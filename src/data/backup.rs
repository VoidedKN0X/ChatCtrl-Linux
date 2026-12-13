// SPDX-License-Identifier: GPL-3.0-only
//! Back up and restore ChatCtrl's own settings (SettingsBackup.kt), in the same file format as
//! the Android app, so a file moves between the two.
//!
//! Nothing about the account is in it: no sign-in, tokens, keys, PIN, server names or drafts.
//! The app lock's settings stay out too, so a file can never weaken the lock, and so do
//! "Verified devices only" and whether notifications are on. Privacy switches only ever move to
//! the more private side on import.

use serde_json::{json, Map, Value};

use crate::data::prefs::{self, Prefs, BUBBLE_STYLES};

pub const FORMAT: &str = "chatctrl-settings";
pub const VERSION: i64 = 1;
pub const MAX_BYTES: usize = 64 * 1024;

pub const BUBBLE_STYLE: &str = "bubbleStyle";
pub const CHAT_AVATARS: &str = "chatAvatars";
pub const DOUBLE_TAP: &str = "doubleTapReaction";
pub const SHOW_READ_RECEIPTS: &str = "showReadReceipts";
pub const SHOW_ROOM_EVENTS: &str = "showRoomEvents";
pub const SEND_ON_ENTER: &str = "sendOnEnter";
pub const LINK_PREVIEWS: &str = "linkPreviews";
pub const LINK_PREVIEWS_ENCRYPTED: &str = "linkPreviewsEncrypted";
pub const PRIVATE_READ_RECEIPTS: &str = "privateReadReceipts";
pub const SEND_TYPING: &str = "sendTyping";

const BOOLEANS: [&str; 8] = [CHAT_AVATARS, SHOW_READ_RECEIPTS, SHOW_ROOM_EVENTS, SEND_ON_ENTER, LINK_PREVIEWS, LINK_PREVIEWS_ENCRYPTED, PRIVATE_READ_RECEIPTS, SEND_TYPING];

/// The value a privacy switch may be imported to (its more private side).
fn only_towards(key: &str) -> Option<&'static str> {
    match key {
        LINK_PREVIEWS_ENCRYPTED => Some("false"),
        PRIVATE_READ_RECEIPTS => Some("true"),
        SEND_TYPING => Some("false"),
        _ => None,
    }
}

#[derive(Debug)]
pub enum BackupError {
    NotSettings,
    Newer,
}

/// One setting an import would change.
#[derive(Clone, Debug)]
pub struct Change {
    pub key: String,
    pub from: String,
    pub to: String,
}

/// The settings as they are now, by key, in the file's order. Booleans as "true"/"false".
pub fn current(p: &Prefs) -> Vec<(&'static str, String)> {
    vec![
        (BUBBLE_STYLE, p.bubble_style.clone()),
        (CHAT_AVATARS, p.chat_avatars.to_string()),
        (DOUBLE_TAP, p.double_tap_reaction.clone()),
        (SHOW_READ_RECEIPTS, p.show_read_receipts.to_string()),
        (SHOW_ROOM_EVENTS, p.show_state_events.to_string()),
        (SEND_ON_ENTER, p.send_on_enter.to_string()),
        (LINK_PREVIEWS, p.link_previews.to_string()),
        (LINK_PREVIEWS_ENCRYPTED, p.link_previews_encrypted.to_string()),
        (PRIVATE_READ_RECEIPTS, p.private_read_receipts.to_string()),
        (SEND_TYPING, p.send_typing.to_string()),
    ]
}

pub fn export(p: &Prefs) -> String {
    let mut settings = Map::new();
    for (k, v) in current(p) {
        if BOOLEANS.contains(&k) {
            settings.insert(k.into(), Value::Bool(v == "true"));
        } else {
            settings.insert(k.into(), Value::String(v));
        }
    }
    let created = gtk::glib::DateTime::now_utc().ok().and_then(|d| d.format_iso8601().ok()).map(|s| s.to_string()).unwrap_or_default();
    serde_json::to_string_pretty(&json!({
        "format": FORMAT,
        "version": VERSION,
        "appVersion": concat!(env!("CARGO_PKG_VERSION"), " (Linux)"),
        "createdAt": created,
        "settings": settings,
    }))
    .unwrap_or_default()
}

/// Reads a backup file into the settings it holds (only keys and values this version knows).
pub fn parse(text: &str) -> Result<Vec<(String, String)>, BackupError> {
    let root: Value = serde_json::from_str(text).map_err(|_| BackupError::NotSettings)?;
    if root.get("format").and_then(Value::as_str) != Some(FORMAT) {
        return Err(BackupError::NotSettings);
    }
    if root.get("version").and_then(Value::as_i64).unwrap_or(0) > VERSION {
        return Err(BackupError::Newer);
    }
    let s = root.get("settings").and_then(Value::as_object).ok_or(BackupError::NotSettings)?;
    let mut out = Vec::new();
    for key in BOOLEANS {
        if let Some(b) = s.get(key).and_then(Value::as_bool) {
            out.push((key.to_string(), b.to_string()));
        }
    }
    if let Some(name) = s.get(BUBBLE_STYLE).and_then(Value::as_str) {
        if BUBBLE_STYLES.contains(&name) {
            out.push((BUBBLE_STYLE.to_string(), name.to_string()));
        }
    }
    if let Some(emoji) = s.get(DOUBLE_TAP).and_then(Value::as_str) {
        if emoji.chars().count() <= 16 && !emoji.chars().any(|c| c.is_control() || c.is_whitespace()) {
            out.push((DOUBLE_TAP.to_string(), emoji.to_string()));
        }
    }
    Ok(out)
}

/// What applying [file] would change, in the order of [current]. Privacy switches only move one way.
pub fn changes(p: &Prefs, file: &[(String, String)]) -> Vec<Change> {
    current(p)
        .into_iter()
        .filter_map(|(key, old)| {
            let new = file.iter().find(|(k, _)| k == key)?.1.clone();
            if new == old {
                return None;
            }
            if let Some(allowed) = only_towards(key) {
                if new != allowed {
                    return None;
                }
            }
            Some(Change { key: key.to_string(), from: old, to: new })
        })
        .collect()
}

pub fn apply(changes: &[Change]) {
    prefs::update(|p| {
        for c in changes {
            let on = c.to == "true";
            match c.key.as_str() {
                BUBBLE_STYLE => p.bubble_style = c.to.clone(),
                CHAT_AVATARS => p.chat_avatars = on,
                DOUBLE_TAP => p.double_tap_reaction = c.to.clone(),
                SHOW_READ_RECEIPTS => p.show_read_receipts = on,
                SHOW_ROOM_EVENTS => p.show_state_events = on,
                SEND_ON_ENTER => p.send_on_enter = on,
                LINK_PREVIEWS => p.link_previews = on,
                LINK_PREVIEWS_ENCRYPTED if !on => p.link_previews_encrypted = false,
                PRIVATE_READ_RECEIPTS if on => p.private_read_receipts = true,
                SEND_TYPING if !on => p.send_typing = false,
                _ => {}
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_privacy() {
        let mut p = Prefs::default();
        p.private_read_receipts = true;
        p.bubble_style = "VIVID".into();
        let file = parse(&export(&p)).unwrap();
        let fresh = Prefs::default();
        let ch = changes(&fresh, &file);
        assert!(ch.iter().any(|c| c.key == BUBBLE_STYLE && c.to == "VIVID"));
        assert!(ch.iter().any(|c| c.key == PRIVATE_READ_RECEIPTS));
        // A file can't turn private receipts off.
        let ch2 = changes(&p, &parse(&export(&fresh)).unwrap());
        assert!(!ch2.iter().any(|c| c.key == PRIVATE_READ_RECEIPTS));
        assert!(matches!(parse("{\"format\":\"chatctrl-settings\",\"version\":9,\"settings\":{}}"), Err(BackupError::Newer)));
    }
}
