// SPDX-License-Identifier: GPL-3.0-only
//! One row of the timeline (MessageViews.kt): a message in the chosen bubble style, with its
//! reply quote, media, poll or location, reactions, thread summary, send state and who has read
//! up to it; or a room event, a date divider or the "new" line.

use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, glib};
use matrix_sdk::encryption::VerificationState;
use matrix_sdk::encryption::recovery::RecoveryState;
use matrix_sdk::ruma::events::room::message::MessageType;
use matrix_sdk::ruma::events::room::MediaSource;
use matrix_sdk::ruma::events::sticker::StickerMediaSource;
use matrix_sdk_base::crypto::types::events::UtdCause;
use matrix_sdk_ui::timeline::{
    EncryptedMessage,
    EventSendState, EventTimelineItem, LiveLocationState, MsgLikeKind, TimelineDetails, TimelineItemKind,
    VirtualTimelineItem,
};

use super::{actions, poll, voice, Ctx, Item};
use crate::i18n::{f, plural, t};
use crate::matrix::describe;
use crate::rt;
use crate::ui::{aside, avatar, markup, media, util, widgets::*};

pub fn sender_name(ctx: &Ctx, ev: &EventTimelineItem) -> String {
    match ev.sender_profile() {
        TimelineDetails::Ready(p) => p.display_name.clone().unwrap_or_else(|| ctx.member(&ev.sender().to_owned()).name),
        _ => ctx.member(&ev.sender().to_owned()).name,
    }
}

fn sender_avatar(ev: &EventTimelineItem) -> Option<matrix_sdk::ruma::OwnedMxcUri> {
    match ev.sender_profile() {
        TimelineDetails::Ready(p) => p.avatar_url.clone(),
        _ => None,
    }
}

/// Same sender, both messages, close in time: drawn as one run.
fn same_run(a: &EventTimelineItem, b: &EventTimelineItem) -> bool {
    a.sender() == b.sender()
        && a.content().as_msglike().is_some()
        && b.content().as_msglike().is_some()
        && (u64::from(a.timestamp().0) as i64 - u64::from(b.timestamp().0) as i64).abs() < 5 * 60 * 1000
}

pub fn build(ctx: &Rc<Ctx>, item: &Item, pos: u32) -> gtk::Widget {
    match item.kind() {
        TimelineItemKind::Virtual(VirtualTimelineItem::DateDivider(ts)) => label_c(&util::day_label(u64::from(ts.0)), "day-divider"),
        TimelineItemKind::Virtual(VirtualTimelineItem::ReadMarker) => {
            let b = hbox(6);
            b.set_margin_start(12);
            b.set_margin_end(12);
            let l = gtk::Separator::new(gtk::Orientation::Horizontal);
            l.set_hexpand(true);
            l.set_valign(gtk::Align::Center);
            b.append(&l);
            b.append(&gtk::Label::builder().label(t("New").to_uppercase()).css_classes(["read-marker"]).build());
            let r = gtk::Separator::new(gtk::Orientation::Horizontal);
            r.set_hexpand(true);
            r.set_valign(gtk::Align::Center);
            b.append(&r);
            b.upcast()
        }
        TimelineItemKind::Virtual(VirtualTimelineItem::TimelineStart) => room_start(ctx),
        TimelineItemKind::Event(ev) => {
            if ev.content().as_msglike().is_none() {
                if !crate::data::prefs::load().show_state_events {
                    return gtk::Box::new(gtk::Orientation::Vertical, 0).upcast();
                }
                let who = sender_name(ctx, ev);
                return label_c(&describe::content(ev.content(), &who), "timeline-notice");
            }
            let prev = pos.checked_sub(1).and_then(|p| ctx.event_at(p));
            let next = ctx.event_at(pos + 1);
            let first = !prev.as_ref().and_then(|p| p.as_event()).is_some_and(|p| same_run(p, ev));
            let last = !next.as_ref().and_then(|n| n.as_event()).is_some_and(|n| same_run(ev, n));
            message_row(ctx, ev, first, last)
        }
    }
}

fn label_c(text: &str, class: &str) -> gtk::Widget {
    let l = gtk::Label::builder().label(text).wrap(true).justify(gtk::Justification::Center).css_classes([class]).build();
    l.upcast()
}

fn room_start(ctx: &Ctx) -> gtk::Widget {
    let b = vbox(4);
    b.add_css_class("room-start");
    let name = ctx.name.borrow().clone();
    let title = if ctx.is_dm.get() { t("This is the beginning of your chat").to_string() } else { f("This is the beginning of {name}", &[("name", &name)]) };
    b.append(&para(&title, &["heading"]));
    if ctx.encrypted.get() {
        b.append(&para(t("Messages are end-to-end encrypted."), &["dim-label", "caption"]));
    }
    b.upcast()
}

/// The text of a message for copying, replying and editing.
pub fn plain_text(ev: &EventTimelineItem) -> String {
    match ev.content().as_msglike().map(|m| &m.kind) {
        Some(MsgLikeKind::Message(m)) => match m.msgtype() {
            MessageType::Text(t) => t.body.clone(),
            MessageType::Notice(n) => n.body.clone(),
            MessageType::Emote(e) => e.body.clone(),
            other => describe::message_type(other),
        },
        _ => describe::content(ev.content(), ""),
    }
}

fn formatted(msgtype: &MessageType) -> Option<String> {
    let fb = match msgtype {
        MessageType::Text(t) => t.formatted.as_ref(),
        MessageType::Notice(n) => n.formatted.as_ref(),
        MessageType::Emote(e) => e.formatted.as_ref(),
        _ => None,
    }?;
    (fb.format == matrix_sdk::ruma::events::room::message::MessageFormat::Html).then(|| fb.body.clone())
}

/// A label for message text with tappable links; links that show another address ask first.
pub fn text_label(ctx: &Rc<Ctx>, markup_text: &str, big: bool) -> gtk::Label {
    let l = gtk::Label::builder().wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).xalign(0.0).selectable(false).build();
    crate::ui::widgets::no_hyphens(&l);
    l.set_markup(markup_text);
    if big {
        l.add_css_class("big-emoji");
    }
    let (ctx, m) = (ctx.clone(), markup_text.to_string());
    l.connect_activate_link(move |_, uri| {
        open_link(&ctx, uri, &m);
        glib::Propagation::Stop
    });
    crate::ui::label_links::free(&l);
    l
}

/// Opens a link from a message: matrix.to / matrix: links inside ChatCtrl, others in the browser.
pub fn open_link(ctx: &Rc<Ctx>, uri: &str, markup_text: &str) {
    if crate::ui::links::handle(&ctx.win, uri) {
        return;
    }
    if let Some(shown) = markup::suspicious(markup_text, uri) {
        let u = uri.to_string();
        let w = ctx.win.clone();
        confirm(ctx.win.widget(), t("Open this link?"), &f("The link says \"{shown}\" but really goes to:\n\n{url}", &[("shown", &shown), ("url", &uri)]), t("Open"), false, move || {
            crate::data::away::expect_return();
            open_uri(w.widget(), &u);
        });
        return;
    }
    crate::data::away::expect_return();
    open_uri(ctx.win.widget(), uri);
}

/// How far a message is pulled to the right to reply, in px, as on Android (there the finger goes 8 px before it moves).
const REPLY: f64 = 64.0;

/// How far a message moves for a drag of [dx], [dy]: with the finger up to REPLY, then four times as heavy, up to ASIDE.
fn pulled(dx: f64, dy: f64) -> f64 {
    let far = dx - 8.0;
    if far <= 0.0 || dy.abs() > 40.0 {
        return 0.0;
    }
    (far.min(REPLY) + (far - REPLY).max(0.0) / 4.0).min(f64::from(crate::theme::ASIDE))
}

/// Where the finger or the pointer of [g] is in the window.
fn in_window(g: &gtk::GestureDrag) -> Option<(f64, f64)> {
    let (w, (x, y)) = (g.widget()?, g.point(g.current_sequence().as_ref())?);
    let p = w.compute_point(&w.root()?, &gtk::graphene::Point::new(x as f32, y as f32))?;
    Some((f64::from(p.x()), f64::from(p.y())))
}

/// Moves a message [px] to the right while it is swiped (style classes from theme.rs). A margin would lay it out again: its
/// text can then need one line more, the list jumps, and the gesture takes that for a move up or down.
fn shift(row: &impl IsA<gtk::Widget>, px: i32) {
    let new = (px > 0).then(|| format!("aside-{}", px.min(crate::theme::ASIDE)));
    for c in row.css_classes().iter().filter(|c| c.starts_with("aside-") && Some(c.as_str()) != new.as_deref()) {
        row.remove_css_class(c);
    }
    if let Some(c) = new {
        row.add_css_class(&c);
    }
}

/// The reply symbol, for the whole chat: empty and without taps, over the list. Moving the message lays nothing out.
pub fn mark() -> gtk::Fixed {
    let symbol = gtk::Image::builder().icon_name("mail-reply-sender-symbolic").css_classes(["reply-mark"]).accessible_role(gtk::AccessibleRole::Presentation).build();
    let over = gtk::Fixed::builder().can_target(false).overflow(gtk::Overflow::Hidden).visible(false).accessible_role(gtk::AccessibleRole::Presentation).build();
    over.put(&symbol, 0.0, 0.0);
    over
}

/// Shows the symbol beside [row], or beside the middle of what can be seen of it.
fn mark_at(over: &gtk::Fixed, row: &gtk::Box) {
    let (Some(area), Some(symbol)) = (over.parent(), over.first_child()) else { return };
    let Some(b) = row.compute_bounds(&area) else { return };
    let (top, end) = (b.y().max(0.0), (b.y() + b.height()).min(area.height() as f32));
    over.move_(&symbol, 0.0, f64::from((top + end) / 2.0) - 17.0);
}

/// Moves the message, and the symbol beside it.
fn pull(over: &gtk::Fixed, row: Option<&gtk::Box>, far: f64) {
    if let Some(row) = row {
        shift(row, far as i32);
    }
    over.set_visible(far >= 1.0);
    let Some(symbol) = over.first_child() else { return };
    shift(&symbol, far as i32);
    if far >= REPLY {
        symbol.add_css_class("far");
    } else {
        symbol.remove_css_class("far");
    }
}

fn message_row(ctx: &Rc<Ctx>, ev: &EventTimelineItem, first: bool, last: bool) -> gtk::Widget {
    let prefs = crate::data::prefs::load();
    let style = prefs.bubble_style.as_str();
    let flat = style == "FLAT";
    let is_dm = ctx.is_dm.get();
    let own = ev.is_own() && !flat;
    let with_avatar = flat || prefs.chat_avatars || (!own && !is_dm);
    let with_name = flat || (!own && !is_dm);
    let who = sender_name(ctx, ev);
    let msglike = ev.content().as_msglike().unwrap();
    let is_media = matches!(&msglike.kind, MsgLikeKind::Message(m) if matches!(m.msgtype(), MessageType::Image(_) | MessageType::Video(_))) || matches!(msglike.kind, MsgLikeKind::Sticker(_));

    let outer = hbox(6);
    outer.add_css_class("msg-row");
    if first {
        outer.add_css_class("first");
    }
    if ctx.highlight.borrow().as_deref().is_some_and(|h| ev.event_id().map(|e| e.as_str()) == Some(h)) {
        outer.add_css_class("jump-highlight");
    }
    let avatar_here = if flat { first } else { last };
    let make_avatar = || {
        let size = if flat { 36 } else { 32 };
        let av = adw::Avatar::new(size, Some(&who), true);
        av.set_valign(if flat { gtk::Align::Start } else { gtk::Align::End });
        avatar::set(&av, &ctx.session.client, sender_avatar(ev));
        let id = ev.sender().to_owned();
        let c2 = ctx.clone();
        // (A tap doesn't move the focus here, nor to a reaction: in a message higher than the page the list would jump.)
        let b = gtk::Button::builder().child(&av).css_classes(["flat", "circular", "avatar-button"]).valign(av.valign()).focus_on_click(false).build();
        b.connect_clicked(move |_| crate::ui::room::details::open_user(&c2, &id));
        b.upcast::<gtk::Widget>()
    };
    let spacer = |w: i32| {
        let s = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        s.set_size_request(w, -1);
        s.upcast::<gtk::Widget>()
    };
    if with_avatar && !own {
        outer.append(&if avatar_here { make_avatar() } else { spacer(if flat { 36 } else { 32 }) });
    }

    let column = vbox(2);
    column.set_halign(if own { gtk::Align::End } else { gtk::Align::Start });
    column.set_hexpand(true);
    if with_name && first {
        let name_row = hbox(6);
        let n = gtk::Label::builder().label(if flat && ev.is_own() { t("You").to_string() } else { who.clone() }).xalign(0.0).css_classes(["sender"]).ellipsize(gtk::pango::EllipsizeMode::End).build();
        name_row.append(&n);
        if flat {
            name_row.append(&gtk::Label::builder().label(util::clock_time(u64::from(ev.timestamp().0))).css_classes(["meta"]).build());
        }
        if !flat {
            name_row.set_margin_start(12);
        }
        column.append(&name_row);
    }

    let bubble = vbox(4);
    bubble.add_css_class("bubble");
    bubble.add_css_class(&format!("bubble-{}", style.to_lowercase()));
    if own {
        bubble.add_css_class("own");
    }
    if is_media {
        bubble.add_css_class("media");
    }
    if !last {
        bubble.add_css_class("run");
    }
    if !first {
        bubble.add_css_class("cont");
    }

    // Reply quote: tap jumps to it.
    if let Some(reply) = &msglike.in_reply_to {
        let q = vbox(0);
        q.add_css_class("reply-quote");
        let (name, text) = match &reply.event {
            TimelineDetails::Ready(e) => {
                let name = match &e.sender_profile {
                    TimelineDetails::Ready(p) => p.display_name.clone().unwrap_or_else(|| e.sender.localpart().to_string()),
                    _ => ctx.member(&e.sender).name,
                };
                let text = describe::content(&e.content, &name);
                (name, text)
            }
            TimelineDetails::Error(_) => (t("This message can't be shown").to_string(), String::new()),
            _ => {
                // Not loaded with the chat (an older message): asked for once, the row redraws when it's there.
                if let Some(id) = ev.event_id() {
                    ctx.fetch_details(id.to_owned());
                }
                (t("Loading…").to_string(), String::new())
            }
        };
        q.append(&gtk::Label::builder().label(&name).xalign(0.0).css_classes(["reply-name"]).ellipsize(gtk::pango::EllipsizeMode::End).build());
        q.append(&gtk::Label::builder().label(text.replace('\n', " ")).xalign(0.0).css_classes(["reply-text"]).ellipsize(gtk::pango::EllipsizeMode::End).max_width_chars(36).build());
        let click = gtk::GestureClick::new();
        let (c2, id) = (ctx.clone(), reply.event_id.to_string());
        click.connect_released(move |g, _, _, _| {
            g.set_state(gtk::EventSequenceState::Claimed);
            c2.jump_to(&id);
        });
        q.add_controller(click);
        bubble.append(&q);
    }

    bubble.append(&body(ctx, ev, flat));

    // Meta: edited, time, send state, read.
    let meta = hbox(4);
    meta.set_halign(if flat { gtk::Align::Start } else { gtk::Align::End });
    meta.add_css_class("meta-row");
    if msglike.as_message().is_some_and(|m| m.is_edited()) {
        meta.append(&gtk::Label::builder().label(if flat { t("(edited)") } else { t("edited ·") }).css_classes(["meta"]).build());
    }
    if !flat {
        meta.append(&gtk::Label::builder().label(util::clock_time(u64::from(ev.timestamp().0))).css_classes(["meta"]).build());
    }
    let mut failed: Option<String> = None;
    let mut refused = false;
    match ev.send_state() {
        Some(EventSendState::NotSentYet { progress }) => {
            meta.append(&gtk::Image::builder().icon_name("content-loading-symbolic").pixel_size(12).tooltip_text(t("Sending")).css_classes(["meta"]).build());
            if let Some(p) = progress {
                let frac = if p.progress.total > 0 { p.progress.current as f64 / p.progress.total as f64 } else { 0.0 };
                let bar = gtk::ProgressBar::builder().fraction(frac).build();
                bar.set_tooltip_text(Some(&f("Uploading, {percent}%", &[("percent", &((frac * 100.0) as i64))])));
                bubble.append(&bar);
            }
        }
        Some(EventSendState::SendingFailed { error, is_recoverable }) => {
            refused = !is_recoverable;
            meta.append(&gtk::Image::builder().icon_name("dialog-error-symbolic").pixel_size(14).tooltip_text(t("Not sent, tap to retry")).css_classes(["error"]).build());
            failed = Some(error.to_string());
        }
        Some(EventSendState::Sent { .. }) | None if ev.is_own() && !flat => {
            let read = ev.read_receipts().keys().any(|u| Some(u) != ctx.me().as_ref());
            meta.append(&gtk::Image::builder().icon_name(if read { "object-select-symbolic" } else { "mail-send-symbolic" }).pixel_size(12).tooltip_text(if read { t("Read") } else { t("Sent") }).css_classes(["meta"]).build());
        }
        _ => {}
    }
    bubble.append(&meta);
    column.append(&bubble);

    if failed.is_some() {
        let l = gtk::Label::builder().label(if refused { t("Not sent, and what you write after it waits. Tap to retry, hold for options.") } else { t("Not sent. Tap to retry, hold for options.") }).wrap(true).css_classes(["error", "caption"]).xalign(if own { 1.0 } else { 0.0 }).build();
        // The line, and the message's own line with the red sign (a picture above it still opens).
        for w in [l.upcast_ref::<gtk::Widget>(), meta.upcast_ref()] {
            let click = gtk::GestureClick::new();
            let (c2, id) = (ctx.clone(), ev.identifier());
            click.connect_released(move |_, _, _, _| actions::retry(&c2, id.clone()));
            w.add_controller(click);
        }
        column.append(&l);
    }

    // Thread summary.
    if let Some(summary) = &msglike.thread_summary {
        if ctx.thread.is_none() {
            let latest = match &summary.latest_event {
                TimelineDetails::Ready(e) => {
                    let name = match &e.sender_profile {
                        TimelineDetails::Ready(p) => p.display_name.clone().unwrap_or_default(),
                        _ => ctx.member(&e.sender).name,
                    };
                    Some(format!("{name}: {}", describe::content(&e.content, &name)))
                }
                _ => None,
            };
            let n = summary.num_replies as i64;
            let text = match latest {
                Some(l) => plural(n, "{n} reply · {latest}", "{n} replies · {latest}", &[("latest", &l.replace('\n', " "))]),
                None => plural(n, "{n} reply", "{n} replies", &[]),
            };
            let b = gtk::Button::builder().css_classes(["flat", "thread-chip"]).halign(if own { gtk::Align::End } else { gtk::Align::Start }).build();
            let c = hbox(6);
            c.append(&gtk::Image::from_icon_name("mail-reply-all-symbolic"));
            c.append(&gtk::Label::builder().label(text).ellipsize(gtk::pango::EllipsizeMode::End).max_width_chars(30).build());
            b.set_child(Some(&c));
            if let Some(root) = ev.event_id().map(|e| e.to_owned()) {
                let c2 = ctx.clone();
                b.connect_clicked(move |_| open_thread(&c2, root.clone()));
            }
            column.append(&b);
        }
    }

    // Reactions.
    let reactions = ev.reactions();
    if !reactions.is_empty() {
        let chips = adw::WrapBox::builder().child_spacing(4).line_spacing(4).halign(if own { gtk::Align::End } else { gtk::Align::Start }).build();
        for (key, senders) in reactions.iter() {
            let mine = ctx.me().is_some_and(|me| senders.contains_key(&me));
            let chip = gtk::Button::builder().label(format!("{key} {}", senders.len())).css_classes(["reaction"]).focus_on_click(false).build();
            if mine {
                chip.add_css_class("mine");
            }
            let names: Vec<String> = senders.keys().take(10).map(|u| ctx.member(u).name).collect();
            chip.set_tooltip_text(Some(&names.join(", ")));
            let (c2, key, id) = (ctx.clone(), key.clone(), ev.identifier());
            chip.connect_clicked(move |_| actions::react(&c2, id.clone(), key.clone()));
            chips.append(&chip);
        }
        column.append(&chips);
    }

    // Who has read up to here (Element X style): small pictures, "+3" when more.
    if prefs.show_read_receipts {
        let me = ctx.me();
        let readers: Vec<_> = ev.read_receipts().keys().filter(|u| Some(*u) != me.as_ref()).cloned().collect();
        if !readers.is_empty() {
            let r = hbox(0);
            r.add_css_class("receipts");
            r.set_halign(if own || !flat { gtk::Align::End } else { gtk::Align::Start });
            for u in readers.iter().take(3) {
                let m = ctx.member(u);
                let av = adw::Avatar::new(16, Some(&m.name), true);
                avatar::set(&av, &ctx.session.client, m.avatar.clone());
                r.append(&av);
            }
            if readers.len() > 3 {
                r.append(&gtk::Label::builder().label(format!("+{}", readers.len() - 3)).css_classes(["meta"]).build());
            }
            let names: Vec<String> = readers.iter().map(|u| ctx.member(u).name).collect();
            r.set_tooltip_text(Some(&f("Seen by {names}", &[("names", &names.join(", "))])));
            let click = gtk::GestureClick::new();
            let (c2, readers2) = (ctx.clone(), readers.clone());
            click.connect_released(move |_, _, _, _| actions::seen_by(&c2, &readers2));
            r.add_controller(click);
            column.append(&r);
        }
    }

    // Bubbles are at most 320 wide (Android's widthIn(max = 320.dp)) and otherwise reach the row's edge,
    // so long messages from others end as close to the right as yours do to the left.
    if flat {
        outer.append(&column);
    } else {
        let clamp = adw::Clamp::builder().maximum_size(320).tightening_threshold(320).child(&column).hexpand(true).halign(if own { gtk::Align::End } else { gtk::Align::Start }).build();
        outer.append(&clamp);
    }
    if with_avatar && own {
        outer.append(&if avatar_here { make_avatar() } else { spacer(32) });
    }

    // Gestures: hold or right-click for the actions, double-tap reacts, swipe right replies.
    let open_actions = {
        let (c2, item) = (ctx.clone(), ev.clone());
        let failed = failed.clone();
        move || actions::sheet(&c2, &item, failed.clone())
    };
    let press = gtk::GestureLongPress::new();
    {
        let o = open_actions.clone();
        press.connect_pressed(move |g, _, _| {
            crate::haptic::haptic(crate::app_id(), crate::haptic::FIRM);
            g.set_state(gtk::EventSequenceState::Claimed);
            if let Some(row) = g.widget().and_then(|w| w.parent()) {
                row.grab_focus();
            }
            o();
        });
    }
    outer.add_controller(press);
    let right = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
    right.connect_pressed(move |_, _, _, _| open_actions());
    outer.add_controller(right);
    let emoji = prefs.double_tap_reaction.clone();
    if !emoji.is_empty() {
        let dbl = gtk::GestureClick::new();
        let (c2, id) = (ctx.clone(), ev.identifier());
        dbl.connect_pressed(move |_, n, _, _| {
            if n == 2 {
                actions::react(&c2, id.clone(), emoji.clone());
            }
        });
        outer.add_controller(dbl);
    }
    if ev.can_be_replied_to() && ctx.perms.borrow().can_send {
        let drag = gtk::GestureDrag::new();
        drag.set_propagation_phase(gtk::PropagationPhase::Bubble);
        let (c2, item) = (ctx.clone(), ev.clone());
        // Measured in the window: the message moves along, and in its own coordinates that would come off the distance.
        let from = Rc::new(std::cell::Cell::new(None));
        let gone = {
            let from = from.clone();
            move |g: &gtk::GestureDrag| {
                let ((x0, y0), (x, y)) = (from.get()?, in_window(g)?);
                Some((x - x0, y - y0))
            }
        };
        let f = from.clone();
        drag.connect_drag_begin(move |g, _, _| f.set(in_window(g).filter(|_| !aside::from_edge(g))));
        // Weak: the row holds this gesture (a strong one here kept the row, and with it the chat, alive).
        let row = outer.downgrade();
        let g2 = gone.clone();
        // Whether it is a drag to the right, and whether the phone has buzzed for it.
        let (ours, buzzed) = (Rc::new(std::cell::Cell::new(false)), std::cell::Cell::new(false));
        let (o2, over) = (ours.clone(), ctx.mark.clone());
        drag.connect_drag_update(move |g, _, _| {
            let (Some((dx, dy)), Some(row)) = (g2(g), row.upgrade()) else { return };
            if !o2.get() {
                if !aside::right(g, dx, dy) {
                    return;
                }
                o2.set(true);
                buzzed.set(false);
            }
            // (Each time: a new message can move the list meanwhile.)
            mark_at(&over, &row);
            let far = pulled(dx, dy);
            pull(&over, Some(&row), far);
            // Far enough: letting go now replies.
            if far >= REPLY && !buzzed.replace(true) {
                crate::ui::util::haptic(crate::haptic::FIRM);
            }
        });
        // (A drag that was taken away, by a second finger or by the list, ends too: that is no reply.)
        let f = from.clone();
        drag.connect_cancel(move |_, _| f.set(None));
        let row = outer.downgrade();
        drag.connect_drag_end(move |g, _, _| {
            if !ours.take() {
                return;
            }
            pull(&c2.mark, row.upgrade().as_ref(), 0.0);
            if gone(g).is_some_and(|(dx, dy)| pulled(dx, dy) >= REPLY) {
                if let Some(c) = c2.composer.borrow().as_ref() {
                    c.reply_to(&item, &sender_name(&c2, &item));
                }
            }
        });
        outer.add_controller(drag);
    }
    outer.upcast()
}

pub fn open_thread(ctx: &Rc<Ctx>, root: matrix_sdk::ruma::OwnedEventId) {
    let page = super::page(&ctx.win, ctx.session.clone(), ctx.room.clone(), ctx.name.borrow().clone(), super::Focus { event: None, thread: Some(root) });
    ctx.win.push_of_chat(&page);
}

/// What's inside the bubble.
fn body(ctx: &Rc<Ctx>, ev: &EventTimelineItem, flat: bool) -> gtk::Widget {
    let msglike = ev.content().as_msglike().unwrap();
    match &msglike.kind {
        MsgLikeKind::Message(m) => message_body(ctx, ev, m.msgtype(), flat),
        MsgLikeKind::Sticker(s) => {
            let c = s.content();
            let source = match &c.source {
                StickerMediaSource::Plain(u) => MediaSource::Plain(u.clone()),
                StickerMediaSource::Encrypted(e) => MediaSource::Encrypted(e.clone()),
                _ => return gtk::Label::new(Some(t("Sticker"))).upcast(),
            };
            let pic = media::picture(&ctx.session.client, source, 256);
            pic.set_content_fit(gtk::ContentFit::Contain);
            pic.set_size_request(160, 160);
            pic.set_tooltip_text(Some(&c.body));
            pic.upcast()
        }
        MsgLikeKind::Poll(p) => poll::view(ctx, ev, p),
        MsgLikeKind::Redacted => italic(t("Message deleted")),
        MsgLikeKind::UnableToDecrypt(m) => {
            crate::matrix::again::key(&ctx.session.client, ctx.room.room_id(), ev.event_id().map(ToOwned::to_owned), m);
            utd(ctx, m)
        }
        MsgLikeKind::LiveLocation(l) => live_location(ctx, ev, l),
        _ => italic(t("Unsupported message")),
    }
}

fn italic(text: &str) -> gtk::Widget {
    gtk::Label::builder().label(text).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).xalign(0.0).css_classes(["dim-label", "italic"]).build().upcast()
}

/// Why a message can't be read, in words; true: an older message the recovery key may open.
fn utd_reason(m: &EncryptedMessage) -> (&'static str, bool) {
    let cause = match m {
        EncryptedMessage::MegolmV1AesSha2 { cause, .. } => *cause,
        _ => UtdCause::Unknown,
    };
    match cause {
        UtdCause::SentBeforeWeJoined => (t("You don't have access to this message: it was sent before you joined."), false),
        UtdCause::VerificationViolation => (t("Not shown: the sender's verified identity changed."), false),
        UtdCause::UnsignedDevice | UtdCause::UnknownDevice => (t("Not shown: sent from an unverified device."), false),
        UtdCause::HistoricalMessageAndBackupIsDisabled | UtdCause::HistoricalMessageAndDeviceIsUnverified => (t("Enter your recovery key to read older messages."), true),
        UtdCause::WithheldForUnverifiedOrInsecureDevice => (t("The sender doesn't share keys with unverified devices."), false),
        UtdCause::WithheldBySender => (t("The sender didn't share the key for this message."), false),
        UtdCause::Unknown | UtdCause::Malformed => (t("Waiting for this message. It may take a moment to decrypt."), false),
    }
}

fn utd(ctx: &Rc<Ctx>, m: &EncryptedMessage) -> gtk::Widget {
    let b = vbox(4);
    let (reason, historical) = utd_reason(m);
    let enc = ctx.session.client.encryption();
    let (text, action) = if enc.verification_state().get() == VerificationState::Unverified {
        (t("Verify this device to read this message."), t("Verify"))
    } else if historical || enc.recovery().state() == RecoveryState::Incomplete {
        (t("Enter your recovery key to read older messages."), t("Enter key"))
    } else {
        b.append(&italic(&format!("🔒 {reason}")));
        return b.upcast();
    };
    b.append(&italic(&format!("🔒 {text}")));
    let w = ctx.win.clone();
    let s = ctx.session.clone();
    b.append(&gtk::Button::builder().label(action).css_classes(["pill", "small"]).halign(gtk::Align::Start).build());
    if let Some(btn) = b.last_child().and_downcast::<gtk::Button>() {
        btn.connect_clicked(move |_| crate::ui::security::open(&w, s.clone()));
    }
    b.upcast()
}

fn caption_label(ctx: &Rc<Ctx>, caption: Option<&str>, formatted_caption: Option<String>) -> Option<gtk::Label> {
    let c = caption.filter(|c| !c.is_empty())?;
    let m = formatted_caption.map(|h| markup::html_to_pango(&h)).unwrap_or_else(|| markup::linkify(c));
    let l = text_label(ctx, &m, false);
    l.add_css_class("caption-text");
    Some(l)
}

fn message_body(ctx: &Rc<Ctx>, ev: &EventTimelineItem, msgtype: &MessageType, _flat: bool) -> gtk::Widget {
    let client = &ctx.session.client;
    match msgtype {
        MessageType::Text(_) | MessageType::Notice(_) | MessageType::Emote(_) => {
            let plain = plain_text(ev);
            let big = markup::is_only_emoji(&plain);
            let mut m = formatted(msgtype).map(|h| markup::html_to_pango(&h)).unwrap_or_else(|| markup::linkify(&plain));
            if let MessageType::Emote(_) = msgtype {
                m = format!("<i>* {} {m}</i>", glib::markup_escape_text(&sender_name(ctx, ev)));
            }
            let b = vbox(6);
            let l = text_label(ctx, &m, big);
            if let MessageType::Notice(_) = msgtype {
                l.add_css_class("dim-label");
            }
            b.append(&l);
            if let Some(url) = markup::first_url(&plain) {
                let p = crate::data::prefs::load();
                if p.link_previews && (!ctx.encrypted.get() || p.link_previews_encrypted) {
                    link_preview(ctx, &b, url);
                }
            }
            b.upcast()
        }
        MessageType::Image(img) => {
            let b = vbox(4);
            let (w, h) = img.info.as_ref().map(|i| (i.width.map(u64::from).unwrap_or(0), i.height.map(u64::from).unwrap_or(0))).unwrap_or((0, 0));
            let source = img.info.as_ref().and_then(|i| i.thumbnail_source.clone()).filter(|_| matches!(img.source, MediaSource::Encrypted(_))).unwrap_or_else(|| img.source.clone());
            let pic = media::picture(client, source, 600);
            size_media(&pic, w, h);
            // (Its role is what lets a screen reader say the name.)
            let frame = gtk::Overlay::builder().accessible_role(gtk::AccessibleRole::Button).build();
            frame.update_property(&[gtk::accessible::Property::Label(&describe::message_type(msgtype))]);
            frame.set_child(Some(&pic));
            frame.add_css_class("media-frame");
            let click = gtk::GestureClick::new();
            let (c2, full, name, cap) = (ctx.clone(), img.source.clone(), img.filename().to_string(), img.caption().map(str::to_string));
            click.connect_released(move |_, n, _, _| {
                if n == 1 {
                    crate::ui::viewer::image(&c2.win, &c2.session.client, full.clone(), name.clone(), cap.clone());
                }
            });
            frame.add_controller(click);
            b.append(&frame);
            if let Some(c) = caption_label(ctx, img.caption(), img.formatted_caption().map(|f| f.body.clone())) {
                b.append(&c);
            }
            b.upcast()
        }
        MessageType::Video(v) => {
            let b = vbox(4);
            let info = v.info.as_ref();
            let (w, h) = info.map(|i| (i.width.map(u64::from).unwrap_or(0), i.height.map(u64::from).unwrap_or(0))).unwrap_or((0, 0));
            let frame = gtk::Overlay::builder().accessible_role(gtk::AccessibleRole::Button).build();
            frame.set_css_classes(&["media-frame", "film"]);
            if let Some(thumb) = info.and_then(|i| i.thumbnail_source.clone()) {
                let pic = media::picture(client, thumb, 600);
                size_media(&pic, w, h);
                frame.set_child(Some(&pic));
            } else {
                let ph = gtk::Box::new(gtk::Orientation::Vertical, 0);
                ph.set_size_request(240, 160);
                ph.add_css_class("video-placeholder");
                frame.set_child(Some(&ph));
            }
            frame.update_property(&[gtk::accessible::Property::Label(&describe::message_type(msgtype))]);
            let play = gtk::Image::builder().icon_name("media-playback-start-symbolic").pixel_size(48).css_classes(["play-overlay"]).halign(gtk::Align::Center).valign(gtk::Align::Center).build();
            frame.add_overlay(&play);
            if let Some(d) = info.and_then(|i| i.duration) {
                let l = gtk::Label::builder().label(media::duration(d.as_millis() as u64)).css_classes(["duration-badge"]).halign(gtk::Align::End).valign(gtk::Align::End).build();
                frame.add_overlay(&l);
            }
            let click = gtk::GestureClick::new();
            let (c2, src, name, cap) = (ctx.clone(), v.source.clone(), v.filename().to_string(), v.caption().map(str::to_string));
            click.connect_released(move |_, _, _, _| crate::ui::viewer::video(&c2.win, &c2.session.client, src.clone(), name.clone(), cap.clone()));
            frame.add_controller(click);
            b.append(&frame);
            if let Some(c) = caption_label(ctx, v.caption(), v.formatted_caption().map(|f| f.body.clone())) {
                b.append(&c);
            }
            b.upcast()
        }
        MessageType::Audio(a) => {
            let b = vbox(4);
            let dur = a.info.as_ref().and_then(|i| i.duration).map(|d| d.as_millis() as u64).unwrap_or(0);
            let wave: Vec<f32> = a.audio.as_ref().map(|x| x.waveform.iter().map(|v| serde_json::to_value(v).ok().and_then(|j| j.as_f64()).unwrap_or(0.0) as f32 / 1024.0).collect()).unwrap_or_default();
            let key = ev.event_id().map(|e| e.to_string()).unwrap_or_default();
            b.append(&voice::player(ctx, key, a.source.clone(), a.filename().to_string(), dur, wave, a.voice.is_some()));
            if a.voice.is_none() {
                if let Some(c) = caption_label(ctx, a.caption(), None) {
                    b.append(&c);
                }
            }
            b.upcast()
        }
        MessageType::File(file) => {
            let size = file.info.as_ref().and_then(|i| i.size).map(|s| media::human_size(u64::from(s))).unwrap_or_default();
            let mime = file.info.as_ref().and_then(|i| i.mimetype.clone()).unwrap_or_default();
            let sub = [size, mime.split('/').next_back().unwrap_or("").to_uppercase()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
            let b = vbox(4);
            b.append(&attachment_row("text-x-generic-symbolic", file.filename(), &sub));
            let click = gtk::GestureClick::new();
            let (c2, src, name) = (ctx.clone(), file.source.clone(), file.filename().to_string());
            click.connect_released(move |_, _, _, _| media::open(&c2.win, &c2.session.client, src.clone(), name.clone()));
            b.add_controller(click);
            if let Some(c) = caption_label(ctx, file.caption(), file.formatted_caption().map(|f| f.body.clone())) {
                b.append(&c);
            }
            b.upcast()
        }
        MessageType::Location(loc) => {
            let desc = loc.location.as_ref().and_then(|l| l.description.clone()).unwrap_or_else(|| if loc.body.starts_with("geo:") || loc.body.is_empty() { t("Location").to_string() } else { loc.body.clone() });
            let sub = crate::ui::location::parse_geo(&loc.geo_uri).map(|(lat, lon)| format!("{} · {}", crate::ui::location::display(lat, lon), t("tap to view"))).unwrap_or_default();
            let b = attachment_row("mark-location-symbolic", &desc, &sub);
            let click = gtk::GestureClick::new();
            let (c2, geo, d) = (ctx.clone(), loc.geo_uri.clone(), desc.clone());
            click.connect_released(move |_, _, _, _| crate::ui::location::view(&c2, &geo, &d, None));
            b.add_controller(click);
            b.upcast()
        }
        other => {
            let l = gtk::Label::builder().label(describe::message_type(other)).wrap(true).xalign(0.0).build();
            l.upcast()
        }
    }
}

fn size_media(pic: &gtk::Picture, w: u64, h: u64) {
    let (maxw, maxh) = (260.0, 320.0);
    let (w, h) = if w == 0 || h == 0 { (240.0, 180.0) } else { (w as f64, h as f64) };
    let k = (maxw / w).min(maxh / h).min(1.0);
    let (w, h) = ((w * k).max(80.0), (h * k).max(60.0));
    pic.set_size_request(w as i32, h as i32);
}

pub fn attachment_row(icon: &str, title: &str, subtitle: &str) -> gtk::Box {
    let row = hbox(10);
    row.add_css_class("attachment");
    let i = gtk::Image::builder().icon_name(icon).pixel_size(24).css_classes(["attachment-icon"]).build();
    row.append(&i);
    let col = vbox(0);
    col.append(&gtk::Label::builder().label(title).xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::Middle).max_width_chars(28).css_classes(["heading"]).build());
    if !subtitle.is_empty() {
        col.append(&gtk::Label::builder().label(subtitle).xalign(0.0).css_classes(["caption", "dim-label"]).build());
    }
    row.append(&col);
    row
}

fn live_location(ctx: &Rc<Ctx>, _ev: &EventTimelineItem, l: &LiveLocationState) -> gtk::Widget {
    let running = l.is_live();
    let ends = u64::from(l.ts().0) + l.timeout().as_millis() as u64;
    let last = l.latest_location();
    let sub = match (running, last) {
        (true, Some(p)) => f("Live until {end} · updated {time}", &[("end", &util::clock_time(ends)), ("time", &util::clock_time(u64::from(p.ts().0)))]),
        (true, None) => f("Live until {end} · waiting for the first position", &[("end", &util::clock_time(ends))]),
        (false, Some(p)) => f("Live location ended · last position {time}", &[("time", &util::clock_time(u64::from(p.ts().0)))]),
        (false, None) => t("Live location ended").to_string(),
    };
    let title = l.description().map(str::to_string).unwrap_or_else(|| t("Live location").to_string());
    let b = attachment_row(if running { "location-services-active-symbolic" } else { "location-services-disabled-symbolic" }, &title, &sub);
    let click = gtk::GestureClick::new();
    let c2 = ctx.clone();
    let geo = last.map(|p| p.geo_uri().to_string());
    let event = _ev.event_id().map(|e| e.to_owned());
    click.connect_released(move |_, _, _, _| match &geo {
        Some(g) => crate::ui::location::view(&c2, g, &title, event.clone()),
        None => c2.toast(t("No position has come in yet")),
    });
    b.add_controller(click);
    b.upcast()
}

thread_local! {
    static PREVIEWS: std::cell::RefCell<std::collections::HashMap<String, Option<(String, String, Option<String>)>>> = std::cell::RefCell::new(Default::default());
}

/// Title, description and picture for the first link in a message, fetched by the homeserver.
fn link_preview(ctx: &Rc<Ctx>, into: &gtk::Box, url: String) {
    let card = vbox(2);
    card.add_css_class("link-preview");
    card.set_visible(false);
    into.append(&card);
    let fill = {
        let (card, ctx, url) = (card.clone(), ctx.clone(), url.clone());
        move |p: &Option<(String, String, Option<String>)>| {
            let Some((title, desc, image)) = p else { return };
            if let Some(img) = image.as_ref().and_then(|i| matrix_sdk::ruma::OwnedMxcUri::try_from(i.as_str()).ok()) {
                let pic = media::picture(&ctx.session.client, MediaSource::Plain(img), 320);
                pic.set_size_request(-1, 120);
                pic.add_css_class("preview-image");
                card.append(&pic);
            }
            if !title.is_empty() {
                card.append(&gtk::Label::builder().label(title).xalign(0.0).wrap(true).lines(2).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["heading"]).build());
            }
            if !desc.is_empty() {
                card.append(&gtk::Label::builder().label(desc).xalign(0.0).wrap(true).lines(3).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["caption"]).build());
            }
            card.set_visible(!title.is_empty() || !desc.is_empty());
            let click = gtk::GestureClick::new();
            let (c2, u) = (ctx.clone(), url.clone());
            click.connect_released(move |_, _, _, _| open_link(&c2, &u, ""));
            card.add_controller(click);
        }
    };
    if let Some(p) = PREVIEWS.with(|c| c.borrow().get(&url).cloned()) {
        fill(&p);
        return;
    }
    let client = ctx.session.client.clone();
    rt::spawn_local(async move {
        let u2 = url.clone();
        let p = rt::run(async move {
            let raw = client.media().get_media_preview(&u2, None).await.ok().flatten()?;
            let v: serde_json::Value = serde_json::from_str(raw.get()).ok()?;
            let s = |k: &str| v.get(k).and_then(|x| x.as_str()).map(str::to_string);
            let title = s("og:title").unwrap_or_default();
            let desc = s("og:description").unwrap_or_default();
            Some((title, desc, s("og:image")))
        })
        .await;
        PREVIEWS.with(|c| c.borrow_mut().insert(url, p.clone()));
        fill(&p);
    });
}

#[cfg(test)]
mod swipe {
    use super::*;

    #[test]
    fn as_far_as_on_android() {
        assert_eq!([pulled(-50.0, 0.0), pulled(8.0, 0.0), pulled(40.0, 0.0)], [0.0, 0.0, 32.0]);
        assert!(pulled(71.0, 0.0) < REPLY && pulled(72.0, 0.0) >= REPLY);
        // Heavier from there, and at most half as far again.
        assert_eq!([pulled(112.0, 0.0), pulled(200.0, 0.0), pulled(900.0, 0.0)], [74.0, 96.0, 96.0]);
        assert_eq!(pulled(100.0, 41.0), 0.0);
    }
}
