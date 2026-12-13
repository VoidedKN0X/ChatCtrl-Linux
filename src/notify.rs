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

use crate::matrix::{describe, session::Session};
use crate::rt;

#[derive(Clone, Debug)]
pub struct Note {
    pub room_id: OwnedRoomId,
    pub event_id: Option<OwnedEventId>,
    pub title: String,
    pub body: String,
    pub ring: bool,
    pub mention: bool,
}

/// Starts delivering notifications for `session` to `on_note` (on the GTK main loop).
pub fn start(session: Arc<Session>, on_note: impl Fn(Note) + 'static) {
    let (tx, rx) = async_channel::unbounded::<Note>();
    let client = session.client.clone();
    let sync = session.sync.clone();
    rt::rt().spawn(async move {
        let nc = match NotificationClient::new(client.clone(), NotificationProcessSetup::SingleProcess { sync_service: sync }).await {
            Ok(nc) => Arc::new(nc),
            Err(e) => {
                tracing::warn!("notifications unavailable: {e}");
                return;
            }
        };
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
                            title: room.cached_display_name().map(|n| n.to_string()).unwrap_or_else(|| "New invite".into()),
                            body: "Invited you".into(),
                            ring: false,
                            mention: true,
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
    let sender = item.sender_display_name.clone().unwrap_or_else(|| "Someone".into());
    let room = item.room_computed_display_name.clone();
    let (body, ring) = match &item.event {
        NotificationEvent::Timeline(ev) => {
            let ty = ev.event_type().to_string();
            if ty.contains("rtc.notification") || ty.contains("call.notify") {
                ("Incoming call".to_string(), true)
            } else {
                (timeline_text(ev), false)
            }
        }
        NotificationEvent::Invite(_) => ("Invited you".to_string(), false),
    };
    let prefs = crate::data::prefs::load();
    let body = if prefs.notification_previews || ring { body } else { "New message".into() };
    let (title, body) = if item.is_direct_message_room || ring {
        (if item.is_direct_message_room { sender.clone() } else { room.clone() }, if ring && !item.is_direct_message_room { format!("{sender} started a call") } else { body })
    } else {
        (room, format!("{sender}: {body}"))
    };
    Some(Note { room_id, event_id, title, body, ring, mention: item.has_mention.unwrap_or(false) })
}

fn timeline_text(ev: &AnySyncTimelineEvent) -> String {
    match ev {
        AnySyncTimelineEvent::MessageLike(AnySyncMessageLikeEvent::RoomMessage(m)) => match m.as_original() {
            Some(o) => describe::message_type(&o.content.msgtype),
            None => "Message deleted".into(),
        },
        AnySyncTimelineEvent::MessageLike(AnySyncMessageLikeEvent::RoomEncrypted(_)) => "🔒 New encrypted message".into(),
        AnySyncTimelineEvent::MessageLike(AnySyncMessageLikeEvent::Sticker(_)) => "Sticker".into(),
        AnySyncTimelineEvent::MessageLike(AnySyncMessageLikeEvent::Reaction(_)) => "Reacted to your message".into(),
        _ => "New message".into(),
    }
}

/// Shows `n` as a desktop notification, one per room (a new message replaces the last).
pub fn show(app: &adw::Application, n: &Note) {
    let notif = gio::Notification::new(&n.title);
    notif.set_body(Some(&n.body));
    notif.set_icon(&gio::ThemedIcon::new("com.vknxworks.ChatCtrl"));
    notif.set_default_action_and_target_value("app.open-room", Some(&n.room_id.as_str().to_variant()));
    if n.ring {
        notif.set_priority(gio::NotificationPriority::Urgent);
        notif.set_category(Some("call.incoming"));
        let target = (n.room_id.to_string(), n.event_id.as_ref().map(|e| e.to_string()).unwrap_or_default()).to_variant();
        notif.add_button_with_target_value("Decline", "app.decline-call", Some(&target));
        notif.add_button_with_target_value("Answer", "app.answer-call", Some(&target));
        ring_start();
    } else {
        notif.set_priority(if n.mention { gio::NotificationPriority::High } else { gio::NotificationPriority::Normal });
        notif.set_category(Some("im.received"));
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
