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
    HashMap::from([("application", "com.vknxworks.ChatCtrl"), ("kind", "session")])
}

async fn keyring() -> Result<oo7::Keyring> {
    oo7::Keyring::new().await.context("the keyring (Secret Service) is not available")
}

/// The saved session, or None when there is none.
pub async fn load() -> Result<Option<StoredSession>> {
    let kr = keyring().await?;
    kr.unlock().await.ok();
    let items = kr.search_items(&attributes()).await?;
    let Some(item) = items.first() else { return Ok(None) };
    let secret = item.secret().await?;
    Ok(serde_json::from_slice(&secret).ok())
}

pub async fn save(session: &StoredSession) -> Result<()> {
    let kr = keyring().await?;
    kr.unlock().await.ok();
    let json = serde_json::to_vec(session)?;
    kr.create_item(&format!("ChatCtrl session ({})", session.user_id()), &attributes(), json, true)
        .await?;
    Ok(())
}

pub async fn clear() -> Result<()> {
    let kr = keyring().await?;
    kr.delete(&attributes()).await?;
    Ok(())
}
