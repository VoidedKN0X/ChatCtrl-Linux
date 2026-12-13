// SPDX-License-Identifier: GPL-3.0-only
//! The app's own settings (not the account): a small JSON file in ~/.config/chatctrl.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    /// Keep running (and syncing) when the window is closed, and start at login,
    /// so notifications arrive. On by default, like notifications on Android.
    pub background: bool,
    /// Show message text in notifications.
    pub notification_previews: bool,
    /// "system", "light", "dark" or "black" (as on Android).
    pub theme: String,
}

impl Default for Prefs {
    fn default() -> Self {
        Self { background: true, notification_previews: true, theme: "system".into() }
    }
}

fn path() -> PathBuf {
    gtk::glib::user_config_dir().join("chatctrl").join("settings.json")
}

pub fn load() -> Prefs {
    std::fs::read(path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

pub fn save(p: &Prefs) {
    let path = path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(json) = serde_json::to_vec_pretty(p) {
        let _ = std::fs::write(path, json);
    }
    set_autostart(p.background);
}

/// The login autostart entry that starts ChatCtrl in the background (no window).
pub fn set_autostart(on: bool) {
    let dir = gtk::glib::user_config_dir().join("autostart");
    let file = dir.join("com.vknxworks.ChatCtrl.Background.desktop");
    if !on {
        let _ = std::fs::remove_file(file);
        return;
    }
    let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_else(|_| "chatctrl".into());
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(
        file,
        format!(
            "[Desktop Entry]\nType=Application\nName=ChatCtrl (background)\nComment=Receives ChatCtrl notifications\n\
             Exec={exe} --background\nIcon=com.vknxworks.ChatCtrl\nNoDisplay=true\nX-GNOME-Autostart-enabled=true\n"
        ),
    );
}
