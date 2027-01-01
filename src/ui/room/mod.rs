// SPDX-License-Identifier: GPL-3.0-only
//! A chat (RoomScreen.kt): the live timeline, its banners and the composer. A thread or a
//! jump to an older message opens the same screen with another timeline focus.

pub mod actions;
pub mod attach;
pub mod composer;
pub mod details;
pub mod edits;
pub mod gallery;
pub mod message;
mod pieces;
pub mod poll;
pub mod search;
pub mod stickers;
pub mod voice;

// (The shared cover.rs looks for it in `room`, which is the chat here: low_window.rs is the shared room.rs.)
pub use super::low_window::{whole, LOW};

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
use eyeball_im::VectorDiff;
use futures_util::StreamExt;
use gtk::{gio, glib};
use matrix_sdk::ruma::api::client::receipt::create_receipt::v3::ReceiptType;
use matrix_sdk::ruma::events::{AnySyncTimelineEvent, MessageLikeEventType, StateEventType};
use matrix_sdk::ruma::room_version_rules::RoomVersionRules;
use matrix_sdk::ruma::{OwnedEventId, OwnedMxcUri, OwnedUserId};
use matrix_sdk::{Room, RoomMemberships, RoomState};
use matrix_sdk_ui::timeline::{RoomExt, Timeline, TimelineEventFocusThreadMode, TimelineFocus, TimelineItem, TimelineItemKind};

use crate::i18n::{f, plural, t};
use crate::matrix::session::Session;
use self::pieces::Pieces;
use crate::rt;
use crate::ui::{avatar, room_list, util, widgets::*, window::Window};

pub type Item = Arc<TimelineItem>;

/// What the chat opens on: the live end, an older message, or a thread.
#[derive(Clone, Default)]
pub struct Focus {
    pub event: Option<String>,
    pub thread: Option<OwnedEventId>,
}

/// What you may do in this room (from its power levels).
#[derive(Clone, Default, PartialEq)]
pub struct Perms {
    pub can_send: bool,
    pub can_redact_own: bool,
    pub can_redact_other: bool,
    pub can_pin: bool,
    pub can_invite: bool,
    pub can_kick: bool,
    pub can_ban: bool,
    pub can_name: bool,
    pub can_topic: bool,
    pub can_avatar: bool,
    pub can_encrypt: bool,
}

#[derive(Clone)]
pub struct Member {
    pub name: String,
    pub avatar: Option<OwnedMxcUri>,
}

/// How long after the reader's last movement the list keeps still (a flick runs on without the finger).
const READER: std::time::Duration = std::time::Duration::from_millis(400);

pub struct Ctx {
    pub win: Window,
    pub session: Arc<Session>,
    pub room: Room,
    pub name: RefCell<String>,
    pub title: adw::WindowTitle,
    pub timeline: RefCell<Option<Arc<Timeline>>>,
    pub thread: Option<OwnedEventId>,
    pub is_dm: Cell<bool>,
    pub encrypted: Cell<bool>,
    pub perms: RefCell<Perms>,
    pub members: RefCell<HashMap<OwnedUserId, Member>>,
    pub store: gio::ListStore,
    pub list: gtk::ListView,
    pub stack: gtk::Stack,
    pub composer: RefCell<Option<Rc<composer::Composer>>>,
    pub bottom: gtk::Box,
    pub banners: gtk::Box,
    /// The reply symbol beside a message that is being swiped: one for the chat, over the list.
    pub mark: gtk::Fixed,
    /// Showing an older stretch around a message (not the live end).
    pub focused: Cell<bool>,
    pub highlight: RefCell<Option<String>>,
    guard: RefCell<Vec<rt::TaskGuard>>,
    extra: RefCell<Vec<rt::TaskGuard>>,
    /// Older messages, and newer ones beside a search result.
    older: RefCell<Option<Rc<Pieces>>>,
    newer: RefCell<Option<Rc<Pieces>>>,
    stick: Cell<bool>,
    /// Rows came, went or were replaced, and the list hasn't been laid out since: it may move by itself.
    rows_moved: Cell<u32>,
    /// The reader's own scrolling, a moment ago: it goes before anything the list does by itself.
    reader: Cell<Option<std::time::Instant>>,
    /// The list was left where it was meanwhile, and goes to the end afterwards if it still should.
    held: Cell<bool>,
    typing: RefCell<Vec<OwnedUserId>>,
    voice_call: RefCell<Option<gtk::Button>>,
    /// Replies whose quoted message was asked for.
    asked: RefCell<std::collections::HashSet<OwnedEventId>>,
    pub page: RefCell<Option<adw::NavigationPage>>,
    /// The chat's screen was closed for good: nothing follows the room any more.
    closed: Cell<bool>,
}

// Test builds with CTRL_TEST_RELEASE: whether a closed chat's context goes.
#[cfg(feature = "testhooks")]
impl Drop for Ctx {
    fn drop(&mut self) {
        if std::env::var_os("CTRL_TEST_RELEASE").is_some() {
            eprintln!("TEST release: chat context dropped");
        }
    }
}

impl Ctx {
    pub fn timeline(&self) -> Option<Arc<Timeline>> {
        self.timeline.borrow().clone()
    }

    /// Before something new is sent: the sending in this chat may have stopped after a failure.
    pub fn sending_on(&self) {
        self.room.send_queue().set_enabled(true);
    }

    /// Before a new message of your own is sent: the list goes to it, wherever you were reading.
    pub fn sending_new(self: &Rc<Self>) {
        self.sending_on();
        self.jump_to_latest();
    }

    pub fn me(&self) -> Option<OwnedUserId> {
        self.session.client.user_id().map(|u| u.to_owned())
    }

    pub fn member(&self, id: &OwnedUserId) -> Member {
        self.members.borrow().get(id).cloned().unwrap_or_else(|| Member { name: id.localpart().to_string(), avatar: None })
    }

    pub fn toast(&self, text: &str) {
        self.win.toast(text);
    }

    /// The timeline item at [pos] in the list, if it's an event.
    pub fn event_at(&self, pos: u32) -> Option<Item> {
        let obj = self.store.item(pos).and_downcast::<glib::BoxedAnyObject>()?;
        let item = obj.borrow::<Item>().clone();
        matches!(item.kind(), TimelineItemKind::Event(_)).then_some(item)
    }

    fn set_subtitle(&self) {
        let typing = self.typing.borrow().clone();
        if !typing.is_empty() {
            let names: Vec<String> = typing.iter().take(2).map(|u| self.member(u).name).collect();
            let mut list = names.join(", ");
            if typing.len() > 2 {
                list = format!("{list}, {}", t("others"));
            }
            self.title.set_subtitle(&if typing.len() == 1 { f("{names} is typing…", &[("names", &list)]) } else { f("{names} are typing…", &[("names", &list)]) });
            return;
        }
        if self.thread.is_some() {
            self.title.set_subtitle(&self.name.borrow());
        } else if self.is_dm.get() {
            self.title.set_subtitle(if self.encrypted.get() { t("Encrypted chat") } else { "" });
        } else {
            let n = self.room.joined_members_count();
            self.title.set_subtitle(&plural(n as i64, "{n} member", "{n} members", &[]));
        }
    }

    /// Scrolls to [event] when it's loaded; otherwise opens the stretch of history around it.
    pub fn jump_to(self: &Rc<Self>, event: &str) {
        for i in 0..self.store.n_items() {
            if let Some(item) = self.event_at(i) {
                if item.as_event().and_then(|e| e.event_id()).map(|e| e.as_str()) == Some(event) {
                    self.highlight.replace(Some(event.to_string()));
                    self.stick.set(false);
                    self.list.scroll_to(i, gtk::ListScrollFlags::NONE, None);
                    self.rebind_all();
                    let me = self.clone();
                    glib::timeout_add_local_once(std::time::Duration::from_secs(2), move || {
                        me.highlight.replace(None);
                        me.rebind_all();
                    });
                    return;
                }
            }
        }
        if self.thread.is_some() {
            self.toast(t("That message isn't loaded. Scroll up to find it."));
            return;
        }
        self.load(Focus { event: Some(event.to_string()), thread: None });
    }

    /// Draws every row again (after a setting or the highlight changed).
    pub fn rebind_all(&self) {
        // Taken away and set again: a list keeps the row of an item it already shows, without filling it again.
        let f = self.list.factory();
        self.list.set_factory(gtk::ListItemFactory::NONE);
        self.list.set_factory(f.as_ref());
    }

    /// Back to the live end after looking at older messages.
    pub fn jump_to_latest(self: &Rc<Self>) {
        if self.highlight.take().is_some() {
            self.rebind_all();
        }
        self.stick.set(true);
        self.reader.set(None);
        if self.focused.get() {
            self.load(Focus::default());
        } else if self.store.n_items() > 0 {
            self.to_end();
        }
    }

    /// Whether the reader is scrolling: then the list isn't moved under the finger.
    fn reader_moves(&self) -> bool {
        let moves = self.reader.get().is_some_and(|t| t.elapsed() < READER);
        if moves {
            self.held.set(true);
        }
        moves
    }

    fn reader_moved(self: &Rc<Self>) {
        if self.reader.replace(Some(std::time::Instant::now())).is_some() {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::timeout_add_local(READER / 4, move || {
            let Some(ctx) = weak.upgrade() else { return glib::ControlFlow::Break };
            if ctx.reader.get().is_some_and(|t| t.elapsed() < READER) {
                return glib::ControlFlow::Continue;
            }
            ctx.reader.set(None);
            if ctx.held.replace(false) && ctx.stick.get() && ctx.highlight.borrow().is_none() {
                ctx.to_end();
            }
            glib::ControlFlow::Break
        });
    }

    /// Shows the last message whole. `scroll_to` alone lets it end under the input field: it doesn't
    /// count the room the list keeps for that, so the rest follows while the new row gets its height.
    fn to_end(self: &Rc<Self>) {
        let last = self.store.n_items();
        // The list can have become shorter by now.
        if last == 0 || self.list.model().is_none_or(|m| last > m.n_items()) {
            return;
        }
        self.list.scroll_to(last - 1, gtk::ListScrollFlags::NONE, None);
        let (weak, frames) = (Rc::downgrade(self), Cell::new(0));
        self.list.add_tick_callback(move |list, _| {
            if !weak.upgrade().is_some_and(|c| c.stick.get() && c.highlight.borrow().is_none() && !c.reader_moves()) {
                return glib::ControlFlow::Break;
            }
            if let Some(a) = list.vadjustment() {
                let end = a.upper() - a.page_size();
                if end - a.value() > 0.5 {
                    a.set_value(end);
                }
            }
            frames.set(frames.get() + 1);
            if frames.get() < 10 { glib::ControlFlow::Continue } else { glib::ControlFlow::Break }
        });
    }

    fn paginate(&self) {
        let older = self.older.borrow().clone();
        if let Some(p) = older {
            p.go();
        }
    }

    /// The message a reply quotes, when it isn't loaded.
    pub fn fetch_details(&self, id: OwnedEventId) {
        let Some(t) = self.timeline() else { return };
        if self.asked.borrow_mut().insert(id.clone()) {
            rt::rt().spawn(async move {
                let _ = t.fetch_details_for_event(&id).await;
            });
        }
    }

    fn paginate_forwards(&self) {
        let newer = self.newer.borrow().clone();
        if let Some(p) = newer {
            p.ask();
        }
    }

    /// More messages for `timeline`, as the reader comes near either end.
    fn pieces_of(self: &Rc<Self>, timeline: &Arc<Timeline>) {
        let busy = Rc::new(Cell::new(false));
        let (me, told) = (Rc::downgrade(self), Rc::downgrade(self));
        let older = Pieces::new(&self.session, &self.stack, timeline.clone(), true, 30, 300, busy.clone(), move || me.upgrade().and_then(|c| c.list.vadjustment()).is_some_and(|a| a.value() < 600.0), move |_| {
            if let Some(c) = told.upgrade() {
                c.show_what_is_there();
            }
        });
        let newer = self.focused.get().then(|| {
            let (me, told) = (Rc::downgrade(self), Rc::downgrade(self));
            Pieces::new(&self.session, &self.stack, timeline.clone(), false, 30, 300, busy, move || me.upgrade().and_then(|c| c.list.vadjustment()).is_some_and(|a| a.value() + a.page_size() >= a.upper() - 60.0), move |p| {
                if let Some(c) = told.upgrade().filter(|_| p.at_end()) {
                    // Caught up with the live end.
                    c.load(Focus::default());
                }
            })
        });
        self.older.replace(Some(older));
        self.newer.replace(newer);
    }

    /// The messages; while there are none, the ring, or that they can't be loaded now.
    fn show_what_is_there(&self) {
        let any = (0..self.store.n_items()).rev().any(|i| self.store.item(i).and_downcast::<glib::BoxedAnyObject>().is_some_and(|o| matches!(o.borrow::<Item>().kind(), TimelineItemKind::Event(_))));
        let older = self.older.borrow().clone();
        self.stack.set_visible_child_name(match older {
            Some(p) if !any && !p.at_end() && self.room.state() == RoomState::Joined => if p.stuck() { "not-loaded" } else { "loading" },
            _ => "timeline",
        });
    }

    /// Marks the chat read (privately when "Private read receipts" is on).
    pub fn mark_read(&self) {
        if self.focused.get() || !self.win.widget().is_active() || crate::data::lock::is_locked() {
            return;
        }
        let Some(t) = self.timeline() else { return };
        let private = crate::data::prefs::load().private_read_receipts;
        rt::rt().spawn(async move {
            crate::matrix::again::read(&t, receipt_type(private)).await;
        });
    }

    /// (Re)builds the timeline for [focus] and follows it.
    pub fn load(self: &Rc<Self>, focus: Focus) {
        self.guard.borrow_mut().clear();
        self.store.remove_all();
        self.stack.set_visible_child_name("loading");
        self.older.replace(None);
        self.newer.replace(None);
        self.focused.set(focus.event.is_some());
        self.update_banners();
        let room = self.room.clone();
        let thread = self.thread.clone();
        let me = self.clone();
        let target = focus.event.clone();
        rt::spawn_local(async move {
            let built = rt::run(async move {
                let tl_focus = if let Some(thread_id) = thread {
                    TimelineFocus::Thread { thread_id }
                } else if let Some(ev) = focus.event.as_deref().and_then(|e| OwnedEventId::try_from(e).ok()) {
                    TimelineFocus::Event { target: ev, num_context_events: 30, thread_mode: TimelineEventFocusThreadMode::Automatic { hide_threaded_events: true } }
                } else {
                    TimelineFocus::Live { hide_threaded_events: true }
                };
                room.timeline_builder().with_focus(tl_focus).event_filter(shown_in_timeline).build().await.map(Arc::new).map_err(anyhow::Error::from)
            })
            .await;
            let timeline = match built {
                Ok(t) => t,
                Err(e) => {
                    me.toast(&util::humanize(&e));
                    me.stack.set_visible_child_name("timeline");
                    return;
                }
            };
            // Closed while the timeline was being built: don't start following it.
            if me.closed.get() {
                return;
            }
            me.timeline.replace(Some(timeline.clone()));
            me.pieces_of(&timeline);
            let t2 = timeline.clone();
            let first = Rc::new(Cell::new(true));
            let g = rt::forward(move || stream_from(t2), {
                let me = me.clone();
                let target = target.clone();
                move |d: VectorDiff<Item>| {
                    room_list::apply(&me.store, d);
                    me.show_what_is_there();
                    if first.replace(false) {
                        if let Some(ev) = &target {
                            let (me, ev) = (me.clone(), ev.clone());
                            glib::idle_add_local_once(move || me.jump_to(&ev));
                        }
                    }
                }
            });
            me.guard.borrow_mut().push(g);
            if !me.focused.get() {
                me.paginate();
                me.mark_read();
            }
        });
    }

    pub fn update_banners(self: &Rc<Self>) {
        clear(&self.banners);
        // Upgraded room.
        if let Some(successor) = self.room.successor_room() {
            let b = banner(t("This room has been upgraded."), Some(t("Go to new room")));
            let (w, id) = (self.win.clone(), successor.room_id.to_string());
            b.1.connect_clicked(move |_| w.open_room_at(&id, None));
            self.banners.append(&b.0);
        }
        #[cfg(feature = "calls")]
        // In the call already: its card floats over the chat, right where this would be.
        if self.room.has_active_room_call() && self.thread.is_none() && !crate::ui::call::is_in(self.room.room_id().as_str()) {
            let b = banner(t("Call in progress"), Some(t("Join")));
            let people = self.room.active_room_call_participants().len();
            if people > 0 {
                if let Some(l) = b.0.first_child().and_downcast::<gtk::Label>() {
                    let col = vbox(0);
                    col.set_hexpand(true);
                    b.0.remove(&l);
                    col.append(&l);
                    col.append(&label(&f("{n} in the call", &[("n", &people)]), &["caption", "dim-label"]));
                    b.0.prepend(&col);
                }
            }
            let join = |audio_only: bool| {
                let (win, session, room, name) = (self.win.clone(), self.session.clone(), self.room.clone(), self.name.borrow().clone());
                move |_: &gtk::Button| crate::ui::call::open(&win, session.clone(), room.clone(), name.clone(), crate::ui::call::CallRequest { audio_only })
            };
            // In a direct chat also with voice only (as on Android).
            if self.is_dm.get() {
                let v = gtk::Button::builder().icon_name("call-start-symbolic").css_classes(["flat", "circular"]).valign(gtk::Align::Center).tooltip_text(t("Join with voice only")).build();
                v.connect_clicked(join(true));
                b.0.insert_child_after(&v, b.0.first_child().as_ref());
            }
            b.1.connect_clicked(join(false));
            self.banners.append(&b.0);
        }
        if self.focused.get() {
            let b = banner(t("Viewing earlier messages"), Some(t("Jump to latest")));
            let me = self.clone();
            b.1.connect_clicked(move |_| me.jump_to_latest());
            self.banners.append(&b.0);
        }
        // Pinned messages: the latest one; a tap jumps to it and shows the next.
        let pinned = self.room.pinned_event_ids().unwrap_or_default();
        if !pinned.is_empty() && self.thread.is_none() {
            let idx = Rc::new(Cell::new(pinned.len() - 1));
            let row = hbox(8);
            row.add_css_class("pinned-banner");
            row.append(&gtk::Image::from_icon_name("view-pin-symbolic"));
            let col = vbox(0);
            col.set_hexpand(true);
            let head = label(&plural(pinned.len() as i64, "{n} pinned message", "{n} pinned messages", &[]), &["caption", "accent"]);
            let text = label("", &["caption"]);
            text.set_wrap(false);
            text.set_ellipsize(gtk::pango::EllipsizeMode::End);
            col.append(&head);
            col.append(&text);
            row.append(&col);
            let load_text = {
                let (room, text) = (self.room.clone(), text.clone());
                let pinned = pinned.clone();
                move |i: usize| {
                    let (room, text, id) = (room.clone(), text.clone(), pinned[i].clone());
                    rt::spawn_local(async move {
                        let body = rt::run(async move {
                            let ev = room.load_or_fetch_event(&id, None).await.ok()?;
                            let raw = ev.raw().json().get().to_string();
                            let v: serde_json::Value = serde_json::from_str(&raw).ok()?;
                            v.pointer("/content/body").and_then(|b| b.as_str()).map(str::to_string)
                        })
                        .await;
                        text.set_label(&body.unwrap_or_else(|| t("Message").to_string()).replace('\n', " "));
                    });
                }
            };
            load_text(idx.get());
            let click = gtk::GestureClick::new();
            {
                let me = self.clone();
                click.connect_released(move |_, _, _, _| {
                    let i = idx.get();
                    me.jump_to(pinned[i].as_str());
                    let next = if i == 0 { pinned.len() - 1 } else { i - 1 };
                    idx.set(next);
                    load_text(next);
                });
            }
            row.add_controller(click);
            self.banners.append(&row);
        }
        self.banners.set_visible(self.banners.first_child().is_some());
    }

    /// The bottom of the screen: the composer, or why you can't post, or the invite.
    pub fn update_bottom(self: &Rc<Self>) {
        // The composer comes back when you may write again, so it isn't let go of like the rest.
        crate::ui::widgets::let_go(&self.bottom);
        if let Some(c) = self.composer.borrow().as_ref().filter(|c| c.root.parent().as_ref() == Some(self.bottom.upcast_ref())) {
            self.bottom.remove(&c.root);
        }
        clear(&self.bottom);
        match self.room.state() {
            RoomState::Invited => {
                let b = vbox(8);
                b.add_css_class("composer-island");
                let who = self.name.borrow().clone();
                b.append(&para(&f("{name} invited you to join.", &[("name", &who)]), &[]));
                let row = hbox(8);
                row.set_homogeneous(true);
                let me = self.clone();
                row.append(&pill(t("Decline"), false, move |_| {
                    let (me2, room) = (me.clone(), me.room.clone());
                    rt::spawn_local(async move {
                        if let Err(e) = rt::run(async move { crate::matrix::whole::leave(&room).await }).await {
                            return me2.toast(&util::humanize(&e));
                        }
                        if let Some(p) = me2.page.borrow().as_ref() {
                            me2.win.close_page(p);
                        }
                    });
                }));
                let me = self.clone();
                row.append(&pill(t("Accept"), true, move |_| {
                    let (me2, room) = (me.clone(), me.room.clone());
                    rt::spawn_local(async move {
                        match rt::run(async move { crate::matrix::whole::accept(&room).await }).await {
                            Ok(()) => {
                                me2.update_bottom();
                                me2.load(Focus::default());
                            }
                            Err(e) => me2.toast(&util::humanize(&e)),
                        }
                    });
                }));
                b.append(&row);
                self.bottom.append(&b);
            }
            RoomState::Left | RoomState::Banned => {
                let banned = self.room.state() == RoomState::Banned;
                self.bottom.append(&note(if banned { t("You were banned from this room.") } else { t("You left this room.") }));
            }
            _ if !self.perms.borrow().can_send => self.bottom.append(&note(t("You don't have permission to post here."))),
            _ => {
                if let Some(c) = self.composer.borrow().as_ref() {
                    self.bottom.append(&c.root);
                }
            }
        }
    }
}

pub fn receipt_type(private: bool) -> ReceiptType {
    if private { ReceiptType::ReadPrivate } else { ReceiptType::Read }
}

fn banner(text: &str, action: Option<&str>) -> (gtk::Box, gtk::Button) {
    let row = hbox(8);
    row.add_css_class("room-banner");
    let l = label(text, &[]);
    l.set_hexpand(true);
    row.append(&l);
    let b = gtk::Button::builder().label(action.unwrap_or("")).css_classes(["flat"]).valign(gtk::Align::Center).build();
    b.set_visible(action.is_some());
    row.append(&b);
    (row, b)
}

fn note(text: &str) -> gtk::Widget {
    let l = para(text, &["dim-label"]);
    l.add_css_class("composer-island");
    l.upcast()
}

/// The timeline's items followed by its live changes, as one stream.
fn stream_from(timeline: Arc<Timeline>) -> impl futures_util::Stream<Item = VectorDiff<Item>> + Send {
    futures_util::stream::once(async move {
        let (items, stream) = timeline.subscribe().await;
        let first = futures_util::stream::iter(vec![VectorDiff::Reset { values: items }]);
        let rest = stream.flat_map(futures_util::stream::iter);
        first.chain(rest).map(move |d| {
            let _keep = &timeline;
            d
        })
    })
    .flatten()
}

/// What the chat's screen shows of the room itself: when one of these changes, it is drawn again.
#[derive(Clone, PartialEq)]
struct Facts {
    name: Option<String>,
    avatar: Option<OwnedMxcUri>,
    pinned: Vec<OwnedEventId>,
    call: Option<usize>,
    upgraded: bool,
    state: RoomState,
    members: u64,
    perms: Perms,
}

async fn facts(room: &Room) -> Facts {
    Facts {
        name: room.cached_display_name().map(|n| n.to_string()),
        avatar: room.avatar_url(),
        pinned: room.pinned_event_ids().unwrap_or_default(),
        call: room.has_active_room_call().then(|| room.active_room_call_participants().len()),
        upgraded: room.successor_room().is_some(),
        state: room.state(),
        members: room.joined_members_count(),
        perms: load_perms(room).await,
    }
}

async fn load_perms(room: &Room) -> Perms {
    let Some(me) = room.client().user_id().map(|u| u.to_owned()) else { return Perms::default() };
    let Ok(Some(m)) = room.get_member_no_sync(&me).await else {
        return Perms { can_send: room.state() == RoomState::Joined, can_redact_own: true, ..Default::default() };
    };
    Perms {
        can_send: m.can_send_message(MessageLikeEventType::RoomMessage),
        can_redact_own: m.can_redact_own(),
        can_redact_other: m.can_redact_other(),
        can_pin: m.can_pin_or_unpin_event(),
        can_invite: m.can_invite(),
        can_kick: m.can_kick(),
        can_ban: m.can_ban(),
        can_name: m.can_send_state(StateEventType::RoomName),
        can_topic: m.can_send_state(StateEventType::RoomTopic),
        can_avatar: m.can_send_state(StateEventType::RoomAvatar),
        can_encrypt: m.can_send_state(StateEventType::RoomEncryption),
    }
}

/// Opens a chat page.
pub fn page(win: &Window, session: Arc<Session>, room: Room, name: String, focus: Focus) -> adw::NavigationPage {
    let store = gio::ListStore::new::<glib::BoxedAnyObject>();
    let factory = gtk::SignalListItemFactory::new();
    let list = gtk::ListView::builder().model(&gtk::NoSelection::new(Some(store.clone()))).factory(&factory).css_classes(["background", "timeline"]).build();
    let scrolled = gtk::ScrolledWindow::builder().child(&list).vexpand(true).hscrollbar_policy(gtk::PolicyType::Never).build();
    let stack = gtk::Stack::new();
    stack.add_named(&util::loading_page(t("Loading messages…")), Some("loading"));
    stack.add_named(&scrolled, Some("timeline"));
    let again: Rc<RefCell<std::rc::Weak<Ctx>>> = Rc::default();
    {
        let again = again.clone();
        stack.add_named(&pieces::not_loaded(t("This chat's messages aren't on this phone. They load once your server can be reached."), move || {
            let older = again.borrow().upgrade().and_then(|c| c.older.borrow().clone());
            if let Some(p) = older {
                p.retry();
            }
        }), Some("not-loaded"));
    }
    let title = adw::WindowTitle::new(if focus.thread.is_some() { t("Thread") } else { &name }, "");
    let ctx = Rc::new(Ctx {
        win: win.clone(),
        session: session.clone(),
        room: room.clone(),
        name: RefCell::new(name.clone()),
        title: title.clone(),
        timeline: RefCell::new(None),
        thread: focus.thread.clone(),
        is_dm: Cell::new(false),
        encrypted: Cell::new(false),
        perms: RefCell::new(Perms { can_send: true, can_redact_own: true, ..Default::default() }),
        members: RefCell::new(HashMap::new()),
        store: store.clone(),
        list: list.clone(),
        stack: stack.clone(),
        mark: message::mark(),
        composer: RefCell::new(None),
        bottom: vbox(0),
        banners: vbox(0),
        focused: Cell::new(false),
        highlight: RefCell::new(None),
        guard: RefCell::new(Vec::new()),
        extra: RefCell::new(Vec::new()),
        closed: Cell::new(false),
        older: RefCell::new(None),
        newer: RefCell::new(None),
        stick: Cell::new(true),
        rows_moved: Cell::new(0),
        reader: Cell::new(None),
        held: Cell::new(false),
        typing: RefCell::new(Vec::new()),
        voice_call: Default::default(),
        asked: Default::default(),
        page: RefCell::new(None),
    });

    again.replace(Rc::downgrade(&ctx));
    {
        let weak = Rc::downgrade(&ctx);
        let g = pieces::follow(&ctx.session, &stack, move || weak.upgrade().map(|c| [c.older.borrow().clone(), c.newer.borrow().clone()].into_iter().flatten().collect()).unwrap_or_default());
        ctx.extra.borrow_mut().push(g);
    }
    factory.connect_setup(|_, li| li.downcast_ref::<gtk::ListItem>().unwrap().set_selectable(false));
    {
        let ctx = ctx.clone();
        factory.connect_bind(move |_, li| {
            let li = li.downcast_ref::<gtk::ListItem>().unwrap();
            let Some(obj) = li.item().and_downcast::<glib::BoxedAnyObject>() else { return };
            let item = obj.borrow::<Item>().clone();
            let child = message::build(&ctx, &item, li.position());
            crate::ui::widgets::press_keeps_place(&child);
            li.set_child(Some(&child));
        });
    }
    factory.connect_unbind(|_, li| {
        let li = li.downcast_ref::<gtk::ListItem>().unwrap();
        // Each bind builds a new row: the old one's handlers go (they hold the chat's context).
        if let Some(old) = li.child() {
            li.set_child(None::<&gtk::Widget>);
            crate::ui::release::removed(&old);
        }
    });

    // Stick to the bottom while the reader is there; load more at either end.
    let to_bottom = gtk::Button::builder().icon_name("go-bottom-symbolic").css_classes(["circular", "osd", "jump-bottom"]).halign(gtk::Align::End).valign(gtk::Align::End).tooltip_text(t("Jump to latest")).visible(false).build();
    {
        let (ctx, to_bottom) = (ctx.clone(), to_bottom.clone());
        let last_upper = Rc::new(Cell::new(0.0f64));
        scrolled.vadjustment().connect_value_changed(move |adj| {
            let at_bottom = adj.value() + adj.page_size() >= adj.upper() - 60.0;
            // Only the reader scrolling decides whether to stay at the bottom, not new content. (A row that is
            // replaced, as your own message is once the server has it, moves the list by its height too.)
            if ctx.reader_moves() || ctx.rows_moved.get() == 0 && (adj.upper() - last_upper.get()).abs() < 1.0 {
                ctx.stick.set(at_bottom && !ctx.focused.get());
            } else if ctx.stick.get() {
                let a = adj.clone();
                glib::idle_add_local_once(move || a.set_value(a.upper() - a.page_size()));
            }
            last_upper.set(adj.upper());
            to_bottom.set_visible(!at_bottom || ctx.focused.get());
            if adj.value() < 600.0 {
                ctx.paginate();
            }
            if at_bottom {
                ctx.paginate_forwards();
            }
        });
    }
    {
        // A tap beside the input field takes the focus from it, so the keyboard goes: now by the tap, not the press.
        // (Only a tap: a swipe that began a reply has just put the cursor into the field.)
        let tap = gtk::GestureClick::new();
        let from = Rc::new(Cell::new((0.0, 0.0)));
        let f = from.clone();
        tap.connect_pressed(move |_, _, x, y| f.set((x, y)));
        tap.connect_released(move |g, _, x, y| {
            let Some(list) = g.widget() else { return };
            if (x - from.get().0).abs() > 8.0 || (y - from.get().1).abs() > 8.0 {
                return;
            }
            let mut at = list.pick(x, y, gtk::PickFlags::DEFAULT);
            while let Some(w) = at {
                at = w.parent();
                if at.as_ref() == Some(&list) {
                    w.grab_focus();
                }
            }
        });
        list.add_controller(tap);
    }
    {
        // The wheel, a touchpad, a finger, the scrollbar. (Not a swipe aside, which replies.)
        let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        wheel.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(&ctx);
        wheel.connect_scroll(move |_, _, _| {
            if let Some(ctx) = weak.upgrade() {
                ctx.reader_moved();
            }
            glib::Propagation::Proceed
        });
        scrolled.add_controller(wheel);
        let finger = gtk::GestureDrag::new();
        finger.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(&ctx);
        finger.connect_drag_update(move |_, x, y| {
            if let Some(ctx) = weak.upgrade().filter(|_| y.abs() > 8.0 && y.abs() > x.abs()) {
                ctx.reader_moved();
            }
        });
        scrolled.add_controller(finger);
    }
    {
        let ctx2 = ctx.clone();
        let keep = move |a: &gtk::Adjustment| {
            if ctx2.stick.get() && ctx2.highlight.borrow().is_none() && !ctx2.reader_moves() {
                let a = a.clone();
                glib::idle_add_local_once(move || a.set_value(a.upper() - a.page_size()));
            }
        };
        // New content, and less room for it (the pinned messages' banner, the keyboard).
        scrolled.vadjustment().connect_upper_notify(keep.clone());
        scrolled.vadjustment().connect_page_size_notify(keep);
    }
    {
        let ctx2 = ctx.clone();
        to_bottom.connect_clicked(move |_| ctx2.jump_to_latest());
    }
    {
        // Weak: the context holds the store (a strong one here would keep both for ever).
        let weak = Rc::downgrade(&ctx);
        store.connect_items_changed(move |s, _, _, added| {
            let Some(ctx) = weak.upgrade() else { return };
            // Until the frame after the next layout.
            ctx.rows_moved.set(ctx.rows_moved.get() + 1);
            let (w, laid_out) = (weak.clone(), Cell::new(false));
            ctx.list.add_tick_callback(move |_, _| {
                if !laid_out.replace(true) {
                    return glib::ControlFlow::Continue;
                }
                if let Some(ctx) = w.upgrade() {
                    ctx.rows_moved.set(ctx.rows_moved.get().saturating_sub(1));
                }
                glib::ControlFlow::Break
            });
            if ctx.stick.get() && s.n_items() > 0 && ctx.highlight.borrow().is_none() {
                let weak = weak.clone();
                glib::idle_add_local_once(move || {
                    if let Some(ctx) = weak.upgrade().filter(|c| !c.reader_moves()) {
                        ctx.to_end();
                    }
                });
                if added > 0 {
                    ctx.mark_read();
                }
            }
        });
    }
    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(&stack));
    to_bottom.set_margin_end(14);
    to_bottom.set_margin_bottom(14);
    overlay.add_overlay(&ctx.mark);
    overlay.add_overlay(&to_bottom);
    // The composer floats over the timeline, which scrolls on under it, blurred (glassIsland: 20 dp,
    // the surface at 92%). The timeline keeps room at its end for it, so the last message clears it.
    ctx.bottom.add_css_class("composer-dock");
    let dock = crate::ui::blurbar::BlurBar::new(&ctx.bottom, &stack, 22.0, true);
    dock.set_valign(gtk::Align::End);
    overlay.add_overlay(&dock);
    {
        let (list, to_bottom, dock2) = (list.clone(), to_bottom.clone(), dock.clone());
        overlay.connect_get_child_position(move |o, w| {
            if w == dock2.upcast_ref::<gtk::Widget>() {
                let (_, h, _, _) = w.measure(gtk::Orientation::Vertical, o.width());
                if list.margin_bottom() != h {
                    let (list, to_bottom) = (list.clone(), to_bottom.clone());
                    glib::idle_add_local_once(move || {
                        list.set_margin_bottom(h);
                        to_bottom.set_margin_bottom(h + 14);
                    });
                }
            }
            None
        });
    }

    // ---- header
    // CtrlSubBar: the square back button, then the room's picture and name on the left.
    // A plain row rather than a header bar: a header bar keeps its title slot centred, which made the
    // bar ask for more than a phone's width.
    let header = hbox(0);
    header.add_css_class("ctrl-subbar");
    header.add_css_class("room-bar");
    let back = gtk::Button::builder().icon_name("go-previous-symbolic").tooltip_text(t("Back")).css_classes(["square-button"]).valign(gtk::Align::Center).action_name("navigation.pop").build();
    crate::ui::widgets::auto_back(&header, &back);
    header.append(&back);
    let actions = hbox(0);
    actions.set_valign(gtk::Align::Center);
    let title_box = hbox(12);
    // The name and the line under it, on the left (titleLarge, then the mono meta line); they follow the
    // window title kept in the context, which the rest of the chat updates.
    let name_l = gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["title"]).build();
    let sub_l = gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["subtitle"]).build();
    title.bind_property("title", &name_l, "label").sync_create().build();
    title.bind_property("subtitle", &sub_l, "label").sync_create().build();
    title.bind_property("subtitle", &sub_l, "visible").transform_to(|_, s: String| Some(!s.is_empty())).sync_create().build();
    let names = vbox(0);
    names.add_css_class("room-title");
    names.set_valign(gtk::Align::Center);
    names.append(&name_l);
    names.append(&sub_l);
    let room_avatar = adw::Avatar::new(40, Some(&name), true);
    avatar::set(&room_avatar, &session.client, room.avatar_url());
    // A chat that was just joined gets its name (and picture) a moment later.
    ctx.title.bind_property("title", &room_avatar, "text").build();
    if focus.thread.is_none() {
        title_box.append(&room_avatar);
    }
    title_box.append(&names);
    let title_button = gtk::Button::builder().child(&title_box).css_classes(["flat", "room-title-button"]).hexpand(true).halign(gtk::Align::Start).build();
    header.append(&title_button);
    header.append(&actions);
    if focus.thread.is_none() {
        let ctx2 = ctx.clone();
        title_button.connect_clicked(move |_| details::open(&ctx2));
        let info = gtk::Button::builder().icon_name("help-about-symbolic").css_classes(["flat"]).tooltip_text(t("Room info")).build();
        let ctx2 = ctx.clone();
        info.connect_clicked(move |_| details::open(&ctx2));
        actions.prepend(&info);
    }
    let search_b = gtk::Button::builder().icon_name("system-search-symbolic").css_classes(["flat"]).tooltip_text(t("Search messages")).build();
    {
        let ctx2 = ctx.clone();
        search_b.connect_clicked(move |_| search::open(&ctx2));
    }
    actions.prepend(&search_b);
    #[cfg(feature = "calls")]
    if focus.thread.is_none() {
        let video = gtk::Button::builder().icon_name("camera-web-symbolic").css_classes(["flat"]).tooltip_text(t("Video call")).build();
        let voice = gtk::Button::builder().icon_name("call-start-symbolic").css_classes(["flat"]).tooltip_text(t("Voice call")).build();
        actions.prepend(&video);
        actions.prepend(&voice);
        // Voice calls are for direct chats; a group's call starts with video (as on Android).
        voice.set_visible(ctx.is_dm.get());
        ctx.voice_call.replace(Some(voice.clone()));
        for (b, audio_only) in [(&voice, true), (&video, false)] {
            let (win, session, room, name) = (win.clone(), session.clone(), room.clone(), name.clone());
            b.connect_clicked(move |_| {
                crate::ui::call::open(&win, session.clone(), room.clone(), name.clone(), crate::ui::call::CallRequest { audio_only });
            });
        }
    }

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.add_top_bar(&ctx.banners);
    toolbar.set_content(Some(&overlay));
    // The phone on its side with the keyboard open: the message field stays on the screen, the messages make room.
    // (No breakpoint for it: while one takes effect its content is hidden for a moment, the field loses the focus and the
    // keyboard closes.)
    stack.set_vhomogeneous(false);
    let page = adw::NavigationPage::builder().name("chat").title(if focus.thread.is_some() { t("Thread") } else { &name }).child(&toolbar).build();
    ctx.page.replace(Some(page.clone()));
    // CHATCTRL_ROOM_FRAMES=8 (test instances): scrolls the timeline and prints the frame times.
    #[cfg(feature = "testhooks")]
    if crate::test_mode() {
        crate::ui::frametest::schedule(&page, "CHATCTRL_ROOM_FRAMES");
    }

    // ---- composer
    let composer = composer::Composer::new(&ctx);
    ctx.composer.replace(Some(composer.clone()));
    ctx.update_bottom();
    {
        // An edit the server refuses comes back to the box; a refused reaction or deletion doesn't hold up the chat.
        let (me, room) = (Rc::downgrade(&composer), room.clone());
        let g = rt::forward(
            move || {
                use matrix_sdk::send_queue::RoomSendQueueUpdate::SendError;
                let news = futures_util::stream::once(async move { room.send_queue().subscribe().await.ok().map(|(_, rx)| rx) });
                let refused = futures_util::StreamExt::flat_map(news, |rx| {
                    futures_util::stream::unfold(rx, |rx| async move {
                        use tokio::sync::broadcast::error::RecvError;
                        let mut rx = rx?;
                        loop {
                            match rx.recv().await {
                                Ok(SendError { is_recoverable: false, .. }) | Err(RecvError::Lagged(_)) => return Some(((), Some(rx))),
                                Ok(_) => {}
                                Err(RecvError::Closed) => return None,
                            }
                        }
                    })
                });
                Box::pin(refused)
            },
            move |()| {
                if let Some(me) = me.upgrade() {
                    me.take_back();
                }
            },
        );
        ctx.extra.borrow_mut().push(g);
    }
    if focus.thread.is_none() {
        // Files handed over by another app for this chat.
        let ctx = ctx.clone();
        gtk::glib::idle_add_local_once(move || attach::take_shared(&ctx));
    }

    {
        let (win, id) = (win.clone(), room.room_id().to_string());
        page.connect_shown(move |_| win.set_current_room(Some(id.clone())));
    }
    {
        let ctx = ctx.clone();
        page.connect_hidden(move |_| {
            ctx.win.set_current_room(None);
            if let Some(c) = ctx.composer.borrow().as_ref() {
                c.save_draft();
            }
            ctx.mark_read();
        });
    }
    {
        // What came in under the lock is read once it is seen.
        let ctx = Rc::downgrade(&ctx);
        crate::ui::covered::watch(&page, || {}, move || {
            if let Some(ctx) = ctx.upgrade() {
                ctx.mark_read();
            }
        });
    }
    {
        // Stop following the room once the page is gone.
        let ctx = ctx.clone();
        page.connect_unrealize(move |_| {
            if ctx.win.moving() {
                return;
            }
            ctx.guard.borrow_mut().clear();
            ctx.extra.borrow_mut().clear();
        });
    }
    {
        // Once the page is closed for good (release.rs): the context holds the page, its composer
        // and the tasks that hold the context; let go of them so the chat's screen is freed.
        let weak = Rc::downgrade(&ctx);
        crate::ui::release::on_close(&toolbar, move || {
            if let Some(ctx) = weak.upgrade() {
                ctx.closed.set(true);
                ctx.guard.borrow_mut().clear();
                ctx.extra.borrow_mut().clear();
                drop(ctx.composer.take());
                drop(ctx.voice_call.take());
                drop(ctx.page.take());
                drop(ctx.timeline.take());
                ctx.store.remove_all();
                ctx.members.borrow_mut().clear();
                #[cfg(feature = "testhooks")]
                if std::env::var_os("CTRL_TEST_RELEASE").is_some() {
                    eprintln!("TEST release: chat context refs at close {}", Rc::strong_count(&ctx) - 1);
                    let w = weak.clone();
                    glib::timeout_add_local_once(std::time::Duration::from_secs(3), move || {
                        eprintln!("TEST release: chat context refs 3 s later {}", w.strong_count());
                    });
                }
            }
        });
    }

    // ---- room facts, members, typing
    {
        let ctx = ctx.clone();
        rt::spawn_local(async move {
            let r = ctx.room.clone();
            let (is_dm, encrypted, perms, members) = rt::run(async move {
                let is_dm = r.is_direct().await.unwrap_or(false);
                let encrypted = r.latest_encryption_state().await.map(|s| s.is_encrypted()).unwrap_or(false);
                let perms = load_perms(&r).await;
                let members: Vec<(OwnedUserId, Member)> = r
                    .members_no_sync(RoomMemberships::JOIN | RoomMemberships::INVITE)
                    .await
                    .unwrap_or_default()
                    .into_iter()
                    .map(|m| (m.user_id().to_owned(), Member { name: m.display_name().unwrap_or(m.user_id().localpart()).to_string(), avatar: m.avatar_url().map(|a| a.to_owned()) }))
                    .collect();
                (is_dm, encrypted, perms, members)
            })
            .await;
            ctx.is_dm.set(is_dm);
            if let Some(b) = ctx.voice_call.borrow().as_ref() {
                b.set_visible(is_dm);
            }
            ctx.update_banners();
            ctx.encrypted.set(encrypted);
            ctx.perms.replace(perms);
            ctx.members.borrow_mut().extend(members);
            ctx.set_subtitle();
            ctx.update_bottom();
            ctx.rebind_all();
            // The full member list in the background (names for receipts and mentions).
            let r = ctx.room.clone();
            let more = rt::run(async move {
                r.members(RoomMemberships::JOIN)
                    .await
                    .unwrap_or_default()
                    .into_iter()
                    .map(|m| (m.user_id().to_owned(), Member { name: m.display_name().unwrap_or(m.user_id().localpart()).to_string(), avatar: m.avatar_url().map(|a| a.to_owned()) }))
                    .collect::<Vec<_>>()
            })
            .await;
            ctx.members.borrow_mut().extend(more);
        });
    }
    {
        let ctx2 = ctx.clone();
        let room = room.clone();
        let me = session.client.user_id().map(|u| u.to_owned());
        let g = rt::forward(
            move || {
                let (guard, rx) = room.subscribe_to_typing_notifications();
                let s = futures_util::stream::unfold((guard, rx), |(guard, mut rx)| async move { rx.recv().await.ok().map(|v| (v, (guard, rx))) });
                Box::pin(s)
            },
            move |users: Vec<OwnedUserId>| {
                ctx2.typing.replace(users.into_iter().filter(|u| Some(u) != me.as_ref()).collect());
                ctx2.set_subtitle();
            },
        );
        ctx.extra.borrow_mut().push(g);
    }
    // The room itself, followed while its screen is open. The chat list's sync doesn't carry the
    // pinned messages: those only come for a room that is subscribed to.
    {
        let (session2, id) = (session.clone(), room.room_id().to_owned());
        rt::rt().spawn(async move { session2.room_list().set_room_subscriptions(&[&id]).await });
        let (room, ctx2) = (room.clone(), Rc::downgrade(&ctx));
        let g = rt::forward(
            move || {
                futures_util::stream::unfold((room.subscribe_info(), room, None::<Facts>), |(mut sub, room, last)| async move {
                    let mut last = match last {
                        Some(l) => l,
                        None => facts(&room).await,
                    };
                    loop {
                        sub.next().await?;
                        let now = facts(&room).await;
                        if now != last {
                            let was = std::mem::replace(&mut last, now.clone());
                            return Some(((was, now), (sub, room, Some(last))));
                        }
                    }
                })
            },
            move |(was, now): (Facts, Facts)| {
                let Some(ctx) = ctx2.upgrade() else { return };
                if now.name != was.name && ctx.thread.is_none() {
                    if let Some(n) = &now.name {
                        ctx.name.replace(n.clone());
                        ctx.title.set_title(n);
                    }
                }
                if now.avatar != was.avatar {
                    avatar::set(&room_avatar, &ctx.session.client, now.avatar.clone());
                }
                ctx.perms.replace(now.perms.clone());
                ctx.set_subtitle();
                if (was.pinned, was.call, was.upgraded) != (now.pinned, now.call, now.upgraded) {
                    ctx.update_banners();
                }
                // Only when it has to: the text field loses the keyboard when it's put back.
                if was.state != now.state || was.perms.can_send != now.perms.can_send {
                    ctx.update_bottom();
                }
            },
        );
        ctx.extra.borrow_mut().push(g);
    }
    ctx.set_subtitle();
    ctx.update_banners();
    ctx.load(focus);
    // CHATCTRL_ROOM_OPEN=details|people|search|gallery|stickers|poll|location|actions: opens that
    // screen of the chat (for checking screens on a device).
    if let Ok(what) = crate::hook!("CHATCTRL_ROOM_OPEN") {
        let ctx = ctx.clone();
        glib::timeout_add_local_once(std::time::Duration::from_secs(3), move || match what.as_str() {
            "details" => details::open(&ctx),
            "people" => details::members_page(&ctx),
            "search" => search::open(&ctx),
            "gallery" => gallery::open(&ctx),
            "stickers" => stickers::open(&ctx),
            "poll" => poll::create(&ctx),
            "location" => crate::ui::location::pick(&ctx),
            // Scrolls the timeline under the blurred composer and prints the frame times.
            #[cfg(feature = "testhooks")]
            "frames" => crate::ui::frametest::schedule(&ctx.stack, "CHATCTRL_ROOM_FRAMES"),
            w if w.starts_with("send:") || w.starts_with("reply:") || w.starts_with("edit:") || w == "react" || w == "vote" => {
                let n = ctx.store.n_items();
                let last_other = (0..n).rev().filter_map(|i| ctx.event_at(i)).find(|i| i.as_event().is_some_and(|e| !e.is_own() && e.content().as_msglike().is_some()));
                let last_own = (0..n).rev().filter_map(|i| ctx.event_at(i)).find(|i| i.as_event().is_some_and(|e| e.is_own() && e.content().as_message().is_some()));
                let comp = ctx.composer.borrow().clone();
                let Some(comp) = comp else { return };
                if let Some(text) = w.strip_prefix("send:") {
                    comp.set_text(text);
                    comp.send();
                } else if let Some(text) = w.strip_prefix("reply:") {
                    if let Some(it) = last_other {
                        let ev = it.as_event().unwrap();
                        comp.reply_to(ev, &message::sender_name(&ctx, ev));
                        comp.set_text(text);
                        comp.send();
                    }
                } else if let Some(text) = w.strip_prefix("edit:") {
                    if let Some(it) = last_own {
                        comp.edit(it.as_event().unwrap());
                        comp.set_text(text);
                        comp.send();
                    }
                } else if w == "react" {
                    if let Some(it) = last_other {
                        actions::react(&ctx, it.as_event().unwrap().identifier(), "👍".into());
                    }
                }
            }
            w if w.starts_with("attach:") => attach::send_all(&ctx, vec![std::path::PathBuf::from(&w[7..])], Some("A caption".into()), None),
            "voice" => {
                let ctx = ctx.clone();
                rt::spawn_local(async move {
                    match voice::Recorder::start().await {
                        Ok(rec) => {
                            glib::timeout_future(std::time::Duration::from_secs(3)).await;
                            match rec.stop().await {
                                Some(clip) => attach::send_voice(&ctx, clip, None),
                                None => ctx.toast("recording too short"),
                            }
                        }
                        Err(e) => ctx.toast(&e.to_string()),
                    }
                });
            }
            "actions" => {
                let n = ctx.store.n_items();
                if let Some(item) = (0..n).rev().filter_map(|i| ctx.event_at(i)).find(|i| i.as_event().is_some_and(|e| e.content().as_msglike().is_some())) {
                    actions::sheet(&ctx, item.as_event().unwrap(), None);
                }
            }
            _ => {}
        });
    }
    page
}

/// What the timeline shows: the usual events, without the ones that say who joined or left a call
/// (each would read "changed the room settings"; the call bar and the call's own line show the call).
fn shown_in_timeline(ev: &AnySyncTimelineEvent, rules: &RoomVersionRules) -> bool {
    let call_member = matches!(ev, AnySyncTimelineEvent::State(_)) && matches!(ev.event_type().to_string().as_str(), "org.matrix.msc3401.call.member" | "m.call.member" | "org.matrix.msc3401.call" | "m.call");
    !call_member && matrix_sdk_ui::timeline::default_event_filter(ev, rules)
}
