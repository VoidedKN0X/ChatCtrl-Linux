// SPDX-License-Identifier: GPL-3.0-only
//! Notifications while ChatCtrl runs (also with the window closed): every event the
//! push rules say to notify about is decrypted with the SDK's NotificationClient
//! (as Element X does) and shown as a desktop notification. Incoming calls ring
//! through feedbackd and offer Answer / Decline.

use std::sync::Arc;

use adw::prelude::*;
use gtk::{gio, glib};
use matrix_sdk::ruma::events::{AnySyncMessageLikeEvent, AnySyncTimelineEvent};
use matrix_sdk::ruma::{OwnedEventId, OwnedRoomId};
use matrix_sdk::deserialized_responses::RawAnySyncOrStrippedTimelineEvent;
use matrix_sdk_ui::notification_client::{NotificationClient, NotificationEvent, NotificationProcessSetup, NotificationStatus};

use crate::i18n::{f, t};
use crate::matrix::{describe, session::Session};
use crate::rt;

mod feedback;
pub mod history;
pub mod push;

#[derive(Clone, Debug)]
#[cfg_attr(not(feature = "calls"), allow(dead_code))]
pub struct Note {
    pub room_id: OwnedRoomId,
    pub event_id: Option<OwnedEventId>,
    pub title: String,
    pub body: String,
    pub ring: bool,
    pub mention: bool,
    /// A call: it asks for video.
    pub video: bool,
    /// A call: when it stops ringing (ms since 1970).
    pub expires_ms: u64,
}

static CLIENT: std::sync::Mutex<Option<matrix_sdk::Client>> = std::sync::Mutex::new(None);
static NC: std::sync::Mutex<Option<Arc<NotificationClient>>> = std::sync::Mutex::new(None);
/// One notification at a time: what notified is looked up and then remembered.
static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static TX: std::sync::Mutex<Option<async_channel::Sender<Note>>> = std::sync::Mutex::new(None);

/// A pushed event (ntfy): decrypts it with the notification client and shows it.
pub async fn notify_pushed(room_id: OwnedRoomId, event_id: OwnedEventId) {
    let Some(nc) = NC.lock().unwrap().clone() else { return };
    let Some(tx) = TX.lock().unwrap().clone() else { return };
    let Some(client) = CLIENT.lock().unwrap().clone() else { return };
    let _one = ONE.lock().await;
    if history::known(&client, &room_id, event_id.as_str()).await {
        return;
    }
    if let Ok(NotificationStatus::Event(item)) = nc.get_notification(&room_id, &event_id).await {
        if let Some(note) = note_from(room_id.clone(), Some(event_id.clone()), &item) {
            history::remember(&client, &room_id, event_id.as_str()).await;
            let _ = tx.send(note).await;
        }
    }
}

/// Signed out: the notification client, which holds the account, goes.
pub fn stop() {
    *NC.lock().unwrap() = None;
    *CLIENT.lock().unwrap() = None;
    *TX.lock().unwrap() = None;
}

/// Starts delivering notifications for `session` to `on_note` (on the GTK main loop).
pub fn start(session: Arc<Session>, on_note: impl Fn(Note) + 'static) {
    let (tx, rx) = async_channel::unbounded::<Note>();
    *TX.lock().unwrap() = Some(tx.clone());
    let client = session.client.clone();
    let sync = session.sync.clone();
    rt::rt().spawn(async move {
        let nc = match NotificationClient::new(client.clone(), NotificationProcessSetup::SingleProcess { sync_service: sync }).await {
            Ok(nc) => {
                let nc = Arc::new(nc);
                *CLIENT.lock().unwrap() = Some(client.clone());
                *NC.lock().unwrap() = Some(nc.clone());
                nc
            }
            Err(e) => {
                tracing::warn!("notifications unavailable: {e}");
                return;
            }
        };
        // A call declined on another of this account's devices stops ringing here too (MSC4310).
        let me = client.user_id().map(|u| u.to_owned());
        client.add_event_handler(move |ev: matrix_sdk::ruma::events::rtc::decline::OriginalSyncRtcDeclineEvent| {
            let mine = me.as_ref().is_some_and(|m| *m == ev.sender);
            async move {
                if mine {
                    let id = ev.content.relates_to.event_id.to_string();
                    glib::MainContext::default().invoke(move || {
                        #[cfg(feature = "calls")]
                        crate::ui::call::ring::declined_elsewhere(&id);
                        let _ = &id;
                    });
                }
            }
        });
        let since = history::since(&client).await;
        // One after the other, in the order they came, and beside the sync: it waits for the handler below, so
        // with many new messages at once the chats stood still until the server was asked about each of them.
        let (jobs, todo) = async_channel::unbounded::<std::pin::Pin<Box<dyn Future<Output = ()> + Send>>>();
        rt::rt().spawn(async move {
            while let Ok(job) = todo.recv().await {
                job.await;
            }
        });
        client
            .register_notification_handler(move |n, room, client| {
                let (nc, tx, jobs) = (nc.clone(), tx.clone(), jobs.clone());
                let job = async move {
                    // Signed out meanwhile, or signed in again.
                    if !NC.lock().unwrap().as_ref().is_some_and(|now| Arc::ptr_eq(now, &nc)) {
                        return;
                    }
                    #[derive(serde::Deserialize)]
                    struct Unsigned {
                        age: Option<i64>,
                    }
                    let (event_id, ts, age) = match &n.event {
                        RawAnySyncOrStrippedTimelineEvent::Sync(raw) => (
                            raw.get_field::<OwnedEventId>("event_id").ok().flatten(),
                            raw.get_field::<u64>("origin_server_ts").ok().flatten(),
                            raw.get_field::<Unsigned>("unsigned").ok().flatten().and_then(|u| u.age).and_then(|a| u64::try_from(a).ok()),
                        ),
                        _ => (None, None, None),
                    };
                    if history::is_old(since, now_ms(), ts, age) {
                        tracing::debug!("no notification: from before the sign-in");
                        return;
                    }
                    let _one = ONE.lock().await;
                    if let Some(id) = &event_id
                        && history::known(&client, room.room_id(), id.as_str()).await
                    {
                        tracing::debug!("no notification: it was shown before");
                        return;
                    }
                    // (The queue may be behind the chats: read there meanwhile.)
                    let thread = in_thread(&n.event);
                    if let Some(id) = &event_id
                        && history::read(&room, id, thread).await
                    {
                        tracing::debug!("no notification: read before");
                        return;
                    }
                    let asked = event_id.clone();
                    let note = match event_id {
                        Some(id) => match nc.get_notification(room.room_id(), &id).await {
                            Ok(NotificationStatus::Event(item)) => {
                                history::remember(&client, room.room_id(), id.as_str()).await;
                                note_from(room.room_id().to_owned(), Some(id), &item)
                            }
                            Ok(other) => {
                                tracing::debug!("no notification: {}", match other {
                                    NotificationStatus::EventFilteredOut => "filtered out",
                                    NotificationStatus::EventNotFound => "not found",
                                    NotificationStatus::EventRedacted => "redacted",
                                    _ => "other",
                                });
                                None
                            }
                            Err(e) => {
                                tracing::debug!("no notification: {e}");
                                None
                            }
                        },
                        // Invites arrive as stripped state, without an event ID.
                        None => Some(Note {
                            room_id: room.room_id().to_owned(),
                            event_id: None,
                            title: if crate::data::prefs::load().show_notification_content() { room.cached_display_name().map(|n| n.to_string()).unwrap_or_else(|| t("ChatCtrl").into()) } else { t("ChatCtrl").into() },
                            body: t("New invite").into(),
                            ring: false,
                            mention: true,
                            video: false,
                            expires_ms: 0,
                        }),
                    };
                    if let Some(note) = note {
                        if let Some(id) = &asked
                            && history::read(&room, id, thread).await
                        {
                            tracing::debug!("no notification: read meanwhile");
                            return;
                        }
                        let _ = tx.send(note).await;
                    }
                };
                async move {
                    let _ = jobs.send(Box::pin(job)).await;
                }
            })
            .await;
    });
    rt::spawn_local(async move {
        while let Ok(n) = rx.recv().await {
            tracing::debug!("notification, a call that rings: {}", n.ring);
            on_note(n);
        }
    });
}

/// Whether a new event belongs to a thread (that is readable in an encrypted room too).
fn in_thread(ev: &RawAnySyncOrStrippedTimelineEvent) -> bool {
    let RawAnySyncOrStrippedTimelineEvent::Sync(raw) = ev else { return false };
    let content = raw.get_field::<serde_json::Value>("content").ok().flatten();
    content.is_some_and(|c| c["m.relates_to"]["rel_type"] == "m.thread")
}

fn note_from(room_id: OwnedRoomId, event_id: Option<OwnedEventId>, item: &matrix_sdk_ui::notification_client::NotificationItem) -> Option<Note> {
    let sender = item.sender_display_name.clone().unwrap_or_else(|| t("Someone").into());
    let room = item.room_computed_display_name.clone();
    let (mut video, mut expires_ms) = (false, 0u64);
    let (body, ring) = match &item.event {
        NotificationEvent::Timeline(ev) => {
            let ty = ev.event_type().to_string();
            if let AnySyncTimelineEvent::MessageLike(AnySyncMessageLikeEvent::RtcNotification(n)) = &**ev {
                // A call notice says whether to ring or only to tell, for how long, and what it asks for.
                match n.as_original() {
                    Some(o) => {
                        let c = &o.content;
                        video = !matches!(c.call_intent, Some(matrix_sdk::ruma::events::rtc::notification::CallIntent::Audio));
                        expires_ms = u64::from(c.sender_ts.0).min(u64::from(o.origin_server_ts.0)) + c.lifetime.as_millis() as u64;
                        let ring = matches!(c.notification_type, matrix_sdk::ruma::events::rtc::notification::NotificationType::Ring);
                        (if ring { t("📞 Incoming call").to_string() } else { t("📞 Started a call").to_string() }, ring)
                    }
                    None => (t("Message deleted").to_string(), false),
                }
            } else if ty.contains("rtc.notification") || ty.contains("call.notify") {
                expires_ms = now_ms() + 30_000;
                (t("📞 Incoming call").to_string(), true)
            } else {
                (timeline_text(ev), false)
            }
        }
        NotificationEvent::Invite(_) => (if item.is_direct_message_room { f("{name} wants to chat", &[("name", &sender)]) } else { f("{name} invited you", &[("name", &sender)]) }, false),
    };
    let prefs = crate::data::prefs::load();
    if !prefs.show_notification_content() {
        // Message content hidden (the app lock's default): no names, no text.
        let body = if ring { t("Incoming call") } else { t("New message") };
        return Some(Note { room_id, event_id, title: t("ChatCtrl").into(), body: body.into(), ring, mention: item.has_mention.unwrap_or(false), video, expires_ms });
    }
    let (title, body) = if item.is_direct_message_room || ring {
        (if item.is_direct_message_room { sender.clone() } else { room.clone() }, if ring && !item.is_direct_message_room { f("{name} started a call", &[("name", &sender)]) } else { body })
    } else {
        (room, format!("{sender}: {body}"))
    };
    Some(Note { room_id, event_id, title, body, ring, mention: item.has_mention.unwrap_or(false), video, expires_ms })
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn timeline_text(ev: &AnySyncTimelineEvent) -> String {
    match ev {
        AnySyncTimelineEvent::MessageLike(AnySyncMessageLikeEvent::RoomMessage(m)) => match m.as_original() {
            Some(o) => describe::message_type(&o.content.msgtype),
            None => t("Message deleted").into(),
        },
        AnySyncTimelineEvent::MessageLike(AnySyncMessageLikeEvent::RoomEncrypted(_)) => t("🔒 New encrypted message").into(),
        AnySyncTimelineEvent::MessageLike(AnySyncMessageLikeEvent::Sticker(_)) => t("Sticker").into(),
        AnySyncTimelineEvent::MessageLike(AnySyncMessageLikeEvent::Reaction(_)) => t("Reacted to your message").into(),
        AnySyncTimelineEvent::MessageLike(AnySyncMessageLikeEvent::UnstablePollStart(_)) | AnySyncTimelineEvent::MessageLike(AnySyncMessageLikeEvent::PollStart(_)) => t("📊 Poll").into(),
        _ => t("New message").into(),
    }
}

/// Shows `n` as a desktop notification, one per room (a new message replaces the last).
pub fn show(app: &adw::Application, n: &Note) {
    let notif = gio::Notification::new(&n.title);
    notif.set_body(Some(&n.body));
    notif.set_icon(&gio::ThemedIcon::new("com.vknxworks.ChatCtrl"));
    let _ = &f;
    notif.set_default_action_and_target_value("app.open-room", Some(&n.room_id.as_str().to_variant()));
    if n.ring {
        notif.set_priority(gio::NotificationPriority::Urgent);
        notif.set_category(Some("call.incoming"));
        notif.set_body(Some(if !crate::data::prefs::load().show_notification_content() { t("Incoming call") } else if n.video { t("Incoming video call") } else { t("Incoming voice call") }));
        let target = (n.room_id.to_string(), n.event_id.as_ref().map(|e| e.to_string()).unwrap_or_default()).to_variant();
        notif.add_button_with_target_value(t("Decline"), "app.decline-call", Some(&target));
        notif.add_button_with_target_value(t("Answer"), if n.video { "app.answer-call" } else { "app.answer-call-voice" }, Some(&target));
        ring_start();
    } else {
        notif.set_priority(if n.mention { gio::NotificationPriority::High } else { gio::NotificationPriority::Normal });
        notif.set_category(Some("im.received"));
        let target = n.room_id.as_str().to_variant();
        notif.add_button_with_target_value(t("Mark as read"), "app.mark-read", Some(&target));
        // Phosh has no inline reply: Reply opens the chat with the keyboard ready. Never with
        // the app lock on (nobody can answer as you without the PIN).
        if !crate::data::lock::enabled() {
            notif.add_button_with_target_value(t("Reply"), "app.reply", Some(&target));
        }
    }
    app.send_notification(Some(&notification_id(&n.room_id)), &notif);
}

pub fn withdraw(app: &adw::Application, room_id: &str) {
    app.withdraw_notification(&format!("room-{room_id}"));
}

fn notification_id(room_id: &OwnedRoomId) -> String {
    format!("room-{room_id}")
}

// ---- ringing through feedbackd (the phone's ringtone and vibration)

thread_local! {
    static RING: std::cell::RefCell<Option<feedback::Signal>> = const { std::cell::RefCell::new(None) };
}

/// Rings like a phone call until [ring_stop], at most for as long as a call rings (90 s).
pub fn ring_start() {
    let s = feedback::Signal::start("com.vknxworks.ChatCtrl", "phone-incoming-call", &[], 90);
    RING.with(|r| r.replace(Some(s)));
}

pub fn ring_stop() {
    RING.with(|r| r.take());
}
