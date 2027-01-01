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
    keep_syncing(&sync);
    keep_sending(&client, &sync);
    Ok(Arc::new(Session { client, sync, paths, spaces: tokio::sync::OnceCell::new() }))
}

/// The sync service stops on an error (the server down, a bad gateway, no network): start it
/// again after a growing pause (5 s up to 5 minutes), as Android's sync supervisor does. Only
/// errors are retried; a sync stopped on purpose (resting for push, the app lock) stays stopped.
fn keep_syncing(sync: &Arc<SyncService>) {
    use matrix_sdk_ui::sync_service::State;
    let weak = Arc::downgrade(sync);
    let mut states = sync.state();
    tokio::spawn(async move {
        let mut pause = 5u64;
        while let Some(state) = states.next().await {
            match state {
                State::Error(_) | State::Offline => {
                    tokio::time::sleep(std::time::Duration::from_secs(pause)).await;
                    pause = (pause * 2).min(300);
                    let Some(sync) = weak.upgrade() else { break };
                    if matches!(sync.state().get(), State::Error(_) | State::Offline) {
                        sync.start().await;
                    }
                }
                State::Running => pause = 5,
                _ => {}
            }
        }
    });
}

/// A message that fails because the server can't be reached stops the sending in its chat, and the
/// ones after it would wait for ever: sending goes on after the same growing pause. The same
/// message keeps its number, so one that arrived after all isn't there twice.
fn keep_sending(client: &Client, sync: &Arc<SyncService>) {
    use matrix_sdk_ui::sync_service::State;
    use tokio::sync::broadcast::error::RecvError;
    // Weak, both: a session that was closed (the app lock, signing out) must not be kept, let alone send.
    let (weak, sync) = (client.downgrade(), Arc::downgrade(sync));
    let mut errors = client.send_queue().subscribe_errors();
    tokio::spawn(async move {
        let mut pause = 5u64;
        let mut last = std::time::Instant::now();
        loop {
            let asked = match errors.recv().await {
                // (One the server refuses waits for you: tap to try again, or delete it.)
                Ok(e) if !e.is_recoverable => continue,
                Ok(e) => asked_to_wait(&e.error),
                Err(RecvError::Lagged(_)) => 0,
                Err(RecvError::Closed) => break,
            };
            if last.elapsed().as_secs() > 2 * pause {
                pause = 5;
            }
            let Some(mut states) = sync.upgrade().map(|s| s.state()) else { break };
            // (At once when the server answers again, unless it asked for the pause.)
            let back = async {
                while !matches!(states.next().await, None | Some(State::Running)) {}
            };
            let waited = tokio::time::sleep(std::time::Duration::from_secs(pause.max(asked)));
            tokio::select! {
                () = waited => {}
                () = back, if asked == 0 => {}
            }
            pause = (pause * 2).min(300);
            // Resting (push does the waking) or being closed: nothing goes out before it runs again.
            while matches!(states.get(), State::Idle | State::Terminated) {
                if states.next().await.is_none() {
                    return;
                }
            }
            let Some(client) = weak.get().filter(|_| sync.strong_count() > 0 && !crate::data::reset::pending()) else { break };
            last = std::time::Instant::now();
            // What failed in other chats meanwhile is tried in the same go.
            errors = errors.resubscribe();
            client.send_queue().set_enabled(true).await;
        }
    });
}

/// The seconds a server that has too much to do asks to be left alone (at most an hour).
fn asked_to_wait(e: &matrix_sdk::Error) -> u64 {
    use matrix_sdk::ruma::api::error::{ErrorKind, RetryAfter};
    match e.client_api_error_kind() {
        Some(ErrorKind::LimitExceeded(l)) => match l.retry_after {
            Some(RetryAfter::Delay(d)) => d.as_secs() + 1,
            Some(RetryAfter::DateTime(t)) => t.duration_since(std::time::SystemTime::now()).map_or(0, |d| d.as_secs() + 1),
            None => 0,
        },
        _ => 0,
    }
    .min(3600)
}

/// OAuth servers rotate tokens: save the new ones so the next start can restore the session.
fn keep_tokens_saved(client: &Client, stored: StoredSession) {
    let client = client.clone();
    let mut changes = client.subscribe_to_session_changes();
    tokio::spawn(async move {
        let mut stored = stored;
        while let Ok(change) = changes.recv().await {
            // Being erased, or erased ("Forgot PIN?"): nothing of this sign-in is saved again.
            if crate::data::reset::pending() || !session_store::SessionPaths::for_dir(stored.directory.clone(), String::new()).data_dir.exists() {
                break;
            }
            if let matrix_sdk::SessionChange::UnknownToken(_) = change {
                // The server ended this sign-in (signed out elsewhere, or the token expired): the
                // saved sign-in is useless now, so it goes and you're asked to sign in again.
                let _ = session_store::clear().await;
                gtk::glib::MainContext::default().invoke(|| {
                    if let Some(w) = crate::ui::window::Window::current() {
                        w.session_ended();
                    }
                });
                break;
            }
            if !matches!(change, matrix_sdk::SessionChange::TokensRefreshed) {
                continue;
            }
            match client.session() {
                Some(matrix_sdk::AuthSession::Matrix(s)) => stored.auth = StoredAuth::Matrix(s),
                Some(matrix_sdk::AuthSession::OAuth(s)) => stored.auth = StoredAuth::OAuth(*s),
                _ => continue,
            }
            if let Err(e) = session_store::save_renewed(&stored).await {
                tracing::warn!("could not save refreshed tokens: {e:#}");
            }
        }
    });
}

/// "Forgot PIN?": stops syncing and asks the server to end the session, for at most `wait`.
/// True only when the server did; the caller erases this phone's copy either way.
pub async fn leave_server(session: &Arc<Session>, wait: std::time::Duration) -> bool {
    let _ = tokio::time::timeout(std::time::Duration::from_secs(3), session.sync.stop()).await;
    let work = async {
        crate::notify::push::remove_pusher(session).await;
        session.client.logout().await
    };
    match tokio::time::timeout(wait, work).await {
        Ok(Ok(())) => true,
        Ok(Err(e)) => {
            tracing::warn!("signing out at the server: {e}");
            false
        }
        Err(_) => false,
    }
}

/// Signs out on the server (best effort), then forgets the session and its databases. [older]: also an
/// earlier sign-in that couldn't be read, with its databases (all that are left).
pub async fn sign_out(session: Arc<Session>, older: bool) -> Result<()> {
    if crate::data::prefs::load().push_ntfy {
        crate::notify::push::disable(session.clone()).await;
    }
    session.sync.stop().await;
    super::again::soon(|| session.client.logout()).await;
    session_store::clear().await?;
    session.paths.delete_all();
    if older {
        let gone = async {
            session_store::clear_unreadable().await?;
            tokio::task::spawn_blocking(|| {
                for dir in [gtk::glib::user_data_dir(), gtk::glib::user_cache_dir()] {
                    crate::data::reset::erase_dir(&dir.join("chatctrl").join("sessions"))?;
                }
                anyhow::Ok(())
            })
            .await?
        };
        gone.await.map_err(|e| {
            tracing::warn!("deleting the unreadable sign-in: {e:#}");
            crate::ui::util::Said::t("An earlier sign-in that couldn't be read wasn't deleted completely. Some of it is still on this phone.")
        })?;
    }
    Ok(())
}

#[allow(dead_code)]
fn _assert_types(_: MatrixSession) {}
