// SPDX-License-Identifier: GPL-3.0-only
//! A chat: the live timeline and the composer (RoomScreen.kt / MessageViews.kt).

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
use eyeball_im::VectorDiff;
use futures_util::StreamExt;
use gtk::{gdk, gio, glib};
use matrix_sdk::ruma::events::receipt::ReceiptThread;
use matrix_sdk::ruma::events::room::message::RoomMessageEventContentWithoutRelation;
use matrix_sdk::ruma::api::client::receipt::create_receipt::v3::ReceiptType;
use matrix_sdk::Room;
use matrix_sdk_ui::timeline::{
    EventSendState, EventTimelineItem, MsgLikeKind, RoomExt, Timeline, TimelineDetails, TimelineEventItemId,
    TimelineItem, TimelineItemKind, VirtualTimelineItem,
};

use crate::matrix::{describe, session::Session};
use crate::rt;
use crate::ui::{avatar, room_list, util, window::Window};

type Item = Arc<TimelineItem>;

struct State {
    timeline: Option<Arc<Timeline>>,
    reply_to: Option<(TimelineEventItemId, String)>,
    is_dm: bool,
    paginating: bool,
    at_start: bool,
}

pub fn page(win: &Window, session: Arc<Session>, room: Room, name: String) -> adw::NavigationPage {
    let state = Rc::new(RefCell::new(State { timeline: None, reply_to: None, is_dm: false, paginating: false, at_start: false }));
    let store = gio::ListStore::new::<glib::BoxedAnyObject>();
    let client = session.client.clone();

    // ---- timeline list
    let factory = gtk::SignalListItemFactory::new();
    {
        let (state, client, win) = (state.clone(), client.clone(), win.clone());
        factory.connect_bind(move |_, li| {
            let li = li.downcast_ref::<gtk::ListItem>().unwrap();
            let Some(obj) = li.item().and_downcast::<glib::BoxedAnyObject>() else { return };
            let item = obj.borrow::<Item>().clone();
            li.set_child(Some(&build_row(&item, &state, &client, &win)));
        });
    }
    let list = gtk::ListView::builder()
        .model(&gtk::NoSelection::new(Some(store.clone())))
        .factory(&factory)
        .css_classes(["background"])
        .build();
    let scrolled = gtk::ScrolledWindow::builder().child(&list).vexpand(true).hscrollbar_policy(gtk::PolicyType::Never).build();

    // Stick to the bottom while the reader is there.
    let stick = Rc::new(std::cell::Cell::new(true));
    {
        let stick = stick.clone();
        let (state, store) = (state.clone(), store.clone());
        scrolled.vadjustment().connect_value_changed(move |adj| {
            stick.set(adj.value() + adj.page_size() >= adj.upper() - 60.0);
            if adj.value() < 600.0 {
                paginate(&state, &store);
            }
        });
    }
    {
        let (stick, list) = (stick.clone(), list.clone());
        store.connect_items_changed(move |s, _, _, _| {
            if stick.get() && s.n_items() > 0 {
                let list = list.clone();
                let last = s.n_items() - 1;
                glib::idle_add_local_once(move || list.scroll_to(last, gtk::ListScrollFlags::NONE, None));
            }
        });
    }

    // ---- composer
    let reply_bar = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    reply_bar.set_margin_start(12);
    reply_bar.set_margin_end(6);
    reply_bar.set_visible(false);
    let reply_label = gtk::Label::builder().xalign(0.0).hexpand(true).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["dim-label"]).build();
    let reply_close = gtk::Button::builder().icon_name("window-close-symbolic").css_classes(["flat", "circular"]).build();
    reply_bar.append(&gtk::Image::from_icon_name("mail-reply-sender-symbolic"));
    reply_bar.append(&reply_label);
    reply_bar.append(&reply_close);
    {
        let (state, reply_bar) = (state.clone(), reply_bar.clone());
        reply_close.connect_clicked(move |_| {
            state.borrow_mut().reply_to = None;
            reply_bar.set_visible(false);
        });
    }
    let text = gtk::TextView::builder().wrap_mode(gtk::WrapMode::WordChar).accepts_tab(false).top_margin(6).bottom_margin(6).build();
    text.set_input_hints(gtk::InputHints::SPELLCHECK | gtk::InputHints::EMOJI);
    let text_scroll = gtk::ScrolledWindow::builder().child(&text).propagate_natural_height(true).max_content_height(140).hexpand(true).hscrollbar_policy(gtk::PolicyType::Never).build();
    let frame = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    frame.add_css_class("composer-frame");
    frame.append(&text_scroll);
    let placeholder = gtk::Label::builder().label("Message").css_classes(["dim-label"]).xalign(0.0).can_target(false).build();
    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(&frame));
    placeholder.set_margin_start(14);
    overlay.add_overlay(&placeholder);
    overlay.set_hexpand(true);
    text.buffer().connect_changed({
        let placeholder = placeholder.clone();
        move |b| placeholder.set_visible(b.char_count() == 0)
    });
    let send = gtk::Button::builder().icon_name("paper-plane-symbolic").css_classes(["suggested-action", "circular"]).valign(gtk::Align::End).tooltip_text("Send").build();
    let composer_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    composer_row.add_css_class("composer");
    composer_row.append(&overlay);
    composer_row.append(&send);
    let composer = gtk::Box::new(gtk::Orientation::Vertical, 0);
    composer.append(&reply_bar);
    composer.append(&composer_row);

    let do_send = {
        let (state, text, reply_bar, win) = (state.clone(), text.clone(), reply_bar.clone(), win.clone());
        move || {
            let buf = text.buffer();
            let body = buf.text(&buf.start_iter(), &buf.end_iter(), false).to_string();
            if body.trim().is_empty() {
                return;
            }
            let Some(timeline) = state.borrow().timeline.clone() else { return };
            let reply = state.borrow_mut().reply_to.take();
            reply_bar.set_visible(false);
            buf.set_text("");
            let win = win.clone();
            rt::spawn_local(async move {
                let res = rt::run(async move {
                    let content = RoomMessageEventContentWithoutRelation::text_markdown(body.trim());
                    match reply {
                        Some((TimelineEventItemId::EventId(id), _)) => timeline.send_reply(content, id).await.map(|_| ()).map_err(anyhow::Error::from),
                        _ => timeline.send(content.with_relation(None).into()).await.map(|_| ()).map_err(anyhow::Error::from),
                    }
                })
                .await;
                if let Err(e) = res {
                    win.toast(&util::humanize(&e));
                }
            });
        }
    };
    {
        let do_send = do_send.clone();
        send.connect_clicked(move |_| do_send());
    }
    // Ctrl+Enter sends from a hardware keyboard; Enter adds a line (as with "Enter sends" off).
    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed(move |_, key, _, mods| {
        if (key == gdk::Key::Return || key == gdk::Key::KP_Enter) && mods.contains(gdk::ModifierType::CONTROL_MASK) {
            do_send();
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    text.add_controller(keys);

    // ---- page
    let title = adw::WindowTitle::new(&name, "");
    let header = adw::HeaderBar::builder().title_widget(&title).build();
    let room_avatar = adw::Avatar::new(32, Some(&name), true);
    avatar::set(&room_avatar, &client, room.avatar_url());
    header.pack_start(&room_avatar);
    #[cfg(feature = "calls")]
    {
        let video = gtk::Button::builder().icon_name("camera-web-symbolic").tooltip_text("Video call").build();
        let voice = gtk::Button::builder().icon_name("call-start-symbolic").tooltip_text("Voice call").build();
        header.pack_end(&video);
        header.pack_end(&voice);
        for (b, audio_only) in [(&voice, true), (&video, false)] {
            let (win, session, room, name) = (win.clone(), session.clone(), room.clone(), name.clone());
            b.connect_clicked(move |_| {
                crate::ui::call::open(&win, session.clone(), room.clone(), name.clone(), crate::ui::call::CallRequest { audio_only });
            });
        }
    }
    let loading = util::loading_page("Loading messages…");
    let stack = gtk::Stack::new();
    stack.add_named(&loading, Some("loading"));
    stack.add_named(&scrolled, Some("timeline"));
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&stack));
    toolbar.add_bottom_bar(&composer);
    toolbar.set_bottom_bar_style(adw::ToolbarStyle::Raised);
    let page = adw::NavigationPage::builder().title(&name).child(&toolbar).build();
    {
        let (win, id) = (win.clone(), room.room_id().to_string());
        page.connect_shown(move |_| win.set_current_room(Some(id.clone())));
    }
    {
        let win = win.clone();
        page.connect_hidden(move |_| win.set_current_room(None));
    }

    // Expose reply UI to rows.
    REPLY_UI.with(|r| r.replace(Some((reply_bar.clone(), reply_label.clone(), text.clone()))));

    // ---- load the timeline
    let guard: Rc<RefCell<Option<rt::TaskGuard>>> = Default::default();
    {
        let (state, store, stack, win, guard, title) = (state.clone(), store.clone(), stack.clone(), win.clone(), guard.clone(), title.clone());
        let room2 = room.clone();
        rt::spawn_local(async move {
            let r = room2.clone();
            let built = rt::run(async move {
                let is_dm = r.is_direct().await.unwrap_or(false);
                let members = r.joined_members_count();
                r.timeline().await.map(|t| (Arc::new(t), is_dm, members)).map_err(anyhow::Error::from)
            })
            .await;
            let (timeline, is_dm, members) = match built {
                Ok(t) => t,
                Err(e) => {
                    win.toast(&util::humanize(&e));
                    return;
                }
            };
            if !is_dm {
                title.set_subtitle(&format!("{members} members"));
            }
            {
                let mut s = state.borrow_mut();
                s.timeline = Some(timeline.clone());
                s.is_dm = is_dm;
            }
            let t2 = timeline.clone();
            let g = rt::forward(
                move || {
                    async_stream_from(t2)
                },
                {
                    let store = store.clone();
                    let stack = stack.clone();
                    move |d: VectorDiff<Item>| {
                        room_list::apply(&store, d);
                        stack.set_visible_child_name("timeline");
                    }
                },
            );
            guard.replace(Some(g));
            paginate(&state, &store);
            let t3 = timeline.clone();
            rt::rt().spawn(async move {
                let _ = t3.mark_as_read(ReceiptType::Read).await;
            });
        });
    }
    {
        // Keep the subscription alive while the page exists; stop it when the page is gone.
        let guard = guard.clone();
        let state = state.clone();
        page.connect_unrealize(move |_| {
            if let Some(t) = state.borrow().timeline.clone() {
                rt::rt().spawn(async move {
                    let _ = t.mark_as_read(ReceiptType::Read).await;
                });
            }
            guard.replace(None);
        });
    }
    let _ = ReceiptThread::Unthreaded;
    page
}

/// The timeline's initial items followed by its live changes, as one stream.
fn async_stream_from(timeline: Arc<Timeline>) -> impl futures_util::Stream<Item = VectorDiff<Item>> + Send {
    futures_util::stream::once(async move {
        let (items, stream) = timeline.subscribe().await;
        let first = futures_util::stream::iter(vec![VectorDiff::Reset { values: items }]);
        let rest = stream.flat_map(futures_util::stream::iter);
        // Keep the timeline alive as long as the stream is read.
        first.chain(rest).map(move |d| {
            let _keep = &timeline;
            d
        })
    })
    .flatten()
}

fn paginate(state: &Rc<RefCell<State>>, _store: &gio::ListStore) {
    let timeline = {
        let mut s = state.borrow_mut();
        if s.paginating || s.at_start {
            return;
        }
        let Some(t) = s.timeline.clone() else { return };
        s.paginating = true;
        t
    };
    let state = state.clone();
    rt::spawn_local(async move {
        let reached = rt::run(async move { timeline.paginate_backwards(30).await.unwrap_or(false) }).await;
        let mut s = state.borrow_mut();
        s.paginating = false;
        s.at_start = reached;
    });
}

thread_local! {
    static REPLY_UI: RefCell<Option<(gtk::Box, gtk::Label, gtk::TextView)>> = const { RefCell::new(None) };
}

fn sender_name(ev: &EventTimelineItem) -> String {
    match ev.sender_profile() {
        TimelineDetails::Ready(p) => p.display_name.clone().unwrap_or_else(|| ev.sender().to_string()),
        _ => ev.sender().to_string(),
    }
}

fn build_row(item: &Item, state: &Rc<RefCell<State>>, client: &matrix_sdk::Client, win: &Window) -> gtk::Widget {
    match item.kind() {
        TimelineItemKind::Virtual(VirtualTimelineItem::DateDivider(ts)) => gtk::Label::builder()
            .label(util::day_label(u64::from(ts.0)))
            .css_classes(["day-divider"])
            .build()
            .upcast(),
        TimelineItemKind::Virtual(VirtualTimelineItem::ReadMarker) => {
            let b = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            b.set_margin_start(12);
            b.set_margin_end(12);
            let l = gtk::Separator::new(gtk::Orientation::Horizontal);
            l.set_hexpand(true);
            l.set_valign(gtk::Align::Center);
            b.append(&l);
            b.append(&gtk::Label::builder().label("New").css_classes(["read-marker"]).build());
            b.upcast()
        }
        TimelineItemKind::Virtual(VirtualTimelineItem::TimelineStart) => gtk::Label::builder()
            .label("This is the start of the conversation")
            .css_classes(["timeline-notice"])
            .build()
            .upcast(),
        TimelineItemKind::Event(ev) => event_row(ev, state, client, win),
        _ => gtk::Box::new(gtk::Orientation::Horizontal, 0).upcast(),
    }
}

fn event_row(ev: &EventTimelineItem, state: &Rc<RefCell<State>>, client: &matrix_sdk::Client, win: &Window) -> gtk::Widget {
    let who = sender_name(ev);
    let content = ev.content();
    let Some(msglike) = content.as_msglike() else {
        // State events: one centred line.
        return gtk::Label::builder()
            .label(describe::content(content, &who))
            .wrap(true)
            .justify(gtk::Justification::Center)
            .css_classes(["timeline-notice"])
            .build()
            .upcast();
    };
    let own = ev.is_own();
    let is_dm = state.borrow().is_dm;

    let outer = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    outer.set_margin_start(8);
    outer.set_margin_end(8);
    outer.set_margin_top(2);
    outer.set_margin_bottom(2);
    if !own && !is_dm {
        let av = adw::Avatar::new(28, Some(&who), true);
        av.set_valign(gtk::Align::End);
        if let TimelineDetails::Ready(p) = ev.sender_profile() {
            avatar::set(&av, client, p.avatar_url.clone());
        }
        outer.append(&av);
    }

    let column = gtk::Box::new(gtk::Orientation::Vertical, 2);
    column.set_halign(if own { gtk::Align::End } else { gtk::Align::Start });
    column.set_hexpand(true);
    let bubble = gtk::Box::new(gtk::Orientation::Vertical, 2);
    bubble.add_css_class("bubble");
    if own {
        bubble.add_css_class("own");
    }
    if !own && !is_dm {
        bubble.append(&gtk::Label::builder().label(&who).xalign(0.0).css_classes(["sender"]).build());
    }
    if let Some(reply) = &msglike.in_reply_to {
        let quoted = match &reply.event {
            TimelineDetails::Ready(e) => {
                let name = match &e.sender_profile {
                    TimelineDetails::Ready(p) => p.display_name.clone().unwrap_or_else(|| e.sender.to_string()),
                    _ => e.sender.to_string(),
                };
                format!("{name}: {}", describe::content(&e.content, &name))
            }
            _ => "In reply to a message".into(),
        };
        let q = gtk::Label::builder().label(quoted).xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).max_width_chars(40).css_classes(["dim-label", "caption"]).build();
        bubble.append(&q);
    }
    let body_text = match &msglike.kind {
        MsgLikeKind::Message(m) => describe::message_type(m.msgtype()),
        _ => describe::content(content, &who),
    };
    let body = gtk::Label::builder()
        .label(&body_text)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .xalign(0.0)
        .max_width_chars(42)
        .build();
    if matches!(msglike.kind, MsgLikeKind::Redacted | MsgLikeKind::UnableToDecrypt(_)) {
        body.add_css_class("dim-label");
    }
    bubble.append(&body);

    let mut meta = util::clock_time(u64::from(ev.timestamp().0));
    if msglike.as_message().is_some_and(|m| m.is_edited()) {
        meta.push_str(" · edited");
    }
    match ev.send_state() {
        Some(EventSendState::NotSentYet { .. }) => meta.push_str(" · Sending"),
        Some(EventSendState::SendingFailed { .. }) => meta.push_str(" · Not sent"),
        _ => {}
    }
    bubble.append(&gtk::Label::builder().label(meta).xalign(1.0).css_classes(["meta"]).build());
    column.append(&bubble);

    // Reactions.
    let reactions = ev.reactions();
    if !reactions.is_empty() {
        let chips = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        chips.set_halign(if own { gtk::Align::End } else { gtk::Align::Start });
        for (key, senders) in reactions.iter() {
            let mine = client.user_id().is_some_and(|me| senders.contains_key(me));
            let chip = gtk::Button::builder().label(format!("{key} {}", senders.len())).css_classes(["pill", "small"]).build();
            if mine {
                chip.add_css_class("suggested-action");
            }
            let (state, key, id) = (state.clone(), key.clone(), ev.identifier());
            chip.connect_clicked(move |_| react(&state, id.clone(), key.clone()));
            chips.append(&chip);
        }
        column.append(&chips);
    }
    outer.append(&column);

    // Long-press (touch) or right-click: reply, react, copy, delete.
    let menu_for = {
        let (state, win) = (state.clone(), win.clone());
        let (id, text, own, can_reply) = (ev.identifier(), body_text.clone(), own, ev.can_be_replied_to());
        let who = who.clone();
        let bubble = bubble.clone();
        move || message_menu(&bubble, &state, &win, id.clone(), &who, &text, own, can_reply)
    };
    let press = gtk::GestureLongPress::new();
    {
        let m = menu_for.clone();
        press.connect_pressed(move |_, _, _| m());
    }
    outer.add_controller(press);
    let click = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
    click.connect_pressed(move |_, _, _, _| menu_for());
    outer.add_controller(click);
    // Double-tap reacts with 👍 (as on Android).
    let dbl = gtk::GestureClick::new();
    {
        let (state, id) = (state.clone(), ev.identifier());
        dbl.connect_pressed(move |_, n, _, _| {
            if n == 2 {
                react(&state, id.clone(), "👍".into());
            }
        });
    }
    outer.add_controller(dbl);
    outer.upcast()
}

fn react(state: &Rc<RefCell<State>>, id: TimelineEventItemId, key: String) {
    let Some(t) = state.borrow().timeline.clone() else { return };
    rt::rt().spawn(async move {
        let _ = t.toggle_reaction(&id, &key).await;
    });
}

#[allow(clippy::too_many_arguments)]
fn message_menu(anchor: &gtk::Box, state: &Rc<RefCell<State>>, win: &Window, id: TimelineEventItemId, who: &str, text: &str, own: bool, can_reply: bool) {
    let pop = gtk::Popover::new();
    pop.set_parent(anchor);
    let col = gtk::Box::new(gtk::Orientation::Vertical, 4);
    let quick = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    for emoji in ["👍", "❤️", "😂", "😮", "😢", "🎉"] {
        let b = gtk::Button::builder().label(emoji).css_classes(["flat"]).build();
        let (state, id, pop) = (state.clone(), id.clone(), pop.clone());
        b.connect_clicked(move |_| {
            react(&state, id.clone(), emoji.to_string());
            pop.popdown();
        });
        quick.append(&b);
    }
    col.append(&quick);
    let item = |label: &str, icon: &str| {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        row.append(&gtk::Image::from_icon_name(icon));
        row.append(&gtk::Label::new(Some(label)));
        gtk::Button::builder().child(&row).css_classes(["flat"]).build()
    };
    if can_reply {
        let b = item("Reply", "mail-reply-sender-symbolic");
        let (state, id, pop, who, text) = (state.clone(), id.clone(), pop.clone(), who.to_string(), text.to_string());
        b.connect_clicked(move |_| {
            state.borrow_mut().reply_to = Some((id.clone(), who.clone()));
            REPLY_UI.with(|r| {
                if let Some((bar, label, tv)) = r.borrow().as_ref() {
                    label.set_label(&format!("Replying to {who}: {}", text.replace('\n', " ")));
                    bar.set_visible(true);
                    tv.grab_focus();
                }
            });
            pop.popdown();
        });
        col.append(&b);
    }
    {
        let b = item("Copy", "edit-copy-symbolic");
        let (pop, text, win) = (pop.clone(), text.to_string(), win.clone());
        b.connect_clicked(move |b| {
            b.clipboard().set_text(&text);
            win.toast("Copied");
            pop.popdown();
        });
        col.append(&b);
    }
    if own {
        let b = item("Delete", "user-trash-symbolic");
        b.add_css_class("error");
        let (state, id, pop) = (state.clone(), id.clone(), pop.clone());
        b.connect_clicked(move |_| {
            if let Some(t) = state.borrow().timeline.clone() {
                let id = id.clone();
                rt::rt().spawn(async move {
                    let _ = t.redact(&id, None).await;
                });
            }
            pop.popdown();
        });
        col.append(&b);
    }
    pop.set_child(Some(&col));
    pop.connect_closed(|p| p.unparent());
    pop.popup();
}
