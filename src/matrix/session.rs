// SPDX-License-Identifier: GPL-3.0-only
//! A signed-in account: the client, the sync service and the room list.

use std::sync::Arc;

use anyhow::{Context, Result};
use matrix_sdk::authentication::matrix::MatrixSession;
use matrix_sdk::store::RoomLoadSettings;
use matrix_sdk::Client;
use matrix_sdk_ui::room_list_service::RoomListService;
use matrix_sdk_ui::sync_service::SyncService;

use crate::data::session_store::{self, SessionPaths, StoredAuth, StoredSession};
use crate::matrix::client;

pub struct Session {
    pub client: Client,
    pub sync: Arc<SyncService>,
    pub paths: SessionPaths,
    spaces: tokio::sync::OnceCell<Arc<matrix_sdk_ui::spaces::SpaceService>>,
}

impl Session {
    /// The spaces you're in (made once, on first use).
    pub async fn spaces(&self) -> Arc<matrix_sdk_ui::spaces::SpaceService> {
        self.spaces.get_or_init(|| async { Arc::new(matrix_sdk_ui::spaces::SpaceService::new(self.client.clone()).await) }).await.clone()
    }

    pub fn room_list(&self) -> Arc<RoomListService> {
        self.sync.room_list_service()
    }

    pub fn user_id(&self) -> String {
        self.client.user_id().map(|u| u.to_string()).unwrap_or_default()
    }
}

/// Opens a saved account and starts syncing.
pub async fn restore(stored: StoredSession) -> Result<Arc<Session>> {
    let paths = SessionPaths::for_dir(stored.directory.clone(), stored.db_passphrase.clone());
    let client = client::restore_client(&paths, &stored.homeserver_url, &stored.sliding_sync).await?;
    match stored.auth.clone() {
        StoredAuth::Matrix(s) => {
            client.matrix_auth().restore_session(s, RoomLoadSettings::default()).await?
        }
        StoredAuth::OAuth(s) => client.oauth().restore_session(s, RoomLoadSettings::default()).await?,
    }
    keep_tokens_saved(&client, stored);
    let sync = Arc::new(SyncService::builder(client.clone()).build().await.context("starting sync")?);
    sync.start().await;
    Ok(Arc::new(Session { client, sync, paths, spaces: tokio::sync::OnceCell::new() }))
}

/// OAuth servers rotate tokens: save the new ones so the next start can restore the session.
fn keep_tokens_saved(client: &Client, stored: StoredSession) {
    let client = client.clone();
    let mut changes = client.subscribe_to_session_changes();
    tokio::spawn(async move {
        let mut stored = stored;
        while let Ok(change) = changes.recv().await {
            if !matches!(change, matrix_sdk::SessionChange::TokensRefreshed) {
                continue;
            }
            match client.session() {
                Some(matrix_sdk::AuthSession::Matrix(s)) => stored.auth = StoredAuth::Matrix(s),
                Some(matrix_sdk::AuthSession::OAuth(s)) => stored.auth = StoredAuth::OAuth(*s),
                _ => continue,
            }
            if let Err(e) = session_store::save(&stored).await {
                tracing::warn!("could not save refreshed tokens: {e:#}");
            }
        }
    });
}

/// "Forgot PIN?" while the sign-in is sealed: only this phone's copy goes (every account folder
/// and the keyring item); the session can't be signed out on the server.
pub async fn forget_local() {
    let _ = session_store::clear().await;
    for base in [gtk::glib::user_data_dir(), gtk::glib::user_cache_dir()] {
        let _ = std::fs::remove_dir_all(base.join("chatctrl").join("sessions"));
    }
}

/// Signs out on the server (best effort), then forgets the session and its databases.
pub async fn sign_out(session: Arc<Session>) -> Result<()> {
    if crate::data::prefs::load().push_ntfy {
        crate::notify::push::disable(session.clone()).await;
    }
    session.sync.stop().await;
    let _ = session.client.logout().await;
    session_store::clear().await?;
    session.paths.delete_all();
    Ok(())
}

#[allow(dead_code)]
fn _assert_types(_: MatrixSession) {}
