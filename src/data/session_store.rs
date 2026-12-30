// SPDX-License-Identifier: GPL-3.0-only
//! Keeps the signed-in account (tokens and the key to the SDK's encrypted databases)
//! in the desktop keyring (Secret Service: GNOME Keyring on Phosh), the Linux
//! counterpart of the Android app's Keystore-encrypted store. One account at a time.

use std::path::PathBuf;
use std::sync::Mutex;

use anyhow::{Context, Result};
use matrix_sdk::authentication::matrix::MatrixSession;
use matrix_sdk::authentication::oauth::OAuthSession;
use serde::{Deserialize, Serialize};

use crate::data::guard::Secret;
use crate::ui::util::Said;

#[derive(Clone, Serialize, Deserialize)]
pub enum StoredAuth {
    Matrix(MatrixSession),
    OAuth(OAuthSession),
}

/// Everything needed to restore a signed-in account after the app restarts.
#[derive(Clone, Serialize, Deserialize)]
pub struct StoredSession {
    pub auth: StoredAuth,
    pub homeserver_url: String,
    /// Passphrase that encrypts the SDK's local databases (messages, keys, cache).
    pub db_passphrase: String,
    /// Folder name under the data and cache dirs that holds this account's databases.
    pub directory: String,
    /// The sliding sync version discovered at sign-in ("stable", "unstable").
    #[serde(default)]
    pub sliding_sync: String,
}

impl StoredSession {
    pub fn user_id(&self) -> String {
        match &self.auth {
            StoredAuth::Matrix(s) => s.meta.user_id.to_string(),
            StoredAuth::OAuth(s) => s.user.meta.user_id.to_string(),
        }
    }
}

/// Where one account's databases live, plus the passphrase that encrypts them.
#[derive(Clone)]
pub struct SessionPaths {
    pub directory: String,
    pub data_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub passphrase: String,
}

impl SessionPaths {
    pub fn new_random() -> Self {
        use base64::Engine;
        use rand::RngCore;
        let mut key = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut key);
        Self::for_dir(uuid::Uuid::new_v4().to_string(), base64::engine::general_purpose::STANDARD.encode(key))
    }

    pub fn for_dir(directory: String, passphrase: String) -> Self {
        let data_dir = gtk::glib::user_data_dir().join("chatctrl").join("sessions").join(&directory);
        let cache_dir = gtk::glib::user_cache_dir().join("chatctrl").join("sessions").join(&directory);
        Self { directory, data_dir, cache_dir, passphrase }
    }

    pub fn create_dirs(&self) -> Result<()> {
        for d in [&self.data_dir, &self.cache_dir] {
            std::fs::create_dir_all(d).with_context(|| format!("creating {}", d.display()))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o700));
            }
        }
        Ok(())
    }

    pub fn delete_all(&self) {
        let _ = std::fs::remove_dir_all(&self.data_dir);
        let _ = std::fs::remove_dir_all(&self.cache_dir);
    }
}

/// The sign-in in use.
const NOW: &str = "session";
/// An earlier sign-in that couldn't be read, kept as it was: it may hold the only key to its messages. The
/// first one keeps its name; others get "-2", "-3", ...
const ASIDE: &str = "session-unreadable";
const ASIDES: u32 = 9;

#[cfg(not(test))]
async fn ask(kind: &str, what: Secret) -> Result<Option<Vec<u8>>> {
    crate::data::guard::keyring(crate::app_id(), kind, what).await.map_err(|()| anyhow::anyhow!("the keyring didn't answer"))
}
#[cfg(test)]
use tests::ask;

fn aside(n: u32) -> String {
    if n == 1 { ASIDE.into() } else { format!("{ASIDE}-{n}") }
}

/// What the item of the sign-in in use held when it was last read or written here (its hash): that one is
/// known, and may be replaced.
static KNOWN: Mutex<Option<u64>> = Mutex::new(None);

fn hash(raw: &[u8]) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    raw.hash(&mut h);
    h.finish()
}

/// Whether the saved sign-in is sealed with the app PIN: with the app lock on, unless
/// notifications need the account while ChatCtrl is locked.
pub fn seal_policy() -> bool {
    let p = crate::data::prefs::load();
    crate::data::lock::enabled() && !(p.notifications && p.background)
}

/// What the keyring holds.
pub enum Loaded {
    None,
    /// You were signed in to this server, but the keyring answers that it holds no sign-in (its item was deleted, or the
    /// keyring was made anew). Not "signed out": that is said.
    Gone(String),
    Session(StoredSession),
    /// Sealed with the app PIN: unlock first.
    Sealed,
    /// There is one, but it can't be opened or isn't understood. Not "signed out", and never thrown away:
    /// signing in again puts it aside first.
    Damaged,
}

/// A keyring that hasn't answered by then counts as silent; its prompt can still be answered.
const ANSWER: std::time::Duration = std::time::Duration::from_secs(15);

/// The server you are signed in to, beside the databases: tells a sign-in that is gone from the keyring from
/// signing out, which removes it.
fn signed_in_to() -> PathBuf {
    gtk::glib::user_data_dir().join("chatctrl").join("signed-in")
}

fn note(session: &StoredSession) {
    let (p, server) = (signed_in_to(), session.homeserver_url.as_bytes());
    if std::fs::read(&p).ok().as_deref() != Some(server) {
        let _ = crate::data::guard::write_private(&p, server);
    }
}

/// What [raw] holds.
fn read(raw: &[u8]) -> Loaded {
    let text = String::from_utf8_lossy(raw);
    if crate::data::lock::is_sealed(&text) {
        return match crate::data::lock::open(&text) {
            Some(plain) => serde_json::from_str(&plain).map_or(Loaded::Damaged, Loaded::Session),
            // Sealed with another key than the one the PIN opened: asking for the PIN again won't help.
            None if crate::data::lock::is_open() => Loaded::Damaged,
            None => Loaded::Sealed,
        };
    }
    serde_json::from_slice(raw).map_or(Loaded::Damaged, Loaded::Session)
}

/// The saved session, or None when there is none. Err: the keyring didn't answer, so whether
/// you're signed in isn't known.
pub async fn load() -> Result<Loaded> {
    let Some(raw) = tokio::time::timeout(ANSWER, ask(NOW, Secret::Get)).await?? else {
        let was = std::fs::read_to_string(signed_in_to()).unwrap_or_default();
        return Ok(if was.is_empty() { Loaded::None } else { Loaded::Gone(was) });
    };
    let l = read(&raw);
    if let Loaded::Session(s) = &l {
        note(s);
        *KNOWN.lock().unwrap() = Some(hash(&raw));
    }
    Ok(l)
}

/// Before the saved sign-in is replaced: one that isn't known and can't be read now is put aside, and read
/// back there. Err: it isn't kept, so nothing may replace it.
async fn keep_unreadable() -> Result<()> {
    let Some(raw) = ask(NOW, Secret::Get).await? else { return Ok(()) };
    if *KNOWN.lock().unwrap() == Some(hash(&raw)) || matches!(read(&raw), Loaded::Session(_)) {
        return Ok(());
    }
    let kept = async {
        for n in 1..=ASIDES {
            let kind = aside(n);
            if ask(&kind, Secret::Get).await?.is_none() {
                ask(&kind, Secret::PutNew { label: "ChatCtrl session (unreadable)".into(), value: raw.clone() }).await?;
            }
            if ask(&kind, Secret::Get).await?.as_ref() == Some(&raw) {
                return anyhow::Ok(());
            }
        }
        anyhow::bail!("no place left")
    };
    kept.await.map_err(|e| {
        tracing::warn!("keeping the unreadable sign-in: {e:#}");
        Said::t("The earlier sign-in couldn't be kept, so the new one wasn't saved. Try again.").into()
    })
}

/// Whether an earlier sign-in that couldn't be read is still kept.
pub async fn has_unreadable() -> Result<bool> {
    Ok(ask(ASIDE, Secret::Get).await?.is_some())
}

/// Deletes the earlier sign-ins that couldn't be read; the first one last, as [has_unreadable] looks there.
pub async fn clear_unreadable() -> Result<()> {
    for n in (1..=ASIDES).rev() {
        if ask(&aside(n), Secret::Get).await?.is_some() {
            ask(&aside(n), Secret::Delete).await?;
        }
    }
    Ok(())
}

async fn write(session: &StoredSession, sealed: bool) -> Result<()> {
    anyhow::ensure!(!crate::data::reset::pending(), "the sign-in is being erased");
    keep_unreadable().await?;
    let json = serde_json::to_string(session)?;
    let secret = if sealed { crate::data::lock::seal(&json).unwrap_or(json) } else { json }.into_bytes();
    let known = hash(&secret);
    ask(NOW, Secret::Put { label: format!("ChatCtrl session ({})", session.user_id()), value: secret }).await?;
    note(session);
    *KNOWN.lock().unwrap() = Some(known);
    Ok(())
}

/// One at a time: whoever writes the saved sign-in, or reads it to write it again (sealed or not). Without this an older sign-in
/// could take the place of one with new tokens, and the server knows the old ones no more.
pub static SAVING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// The sign-in that was saved here last (its directory, a new one for each), empty after signing out, None since the start: new
/// tokens of an earlier one that arrive late don't bring it back.
static LAST: Mutex<Option<String>> = Mutex::new(None);

/// A new sign-in.
pub async fn save(session: &StoredSession) -> Result<()> {
    let _one = SAVING.lock().await;
    write(session, seal_policy() && crate::data::lock::is_open()).await?;
    *LAST.lock().unwrap() = Some(session.directory.clone());
    Ok(())
}

/// New tokens of the sign-in in use.
pub async fn save_renewed(session: &StoredSession) -> Result<()> {
    let _one = SAVING.lock().await;
    if LAST.lock().unwrap().as_ref().is_some_and(|d| *d != session.directory) {
        return Ok(());
    }
    write(session, seal_policy() && crate::data::lock::is_open()).await
}

/// After the app lock or notifications changed, and after an unlock (the lock came on while it was being turned off, or the keyring
/// didn't answer at that time): seals or unseals the saved sign-in to match.
pub async fn apply_sealing() {
    let _one = SAVING.lock().await;
    seal_as_wanted().await;
}

/// The same for who holds [SAVING]. A sign-in that is as it should be isn't written again.
pub async fn seal_as_wanted() {
    let seal = seal_policy();
    // (Sealing needs the lock's key.)
    if seal && !crate::data::lock::is_open() {
        return;
    }
    let Ok(Ok(Some(raw))) = tokio::time::timeout(ANSWER, ask(NOW, Secret::Get)).await else { return };
    if crate::data::lock::is_sealed(&String::from_utf8_lossy(&raw)) == seal {
        return;
    }
    if let Loaded::Session(s) = read(&raw) {
        *KNOWN.lock().unwrap() = Some(hash(&raw));
        let _ = write(&s, seal).await;
    }
}

/// The app lock is being turned off: the sign-in is stored without the PIN again, and so is one put aside
/// that the PIN's key opens. False: something may still be sealed, so the PIN's key must stay. (For who holds [SAVING].)
#[must_use]
pub async fn unseal_for_good() -> bool {
    for n in 1..=ASIDES {
        let kind = aside(n);
        let Ok(raw) = ask(&kind, Secret::Get).await else { return false };
        let Some(plain) = raw.and_then(|r| crate::data::lock::open(&String::from_utf8_lossy(&r))) else { continue };
        if ask(&kind, Secret::Put { label: "ChatCtrl session (unreadable)".into(), value: plain.into_bytes() }).await.is_err() {
            return false;
        }
    }
    match load().await {
        Ok(Loaded::Session(s)) => write(&s, false).await.is_ok(),
        Ok(Loaded::None | Loaded::Gone(_)) => true,
        Ok(Loaded::Sealed | Loaded::Damaged) | Err(_) => false,
    }
}

/// Forgets the sign-in in use. (Those put aside: [clear_unreadable].)
pub async fn clear() -> Result<()> {
    let _one = SAVING.lock().await;
    ask(NOW, Secret::Delete).await?;
    let _ = std::fs::remove_file(signed_in_to());
    *LAST.lock().unwrap() = Some(String::new());
    Ok(())
}

#[cfg(test)]
#[path = "session_store-test.rs"]
mod tests;
