// SPDX-License-Identifier: GPL-3.0-only
//! An incoming call: the ringing screen (who calls, voice or video, Decline and Answer), next to
//! the notification with the same two buttons and the phone's ringtone and vibration.
//! It rings until you answer or decline, here or on another of your devices, until the caller
//! gives up, or until the call's own time is over (at most 90 seconds); an unanswered call
//! leaves a "Missed call" notification. A second call while one rings or runs is shown as missed.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};

use crate::i18n::t;
use crate::notify::Note;
use crate::rt;
use crate::ui::window::Window;

const MAX_RING_MS: u64 = 90_000;

/// How the ringing ended.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Outcome {
    Answered,
    Declined,
    /// Answered or declined on another device.
    Elsewhere,
    Missed,
}

struct Ringing {
    note: Note,
    win: Window,
    layer: gtk::Box,
    timer: RefCell<Option<glib::SourceId>>,
    _watch: Option<rt::TaskGuard>,
}

thread_local! {
    static RINGING: RefCell<Option<Rc<Ringing>>> = const { RefCell::new(None) };
}

pub fn is_ringing() -> bool {
    RINGING.with(|r| r.borrow().is_some())
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn missed(app: &adw::Application, note: &Note) {
    let n = gio::Notification::new(&note.title);
    n.set_body(Some(if note.video { t("Missed video call") } else { t("Missed voice call") }));
    n.set_icon(&gio::ThemedIcon::new("com.vknxworks.ChatCtrl"));
    n.set_category(Some("call.missed"));
    n.set_priority(gio::NotificationPriority::High);
    n.set_default_action_and_target_value("app.open-room", Some(&note.room_id.as_str().to_variant()));
    app.send_notification(Some(&format!("missed-{}", note.room_id)), &n);
}

/// A call that asks to ring arrived.
pub fn incoming(win: &Window, note: &Note) {
    let left = note.expires_ms.saturating_sub(now_ms()).min(MAX_RING_MS);
    tracing::debug!("call: rings for {left} ms");
    if left == 0 {
        missed(win.app(), note);
        return;
    }
    if RINGING.with(|r| r.borrow().as_ref().is_some_and(|r| r.note.event_id == note.event_id)) {
        return;
    }
    if is_ringing() || super::is_active() {
        missed(win.app(), note);
        return;
    }
    // The call may be over already (the notice came late), or answered on another device.
    let room = win.session().and_then(|s| s.client.get_room(&note.room_id));
    if let Some(room) = &room {
        if !room.has_active_room_call() {
            tracing::debug!("call: nobody is in it any more");
            missed(win.app(), note);
            return;
        }
        if room.active_room_call_participants().iter().any(|u| u == room.own_user_id()) {
            return;
        }
    }
    crate::notify::show(win.app(), note);

    // ---- the ringing screen, over whatever the window shows
    let layer = gtk::Box::new(gtk::Orientation::Vertical, 0);
    layer.add_css_class("call-screen");
    layer.add_css_class("call-incoming");
    let top = gtk::Box::new(gtk::Orientation::Vertical, 12);
    top.set_vexpand(true);
    top.set_valign(gtk::Align::Center);
    let face = adw::Avatar::new(128, Some(&note.title), true);
    face.set_halign(gtk::Align::Center);
    if let (Some(s), Some(room)) = (win.session(), &room) {
        if crate::data::prefs::load().show_notification_content() {
            crate::ui::avatar::set(&face, &s.client, room.avatar_url());
        }
    }
    top.append(&face);
    top.append(&gtk::Label::builder().label(&note.title).css_classes(["call-name"]).wrap(true).justify(gtk::Justification::Center).build());
    top.append(&gtk::Label::builder().label(if note.video { t("Incoming video call") } else { t("Incoming voice call") }).css_classes(["call-status"]).build());
    layer.append(&top);
    let choice = |icon: &str, text: &'static str, class: &str| {
        let b = gtk::Button::builder().icon_name(icon).halign(gtk::Align::Center).css_classes(["circular", "call-button", "call-big", class]).build();
        b.update_property(&[gtk::accessible::Property::Label(text)]);
        let col = gtk::Box::new(gtk::Orientation::Vertical, 8);
        col.append(&b);
        col.append(&gtk::Label::builder().label(text).css_classes(["caption"]).build());
        (col, b)
    };
    let (dc, decline) = choice("call-stop-symbolic", t("Decline"), "call-hang");
    let (vc, voice) = choice("call-start-symbolic", if note.video { t("Voice only") } else { t("Answer") }, "call-answer");
    let (cc, video) = choice("camera-video-symbolic", if note.video { t("Answer") } else { t("With video") }, "call-answer");
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 28);
    row.set_halign(gtk::Align::Center);
    row.add_css_class("call-choices");
    row.append(&dc);
    row.append(&vc);
    row.append(&cc);
    layer.append(&row);
    let (room_id, event_id) = (note.room_id.to_string(), note.event_id.as_ref().map(|e| e.to_string()).unwrap_or_default());
    {
        let (w, r, e) = (win.clone(), room_id.clone(), event_id.clone());
        decline.connect_clicked(move |_| w.decline_call(&r, &e));
    }
    for (b, audio_only) in [(voice, true), (video, false)] {
        let (w, r) = (win.clone(), room_id.clone());
        b.connect_clicked(move |_| w.answer_call(&r, audio_only));
    }
    win.fx().add_overlay(&layer);

    // ---- what ends the ringing without a tap here
    let watch = room.map(|room| {
        let me = room.own_user_id().to_owned();
        rt::forward(
            move || {
                futures_util::stream::unfold((room.subscribe_info(), room, me), |(mut sub, room, me)| async move {
                    loop {
                        sub.next().await?;
                        if room.active_room_call_participants().iter().any(|u| *u == me) {
                            return Some((Outcome::Elsewhere, (sub, room, me)));
                        }
                        if !room.has_active_room_call() {
                            return Some((Outcome::Missed, (sub, room, me)));
                        }
                    }
                })
            },
            {
                let event = note.event_id.clone();
                move |o: Outcome| {
                    if RINGING.with(|r| r.borrow().as_ref().is_some_and(|r| r.note.event_id == event)) {
                        stop(o);
                    }
                }
            },
        )
    });
    let timer = glib::timeout_add_local_once(std::time::Duration::from_millis(left), || {
        if let Some(r) = RINGING.with(|r| r.borrow().clone()) {
            r.timer.replace(None);
        }
        stop(Outcome::Missed);
    });
    RINGING.with(|r| r.replace(Some(Rc::new(Ringing { note: note.clone(), win: win.clone(), layer, timer: RefCell::new(Some(timer)), _watch: watch }))));
    super::hooks::event(if note.video { "ringing video" } else { "ringing voice" });
}

/// Stops ringing: the ringtone, the notification and the ringing screen go.
pub fn stop(outcome: Outcome) {
    crate::notify::ring_stop();
    let Some(r) = RINGING.with(|r| r.borrow_mut().take()) else { return };
    if let Some(id) = r.timer.take() {
        id.remove();
    }
    if r.layer.parent().is_some() {
        r.win.fx().remove_overlay(&r.layer);
    }
    crate::notify::withdraw(r.win.app(), r.note.room_id.as_str());
    if outcome == Outcome::Missed {
        missed(r.win.app(), &r.note);
    }
    super::hooks::event(match outcome {
        Outcome::Answered => "ring answered",
        Outcome::Declined => "ring declined",
        Outcome::Elsewhere => "ring ended elsewhere",
        Outcome::Missed => "ring missed",
    });
}

/// The room that rings, if any (for the test hooks and "Answer" without a room).
pub fn room() -> Option<(String, String, bool)> {
    RINGING.with(|r| r.borrow().as_ref().map(|r| (r.note.room_id.to_string(), r.note.event_id.as_ref().map(|e| e.to_string()).unwrap_or_default(), r.note.video)))
}

/// A call was declined (m.rtc.decline) by one of this account's devices: stop ringing for it.
pub fn declined_elsewhere(event_id: &str) {
    if RINGING.with(|r| r.borrow().as_ref().is_some_and(|r| r.note.event_id.as_ref().is_some_and(|e| e.as_str() == event_id))) {
        stop(Outcome::Elsewhere);
    }
}
