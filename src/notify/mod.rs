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

static NC: std::sync::Mutex<Option<Arc<NotificationClient>>> = std::sync::Mutex::new(None);
static TX: std::sync::Mutex<Option<async_channel::Sender<Note>>> = std::sync::Mutex::new(None);

/// A pushed event (ntfy): decrypts it with the notification client and shows it.
pub async fn notify_pushed(room_id: OwnedRoomId, event_id: OwnedEventId) {
    let Some(nc) = NC.lock().unwrap().clone() else { return };
    let Some(tx) = TX.lock().unwrap().clone() else { return };
    if let Ok(NotificationStatus::Event(item)) = nc.get_notification(&room_id, &event_id).await {
        if let Some(note) = note_from(room_id, Some(event_id), &item) {
            let _ = tx.send(note).await;
        }
    }
}

/// Signed out: the notification client, which holds the account, goes.
pub fn stop() {
    *NC.lock().unwrap() = None;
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
        client
            .register_notification_handler(move |n, room, _client| {
                let (nc, tx) = (nc.clone(), tx.clone());
                async move {
                    let event_id = match &n.event {
                        RawAnySyncOrStrippedTimelineEvent::Sync(raw) => raw.get_field::<OwnedEventId>("event_id").ok().flatten(),
                        _ => None,
                    };
                    let note = match event_id {
                        Some(id) => match nc.get_notification(room.room_id(), &id).await {
                            Ok(NotificationStatus::Event(item)) => note_from(room.room_id().to_owned(), Some(id), &item),
                            _ => None,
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
                        let _ = tx.send(note).await;
                    }
                }
            })
            .await;
    });
    rt::spawn_local(async move {
        while let Ok(n) = rx.recv().await {
            on_note(n);
        }
    });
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
        if !crate::data::prefs::load().app_lock {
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
    static RING_ID: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
}

fn feedback_proxy() -> Option<gio::DBusProxy> {
    gio::DBusProxy::for_bus_sync(
        gio::BusType::Session,
        gio::DBusProxyFlags::DO_NOT_LOAD_PROPERTIES,
        None,
        "org.sigxcpu.Feedback",
        "/org/sigxcpu/Feedback",
        "org.sigxcpu.Feedback",
        gio::Cancellable::NONE,
    )
    .ok()
}

pub fn ring_start() {
    ring_stop();
    let Some(p) = feedback_proxy() else { return };
    let hints = glib::VariantDict::new(None).end();
    // Ring for up to a minute, like a phone call.
    let args = ("com.vknxworks.ChatCtrl", "phone-incoming-call", hints, 60i32).to_variant();
    p.call("TriggerFeedback", Some(&args), gio::DBusCallFlags::NONE, 2000, gio::Cancellable::NONE, |r| {
        if let Ok(v) = r {
            if let Some((id,)) = v.get::<(u32,)>() {
                RING_ID.with(|c| c.set(Some(id)));
            }
        }
    });
}

pub fn ring_stop() {
    let Some(id) = RING_ID.with(|c| c.take()) else { return };
    if let Some(p) = feedback_proxy() {
        p.call("EndFeedback", Some(&(id,).to_variant()), gio::DBusCallFlags::NONE, 2000, gio::Cancellable::NONE, |_| {});
    }
}
