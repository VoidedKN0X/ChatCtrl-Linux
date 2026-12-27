// SPDX-License-Identifier: GPL-3.0-only
//! The app's own settings (Prefs.kt, LockSettings.kt), not the account's: a small JSON file
//! in ~/.config/chatctrl.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::data::intact::{self, State};
use crate::data::lock;

/// The six chat bubble designs (BubbleStyle in Prefs.kt), in the Android order.
pub const BUBBLE_STYLES: [&str; 6] = ["MODERN", "ROUND", "SHARP", "OUTLINED", "VIVID", "FLAT"];

/// "Lock again" choices: seconds away, -1 for "only when the app restarts" (LockTimeout).
pub const LOCK_TIMEOUTS: [i64; 6] = [0, 60, 300, 900, 3600, -1];

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    // ---- Appearance
    /// "system", "light", "dark" or "black".
    pub theme: String,
    /// "Colour from wallpaper" (on by default since Ctrl Island): the tones come from the phone's
    /// accent colour instead of ChatCtrl's violet. A new key, so the old switch (off by default
    /// before) doesn't carry over.
    pub wallpaper_colour: bool,
    /// Solid panels instead of glass.
    pub reduce_transparency: bool,
    /// One of [BUBBLE_STYLES].
    pub bubble_style: String,

    // ---- Notifications
    /// Message notifications on this device.
    pub notifications: bool,
    /// Keep running (and syncing) when the window is closed, and start at login, so
    /// notifications arrive (Android: background work and push).
    pub background: bool,
    /// Show who wrote what in notifications. `None` until chosen: then it follows the app lock
    /// (shown without it, hidden with it).
    pub notification_content: Option<bool>,
    /// Instant push through ntfy instead of a constant connection while in the background.
    pub push_ntfy: bool,
    /// The ntfy server (https://ntfy.sh unless your own).
    pub ntfy_server: String,
    /// The ntfy topic this device listens on (random, made once).
    pub ntfy_topic: String,

    // ---- Privacy and security
    /// Whether the lock is on is in lock.json since 1.0.21 (lockstate.rs). Written here as well, for an
    /// older version that may be installed again. None: these settings don't say.
    pub app_lock: Option<bool>,
    pub app_lock_fingerprint: bool,
    /// The fingers that were enrolled then (fprint.rs). None: turned on by a version that didn't look.
    pub app_lock_fingers: Option<String>,
    /// One of [LOCK_TIMEOUTS].
    pub lock_timeout: i64,
    /// None: never saved. (What can't be read counts as on, see [load].)
    pub verified_devices_only: Option<bool>,
    pub private_read_receipts: bool,
    pub send_typing: bool,

    // ---- Chats
    pub chat_avatars: bool,
    pub show_read_receipts: bool,
    /// Emoji a double-tap reacts with; empty turns double-tap off.
    pub double_tap_reaction: String,
    pub show_state_events: bool,
    pub send_on_enter: bool,
    pub link_previews: bool,
    pub link_previews_encrypted: bool,

    /// Custom servers signed in to before, newest first (at most 5).
    pub recent_servers: Vec<String>,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            theme: "system".into(),
            wallpaper_colour: true,
            reduce_transparency: false,
            bubble_style: "MODERN".into(),
            notifications: true,
            background: true,
            notification_content: None,
            push_ntfy: false,
            ntfy_server: "https://ntfy.sh".into(),
            ntfy_topic: String::new(),
            app_lock: None,
            app_lock_fingerprint: false,
            app_lock_fingers: None,
            lock_timeout: 0,
            verified_devices_only: None,
            private_read_receipts: false,
            send_typing: true,
            chat_avatars: true,
            show_read_receipts: true,
            double_tap_reaction: "❤️".into(),
            show_state_events: true,
            send_on_enter: false,
            link_previews: true,
            link_previews_encrypted: false,
            recent_servers: Vec::new(),
        }
    }
}

impl Prefs {
    /// "Verified devices only".
    pub fn verified_only(&self) -> bool {
        self.verified_devices_only.unwrap_or(false)
    }

    /// Whether notifications show the sender and the text.
    pub fn show_notification_content(&self) -> bool {
        self.notification_content.unwrap_or(!lock::enabled())
    }
}

/// The settings directory (a test instance gets its own through XDG_CONFIG_HOME).
pub fn config_dir() -> PathBuf {
    gtk::glib::user_config_dir().join("chatctrl")
}

fn path() -> PathBuf {
    config_dir().join("settings.json")
}

/// "Verified devices only" was turned on because the settings couldn't be read.
static DOUBT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn verified_in_doubt() -> bool {
    DOUBT.load(std::sync::atomic::Ordering::Relaxed)
}

static CACHE: std::sync::Mutex<Option<Prefs>> = std::sync::Mutex::new(None);

pub fn load() -> Prefs {
    if let Some(p) = CACHE.lock().unwrap().clone() {
        return p;
    }
    let (mut p, state) = intact::load_checked::<Prefs>(&path());
    if settle(&mut p, state) {
        DOUBT.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    *CACHE.lock().unwrap() = Some(p.clone());
    p
}

/// When it isn't known whether "Verified devices only" was on, it is: else messages' keys would go to devices
/// nobody verified, now and (once the settings are written again) from then on. The window says so (window.rs).
fn settle(p: &mut Prefs, state: State) -> bool {
    let doubt = state.suspect() && p.verified_devices_only.is_none();
    if doubt {
        p.verified_devices_only = Some(true);
    }
    doubt
}

/// The app lock's switch as versions before 1.0.21 kept it here, and how the settings were found.
pub fn lock_switch() -> (bool, State) {
    let (p, state) = intact::load_checked::<Prefs>(&path());
    match p.app_lock {
        Some(on) => (on, state),
        None => (false, if state.suspect() { state } else { State::Missing }),
    }
}

/// Settings that could only partly be read are written again (the file as it was is kept, intact.rs).
pub fn repair() {
    if lock_switch().1 == State::Damaged {
        update(|_| {});
    }
}

/// Every setting was read as it was saved.
pub fn complete() -> bool {
    intact::complete(&path())
}

pub fn save(p: &Prefs) {
    // While it isn't known whether the lock is on, the switch can't be written either.
    if lock::asking() {
        return;
    }
    let p = &Prefs { app_lock: Some(lock::enabled()), ..p.clone() };
    // Only for you (0600): it holds the ntfy topic, which is enough to read ChatCtrl's pushes.
    crate::saved::json(p, |b| intact::write(&path(), b));
    *CACHE.lock().unwrap() = Some(p.clone());
    set_autostart(p.background && p.notifications);
}

/// Changes the settings and saves them; returns the new settings.
pub fn update(f: impl FnOnce(&mut Prefs)) -> Prefs {
    // One at a time: the lock and push change these on other threads. (Never call this from inside `f`.)
    static CHANGING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = CHANGING.lock();
    let mut p = load();
    f(&mut p);
    save(&p);
    p
}

pub fn remember_server(address: &str) {
    if crate::data::servers::STANDARD.iter().any(|s| s.address.eq_ignore_ascii_case(address)) {
        return;
    }
    update(|p| {
        p.recent_servers.retain(|s| !s.eq_ignore_ascii_case(address));
        p.recent_servers.insert(0, address.to_string());
        p.recent_servers.truncate(5);
    });
}

/// The login autostart entry that starts ChatCtrl in the background (no window).
pub fn set_autostart(on: bool) {
    if crate::test_mode() {
        return; // a test instance never starts at login
    }
    let dir = gtk::glib::user_config_dir().join("autostart");
    let file = dir.join("com.vknxworks.ChatCtrl.Background.desktop");
    if !on {
        let _ = std::fs::remove_file(file);
        return;
    }
    let exe = crate::exe_path();
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(
        file,
        format!(
            "[Desktop Entry]\nType=Application\nName=ChatCtrl (background)\nComment=Receives ChatCtrl notifications\n\
             Exec={exe} --background\nIcon=com.vknxworks.ChatCtrl\nNoDisplay=true\nX-GNOME-Autostart-enabled=true\n"
        ),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(json: &str, state: State) -> (bool, bool) {
        let mut p: Prefs = serde_json::from_str(json).unwrap();
        let doubt = settle(&mut p, state);
        (p.verified_only(), doubt)
    }

    #[test]
    fn verified_devices_only_is_on_when_it_isnt_known() {
        for state in [State::Damaged, State::Untouchable] {
            assert_eq!(read("{}", state), (true, true));
            // What could still be read of the file holds.
            assert_eq!(read(r#"{"verified_devices_only":false}"#, state), (false, false));
            assert_eq!(read(r#"{"verified_devices_only":true}"#, state), (true, false));
        }
        // A first start, and settings of an older version.
        assert_eq!(read("{}", State::Missing), (false, false));
        assert_eq!(read("{}", State::Good), (false, false));
    }
}
