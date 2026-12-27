// SPDX-License-Identifier: GPL-3.0-only
//! What you can do with a message (the sheet in RoomScreen.kt): react, reply, reply in a
//! thread, edit, copy, forward, save, open, copy link, pin, end a poll, view source, report,
//! remove, see who read it, and for a message that wasn't sent: retry, copy the reason, cancel.

use std::rc::Rc;

use adw::prelude::*;
use matrix_sdk::ruma::events::poll::unstable_end::UnstablePollEndEventContent;
use matrix_sdk::ruma::events::room::message::{MessageType, RoomMessageEventContent};
use matrix_sdk::ruma::events::room::MediaSource;
use matrix_sdk::ruma::events::sticker::StickerMediaSource;
use matrix_sdk::ruma::events::AnyMessageLikeEventContent;
use matrix_sdk::ruma::OwnedUserId;
use matrix_sdk_ui::timeline::{EventSendState, EventTimelineItem, MsgLikeKind, SendTarget, TimelineEventItemId};

use super::message::{plain_text, sender_name};
use super::Ctx;
use crate::i18n::{f, t};
use crate::rt;
use crate::ui::{avatar, util, widgets::*};

pub const QUICK: [&str; 6] = ["👍", "❤️", "😂", "😮", "😢", "🎉"];

pub fn react(ctx: &Rc<Ctx>, id: TimelineEventItemId, key: String) {
    let Some(tl) = ctx.timeline() else { return };
    let w = ctx.win.clone();
    rt::spawn_local(async move {
        if let Err(e) = rt::run(async move { tl.toggle_reaction(&id, &key).await }).await {
            w.toast(&util::humanize(&e.into()));
        }
    });
}

/// Sends a message that failed again (re-enabling the room's send queue after a network error).
pub fn retry(ctx: &Rc<Ctx>, id: TimelineEventItemId) {
    let Some(tl) = ctx.timeline() else { return };
    ctx.sending_on();
    rt::rt().spawn(async move {
        let _ = tl.retry_send(&id, SendTarget::Event).await;
    });
}

fn failed_items(ctx: &Ctx) -> Vec<TimelineEventItemId> {
    (0..ctx.store.n_items())
        .filter_map(|i| ctx.event_at(i))
        .filter_map(|it| it.as_event().filter(|e| matches!(e.send_state(), Some(EventSendState::SendingFailed { .. }))).map(|e| e.identifier()))
        .collect()
}

fn media_of(ev: &EventTimelineItem) -> Option<(MediaSource, String)> {
    match ev.content().as_msglike().map(|m| &m.kind)? {
        MsgLikeKind::Message(m) => match m.msgtype() {
            MessageType::Image(i) => Some((i.source.clone(), i.filename().to_string())),
            MessageType::Video(v) => Some((v.source.clone(), v.filename().to_string())),
            MessageType::Audio(a) => Some((a.source.clone(), a.filename().to_string())),
            MessageType::File(f) => Some((f.source.clone(), f.filename().to_string())),
            _ => None,
        },
        MsgLikeKind::Sticker(s) => match &s.content().source {
            StickerMediaSource::Plain(u) => Some((MediaSource::Plain(u.clone()), format!("{}.png", s.content().body))),
            _ => None,
        },
        _ => None,
    }
}

/// Messages that can be sent on to another chat as they are (not stickers, polls or room events).
fn forwardable(ev: &EventTimelineItem) -> Option<MessageType> {
    match ev.content().as_msglike().map(|m| &m.kind)? {
        MsgLikeKind::Message(m) => Some(m.msgtype().clone()),
        _ => None,
    }
}

/// A picture that isn't encrypted (an mxc:// address), which can go in your sticker pack.
fn sticker_candidate(ev: &EventTimelineItem) -> Option<(String, String, serde_json::Value)> {
    match ev.content().as_msglike().map(|m| &m.kind)? {
        MsgLikeKind::Sticker(s) => match &s.content().source {
            StickerMediaSource::Plain(u) => Some((u.to_string(), s.content().body.clone(), serde_json::to_value(&s.content().info).unwrap_or_default())),
            _ => None,
        },
        MsgLikeKind::Message(m) => match m.msgtype() {
            MessageType::Image(i) => match &i.source {
                MediaSource::Plain(u) => Some((u.to_string(), i.body.clone(), serde_json::to_value(&i.info).unwrap_or_default())),
                _ => None,
            },
            _ => None,
        },
        _ => None,
    }
}

fn sheet_row(title: &str, icon: &str, danger: bool) -> adw::ActionRow {
    let r = adw::ActionRow::builder().title(title).activatable(true).build();
    let i = gtk::Image::from_icon_name(icon);
    if danger {
        i.add_css_class("error");
        r.add_css_class("error");
    }
    r.add_prefix(&i);
    r
}

/// The actions sheet for [ev]. [failed] is the reason it wasn't sent, if it wasn't.
pub fn sheet(ctx: &Rc<Ctx>, ev: &EventTimelineItem, failed: Option<String>) {
    let col = vbox(12);
    col.set_margin_start(12);
    col.set_margin_end(12);
    col.set_margin_bottom(18);
    let list = gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).build();
    let dialog_cell: Rc<std::cell::RefCell<Option<adw::Dialog>>> = Default::default();
    let close = {
        let d = dialog_cell.clone();
        move || {
            if let Some(d) = d.borrow().as_ref() {
                d.close();
            }
        }
    };
    let add = |title: &str, icon: &str, danger: bool, on: Box<dyn Fn()>| {
        let r = sheet_row(title, icon, danger);
        let close = close.clone();
        r.connect_activated(move |_| {
            close();
            on();
        });
        list.append(&r);
    };
    let id = ev.identifier();
    let own = ev.is_own();
    let perms = ctx.perms.borrow().clone();
    let text = plain_text(ev);
    let who = sender_name(ctx, ev);
    let is_poll = matches!(ev.content().as_msglike().map(|m| &m.kind), Some(MsgLikeKind::Poll(_)));

    if let Some(reason) = failed {
        {
            let (c, id) = (ctx.clone(), id.clone());
            add(t("Retry sending"), "view-refresh-symbolic", false, Box::new(move || retry(&c, id.clone())));
        }
        let n = failed_items(ctx).len();
        if n > 1 {
            let c = ctx.clone();
            add(&f("Retry all {n} failed messages", &[("n", &n)]), "view-refresh-symbolic", false, Box::new(move || {
                for i in failed_items(&c) {
                    retry(&c, i);
                }
            }));
        }
        {
            let (c, reason) = (ctx.clone(), reason.clone());
            add(t("Copy the reason it failed"), "edit-copy-symbolic", false, Box::new(move || {
                copy(&reason);
                c.toast(t("Reason copied"));
            }));
        }
        {
            let (c, id) = (ctx.clone(), id.clone());
            add(t("Cancel sending"), "process-stop-symbolic", true, Box::new(move || {
                if let Some(tl) = c.timeline() {
                    let id = id.clone();
                    rt::rt().spawn(async move {
                        let _ = tl.abort_send(&id, SendTarget::Event).await;
                    });
                }
            }));
        }
        let reason_l = label(&reason, &["caption", "error"]);
        col.append(&reason_l);
    } else {
        // Quick reactions.
        if ctx.perms.borrow().can_send && ev.is_remote_event() {
            let quick = hbox(6);
            quick.set_homogeneous(true);
            quick.set_halign(gtk::Align::Center);
            for e in QUICK {
                let b = gtk::Button::builder().label(e).css_classes(["flat", "quick-reaction"]).build();
                let (c, id, close) = (ctx.clone(), id.clone(), close.clone());
                b.connect_clicked(move |_| {
                    close();
                    react(&c, id.clone(), e.to_string());
                });
                quick.append(&b);
            }
            let more = gtk::MenuButton::builder().icon_name("face-smile-big-symbolic").css_classes(["flat", "circular"]).tooltip_text(t("More reactions")).build();
            let chooser = gtk::EmojiChooser::new();
            {
                let (c, id, close) = (ctx.clone(), id.clone(), close.clone());
                chooser.connect_emoji_picked(move |_, e| {
                    close();
                    react(&c, id.clone(), e.to_string());
                });
            }
            more.set_popover(Some(&chooser));
            quick.append(&more);
            // Large text: the row is wider than the menu then, and is pushed aside with the finger.
            let side = gtk::ScrolledWindow::builder().vscrollbar_policy(gtk::PolicyType::Never).hscrollbar_policy(gtk::PolicyType::External).propagate_natural_width(true).child(&quick).build();
            col.append(&side);
        }
        if ev.can_be_replied_to() && perms.can_send {
            let (c, item, who) = (ctx.clone(), ev.clone(), who.clone());
            add(t("Reply"), "mail-reply-sender-symbolic", false, Box::new(move || {
                if let Some(comp) = c.composer.borrow().as_ref() {
                    comp.reply_to(&item, &who);
                }
            }));
            if ctx.thread.is_none() {
                if let Some(eid) = ev.event_id().map(|e| e.to_owned()) {
                    let c = ctx.clone();
                    add(t("Reply in thread"), "mail-reply-all-symbolic", false, Box::new(move || super::message::open_thread(&c, eid.clone())));
                }
            }
        }
        if own && ev.is_editable() {
            let is_media = media_of(ev).is_some();
            let (c, item) = (ctx.clone(), ev.clone());
            add(if is_media { t("Edit caption") } else { t("Edit") }, "document-edit-symbolic", false, Box::new(move || {
                if let Some(comp) = c.composer.borrow().as_ref() {
                    comp.edit(&item);
                }
            }));
        }
        if forwardable(ev).is_some_and(|m| matches!(m, MessageType::Text(_) | MessageType::Notice(_) | MessageType::Emote(_))) {
            let (c, text) = (ctx.clone(), text.clone());
            add(t("Copy text"), "edit-copy-symbolic", false, Box::new(move || {
                copy(&text);
                c.toast(t("Copied"));
            }));
        }
        if let Some((url, body, info)) = sticker_candidate(ev) {
            let c = ctx.clone();
            add(t("Add to my stickers"), "face-smile-symbolic", false, Box::new(move || {
                let (c2, url, body, info) = (c.clone(), url.clone(), body.clone(), info.clone());
                rt::spawn_local(async move {
                    let client = c2.session.client.clone();
                    match rt::run(async move { crate::matrix::stickers::add_existing(&client, &url, &body, info).await }).await {
                        Ok(()) => c2.toast(t("Added to your stickers")),
                        Err(e) => c2.toast(&format!("{}: {}", t("Couldn't add the sticker"), util::humanize(&e))),
                    }
                });
            }));
        }
        if let Some(msg) = forwardable(ev) {
            let c = ctx.clone();
            add(t("Forward"), "mail-forward-symbolic", false, Box::new(move || forward(&c, msg.clone())));
        }
        if let Some((src, name)) = media_of(ev) {
            {
                let (c, src, name) = (ctx.clone(), src.clone(), name.clone());
                add(t("Save to Downloads"), "folder-download-symbolic", false, Box::new(move || crate::ui::media::save(&c.win, &c.session.client, src.clone(), name.clone())));
            }
            let (c, src, name) = (ctx.clone(), src.clone(), name.clone());
            add(t("Open with another app"), "send-to-symbolic", false, Box::new(move || crate::ui::media::open(&c.win, &c.session.client, src.clone(), name.clone())));
        }
        if let Some(eid) = ev.event_id().map(|e| e.to_owned()) {
            {
                let (c, eid) = (ctx.clone(), eid.clone());
                add(t("Copy link"), "insert-link-symbolic", false, Box::new(move || {
                    let (c2, room, eid) = (c.clone(), c.room.clone(), eid.clone());
                    rt::spawn_local(async move {
                        if let Ok(link) = rt::run(async move { room.matrix_to_event_permalink(eid).await }).await {
                            copy(&link.to_string());
                            c2.toast(t("Link copied"));
                        }
                    });
                }));
            }
            if perms.can_pin && ctx.thread.is_none() {
                let pinned = ctx.room.pinned_event_ids().unwrap_or_default().contains(&eid);
                let (c, eid) = (ctx.clone(), eid.clone());
                add(if pinned { t("Unpin") } else { t("Pin") }, "view-pin-symbolic", false, Box::new(move || {
                    let (c2, room, eid) = (c.clone(), c.room.clone(), eid.clone());
                    rt::spawn_local(async move {
                        let res = rt::run(async move { if pinned { room.unpin_event(&eid).await } else { room.pin_event(&eid).await } }).await;
                        match res {
                            Ok(_) => {
                                // The new list arrives with the next sync.
                                let c3 = c2.clone();
                                gtk::glib::timeout_add_local_once(std::time::Duration::from_secs(2), move || c3.update_banners());
                            }
                            Err(e) => c2.toast(&util::humanize(&e.into())),
                        }
                    });
                }));
            }
            if is_poll && own {
                let ended = matches!(ev.content().as_msglike().map(|m| &m.kind), Some(MsgLikeKind::Poll(p)) if p.results().end_time.is_some());
                if !ended {
                    let (c, eid) = (ctx.clone(), eid.clone());
                    add(t("End poll"), "media-playback-stop-symbolic", false, Box::new(move || {
                        if let Some(tl) = c.timeline() {
                            c.sending_on();
                            let content = UnstablePollEndEventContent::new(t("The poll has ended"), eid.clone());
                            let c2 = c.clone();
                            rt::spawn_local(async move {
                                if let Err(e) = rt::run(async move { tl.send(AnyMessageLikeEventContent::UnstablePollEnd(content)).await }).await {
                                    c2.toast(&util::humanize(&e.into()));
                                }
                            });
                        }
                    }));
                }
            }
            {
                let (c, item) = (ctx.clone(), ev.clone());
                add(t("View source"), "text-x-generic-symbolic", false, Box::new(move || view_source(&c, &item)));
            }
            if !own {
                let (c, eid) = (ctx.clone(), eid.clone());
                add(t("Report"), "mail-mark-junk-symbolic", true, Box::new(move || {
                    let (c2, eid) = (c.clone(), eid.clone());
                    text_input(c.win.widget(), t("Report message"), "", Some(t("Reason (optional)")), t("Report"), false, move |reason| {
                        let (c3, room, eid) = (c2.clone(), c2.room.clone(), eid.clone());
                        rt::spawn_local(async move {
                            let reason = Some(reason.trim().to_string()).filter(|r| !r.is_empty());
                            match rt::run(async move { room.report_content(eid, reason).await }).await {
                                Ok(_) => c3.toast(t("Reported to your server's admins")),
                                Err(e) => c3.toast(&util::humanize(&e.into())),
                            }
                        });
                    });
                }));
            }
        }
        let readers: Vec<OwnedUserId> = ev.read_receipts().keys().filter(|u| Some(*u) != ctx.me().as_ref()).cloned().collect();
        if !readers.is_empty() {
            let c = ctx.clone();
            add(t("Seen by"), "object-select-symbolic", false, Box::new(move || seen_by(&c, &readers)));
        }
        let can_remove = (own && perms.can_redact_own) || (!own && perms.can_redact_other);
        if can_remove && !matches!(ev.content().as_msglike().map(|m| &m.kind), Some(MsgLikeKind::Redacted)) {
            let (c, id) = (ctx.clone(), id.clone());
            add(t("Remove"), "user-trash-symbolic", true, Box::new(move || {
                let (c2, id) = (c.clone(), id.clone());
                confirm(c.win.widget(), t("Remove message?"), t("It will be removed for everyone in the room. This can't be undone."), t("Remove"), true, move || {
                    if let Some(tl) = c2.timeline() {
                        let (id, c3) = (id.clone(), c2.clone());
                        rt::spawn_local(async move {
                            if let Err(e) = rt::run(async move { tl.redact(&id, None).await }).await {
                                c3.toast(&util::humanize(&e.into()));
                            }
                        });
                    }
                });
            }));
        }
    }
    if list.first_child().is_some() {
        col.append(&list);
    }
    let d = crate::ui::widgets::sheet(ctx.win.widget(), &who, &col);
    dialog_cell.replace(Some(d));
}

/// Who has read up to a message.
pub fn seen_by(ctx: &Rc<Ctx>, readers: &[OwnedUserId]) {
    let list = gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).margin_start(12).margin_end(12).margin_bottom(18).build();
    for u in readers {
        let m = ctx.member(u);
        let r = adw::ActionRow::builder().title(gtk::glib::markup_escape_text(&m.name)).subtitle(u.as_str()).build();
        let av = adw::Avatar::new(32, Some(&m.name), true);
        avatar::set(&av, &ctx.session.client, m.avatar.clone());
        r.add_prefix(&av);
        list.append(&r);
    }
    crate::ui::widgets::sheet(ctx.win.widget(), t("Seen by"), &list);
}

fn view_source(ctx: &Rc<Ctx>, ev: &EventTimelineItem) {
    let json = ev
        .latest_json()
        .or(ev.original_json())
        .and_then(|r| serde_json::from_str::<serde_json::Value>(r.json().get()).ok())
        .and_then(|v| serde_json::to_string_pretty(&v).ok())
        .unwrap_or_else(|| t("Source isn't available for this event.").to_string());
    let l = gtk::Label::builder().label(&json).selectable(true).wrap(true).wrap_mode(gtk::pango::WrapMode::Char).xalign(0.0).css_classes(["monospace", "caption"]).margin_start(12).margin_end(12).build();
    crate::ui::widgets::no_hyphens(&l);
    let col = vbox(12);
    col.append(&l);
    let c = ctx.clone();
    let j2 = json.clone();
    let b = pill(t("Copy"), true, move |_| {
        copy(&j2);
        c.toast(t("Copied"));
    });
    b.set_halign(gtk::Align::Center);
    b.set_margin_bottom(18);
    col.append(&b);
    crate::ui::widgets::sheet(ctx.win.widget(), t("Event source"), &col);
}

/// Forward: pick a chat, confirm, and send a copy as a new message from you.
fn forward(ctx: &Rc<Ctx>, msg: MessageType) {
    let c = ctx.clone();
    crate::ui::picker::pick_chat(&ctx.win, &ctx.session, t("Forward to"), move |target| {
        let (c2, msg) = (c.clone(), msg.clone());
        let name = target.cached_display_name().map(|n| n.to_string()).unwrap_or_default();
        let room = target.clone();
        rt::spawn_local(async move {
            let r2 = room.clone();
            let encrypted = rt::run(async move { r2.latest_encryption_state().await.map(|s| s.is_encrypted()).unwrap_or(false) }).await;
            let body = if encrypted {
                t("A copy of the message is sent to that chat as a new message from you.")
            } else {
                t("A copy of the message is sent to that chat as a new message from you. That chat isn't encrypted, so the server can read it.")
            };
            let (c3, n2) = (c2.clone(), name.clone());
            confirm(c2.win.widget(), &f("Forward to {name}?", &[("name", &name)]), body, t("Forward"), false, move || {
                let (c4, room, msg, n3) = (c3.clone(), room.clone(), msg.clone(), n2.clone());
                rt::spawn_local(async move {
                    match rt::run(async move { room.send(RoomMessageEventContent::new(msg)).await }).await {
                        Ok(_) => c4.toast(&f("Forwarded to {name}", &[("name", &n3)])),
                        Err(e) => c4.toast(&format!("{}: {}", t("Couldn't forward the message"), util::humanize(&e.into()))),
                    }
                });
            });
        });
    });
}
