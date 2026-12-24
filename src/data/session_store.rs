// SPDX-License-Identifier: GPL-3.0-only
//! Keeps the signed-in account (tokens and the key to the SDK's encrypted databases)
//! in the desktop keyring (Secret Service: GNOME Keyring on Phosh), the Linux
//! counterpart of the Android app's Keystore-encrypted store. One account at a time.

use std::collections::HashMap;
use std::path::PathBuf;

use anyhow::{Context, Result};
use matrix_sdk::authentication::matrix::MatrixSession;
use matrix_sdk::authentication::oauth::OAuthSession;
use serde::{Deserialize, Serialize};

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

fn attributes() -> HashMap<&'static str, &'static str> {
    HashMap::from([("application", crate::app_id()), ("kind", "session")])
}

async fn keyring() -> Result<oo7::Keyring> {
    crate::keyring_open().await.context("the keyring (Secret Service) is not available")
}

/// Whether the saved sign-in is sealed with the app PIN: with the app lock on, unless
/// notifications need the account while ChatCtrl is locked.
pub fn seal_policy() -> bool {
    let p = crate::data::prefs::load();
    p.app_lock && !(p.notifications && p.background)
}

/// What the keyring holds.
pub enum Loaded {
    None,
    Session(StoredSession),
    /// Sealed with the app PIN: unlock first.
    Sealed,
}

/// A keyring that hasn't answered by then counts as silent; its prompt can still be answered.
const ANSWER: std::time::Duration = std::time::Duration::from_secs(15);

async fn read_raw() -> Result<Option<Vec<u8>>> {
    let ask = crate::data::guard::keyring(crate::app_id(), "session", crate::data::guard::Secret::Get);
    match tokio::time::timeout(ANSWER, ask).await {
        Ok(Ok(v)) => Ok(v),
        _ => anyhow::bail!("the keyring didn't answer"),
    }
}

/// The saved session, or None when there is none. Err: the keyring didn't answer, so whether
/// you're signed in isn't known.
pub async fn load() -> Result<Loaded> {
    let Some(raw) = read_raw().await? else { return Ok(Loaded::None) };
    let text = String::from_utf8_lossy(&raw).to_string();
    if crate::data::lock::is_sealed(&text) {
        return Ok(match crate::data::lock::open(&text) {
            Some(plain) => serde_json::from_str(&plain).map(Loaded::Session).unwrap_or(Loaded::None),
            None => Loaded::Sealed,
        });
    }
    Ok(serde_json::from_slice(&raw).map(Loaded::Session).unwrap_or(Loaded::None))
}

async fn write(session: &StoredSession, sealed: bool) -> Result<()> {
    anyhow::ensure!(!crate::data::reset::pending(), "the sign-in is being erased");
    let kr = keyring().await?;
    kr.unlock().await.ok();
    let json = serde_json::to_string(session)?;
    let secret = if sealed { crate::data::lock::seal(&json).unwrap_or(json) } else { json };
    kr.create_item(&format!("ChatCtrl session ({})", session.user_id()), &attributes(), secret.into_bytes(), true)
        .await?;
    Ok(())
}

pub async fn save(session: &StoredSession) -> Result<()> {
    write(session, seal_policy() && crate::data::lock::is_open()).await
}

/// After the app lock or notifications changed: seals or unseals the saved sign-in to match.
pub async fn apply_sealing() {
    if let Ok(Loaded::Session(s)) = load().await {
        let _ = save(&s).await;
    }
}

/// The app lock is being turned off: the sign-in is stored without the PIN again.
/// False: it may still be sealed, so the PIN's key must stay.
#[must_use]
pub async fn unseal_for_good() -> bool {
    match load().await {
        Ok(Loaded::Session(s)) => write(&s, false).await.is_ok(),
        Ok(Loaded::None) => true,
        Ok(Loaded::Sealed) | Err(_) => false,
    }
}

pub async fn clear() -> Result<()> {
    let kr = keyring().await?;
    kr.delete(&attributes()).await?;
    Ok(())
}
