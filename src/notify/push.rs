// SPDX-License-Identifier: GPL-3.0-only
//! Instant push through ntfy (Push.kt, UnifiedPush.kt), the Linux way: ChatCtrl registers a
//! Matrix pusher that goes to your ntfy server's own Matrix gateway, and its background process
//! listens to that ntfy topic over one HTTP stream. While the window is closed the constant
//! connection to the homeserver can then rest; each push wakes ChatCtrl, which fetches and
//! decrypts the message itself. A push only carries the room and event IDs.

use std::sync::{Arc, Mutex};

use anyhow::{anyhow, Result};
use matrix_sdk::ruma::api::client::push::{PusherIds, PusherInit, PusherKind};
use matrix_sdk::ruma::push::{HttpPusherData, PushFormat};
use matrix_sdk::ruma::{OwnedEventId, OwnedRoomId};
use rand::Rng;

use crate::matrix::session::Session;
use crate::rt;

const APP_ID: &str = "com.vknxworks.ChatCtrl.linux";

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Off,
    Registering,
    Active,
    Failed(String),
}

static STATUS: Mutex<Status> = Mutex::new(Status::Off);
static LISTENER: Mutex<Option<tokio::task::JoinHandle<()>>> = Mutex::new(None);
static RESTING: Mutex<Option<tokio::task::JoinHandle<()>>> = Mutex::new(None);
/// The signed-in session, for pushes that come through NtfyCtrl.
static SESSION: Mutex<Option<Arc<Session>>> = Mutex::new(None);

pub fn status() -> Status {
    STATUS.lock().unwrap().clone()
}

fn set_status(s: Status) {
    *STATUS.lock().unwrap() = s;
}

fn server() -> String {
    crate::data::prefs::load().ntfy_server.trim().trim_end_matches('/').to_string()
}

fn endpoint(server: &str, topic: &str) -> String {
    format!("{server}/{topic}?up=1")
}

fn gateway(server: &str) -> String {
    format!("{server}/_matrix/push/v1/notify")
}

/// Starts listening when push is on (at sign-in and start).
pub fn start(session: &Arc<Session>) {
    *SESSION.lock().unwrap() = Some(session.clone());
    let p = crate::data::prefs::load();
    if !p.push_ntfy || p.ntfy_topic.is_empty() {
        crate::ntfyctrl::unregister();
        return;
    }
    set_status(Status::Active);
    listen(session.clone(), server(), p.ntfy_topic);
}

/// NtfyCtrl listens instead of ChatCtrl's own stream: with background mode on (ChatCtrl keeps
/// running for its sync anyway) and NtfyCtrl switched on.
fn handed_over(p: &crate::data::prefs::Prefs) -> bool {
    p.background && p.notifications && crate::ntfyctrl::in_use()
}

fn register_topic(server: &str, topic: &str) {
    crate::ntfyctrl::register(&crate::ntfyctrl::Registration {
        name: "ChatCtrl",
        enabled: true,
        topics: vec![(server.to_string(), topic.to_string())],
        check_every_min: 0,
        first_check_after_s: 0,
        push_min_gap_s: 0,
        extra_checks: vec![],
        // ChatCtrl's background mode (its sync) starts it at login itself.
        resident: false,
        background_args: vec![],
        categories: vec![],
        settings_action: String::new(),
    });
}

/// A push NtfyCtrl handed over (the ntfy message's text). False when no session is up yet.
pub fn pushed(body: &str) -> bool {
    let Some(session) = SESSION.lock().unwrap().clone() else { return false };
    let body = body.to_string();
    rt::rt().spawn(async move { handle_body(&session, &body).await });
    true
}

pub fn stop(_session: &Arc<Session>) {
    crate::ntfyctrl::unregister();
    if let Some(h) = LISTENER.lock().unwrap().take() {
        h.abort();
    }
    if let Some(h) = RESTING.lock().unwrap().take() {
        h.abort();
    }
}

fn listen(session: Arc<Session>, server: String, topic: String) {
    if let Some(h) = LISTENER.lock().unwrap().take() {
        h.abort();
    }
    if handed_over(&crate::data::prefs::load()) {
        register_topic(&server, &topic);
        return;
    }
    crate::ntfyctrl::unregister();
    let handle = rt::rt().spawn(async move {
        let http = matrix_sdk::reqwest::Client::builder().referer(false).user_agent(crate::matrix::client::USER_AGENT).build().unwrap_or_default();
        let mut backoff = 2u64;
        loop {
            let url = format!("{server}/{topic}/json");
            match http.get(&url).send().await {
                Ok(mut resp) if resp.status().is_success() => {
                    backoff = 2;
                    let mut buf = Vec::<u8>::new();
                    while let Ok(Some(chunk)) = resp.chunk().await {
                        buf.extend_from_slice(&chunk);
                        while let Some(i) = buf.iter().position(|b| *b == b'\n') {
                            let line: Vec<u8> = buf.drain(..=i).collect();
                            handle_line(&session, &line).await;
                        }
                    }
                }
                Ok(resp) => tracing::warn!("ntfy: {}", resp.status()),
                Err(e) => tracing::warn!("ntfy: {e}"),
            }
            tokio::time::sleep(std::time::Duration::from_secs(backoff)).await;
            backoff = (backoff * 2).min(300);
        }
    });
    *LISTENER.lock().unwrap() = Some(handle);
}

async fn handle_line(session: &Arc<Session>, line: &[u8]) {
    let Ok(msg) = serde_json::from_slice::<serde_json::Value>(line) else { return };
    if msg.get("event").and_then(|e| e.as_str()) != Some("message") {
        return;
    }
    let Some(body) = msg.get("message").and_then(|m| m.as_str()) else { return };
    handle_body(session, body).await;
}

async fn handle_body(session: &Arc<Session>, body: &str) {
    let Ok(push) = serde_json::from_str::<serde_json::Value>(body) else { return };
    let n = push.get("notification").unwrap_or(&push);
    let room = n.get("room_id").and_then(|v| v.as_str()).and_then(|s| OwnedRoomId::try_from(s).ok());
    let event = n.get("event_id").and_then(|v| v.as_str()).and_then(|s| OwnedEventId::try_from(s).ok());
    if let (Some(room), Some(event)) = (room, event) {
        crate::notify::notify_pushed(room, event).await;
    }
    // Catch up with the rest (receipts, other devices) for a little while.
    wake(session);
}

/// After a push or when the window opens: the sync connection runs again.
pub fn wake(session: &Arc<Session>) {
    if let Some(h) = RESTING.lock().unwrap().take() {
        h.abort();
    }
    let s = session.clone();
    rt::rt().spawn(async move { s.sync.start().await });
}

/// The window closed: with push on, the homeserver connection rests after a minute.
pub fn window_hidden(session: &Arc<Session>) {
    if !matches!(status(), Status::Active) {
        return;
    }
    let s = session.clone();
    let h = rt::rt().spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
        s.sync.stop().await;
    });
    if let Some(old) = RESTING.lock().unwrap().replace(h) {
        old.abort();
    }
}

fn new_topic() -> String {
    let mut rng = rand::thread_rng();
    let chars: String = (0..20).map(|_| rng.sample(rand::distributions::Alphanumeric) as char).collect();
    format!("chatctrl{chars}")
}

fn no_gateway(server: &str) -> anyhow::Error {
    crate::ui::util::Said(crate::i18n::f("There's no push gateway for Matrix at {server}", &[("server", &server)])).into()
}

/// Checks the ntfy server's Matrix gateway is there (no other gateway is ever used).
async fn check_gateway(server: &str) -> Result<()> {
    let resp = matrix_sdk::reqwest::get(gateway(server)).await.map_err(|e| anyhow!("{e}"))?;
    let json: serde_json::Value = serde_json::from_slice(&resp.bytes().await.map_err(|e| anyhow!("{e}"))?).map_err(|_| no_gateway(server))?;
    if json.pointer("/unifiedpush/gateway").and_then(|g| g.as_str()) == Some("matrix") {
        Ok(())
    } else {
        Err(no_gateway(server))
    }
}

async fn register(session: &Session, server: &str, topic: &str) -> Result<()> {
    let mut data = HttpPusherData::new(gateway(server));
    data.format = Some(PushFormat::EventIdOnly);
    let pusher = PusherInit {
        ids: PusherIds::new(endpoint(server, topic), APP_ID.to_string()),
        kind: PusherKind::Http(data),
        app_display_name: "ChatCtrl".into(),
        device_display_name: crate::matrix::client::device_name(),
        profile_tag: None,
        lang: crate::i18n::lang().to_string(),
    };
    session.client.pusher().set(pusher.into(), false).await?;
    Ok(())
}

/// Turns ntfy push on: checks the gateway, registers the pusher and starts listening.
pub async fn enable(session: Arc<Session>) -> Result<()> {
    set_status(Status::Registering);
    let server = server();
    let topic = {
        let p = crate::data::prefs::load();
        if p.ntfy_topic.is_empty() { new_topic() } else { p.ntfy_topic }
    };
    let res = async {
        check_gateway(&server).await?;
        register(&session, &server, &topic).await
    }
    .await;
    match res {
        Ok(()) => {
            let t2 = topic.clone();
            crate::data::prefs::update(move |p| {
                p.push_ntfy = true;
                p.ntfy_topic = t2;
            });
            set_status(Status::Active);
            listen(session, server, topic);
            Ok(())
        }
        Err(e) => {
            set_status(Status::Failed(crate::ui::util::humanize(&e)));
            Err(e)
        }
    }
}

/// The account is gone from this phone: nothing here keeps it.
pub fn forget() {
    *SESSION.lock().unwrap() = None;
    set_status(Status::Off);
}

/// Removes this phone's pusher from the homeserver, when there is one.
pub async fn remove_pusher(session: &Arc<Session>) {
    let p = crate::data::prefs::load();
    if !p.ntfy_topic.is_empty() {
        let ids = PusherIds::new(endpoint(&server(), &p.ntfy_topic), APP_ID.to_string());
        crate::matrix::again::soon(|| async { session.client.pusher().delete(ids.clone()).await }).await;
    }
}

/// Turns ntfy push off and removes the pusher from the homeserver.
pub async fn disable(session: Arc<Session>) {
    remove_pusher(&session).await;
    crate::data::prefs::update(|p| p.push_ntfy = false);
    stop(&session);
    set_status(Status::Off);
    wake(&session);
}
