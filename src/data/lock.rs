// SPDX-License-Identifier: GPL-3.0-only
//! The app lock (LockVault.kt, AppLock.kt): an app PIN of its own that encrypts your saved sign-in.
//!
//! - A random 32-byte vault key seals the saved sign-in and the key to the encrypted message store
//!   (ChaCha20-Poly1305), unless notifications need the account while ChatCtrl is locked. It is kept in the keyring wrapped
//!   with a key stretched from the PIN (600,000 rounds of PBKDF2-SHA256), and only exists in memory
//!   while ChatCtrl is unlocked. The PIN itself is never stored.
//! - Fingerprint unlock (fprintd) releases a second copy of the vault key kept in the keyring; the
//!   PIN is still needed after the phone restarts and at least every 72 hours.
//! - Wrong PINs: after 5 tries a wait of 30 seconds, doubling up to 15 minutes. The wait is measured
//!   on the monotonic clock and survives restarting the app or the phone.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use chacha20poly1305::aead::{Aead, KeyInit};
use base64::Engine;
use rand::RngCore;
use serde::{Deserialize, Serialize};

use crate::data::guard;
use crate::data::intact::Start;
use crate::data::lockstate::{Counter, LockFile, Record};

pub const PIN_MIN: usize = 6;
pub const PIN_MAX: usize = 12;
const SEALED: &str = "vault1:";
const ROUNDS: u32 = 600_000;
const MAX_TRIES: u32 = 5;
const PIN_EVERY_S: i64 = 72 * 3600;

static KEY: Mutex<Option<[u8; 32]>> = Mutex::new(None);
/// The lock screen is showing (or should): requests wait, nothing is sent.
static LOCKED: AtomicBool = AtomicBool::new(false);
static UNLOCKED_ONCE: AtomicBool = AtomicBool::new(false);

fn b64() -> base64::engine::GeneralPurpose {
    base64::engine::general_purpose::STANDARD
}

fn now_s() -> i64 {
    gtk::glib::monotonic_time() / 1_000_000
}

fn boot_id() -> String {
    std::fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap_or_default().trim().to_string()
}

/// Keyring calls give up after this: a keyring that never answers (or an unlock prompt nobody
/// sees) must not leave the app waiting for ever.
const KEYRING_WAIT: std::time::Duration = std::time::Duration::from_secs(15);

/// One keyring request (guard.rs's one function). Err: it didn't answer, so nothing is known.
async fn kr(kind: &str, what: guard::Secret) -> Result<Option<Vec<u8>>, ()> {
    guard::ask_again();
    tokio::time::timeout(KEYRING_WAIT, guard::keyring(crate::app_id(), kind, what)).await.map_err(|_| ())?
}

async fn kr_put(kind: &str, label: &str, value: Vec<u8>) -> bool {
    kr(kind, guard::Secret::Put { label: label.to_string(), value }).await.is_ok()
}

async fn kr_delete(kind: &str) -> bool {
    kr(kind, guard::Secret::Delete).await.is_ok()
}

fn aes_seal(key: &[u8; 32], plain: &[u8]) -> Vec<u8> {
    let c = chacha20poly1305::ChaCha20Poly1305::new_from_slice(key).expect("key");
    let mut iv = [0u8; 12];
    rand::thread_rng().fill_bytes(&mut iv);
    let nonce = chacha20poly1305::Nonce::try_from(&iv[..]).expect("nonce");
    let mut out = iv.to_vec();
    out.extend(c.encrypt(&nonce, plain).expect("encrypt"));
    out
}

fn aes_open(key: &[u8; 32], data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 28 {
        return None;
    }
    let c = chacha20poly1305::ChaCha20Poly1305::new_from_slice(key).ok()?;
    let nonce = chacha20poly1305::Nonce::try_from(&data[..12]).ok()?;
    c.decrypt(&nonce, &data[12..]).ok()
}

/// The key that wraps the vault key: the PIN stretched (PBKDF2), then, from version 2 on, keyed with
/// the pepper from the keyring (HMAC-SHA256, as one PBKDF2 round), so the wrapped key alone isn't
/// enough to try PINs against.
fn kek(pin: &str, salt: &[u8], pepper: Option<&[u8; 32]>) -> [u8; 32] {
    let mut out = [0u8; 32];
    pbkdf2::pbkdf2_hmac::<sha2::Sha256>(pin.as_bytes(), salt, ROUNDS, &mut out);
    if let Some(p) = pepper {
        let mut mixed = [0u8; 32];
        pbkdf2::pbkdf2_hmac::<sha2::Sha256>(&out, p, 1, &mut mixed);
        guard::wipe(&mut out);
        out = mixed;
    }
    out
}

/// What [VaultFile::v] is for a key wrapped with the pepper.
const WITH_PEPPER: u32 = 2;

#[derive(Serialize, Deserialize, Default)]
struct VaultFile {
    salt: String,
    wrapped: String,
    pin_len: usize,
    /// 0 (releases before the pepper): PBKDF2 only. 2: with the keyring pepper.
    #[serde(default)]
    v: u32,
}

// ---------- State on disk (not secret) ----------

/// lock.json (lockstate.rs).
#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct LockState {
    /// None: written by a version before 1.0.21, which kept the switch in the settings.
    on: Option<bool>,
    failed: u32,
    lockout_remaining_s: i64,
    lockout_base_s: i64,
    lockout_boot: String,
    pin_used_s: i64,
    pin_used_boot: String,
}

impl Record for LockState {
    fn on(&self) -> Option<bool> {
        self.on
    }
    fn turn_on(&mut self) {
        self.on = Some(true);
    }
    fn off() -> Self {
        LockState { on: Some(false), ..Default::default() }
    }
    fn counter(&self) -> Counter {
        Counter { failed: self.failed, wait: self.lockout_remaining_s * 1000, base: self.lockout_base_s * 1000, boot: self.lockout_boot.clone() }
    }
    fn set_counter(&mut self, c: Counter) {
        (self.failed, self.lockout_remaining_s, self.lockout_base_s, self.lockout_boot) = (c.failed, (c.wait + 999) / 1000, c.base / 1000, c.boot);
    }
    fn pin_used(&mut self, now: i64, boot: String) {
        (self.pin_used_s, self.pin_used_boot) = (now / 1000, boot);
    }
}

static FILE: std::sync::LazyLock<LockFile<LockState>> = std::sync::LazyLock::new(|| {
    // Data from before: anything else in the app's own folders.
    let others = |d: std::fs::ReadDir| d.flatten().any(|e| !e.file_name().to_string_lossy().starts_with("lock.json"));
    let (config, data) = (crate::data::prefs::config_dir(), gtk::glib::user_data_dir().join("chatctrl"));
    let used = [&config, &data].iter().any(|d| std::fs::read_dir(d).is_ok_and(others));
    LockFile::new(data.join("lock.json"), Some(crate::data::prefs::lock_switch), used, || gtk::glib::monotonic_time() / 1000, boot_id)
});

/// First of all at the start, before anything is written.
pub fn init() {
    std::sync::LazyLock::force(&FILE);
}

/// The PIN was right, but that couldn't be written down (a full phone).
static UNSAVED: AtomicBool = AtomicBool::new(false);

/// True once after that, for the window that tells you.
pub fn take_unsaved() -> bool {
    UNSAVED.swap(false, Ordering::SeqCst)
}

/// The lock is off because its file was damaged and the keyring knew of no lock.
pub fn lost() -> bool {
    FILE.lost() && !enabled()
}

/// Which of the lock's two files that is, for the message.
pub fn lost_file() -> std::path::PathBuf {
    let p = gtk::glib::user_data_dir().join("chatctrl/lock.json");
    if crate::intact::complete(&p) { p.with_file_name("lock.json.copy") } else { p }
}

// ---------- The keyring's copy of the lock state ----------

/// The keyring also knows that a lock is set and how many wrong PINs there were, so deleting
/// the app's files neither turns the lock off nor resets the wait.
async fn sync_mark() {
    let _ = tokio::task::spawn_blocking(move || {
        let m = FILE.mark();
        if m.on {
            guard::mark_save(crate::app_id(), &m);
        } else {
            let _ = guard::mark_clear(crate::app_id());
        }
    })
    .await;
}

/// What [reconcile] changed.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Settled {
    Nothing,
    /// The keyring knows of a lock that the files don't show: the caller shows the lock screen.
    TurnedOn,
    /// The files couldn't say whether there is a lock, and the keyring knows of none.
    Open,
}

/// Call once at start (on a thread: it asks the keyring), and again while [asking]: brings the app's files
/// and the keyring's copy in line. A lock the keyring knows of is on even when the files are gone, and the
/// larger wrong-PIN count and wait win. A lock set by a release before this is written to the keyring
/// here. With a keyring that doesn't answer, the files are what counts.
pub fn reconcile() -> Settled {
    let asked = asking();
    FILE.take_over();
    let Ok(mark) = guard::mark_load(crate::app_id()) else { return Settled::Nothing };
    let marked = mark.is_some_and(|m| m.on);
    // Without a mark, what a PIN is checked with says that there is a lock (from before there was a mark).
    let mut pin_kept = false;
    if asked && !marked {
        match crate::rt::rt().block_on(kr("vault", guard::Secret::Get)) {
            Ok(v) => pin_kept = v.is_some(),
            Err(()) => return Settled::Nothing,
        }
    }
    let turned_on = FILE.settle(mark.as_ref(), pin_kept);
    let m = FILE.mark();
    if m.on && !marked {
        guard::mark_save(crate::app_id(), &m);
    }
    if turned_on {
        Settled::TurnedOn
    } else if asked && !enabled() {
        Settled::Open
    } else {
        Settled::Nothing
    }
}

// ---------- Public API ----------

/// The lock is on, or it isn't known yet whether it is ([asking]).
pub fn enabled() -> bool {
    FILE.status() != Start::Open
}

/// The files can't say whether there is a lock: nothing of the app shows until the keyring has said it.
pub fn asking() -> bool {
    FILE.status() == Start::AskKeyring
}

/// The tests of what the lock seals: as if a PIN had just opened the lock with this key.
#[cfg(test)]
pub fn set_key(k: Option<[u8; 32]>) {
    *KEY.lock().unwrap() = k;
}

pub fn is_open() -> bool {
    KEY.lock().unwrap().is_some()
}

/// ChatCtrl is locked: the lock screen shows and nothing is sent.
pub fn is_locked() -> bool {
    LOCKED.load(Ordering::SeqCst)
}

pub fn is_sealed(v: &str) -> bool {
    v.starts_with(SEALED)
}

pub fn seal(plain: &str) -> Option<String> {
    let k = (*KEY.lock().unwrap())?;
    Some(format!("{SEALED}{}", b64().encode(aes_seal(&k, plain.as_bytes()))))
}

pub fn open(sealed: &str) -> Option<String> {
    let k = (*KEY.lock().unwrap())?;
    let raw = b64().decode(sealed.strip_prefix(SEALED)?).ok()?;
    String::from_utf8(aes_open(&k, &raw)?).ok()
}

/// Too obvious PINs (all the same digit, or a run like 123456) are refused.
pub fn too_easy(pin: &str) -> bool {
    let distinct: std::collections::HashSet<char> = pin.chars().collect();
    distinct.len() == 1 || "0123456789012".contains(pin) || "9876543210987".contains(pin)
}

async fn store_pin(pin: &str, key: &[u8; 32]) -> bool {
    PIN_UNCLEAR.store(false, Ordering::SeqCst);
    let mut salt = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut salt);
    let p = pin.to_string();
    // Without the pepper (a keyring that doesn't answer) nothing is stored: the old PIN stays.
    let Some(mut k) = tokio::task::spawn_blocking(move || guard::pepper(crate::app_id(), true).ok().flatten().map(|pepper| kek(&p, &salt, Some(&pepper)))).await.ok().flatten() else { return false };
    let wrapped = aes_seal(&k, key);
    guard::wipe(&mut k);
    let file = VaultFile { salt: b64().encode(salt), wrapped: b64().encode(wrapped), pin_len: pin.len(), v: WITH_PEPPER };
    let bytes = serde_json::to_vec(&file).unwrap_or_default();
    guard::ask_again();
    let saved = guard::keyring_save(crate::app_id(), "vault", None, "ChatCtrl app lock", bytes, KEYRING_WAIT).await;
    PIN_UNCLEAR.store(saved == guard::Saved::Unclear, Ordering::SeqCst);
    saved == guard::Saved::Yes
}

/// The last new PIN: the keyring didn't say what came of it, so the old one or the new one may hold.
static PIN_UNCLEAR: AtomicBool = AtomicBool::new(false);

pub fn pin_unclear() -> bool {
    PIN_UNCLEAR.load(Ordering::SeqCst)
}

/// Turns the app lock on with [pin]: the saved sign-in is sealed from now on (unless notifications are on).
pub async fn set_up(pin: String) -> bool {
    // Never over a lock that's on: that would replace its PIN without asking for it.
    if enabled() {
        return false;
    }
    let mut key = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut key);
    if !store_pin(&pin, &key).await {
        return false;
    }
    if !FILE.by_pin(|_| {}) {
        kr_delete("vault").await;
        return false;
    }
    *KEY.lock().unwrap() = Some(key);
    crate::data::prefs::update(|_| {});
    UNLOCKED_ONCE.store(true, Ordering::SeqCst);
    sync_mark().await;
    crate::data::session_store::apply_sealing().await;
    true
}

/// A new PIN for the same vault key (needs it open).
pub async fn change_pin(pin: String) -> bool {
    let Some(key) = *KEY.lock().unwrap() else { return false };
    let ok = store_pin(&pin, &key).await;
    if ok {
        FILE.by_pin(|_| {});
    }
    ok
}

/// The keyring no longer says that a lock is set. First of all, as that alone would bring the lock
/// back with no PIN that opens it. False: the keyring didn't answer.
async fn clear_mark() -> bool {
    guard::ask_again();
    tokio::task::spawn_blocking(|| guard::mark_clear(crate::app_id())).await.unwrap_or(false)
}

/// Turns the app lock off (after the PIN was checked): the saved sign-in is unsealed first.
/// False: the keyring didn't answer; the lock is still on and nothing changed.
#[must_use]
pub async fn disable_since(at: u32) -> bool {
    // (Asked for when the app had been locked `at` times: when the lock comes on meanwhile, it stays on.)
    let _one = crate::data::session_store::SAVING.lock().await;
    if !clear_mark().await {
        return false;
    }
    if !crate::data::session_store::unseal_for_good().await {
        // The sign-in may still need the PIN's key: everything stays as it was.
        sync_mark().await;
        return false;
    }
    // (The keyring can take long to answer: locked again meanwhile.)
    if locks() != at || !FILE.turn_off() {
        sync_mark().await;
        // (Locked: the key is gone, so this seals nothing; the next unlock does.)
        crate::data::session_store::seal_as_wanted().await;
        return false;
    }
    crate::data::prefs::update(|p| p.app_lock_fingerprint = false);
    kr_delete("vault").await;
    kr_delete("vault-bio").await;
    drop_key();
    LOCKED.store(false, Ordering::SeqCst);
    let _ = tokio::task::spawn_blocking(|| {
        guard::pepper_clear(crate::app_id());
    })
    .await;
    true
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum PinResult {
    Ok,
    /// The right one, but the app locked meanwhile.
    Locked,
    Wrong,
    LockedOut,
    /// The keyring didn't answer, so the PIN couldn't be checked. Not counted.
    NoKeyring,
    /// What the PIN is checked with is gone from the keyring. The PIN isn't wrong; not counted.
    KeyGone,
}

/// One PIN check at a time: a second try (say, Enter on a keyboard while the first is still being
/// checked) waits its turn, and then sees the wait a wrong PIN before it may have started.
static PIN_GATE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// The PIN on the lock page.
pub async fn unlock_with_pin(pin: String) -> PinResult {
    check_pin(pin, || true).await
}

/// The PIN for something inside the app, asked when it had been locked `at` times. When the lock comes on while the PIN is checked,
/// the key stays away: [PinResult::Locked].
pub async fn confirm_with_pin(pin: String, at: u32) -> PinResult {
    check_pin(pin, move || locks() == at).await
}

/// Checks [pin] (slow on purpose). Every try is counted before it's checked.
async fn check_pin(pin: String, still: impl Fn() -> bool + Send) -> PinResult {
    let _gate = PIN_GATE.lock().await;
    if lockout_remaining() > 0 {
        return PinResult::LockedOut;
    }
    // (Without [KEYRING_WAIT]: every step has its own limit in guard.rs, and the question about the keyring's
    // password stays up for two minutes, so there is time to type it.)
    guard::ask_again();
    let file = match guard::keyring(crate::app_id(), "vault", guard::Secret::Get).await {
        Ok(Some(b)) => serde_json::from_slice::<VaultFile>(&b).ok(),
        Ok(None) => None,
        Err(()) => return PinResult::NoKeyring,
    };
    let Some((file, salt, wrapped)) = file.and_then(|f| Some((b64().decode(&f.salt).ok()?, b64().decode(&f.wrapped).ok()?)).map(|(s, w)| (f, s, w))) else { return PinResult::KeyGone };
    let peppered = file.v >= WITH_PEPPER;
    let pepper = if peppered {
        match tokio::task::spawn_blocking(|| guard::pepper(crate::app_id(), false)).await.unwrap_or(Err(())) {
            Ok(Some(p)) => Some(p),
            Ok(None) => return PinResult::KeyGone,
            Err(()) => return PinResult::NoKeyring,
        }
    } else {
        None
    };
    let (fails, counted) = FILE.count();
    let pin2 = pin.clone();
    let Ok(mut k) = tokio::task::spawn_blocking(move || kek(&pin2, &salt, pepper.as_ref())).await else { return PinResult::Wrong };
    match aes_open(&k, &wrapped).and_then(|v| <[u8; 32]>::try_from(v.as_slice()).ok()) {
        Some(key) => {
            guard::wipe(&mut k);
            // (It opens also when nothing can be written.)
            let put = {
                let mut open = KEY.lock().unwrap();
                // (Asked while it is held: locking counts first and then takes the key away.)
                let put = still();
                if put {
                    *open = Some(key);
                }
                put
            };
            UNSAVED.store(!FILE.by_pin(|_| {}), Ordering::SeqCst);
            // A PIN from a release before the pepper is wrapped again with it (the old item stays
            // as it was when that doesn't work, and is tried again next time).
            if !peppered {
                let _ = store_pin(&pin, &key).await;
            }
            sync_mark().await;
            if put { PinResult::Ok } else { PinResult::Locked }
        }
        None => {
            guard::wipe(&mut k);
            let wait_s = if fails >= MAX_TRIES { (30i64 << ((fails - MAX_TRIES) / MAX_TRIES).min(5)).min(900) } else { 0 };
            FILE.wrong(wait_s * 1000, counted);
            sync_mark().await;
            PinResult::Wrong
        }
    }
}

/// The fingerprint may not be used now: after a restart, or 72 hours after the PIN was last used.
pub fn pin_required() -> bool {
    let st = FILE.state();
    st.pin_used_boot != boot_id() || now_s() - st.pin_used_s > PIN_EVERY_S
}

/// Seconds of wrong-PIN wait left (0 when none).
pub fn lockout_remaining() -> i64 {
    (FILE.wait_left() + 999) / 1000
}

/// The fingers that may unlock: those enrolled when that was turned on. None: turned on by a version that didn't look.
pub fn fingers() -> Option<String> {
    crate::data::prefs::load().app_lock_fingers
}

/// After a PIN: the fingers there are now, for who turned it on before this was kept.
pub fn note_fingers(fingers: String) {
    if !fingers.is_empty() && crate::data::prefs::load().app_lock_fingerprint && self::fingers().is_none() {
        crate::data::prefs::update(|p| p.app_lock_fingers = Some(fingers));
    }
}

/// Fingerprint unlock on, for these fingers: a copy of the vault key for fprintd to release.
pub async fn enable_fingerprint(fingers: String) -> bool {
    let Some(key) = *KEY.lock().unwrap() else { return false };
    if !kr_put("vault-bio", "ChatCtrl fingerprint unlock", key.to_vec()).await {
        return false;
    }
    crate::data::prefs::update(|p| (p.app_lock_fingerprint, p.app_lock_fingers) = (true, Some(fingers)));
    true
}

pub async fn disable_fingerprint() {
    kr_delete("vault-bio").await;
    crate::data::prefs::update(|p| p.app_lock_fingerprint = false);
}

/// After fprintd matched: opens the vault with the fingerprint copy. Not when the app was locked again since `at`.
pub async fn unlock_with_fingerprint(at: u32) -> bool {
    if pin_required() || lockout_remaining() > 0 {
        return false;
    }
    let Ok(Some(v)) = kr("vault-bio", guard::Secret::Get).await else { return false };
    let Ok(key) = <[u8; 32]>::try_from(v.as_slice()) else { return false };
    let mut open = KEY.lock().unwrap();
    // (Asked while it is held: locking counts first and then takes the key away.)
    if locks() != at {
        return false;
    }
    *open = Some(key);
    true
}

/// The keyring is open, or its question was answered (it stays up for two minutes).
pub async fn keyring_opens() -> bool {
    guard::ask_again();
    guard::keyring(crate::app_id(), "vault", guard::Secret::Get).await.is_ok()
}

/// "Forgot PIN?": the vault and its copies go (the account is signed out by the caller).
/// False: the keyring didn't answer; the lock is still on and nothing changed.
#[must_use]
pub async fn reset() -> bool {
    if !clear_mark().await {
        return false;
    }
    if !FILE.turn_off() {
        sync_mark().await;
        return false;
    }
    drop_key();
    crate::data::prefs::update(|p| p.app_lock_fingerprint = false);
    kr_delete("vault").await;
    kr_delete("vault-bio").await;
    LOCKED.store(false, Ordering::SeqCst);
    let _ = tokio::task::spawn_blocking(|| {
        guard::pepper_clear(crate::app_id());
    })
    .await;
    FILE.forget()
}

/// The key leaves memory, overwritten first.
fn drop_key() {
    let mut k = KEY.lock().unwrap();
    if let Some(key) = k.as_mut() {
        guard::wipe(key);
    }
    *k = None;
}

// ---------- Locking and unlocking the app ----------

/// How often the app was locked: a request from before that has ended.
static LOCKS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

pub fn locks() -> u32 {
    LOCKS.load(Ordering::SeqCst)
}

/// Locks now: the key leaves memory (the window closes the account when it's sealed).
pub fn lock() {
    if !enabled() {
        return;
    }
    LOCKED.store(true, Ordering::SeqCst);
    LOCKS.fetch_add(1, Ordering::SeqCst);
    drop_key();
}

pub fn unlocked() {
    LOCKED.store(false, Ordering::SeqCst);
    super::away::here();
    UNLOCKED_ONCE.store(true, Ordering::SeqCst);
}

/// Whether the lock screen should show now (at start, or after the "Lock again" time away).
pub fn needs_unlock() -> bool {
    if !enabled() {
        return false;
    }
    if is_locked() || !UNLOCKED_ONCE.load(Ordering::SeqCst) || !is_open() {
        return true;
    }
    let timeout = crate::data::prefs::load().lock_timeout;
    super::away::must_lock((timeout >= 0).then_some(timeout * 1000))
}
