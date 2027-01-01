// SPDX-License-Identifier: GPL-3.0-only
//! The Chats tab: every joined room and invite, live from the sliding sync room list.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
use eyeball_im::VectorDiff;
use futures_util::StreamExt;
use gtk::{gio, glib};
use matrix_sdk::ruma::{OwnedMxcUri, OwnedRoomId};
use matrix_sdk::Room;
use matrix_sdk_ui::room_list_service::filters;
use matrix_sdk_ui::room_list_service::RoomListItem;
use matrix_sdk_ui::timeline::{LatestEventValue, MsgLikeKind, RoomExt, TimelineDetails};

use crate::i18n::{f, plural, t};
use crate::matrix::{describe, session::Session};
use crate::rt;
use crate::ui::{avatar, util, widgets::*, window::Window};

/// How far (px) the chat list may move by itself at the top before it counts as scrolled: about two rows.
const SELF_MOVE: f64 = 150.0;

/// One row of the chat list, computed on Tokio from the SDK's room.
#[derive(Clone)]
pub struct RoomRow {
    pub room: Room,
    pub id: OwnedRoomId,
    pub name: String,
    pub avatar: Option<OwnedMxcUri>,
    pub preview: String,
    pub time: Option<u64>,
    pub unread: u64,
    pub highlight: bool,
    pub invite: bool,
    pub is_dm: bool,
    pub encrypted: bool,
    pub muted: bool,
    pub favourite: bool,
    pub low_priority: bool,
    pub marked_unread: bool,
    pub failed: bool,
    pub call: bool,
    pub draft: Option<String>,
    pub inviter: Option<String>,
}

async fn row_for(item: RoomListItem) -> RoomRow {
    let room = item.into_inner();
    let name = match room.cached_display_name() {
        Some(n) => n.to_string(),
        None => room.display_name().await.map(|n| n.to_string()).unwrap_or_else(|_| room.room_id().to_string()),
    };
    let latest = RoomExt::latest_event(&room).await;
    let mut failed = false;
    let (preview, time) = match latest {
        LatestEventValue::Remote { timestamp, is_own, profile, content, .. } => {
            let who = match &profile {
                TimelineDetails::Ready(p) => p.display_name.clone().unwrap_or_default(),
                _ => String::new(),
            };
            if let Some(MsgLikeKind::UnableToDecrypt(m)) = content.as_msglike().map(|m| &m.kind) {
                crate::matrix::again::key(&room.client(), room.room_id(), None, m);
            }
            let text = describe::content(&content, &who);
            let text = if is_own && content.as_msglike().is_some() {
                format!("{}{text}", t("You: "))
            } else if content.as_msglike().is_some() && !room.is_direct().await.unwrap_or(false) && !who.is_empty() {
                format!("{who}: {text}")
            } else {
                text
            };
            (text, Some(u64::from(timestamp.0)))
        }
        LatestEventValue::Local { timestamp, content, state, .. } => {
            failed = matches!(state, matrix_sdk_ui::timeline::LatestEventValueLocalState::CannotBeSent);
            (format!("{}{}", t("You: "), describe::content(&content, t("You"))), Some(u64::from(timestamp.0)))
        }
        LatestEventValue::RemoteInvite { timestamp, .. } => (t("Invited you").to_string(), Some(u64::from(timestamp.0))),
        LatestEventValue::None => (String::new(), None),
    };
    let counts = room.unread_notification_counts();
    let is_dm = room.is_direct().await.unwrap_or(false);
    let encrypted = room.encryption_state().is_encrypted();
    let mode = room.cached_user_defined_notification_mode();
    let draft = room.load_composer_draft(None).await.ok().flatten().map(|d| d.plain_text).filter(|t| !t.trim().is_empty());
    let invite = room.state() == matrix_sdk::RoomState::Invited;
    let inviter = if invite {
        room.invite_details().await.ok().and_then(|d| d.inviter).map(|m| m.display_name().unwrap_or(m.user_id().localpart()).to_string())
    } else {
        None
    };
    RoomRow {
        is_dm,
        encrypted,
        muted: matches!(mode, Some(matrix_sdk::notification_settings::RoomNotificationMode::Mute)),
        favourite: room.is_favourite(),
        low_priority: room.is_low_priority(),
        marked_unread: room.is_marked_unread(),
        failed,
        call: room.has_active_room_call(),
        draft,
        inviter,
        id: room.room_id().to_owned(),
        avatar: room.avatar_url(),
        unread: if counts.notification_count > 0 { counts.notification_count } else { room.num_unread_messages() },
        highlight: counts.highlight_count > 0,
        invite,
        room,
        name,
        preview,
        time,
    }
}

async fn map_diff(d: VectorDiff<RoomListItem>) -> VectorDiff<RoomRow> {
    async fn all(v: impl IntoIterator<Item = RoomListItem>) -> imbl::Vector<RoomRow> {
        let mut out = imbl::Vector::new();
        for i in v {
            out.push_back(row_for(i).await);
        }
        out
    }
    match d {
        VectorDiff::Append { values } => VectorDiff::Append { values: all(values).await },
        VectorDiff::Clear => VectorDiff::Clear,
        VectorDiff::PushFront { value } => VectorDiff::PushFront { value: row_for(value).await },
        VectorDiff::PushBack { value } => VectorDiff::PushBack { value: row_for(value).await },
        VectorDiff::PopFront => VectorDiff::PopFront,
        VectorDiff::PopBack => VectorDiff::PopBack,
        VectorDiff::Insert { index, value } => VectorDiff::Insert { index, value: row_for(value).await },
        VectorDiff::Set { index, value } => VectorDiff::Set { index, value: row_for(value).await },
        VectorDiff::Remove { index } => VectorDiff::Remove { index },
        VectorDiff::Truncate { length } => VectorDiff::Truncate { length },
        VectorDiff::Reset { values } => VectorDiff::Reset { values: all(values).await },
    }
}

/// Applies a list change to a store of `BoxedAnyObject`s.
pub fn apply<T: 'static + Clone>(store: &gio::ListStore, diff: VectorDiff<T>) {
    let obj = |v: T| glib::BoxedAnyObject::new(v);
    match diff {
        VectorDiff::Append { values } => {
            let objs: Vec<_> = values.into_iter().map(obj).collect();
            store.splice(store.n_items(), 0, &objs);
        }
        VectorDiff::Clear => store.remove_all(),
        VectorDiff::PushFront { value } => store.insert(0, &obj(value)),
        VectorDiff::PushBack { value } => store.append(&obj(value)),
        VectorDiff::PopFront => {
            if store.n_items() > 0 {
                store.remove(0)
            }
        }
        VectorDiff::PopBack => {
            if store.n_items() > 0 {
                store.remove(store.n_items() - 1)
            }
        }
        VectorDiff::Insert { index, value } => store.insert(index as u32, &obj(value)),
        VectorDiff::Set { index, value } => store.splice(index as u32, 1, &[obj(value)]),
        VectorDiff::Remove { index } => store.remove(index as u32),
        VectorDiff::Truncate { length } => {
            let n = store.n_items();
            if (length as u32) < n {
                store.splice(length as u32, n - length as u32, &[] as &[glib::BoxedAnyObject]);
            }
        }
        VectorDiff::Reset { values } => {
            let objs: Vec<_> = values.into_iter().map(obj).collect();
            store.splice(0, store.n_items(), &objs);
        }
    }
}

enum Cmd {
    MorePages,
    Filter(Filter, Option<Vec<OwnedRoomId>>, String),
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Filter {
    All,
    Unread,
    People,
    Rooms,
    Favourites,
    Invites,
}

fn make_filter(f: Filter, space: Option<Vec<OwnedRoomId>>, query: &str) -> filters::BoxedFilterFn {
    let mut list: Vec<filters::BoxedFilterFn> = vec![Box::new(filters::new_filter_non_left()), Box::new(filters::new_filter_deduplicate_versions())];
    match f {
        Filter::All => list.push(Box::new(filters::new_filter_not(Box::new(filters::new_filter_space())))),
        Filter::Unread => {
            // Unread messages, or marked unread by hand (as on Android).
            let receipts = filters::new_filter_read_receipts(filters::ReadReceiptsCategory::Notifications);
            list.push(Box::new(move |room: &_| receipts(room) || room.is_marked_unread()));
        }
        Filter::People => list.push(Box::new(filters::new_filter_category(filters::RoomCategory::People))),
        Filter::Rooms => {
            list.push(Box::new(filters::new_filter_category(filters::RoomCategory::Group)));
            list.push(Box::new(filters::new_filter_not(Box::new(filters::new_filter_space()))));
        }
        Filter::Favourites => list.push(Box::new(filters::new_filter_favourite())),
        Filter::Invites => list.push(Box::new(filters::new_filter_invite())),
    }
    if let Some(ids) = space {
        list.push(Box::new(filters::new_filter_identifiers(ids)));
    }
    if !query.is_empty() {
        list.push(Box::new(filters::new_filter_normalized_match_room_name(query)));
    }
    Box::new(filters::new_filter_all(list))
}

struct ListState {
    filter: std::cell::Cell<Filter>,
    space: std::cell::RefCell<Option<(String, Vec<OwnedRoomId>)>>,
    query: std::cell::RefCell<String>,
    cmd: async_channel::Sender<Cmd>,
}

impl ListState {
    fn push(&self) {
        let _ = self.cmd.try_send(Cmd::Filter(self.filter.get(), self.space.borrow().as_ref().map(|s| s.1.clone()), self.query.borrow().clone()));
    }
}

pub fn view(win: &Window, session: Arc<Session>) -> gtk::Widget {
    let store = gio::ListStore::new::<glib::BoxedAnyObject>();
    let (cmd_tx, cmd_rx) = async_channel::unbounded::<Cmd>();
    let st = std::rc::Rc::new(ListState { filter: std::cell::Cell::new(Filter::All), space: Default::default(), query: Default::default(), cmd: cmd_tx.clone() });

    // Read the SDK's room list on Tokio and send the rows to the main loop.
    let (tx, rx) = async_channel::unbounded::<VectorDiff<RoomRow>>();
    let rls = session.room_list();
    rt::rt().spawn(async move {
        let Ok(list) = rls.all_rooms().await else { return };
        let (stream, controller) = list.entries_with_dynamic_adapters(50);
        controller.set_filter(make_filter(Filter::All, None, ""));
        futures_util::pin_mut!(stream);
        loop {
            tokio::select! {
                diffs = stream.next() => {
                    let Some(diffs) = diffs else { break };
                    for d in diffs {
                        if tx.send(map_diff(d).await).await.is_err() { return; }
                    }
                }
                cmd = cmd_rx.recv() => match cmd {
                    Ok(Cmd::MorePages) => controller.add_one_page(),
                    Ok(Cmd::Filter(f, space, q)) => { controller.set_filter(make_filter(f, space, &q)); }
                    Err(_) => return,
                },
            }
        }
    });
    {
        let store = store.clone();
        rt::spawn_local(async move {
            while let Ok(d) = rx.recv().await {
                // (The row under the finger stays there until the finger is gone.)
                no_finger().await;
                apply(&store, d);
            }
        });
    }

    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().unwrap();
        item.set_child(Some(&gtk::Box::new(gtk::Orientation::Horizontal, 0)));
        item.set_selectable(false);
    });
    {
        let (client, win, session) = (session.client.clone(), win.clone(), session.clone());
        factory.connect_bind(move |_, item| {
            let item = item.downcast_ref::<gtk::ListItem>().unwrap();
            let Some(obj) = item.item().and_downcast::<glib::BoxedAnyObject>() else { return };
            let row = obj.borrow::<RoomRow>();
            let child = row_widget(&row, &client, &win, &session);
            crate::ui::widgets::press_keeps_place(&child);
            item.set_child(Some(&child));
        });
    }

    // The chats run behind the tab bar: the room under the last one is the list's padding (style.css),
    // which rows scroll through. A margin would cut the list off at the bar.
    let selection = gtk::NoSelection::new(Some(store.clone()));
    let list = gtk::ListView::builder().model(&selection).factory(&factory).single_click_activate(true).css_classes(["navigation-sidebar", "room-list"]).build();
    {
        let win = win.clone();
        list.connect_activate(move |list, pos| {
            let Some(obj) = list.model().and_then(|m| m.item(pos)).and_downcast::<glib::BoxedAnyObject>() else { return };
            let row = obj.borrow::<RoomRow>().clone();
            list.scroll_to(pos, gtk::ListScrollFlags::FOCUS, None);
            win.open_room_at(row.id.as_str(), None);
        });
    }
    let scrolled = gtk::ScrolledWindow::builder().child(&list).vexpand(true).hscrollbar_policy(gtk::PolicyType::Never).build();
    // At the top, stay at the top when chats come in above (the list would otherwise keep the old first
    // row in view and scroll down by itself).
    {
        // "At the top" only ends when the person scrolls. The list also moves by itself, a frame or more
        // after rows come in above (it keeps the old first row in view): that used to read as "scrolled
        // away" and left the first chat half hidden under the filters. So: a small move that no touch,
        // wheel or key caused is put back; anything the person does, or a jump far down, counts.
        let at_top = std::rc::Rc::new(std::cell::Cell::new(true));
        let touched = std::rc::Rc::new(std::cell::Cell::new(i64::MIN / 2));
        let legacy = gtk::EventControllerLegacy::new();
        legacy.set_propagation_phase(gtk::PropagationPhase::Capture);
        let t2 = touched.clone();
        legacy.connect_event(move |_, e| {
            use gtk::gdk::EventType::*;
            if !matches!(e.event_type(), MotionNotify | EnterNotify | LeaveNotify | FocusChange) {
                t2.set(glib::monotonic_time());
            }
            glib::Propagation::Proceed
        });
        scrolled.add_controller(legacy);
        let a = at_top.clone();
        scrolled.vadjustment().connect_value_changed(move |adj| {
            let by_hand = glib::monotonic_time() - touched.get() < 3_000_000;
            if a.get() && !by_hand && (1.0..SELF_MOVE).contains(&adj.value()) {
                let adj = adj.clone();
                glib::idle_add_local_once(move || adj.set_value(0.0));
            } else {
                a.set(adj.value() < 1.0);
            }
        });
        let adj = scrolled.vadjustment();
        store.connect_items_changed(move |_, _, _, _| {
            if at_top.get() {
                let adj = adj.clone();
                glib::idle_add_local_once(move || adj.set_value(0.0));
            }
        });
    }
    scrolled.vadjustment().connect_value_changed(move |adj| {
        if adj.value() + adj.page_size() >= adj.upper() - 400.0 {
            let _ = cmd_tx.try_send(Cmd::MorePages);
        }
    });

    // Filters, spaces and search above the list.
    // The chips scroll from edge to edge with their first and last 20 in (LazyRow contentPadding);
    // the search field sits 20 in.
    let top = vbox(6);
    top.set_margin_top(4);
    let search = gtk::SearchEntry::builder().placeholder_text(t("Search chats")).visible(false).build();
    search.update_property(&[gtk::accessible::Property::Label(t("Search chats"))]);
    crate::ui::hint::fits(&search);
    {
        let st = st.clone();
        search.connect_search_changed(move |e| {
            st.query.replace(e.text().trim().to_string());
            st.push();
        });
    }
    search.set_margin_start(GUTTER);
    search.set_margin_end(GUTTER);
    top.append(&search);
    let chips_row = hbox(6);
    chips_row.set_margin_start(GUTTER);
    chips_row.set_margin_end(GUTTER);
    let space_b = gtk::Button::builder().css_classes(["chip", "space-chip"]).build();
    let space_label = gtk::Label::new(Some(t("Spaces")));
    let sb = hbox(4);
    sb.append(&gtk::Image::from_icon_name("view-grid-symbolic"));
    sb.append(&space_label);
    space_b.set_child(Some(&sb));
    chip_fits(&space_b, &space_label);
    {
        let (w, s, st, sl) = (win.clone(), session.clone(), st.clone(), space_label.clone());
        space_b.connect_clicked(move |b| {
            let (st2, sl2, b2) = (st.clone(), sl.clone(), b.clone());
            crate::ui::spaces::sheet(&w, &s, st.space.borrow().as_ref().map(|x| x.0.clone()), move |sel| {
                match sel {
                    Some((id, name, ids)) => {
                        sl2.set_label(&name);
                        b2.add_css_class("active");
                        st2.space.replace(Some((id, ids)));
                    }
                    None => {
                        sl2.set_label(t("Spaces"));
                        b2.remove_css_class("active");
                        st2.space.replace(None);
                    }
                }
                st2.push();
            });
        });
    }
    let invites_count = std::rc::Rc::new(std::cell::Cell::new(0usize));
    let chips = chip_row(
        vec![
            (Filter::All, t("All").to_string()),
            (Filter::Unread, t("Unread").to_string()),
            (Filter::People, t("People").to_string()),
            (Filter::Rooms, t("Rooms").to_string()),
            (Filter::Favourites, t("Favourites").to_string()),
            (Filter::Invites, t("Invites").to_string()),
        ],
        Some(Filter::All),
        {
            let st = st.clone();
            move |f| {
                st.filter.set(f);
                st.push();
            }
        },
    );
    chips_row.append(&space_b);
    chips_row.append(&chips);
    // The Pulse hero: chats with something new in one glowing ring, lit for their share of all chats.
    // Shown at the top of the list (not while searching), as on Android.
    let hero = Hero::new();
    let hero_reveal = gtk::Revealer::builder().child(&hero.root).reveal_child(false).transition_type(gtk::RevealerTransitionType::SlideDown).build();
    top.append(&hero_reveal);
    let chips_scroll = gtk::ScrolledWindow::builder().child(&chips_row).vscrollbar_policy(gtk::PolicyType::Never).hscrollbar_policy(gtk::PolicyType::External).propagate_natural_height(true).build();
    top.append(&chips_scroll);
    // (With the keyboard open on its side the chats need this room.)
    crate::ui::low_window::only_with(win.widget(), &chips_scroll);
    // Invites (n) on its chip.
    {
        let (client, chips, ic) = (session.client.clone(), chips.clone(), invites_count.clone());
        let chips2 = chips.clone();
        util::every_while_mapped(&chips2, 3, move || {
            let n = client.invited_rooms().len();
            if n != ic.get() {
                ic.set(n);
                if let Some(last) = chips.last_child().and_downcast::<gtk::ToggleButton>() {
                    last.set_label(&if n > 0 { f("Invites ({n})", &[("n", &n)]) } else { t("Invites").to_string() });
                }
            }
        });
    }

    let banners = vbox(6);
    banners.set_margin_start(GUTTER);
    banners.set_margin_end(GUTTER);
    sync_banner(&session, &banners);
    security_banner(win, &session, &banners);

    {
        let (client, hero, hr, search2, adj, banners) = (session.client.clone(), hero.clone(), hero_reveal.clone(), search.clone(), scrolled.vadjustment(), banners.clone());
        let update = move || {
            let rooms: Vec<Room> = client.rooms().into_iter().filter(|r| !r.is_space() && matches!(r.state(), matrix_sdk::RoomState::Joined | matrix_sdk::RoomState::Invited)).collect();
            let unread = rooms.iter().filter(|r| r.state() == matrix_sdk::RoomState::Invited || r.unread_notification_counts().notification_count > 0 || r.num_unread_messages() > 0 || r.is_marked_unread()).count();
            hero.set(unread, rooms.len());
            // Slides away once the list is scrolled (a little slack, so its own size change doesn't bounce it).
            let shown = if adj.value() < 1.0 { true } else if adj.value() > 40.0 { false } else { hr.reveals_child() };
            // (In large text a banner and the ring together are taller than the screen: the banner goes first.)
            let large = large_text();
            let mut next = banners.first_child();
            let mut told = false;
            while let Some(w) = next {
                told |= w.is_visible();
                next = w.next_sibling();
            }
            hr.set_reveal_child(!rooms.is_empty() && !search2.is_visible() && shown && !(large && told) && !low(&hr));
        };
        let u = std::rc::Rc::new(update);
        let u2 = u.clone();
        store.connect_items_changed(move |_, _, _, _| u2());
        let u3 = u.clone();
        scrolled.vadjustment().connect_value_changed(move |_| u3());
        let u4 = u.clone();
        search.connect_visible_notify(move |_| u4());
        util::every_while_mapped(&scrolled, 3, move || u());
    }

    let empty = adw::StatusPage::builder().icon_name("chat-bubbles-text-symbolic").title(t("No chats yet")).description(t("Start a chat with someone or join a room.")).vexpand(true).build();
    let loading = util::loading_page(t("Loading your chats…"));
    let stack = gtk::Stack::new();
    // Only the page showing counts for the height, so the loading page's size doesn't squeeze the ring.
    stack.set_vhomogeneous(false);
    stack.add_named(&loading, Some("loading"));
    stack.add_named(&scrolled, Some("list"));
    stack.add_named(&empty, Some("empty"));
    {
        let (stack1, st1, empty1) = (stack.clone(), st.clone(), empty.clone());
        store.connect_items_changed(move |s, _, _, _| {
            let filtered = st1.filter.get() != Filter::All || st1.space.borrow().is_some() || !st1.query.borrow().is_empty();
            empty1.set_title(if filtered { t("Nothing here") } else { t("No chats yet") });
            empty1.set_description(Some(if filtered { t("Try another filter or search.") } else { t("Start a chat with someone or join a room.") }));
            stack1.set_visible_child_name(if s.n_items() > 0 { "list" } else { "empty" });
        });
        let stack2 = stack.clone();
        let store2 = store.clone();
        glib::timeout_add_seconds_local_once(20, move || {
            if store2.n_items() == 0 && stack2.visible_child_name().as_deref() == Some("loading") {
                stack2.set_visible_child_name("empty");
            }
        });
    }
    let page = vbox(4);
    page.append(&banners);
    page.append(&top);
    page.append(&stack);
    // A low window (a phone on its side) with a banner had no room left for the chats, and the new chat button stood on
    // the banner's: the whole page scrolls then.
    scrolled.set_min_content_height(180);
    let root = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(&page).build();
    // The search field shows from the header's search button (home.rs).
    root.set_widget_name("chats");
    unsafe {
        root.set_data("search", search.clone());
    }
    root.upcast()
}

/// A window as low as a phone on its side.
fn low(w: &impl IsA<gtk::Widget>) -> bool {
    w.root().is_some_and(|r| r.height() > 0 && r.height() < 500)
}

fn large_text() -> bool {
    gtk::Settings::default().is_some_and(|s| s.gtk_xft_dpi() > 98304 * 5 / 4)
}

/// Shows or hides the chat search (from the header's search button).
pub fn toggle_search(view: &gtk::Widget) {
    let Some(search) = (unsafe { view.data::<gtk::SearchEntry>("search").map(|p| p.as_ref().clone()) }) else { return };
    let show = !search.is_visible();
    search.set_visible(show);
    if show {
        search.grab_focus();
    } else {
        search.set_text("");
    }
}

/// "Offline — showing saved messages" / "Connection problem, retrying…" with Reconnect.
fn sync_banner(session: &Arc<Session>, into: &gtk::Box) {
    let b = hbox(8);
    b.add_css_class("room-banner");
    b.add_css_class("warning");
    let l = label("", &[]);
    l.set_hexpand(true);
    b.append(&l);
    let s2 = session.clone();
    b.append(&gtk::Button::builder().label(t("Reconnect")).css_classes(["flat"]).build());
    if let Some(btn) = b.last_child().and_downcast::<gtk::Button>() {
        btn.connect_clicked(move |_| {
            let s = s2.clone();
            rt::rt().spawn(async move { s.sync.start().await });
        });
    }
    b.set_visible(false);
    into.append(&b);
    let sync = session.sync.clone();
    let g = rt::forward(move || sync.state(), move |state: matrix_sdk_ui::sync_service::State| {
        use matrix_sdk_ui::sync_service::State;
        match state {
            State::Error(_) => {
                l.set_label(t("Connection problem, retrying…"));
                b.set_visible(true);
            }
            State::Offline => {
                l.set_label(t("Offline — showing saved messages"));
                b.set_visible(true);
            }
            _ => b.set_visible(false),
        }
    });
    std::mem::forget(g);
}

/// What the card above the list asks for: its title, its text and its button.
type Ask = (&'static str, &'static str, &'static str);

fn to_do(client: &matrix_sdk::Client) -> Option<Ask> {
    use matrix_sdk::encryption::recovery::RecoveryState;
    use matrix_sdk::encryption::VerificationState;
    let enc = client.encryption();
    if enc.verification_state().get() == VerificationState::Unverified {
        return Some((t("Confirm it's you"), t("Verify this device to read your encrypted message history and let others trust it."), t("Verify")));
    }
    match enc.recovery().state() {
        RecoveryState::Disabled => Some((t("Set up recovery"), t("Keep a recovery key so you never lose your encrypted messages if you lose your devices."), t("Set up"))),
        RecoveryState::Incomplete => Some((t("Finish setting up recovery"), t("Keep a recovery key so you never lose your encrypted messages if you lose your devices."), t("Set up"))),
        _ => None,
    }
}

/// "Confirm it's you" and "Set up recovery", with Not now. The card goes, or asks for the next thing, as soon
/// as that is done; "Not now" holds for what it asked.
fn security_banner(win: &Window, session: &Arc<Session>, into: &gtk::Box) {
    let place = vbox(0);
    into.append(&place);
    let shown: Rc<Cell<Option<Ask>>> = Rc::default();
    let put_off: Rc<Cell<Option<Ask>>> = Rc::default();
    let show = {
        let (win, session, place) = (win.clone(), Arc::downgrade(session), place.downgrade());
        move || {
            let (Some(session), Some(place)) = (session.upgrade(), place.upgrade()) else { return };
            // (What was put off stays away, also when the state goes through "unknown" meanwhile.)
            let now = to_do(&session.client).filter(|a| put_off.get() != Some(*a));
            if shown.replace(now) != now {
                clear(&place);
                if let Some(ask) = now {
                    let (off, shown, p) = (put_off.clone(), shown.clone(), place.downgrade());
                    let not_now = move || {
                        off.set(Some(ask));
                        shown.set(None);
                        if let Some(p) = p.upgrade() {
                            p.set_visible(false);
                            clear(&p);
                        }
                    };
                    place.append(&security_card(&win, &session, ask, not_now));
                }
            }
            place.set_visible(place.first_child().is_some());
        }
    };
    show();
    let enc = session.client.encryption();
    let g = rt::forward(move || futures_util::stream::select(enc.verification_state().map(|_| ()), enc.recovery().state_stream().map(|_| ())), move |()| show());
    // (It holds the session.)
    let g = RefCell::new(Some(g));
    place.connect_destroy(move |_| {
        g.borrow_mut().take();
    });
}

fn security_card(win: &Window, session: &Arc<Session>, (title, body, action): Ask, not_now: impl Fn() + 'static) -> gtk::Box {
    let card = vbox(6);
    card.add_css_class("card");
    card.add_css_class("home-banner");
    card.append(&label(title, &["heading"]));
    card.append(&label(body, &["caption"]));
    // (Large text: below each other, or the words on them break.)
    let row = if large_text() { vbox(8) } else { hbox(8) };
    row.set_halign(if large_text() { gtk::Align::Fill } else { gtk::Align::End });
    let not_now = flat(t("Not now"), move |_| not_now());
    let (w, s) = (win.clone(), session.clone());
    let go = pill(action, true, move |_| crate::ui::security::open(&w, s.clone()));
    for b in [&not_now, &go] {
        if let Some(l) = b.child().and_downcast::<gtk::Label>() {
            l.set_ellipsize(gtk::pango::EllipsizeMode::None);
        }
        crate::ui::fit::button(b);
        row.append(b);
    }
    card.append(&row);
    card
}

fn row_widget(row: &RoomRow, client: &matrix_sdk::Client, win: &Window, session: &Arc<Session>) -> gtk::Widget {
    let root = hbox(12);
    root.add_css_class("room-row");
    // The open chat is marked in the two-pane window only: on a phone the mark would still be there
    // after going back to the list.
    if win.pane().is_some() && win.current_room().as_deref() == Some(row.id.as_str()) {
        root.add_css_class("selected");
    }
    let av = adw::Avatar::new(48, Some(&row.name), true);
    avatar::set(&av, client, row.avatar.clone());
    root.append(&av);
    let text = vbox(2);
    text.set_hexpand(true);
    text.set_valign(gtk::Align::Center);
    let top = hbox(4);
    if row.encrypted && !row.invite {
        top.append(&gtk::Image::builder().icon_name("channel-secure-symbolic").pixel_size(12).css_classes(["dim-label"]).tooltip_text(t("Encrypted")).build());
    }
    let name = gtk::Label::builder().label(&row.name).xalign(0.0).hexpand(true).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["room-name"]).build();
    top.append(&name);
    if row.favourite {
        top.append(&gtk::Image::builder().icon_name("emblem-favorite-symbolic").pixel_size(12).css_classes(["dim-label"]).tooltip_text(t("Favourite")).build());
    }
    top.append(&gtk::Label::builder().label(row.time.map(util::short_time).unwrap_or_default()).css_classes(["room-time"]).build());
    text.append(&top);
    let bottom = hbox(6);
    let preview_text = if row.invite {
        if row.is_dm { f("{name} invited you to chat", &[("name", &row.inviter.clone().unwrap_or_else(|| t("Someone").into()))]) } else { f("{name} invited you", &[("name", &row.inviter.clone().unwrap_or_else(|| t("Someone").into()))]) }
    } else if let Some(d) = &row.draft {
        format!("{}{}", t("Draft: "), d)
    } else {
        row.preview.clone()
    };
    let preview = gtk::Label::builder().label(preview_text.replace('\n', " ")).xalign(0.0).hexpand(true).ellipsize(gtk::pango::EllipsizeMode::End).single_line_mode(true).css_classes(["room-preview"]).build();
    if row.draft.is_some() && !row.invite {
        preview.add_css_class("draft");
    }
    bottom.append(&preview);
    if row.failed {
        bottom.append(&gtk::Image::builder().icon_name("dialog-error-symbolic").pixel_size(16).css_classes(["error"]).tooltip_text(t("Not sent")).build());
    }
    if row.call {
        bottom.append(&gtk::Image::builder().icon_name("camera-video-symbolic").pixel_size(16).css_classes(["accent"]).tooltip_text(t("Call in progress")).build());
    }
    if row.muted {
        bottom.append(&gtk::Image::builder().icon_name("notifications-disabled-symbolic").pixel_size(16).css_classes(["dim-label"]).tooltip_text(t("Muted")).build());
    }
    if !row.invite && (row.unread > 0 || row.marked_unread) {
        let badge = gtk::Label::builder().label(if row.unread > 99 { "99+".to_string() } else if row.unread > 0 { row.unread.to_string() } else { "•".into() }).css_classes(["unread-badge"]).valign(gtk::Align::Center).build();
        if !row.highlight && (row.muted || row.unread == 0) {
            badge.add_css_class("muted");
        }
        bottom.append(&badge);
    }
    text.append(&bottom);
    if row.invite {
        let buttons = if large_text() { vbox(8) } else { hbox(8) };
        buttons.set_halign(gtk::Align::End);
        let (r1, w1) = (row.room.clone(), win.clone());
        let decline = pill(t("Decline"), false, move |_| {
            let (r, w) = (r1.clone(), w1.clone());
            rt::spawn_local(async move {
                if let Err(e) = rt::run(async move { crate::matrix::whole::leave(&r).await }).await {
                    w.toast(&util::humanize(&e));
                }
            });
        });
        // The small padding: large text in German wouldn't fit next to each other otherwise.
        decline.add_css_class("small");
        buttons.append(&decline);
        let (r2, w2) = (row.room.clone(), win.clone());
        let accept = pill(t("Accept"), true, move |_| {
            let (r, w) = (r2.clone(), w2.clone());
            rt::spawn_local(async move {
                let id = r.room_id().to_string();
                match rt::run(async move { crate::matrix::whole::accept(&r).await }).await {
                    Ok(()) => w.open_room_at(&id, None),
                    Err(e) => w.toast(&util::humanize(&e)),
                }
            });
        });
        accept.add_css_class("small");
        buttons.append(&accept);
        text.append(&buttons);
    }
    root.append(&text);
    // Hold or right-click: mark read/unread, favourite, low priority, leave.
    let menu = {
        let (row, win) = (row.clone(), win.clone());
        let _ = session;
        move |anchor: &gtk::Box| row_menu(anchor, &row, &win)
    };
    let press = gtk::GestureLongPress::new();
    {
        let (m, a) = (menu.clone(), root.clone());
        press.connect_pressed(move |g, _, _| {
            crate::haptic::haptic(crate::app_id(), crate::haptic::FIRM);
            g.set_state(gtk::EventSequenceState::Claimed);
            if let Some(p) = a.parent() {
                p.grab_focus();
            }
            m(&a);
        });
    }
    root.add_controller(press);
    let right = gtk::GestureClick::builder().button(gtk::gdk::BUTTON_SECONDARY).build();
    {
        let a = root.clone();
        right.connect_pressed(move |_, _, _, _| menu(&a));
    }
    root.add_controller(right);
    root.upcast()
}

fn row_menu(_anchor: &gtk::Box, row: &RoomRow, win: &Window) {
    let lb = gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).margin_start(12).margin_end(12).margin_bottom(18).build();
    let d = sheet(win.widget(), &row.name, &lb);
    let add = |title: &str, icon: &str, danger: bool, on: Box<dyn Fn()>| {
        let r = adw::ActionRow::builder().title(title).activatable(true).build();
        r.add_prefix(&gtk::Image::from_icon_name(icon));
        if danger {
            r.add_css_class("error");
        }
        let d = d.clone();
        r.connect_activated(move |_| {
            d.close();
            on();
        });
        lb.append(&r);
    };
    let room = row.room.clone();
    if row.unread > 0 || row.marked_unread {
        let r = room.clone();
        add(t("Mark as read"), "mail-read-symbolic", false, Box::new(move || {
            let r = r.clone();
            let private = crate::data::prefs::load().private_read_receipts;
            rt::rt().spawn(async move {
                crate::matrix::again::again(|| r.set_unread_flag(false)).await;
                if let Ok(tl) = r.timeline().await {
                    crate::matrix::again::read(&tl, crate::ui::room::receipt_type(private)).await;
                }
            });
        }));
    } else {
        let r = room.clone();
        add(t("Mark as unread"), "mail-unread-symbolic", false, Box::new(move || {
            let r = r.clone();
            rt::rt().spawn(async move {
                crate::matrix::again::again(|| r.set_unread_flag(true)).await;
            });
        }));
    }
    {
        let (r, fav) = (room.clone(), row.favourite);
        add(if fav { t("Remove from favourites") } else { t("Add to favourites") }, "emblem-favorite-symbolic", false, Box::new(move || {
            let r = r.clone();
            rt::rt().spawn(async move {
                let _ = r.set_is_favourite(!fav, None).await;
            });
        }));
        let (r, low) = (room.clone(), row.low_priority);
        add(if low { t("Remove low priority") } else { t("Low priority") }, "go-down-symbolic", false, Box::new(move || {
            let r = r.clone();
            rt::rt().spawn(async move {
                let _ = r.set_is_low_priority(!low, None).await;
            });
        }));
    }
    {
        let (r, w, name, dm) = (room.clone(), win.clone(), row.name.clone(), row.is_dm);
        add(t("Leave"), "application-exit-symbolic", true, Box::new(move || {
            let (r, w2) = (r.clone(), w.clone());
            confirm(w.widget(), &f("Leave {name}?", &[("name", &name)]), if dm { t("You'll stop receiving messages from this chat.") } else { t("You'll need an invite to rejoin if the room is private.") }, t("Leave"), true, move || {
                let (r, w3) = (r.clone(), w2.clone());
                rt::spawn_local(async move {
                    if let Err(e) = rt::run(async move { crate::matrix::whole::leave(&r).await }).await {
                        w3.toast(&util::humanize(&e));
                    }
                });
            });
        }));
    }
    let _ = plural;
}

/// The unread ring (PulseRingHero with CtrlHeroRing): 236 by 236, an 18 wide stroke running from the
/// accent to a lighter tint and back over a soft glow, the number (56, semibold) and "Unread" inside,
/// "N chats" under it. The ring fills to its new share over 0.9 s.
#[derive(Clone)]
struct Hero {
    root: gtk::Box,
    area: gtk::DrawingArea,
    value: gtk::Label,
    line: gtk::Label,
    shown: std::rc::Rc<std::cell::Cell<f64>>,
    last: std::rc::Rc<std::cell::Cell<(usize, usize)>>,
    /// Which fill is the newest.
    run: std::rc::Rc<std::cell::Cell<u32>>,
}

impl Hero {
    fn new() -> Hero {
        const SIZE: i32 = 236;
        let area = gtk::DrawingArea::builder().content_width(SIZE).content_height(SIZE).halign(gtk::Align::Center).build();
        let shown = std::rc::Rc::new(std::cell::Cell::new(0.0f64));
        let sh = shown.clone();
        area.set_draw_func(move |_, cr, w, h| draw_ring(cr, w, h, sh.get()));
        let value = gtk::Label::builder().label("0").css_classes(["hero-number"]).build();
        let inner = vbox(0);
        inner.set_halign(gtk::Align::Center);
        inner.set_valign(gtk::Align::Center);
        inner.append(&value);
        let word = gtk::Label::builder().label(t("Unread")).css_classes(["hero-label"]).build();
        inner.append(&word);
        // The ring doesn't grow with the text: above 1.3 times, what stands inside would lie on it.
        let scale = value.settings().gtk_xft_dpi() as f64 / (96.0 * 1024.0);
        if scale > 1.3 {
            for l in [&value, &word] {
                let small = gtk::pango::AttrList::new();
                small.insert(gtk::pango::AttrFloat::new_scale(1.3 / scale));
                l.set_attributes(Some(&small));
            }
        }
        // The glow: the lit arc again, blurred 14 dp under the ring (Compose's blur on a copy).
        let sh2 = shown.clone();
        let glow = crate::ui::glow::Glow::new(&area, 14.0, move |cr, w, h| draw_glow(cr, w, h, sh2.get()));
        let o = gtk::Overlay::new();
        o.set_child(Some(&glow));
        o.add_overlay(&inner);
        o.set_halign(gtk::Align::Center);
        let line = gtk::Label::builder().css_classes(["hero-line"]).build();
        let root = vbox(14);
        root.add_css_class("hero");
        root.append(&o);
        root.append(&line);
        let a2 = area.downgrade();
        crate::theme::on_change(move || {
            if let Some(a) = a2.upgrade() {
                a.queue_draw();
            }
        });
        Hero { root, area, value, line, shown, last: std::rc::Rc::new(std::cell::Cell::new((usize::MAX, 0))), run: Default::default() }
    }

    fn set(&self, unread: usize, chats: usize) {
        if self.last.get() == (unread, chats) {
            return;
        }
        self.last.set((unread, chats));
        self.value.set_label(&unread.to_string());
        self.line.set_label(&plural(chats as i64, "{n} chat", "{n} chats", &[]));
        let target = if chats > 0 { (unread as f64 / chats as f64).clamp(0.0, 1.0) } else { 0.0 };
        let from = self.shown.get();
        let (shown, area) = (self.shown.clone(), self.area.clone());
        let begin = std::time::Instant::now();
        // GTK runs the newest callback first: without this an older fill that is still there writes
        // its share over the new one (the ring stayed dark right after signing in).
        let run = self.run.clone();
        run.set(run.get().wrapping_add(1));
        let mine = run.get();
        // Out of sight it takes its value at once: a tick callback on a hidden widget keeps the frame
        // clock running without ever being called.
        if !self.area.is_mapped() {
            self.shown.set(target);
            self.area.queue_draw();
            return;
        }
        self.area.add_tick_callback(move |_, _| {
            if run.get() != mine {
                return glib::ControlFlow::Break;
            }
            let p = (begin.elapsed().as_secs_f64() / 0.9).min(1.0);
            let eased = 1.0 - (1.0 - p).powi(3);
            shown.set(from + (target - from) * eased);
            area.queue_draw();
            if p >= 1.0 { glib::ControlFlow::Break } else { glib::ControlFlow::Continue }
        });
    }
}

/// What the glow blurs: the lit arc at 55% (dark) or 35% (light), as Pulse.kt's blurred copy.
fn draw_glow(cr: &gtk::cairo::Context, w: i32, h: i32, frac: f64) {
    use std::f64::consts::{FRAC_PI_2, TAU};
    const STROKE: f64 = 18.0;
    if frac <= 0.0 {
        return;
    }
    let pal = crate::theme::palette();
    let (cx, cy) = (w as f64 / 2.0, h as f64 / 2.0);
    let r = w.min(h) as f64 / 2.0 - (STROKE / 2.0 + 8.0);
    let a = if pal.dark { 0.55 } else { 0.35 };
    cr.set_source_rgba(pal.accent.0 as f64, pal.accent.1 as f64, pal.accent.2 as f64, a);
    cr.set_line_width(STROKE);
    cr.set_line_cap(gtk::cairo::LineCap::Round);
    cr.arc(cx, cy, r, -FRAC_PI_2, -FRAC_PI_2 + frac * TAU);
    let _ = cr.stroke();
}

fn draw_ring(cr: &gtk::cairo::Context, w: i32, h: i32, frac: f64) {
    use std::f64::consts::{FRAC_PI_2, TAU};
    const STROKE: f64 = 18.0;
    let pal = crate::theme::palette();
    let size = w.min(h) as f64;
    let (cx, cy) = (w as f64 / 2.0, h as f64 / 2.0);
    let r = size / 2.0 - (STROKE / 2.0 + 8.0);
    let set = |c: crate::theme::Rgb, a: f64| cr.set_source_rgba(c.0 as f64, c.1 as f64, c.2 as f64, a);
    set(pal.ring_track, 1.0);
    cr.set_line_width(STROKE);
    cr.arc(cx, cy, r, 0.0, TAU);
    let _ = cr.stroke();
    let sweep = frac * TAU;
    if sweep <= 0.0 {
        return;
    }
    let start = -FRAC_PI_2;
    let light = pal.accent.lerp(crate::theme::Rgb(1.0, 1.0, 1.0), 0.45);
    // Drawn in short pieces so the colour runs along the ring: accent, lighter halfway round, accent.
    cr.set_line_width(STROKE);
    let n = (frac * 120.0).ceil().max(1.0) as usize;
    for i in 0..n {
        let a0 = start + sweep * i as f64 / n as f64;
        let a1 = start + sweep * (i + 1) as f64 / n as f64;
        let pos = ((a0 + a1) / 2.0 - start) / TAU;
        let f = 1.0 - (pos * 2.0 - 1.0).abs();
        set(pal.accent.lerp(light, f as f32), 1.0);
        cr.set_line_cap(if i > 0 && i + 1 < n { gtk::cairo::LineCap::Butt } else { gtk::cairo::LineCap::Round });
        cr.arc(cx, cy, r, a0, a1 + 0.002);
        let _ = cr.stroke();
    }
}
/// The chip with the space's name is at most as wide as the window; a longer name ends in "…", the whole one is its hint.
fn chip_fits(chip: &gtk::Button, name: &gtk::Label) {
    fn fit(chip: &gtk::Button, name: &gtk::Label, width: i32) {
        name.set_ellipsize(gtk::pango::EllipsizeMode::None);
        name.set_width_request(-1);
        let wide = |w: &gtk::Widget| w.measure(gtk::Orientation::Horizontal, -1).1;
        let beside = wide(chip.upcast_ref()) - wide(name.upcast_ref());
        let room = width - 2 * GUTTER - beside;
        let cut = width > 0 && wide(name.upcast_ref()) > room;
        if cut {
            name.set_ellipsize(gtk::pango::EllipsizeMode::End);
            name.set_width_request(room.max(40));
        }
        chip.set_tooltip_text(cut.then(|| name.label()).as_deref());
    }
    let l = name.downgrade();
    crate::ui::fit::when_sized(chip, move |c, width| {
        if let Some(l) = l.upgrade() {
            fit(c, &l, width);
        }
    });
    let c = chip.downgrade();
    name.connect_label_notify(move |l| {
        if let Some(c) = c.upgrade() {
            fit(&c, l, c.root().map_or(0, |r| r.width()));
        }
    });
}

