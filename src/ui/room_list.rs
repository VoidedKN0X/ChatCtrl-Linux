// SPDX-License-Identifier: GPL-3.0-only
//! The Chats tab: every joined room and invite, live from the sliding sync room list.

use std::sync::Arc;

use adw::prelude::*;
use eyeball_im::VectorDiff;
use futures_util::StreamExt;
use gtk::{gio, glib};
use matrix_sdk::ruma::{OwnedMxcUri, OwnedRoomId};
use matrix_sdk::Room;
use matrix_sdk_ui::room_list_service::filters;
use matrix_sdk_ui::room_list_service::RoomListItem;
use matrix_sdk_ui::timeline::{LatestEventValue, RoomExt, TimelineDetails};

use crate::matrix::{describe, session::Session};
use crate::rt;
use crate::ui::{avatar, room, util, window::Window};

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
}

async fn row_for(item: RoomListItem) -> RoomRow {
    let room = item.into_inner();
    let name = match room.cached_display_name() {
        Some(n) => n.to_string(),
        None => room.display_name().await.map(|n| n.to_string()).unwrap_or_else(|_| room.room_id().to_string()),
    };
    let latest = RoomExt::latest_event(&room).await;
    let (preview, time) = match latest {
        LatestEventValue::Remote { timestamp, is_own, profile, content, .. } => {
            let who = match &profile {
                TimelineDetails::Ready(p) => p.display_name.clone().unwrap_or_default(),
                _ => String::new(),
            };
            let text = describe::content(&content, &who);
            let text = if is_own && content.as_msglike().is_some() { format!("You: {text}") } else { text };
            (text, Some(u64::from(timestamp.0)))
        }
        LatestEventValue::Local { timestamp, content, .. } => {
            (format!("You: {}", describe::content(&content, "You")), Some(u64::from(timestamp.0)))
        }
        LatestEventValue::RemoteInvite { timestamp, .. } => ("Invited you".to_string(), Some(u64::from(timestamp.0))),
        LatestEventValue::None => (String::new(), None),
    };
    let counts = room.unread_notification_counts();
    RoomRow {
        id: room.room_id().to_owned(),
        avatar: room.avatar_url(),
        unread: if counts.notification_count > 0 { counts.notification_count } else { room.num_unread_messages() },
        highlight: counts.highlight_count > 0,
        invite: room.state() == matrix_sdk::RoomState::Invited,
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
}

pub fn view(win: &Window, session: Arc<Session>) -> gtk::Widget {
    let store = gio::ListStore::new::<glib::BoxedAnyObject>();
    let (cmd_tx, cmd_rx) = async_channel::unbounded::<Cmd>();

    // Read the SDK's room list on Tokio and send the rows to the main loop.
    let (tx, rx) = async_channel::unbounded::<VectorDiff<RoomRow>>();
    let rls = session.room_list();
    rt::rt().spawn(async move {
        let Ok(list) = rls.all_rooms().await else { return };
        let (stream, controller) = list.entries_with_dynamic_adapters(50);
        controller.set_filter(Box::new(filters::new_filter_all(vec![
            Box::new(filters::new_filter_non_left()),
            Box::new(filters::new_filter_deduplicate_versions()),
        ])));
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
                    Err(_) => return,
                },
            }
        }
    });
    {
        let store = store.clone();
        rt::spawn_local(async move {
            while let Ok(d) = rx.recv().await {
                apply(&store, d);
            }
        });
    }

    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().unwrap();
        item.set_child(Some(&RowWidgets::new().root));
    });
    {
        let client = session.client.clone();
        factory.connect_bind(move |_, item| {
            let item = item.downcast_ref::<gtk::ListItem>().unwrap();
            let Some(obj) = item.item().and_downcast::<glib::BoxedAnyObject>() else { return };
            let row = obj.borrow::<RoomRow>();
            let w = RowWidgets::from_root(item.child().unwrap());
            w.bind(&row, &client);
        });
    }

    let selection = gtk::NoSelection::new(Some(store.clone()));
    let list = gtk::ListView::builder()
        .model(&selection)
        .factory(&factory)
        .single_click_activate(true)
        .css_classes(["navigation-sidebar"])
        .build();
    {
        let (win, session) = (win.clone(), session.clone());
        list.connect_activate(move |list, pos| {
            let Some(obj) = list.model().and_then(|m| m.item(pos)).and_downcast::<glib::BoxedAnyObject>() else { return };
            let row = obj.borrow::<RoomRow>().clone();
            win.push(&room::page(&win, session.clone(), row.room, row.name));
        });
    }

    let scrolled = gtk::ScrolledWindow::builder().child(&list).vexpand(true).build();
    // Leave room for the floating tab bar.
    list.set_margin_bottom(76);
    scrolled.vadjustment().connect_value_changed(move |adj| {
        if adj.value() + adj.page_size() >= adj.upper() - 400.0 {
            let _ = cmd_tx.try_send(Cmd::MorePages);
        }
    });

    let empty = adw::StatusPage::builder()
        .icon_name("chat-bubbles-text-symbolic")
        .title("No chats yet")
        .description("Start a chat with someone or join a room.")
        .build();
    let loading = util::loading_page("Loading your chats…");
    let stack = gtk::Stack::new();
    stack.add_named(&loading, Some("loading"));
    stack.add_named(&scrolled, Some("list"));
    stack.add_named(&empty, Some("empty"));
    {
        let stack1 = stack.clone();
        store.connect_items_changed(move |s, _, _, _| {
            stack1.set_visible_child_name(if s.n_items() > 0 { "list" } else { "empty" });
        });
        // If the first sync brings nothing for a while, show the empty state.
        let stack2 = stack.clone();
        let store2 = store.clone();
        glib::timeout_add_seconds_local_once(20, move || {
            if store2.n_items() == 0 && stack2.visible_child_name().as_deref() == Some("loading") {
                stack2.set_visible_child_name("empty");
            }
        });
    }
    stack.upcast()
}

struct RowWidgets {
    root: gtk::Widget,
}

impl RowWidgets {
    fn new() -> Self {
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        root.add_css_class("room-row");
        let avatar = adw::Avatar::new(48, None, true);
        let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
        text.set_hexpand(true);
        text.set_valign(gtk::Align::Center);
        let top = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let name = gtk::Label::builder().xalign(0.0).hexpand(true).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["room-name"]).build();
        let time = gtk::Label::builder().css_classes(["room-time"]).build();
        top.append(&name);
        top.append(&time);
        let bottom = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let preview = gtk::Label::builder().xalign(0.0).hexpand(true).ellipsize(gtk::pango::EllipsizeMode::End).single_line_mode(true).css_classes(["room-preview"]).build();
        let badge = gtk::Label::builder().css_classes(["unread-badge"]).valign(gtk::Align::Center).build();
        bottom.append(&preview);
        bottom.append(&badge);
        text.append(&top);
        text.append(&bottom);
        root.append(&avatar);
        root.append(&text);
        Self { root: root.upcast() }
    }

    fn from_root(root: gtk::Widget) -> Self {
        Self { root }
    }

    fn parts(&self) -> (adw::Avatar, gtk::Label, gtk::Label, gtk::Label, gtk::Label) {
        let avatar = self.root.first_child().unwrap().downcast::<adw::Avatar>().unwrap();
        let text = avatar.next_sibling().unwrap();
        let top = text.first_child().unwrap();
        let bottom = top.next_sibling().unwrap();
        let name = top.first_child().unwrap().downcast::<gtk::Label>().unwrap();
        let time = name.next_sibling().unwrap().downcast::<gtk::Label>().unwrap();
        let preview = bottom.first_child().unwrap().downcast::<gtk::Label>().unwrap();
        let badge = preview.next_sibling().unwrap().downcast::<gtk::Label>().unwrap();
        (avatar, name, time, preview, badge)
    }

    fn bind(&self, row: &RoomRow, client: &matrix_sdk::Client) {
        let (av, name, time, preview, badge) = self.parts();
        av.set_text(Some(&row.name));
        avatar::set(&av, client, row.avatar.clone());
        name.set_label(&row.name);
        time.set_label(&row.time.map(util::short_time).unwrap_or_default());
        preview.set_label(&row.preview.replace('\n', " "));
        if row.invite {
            badge.set_label("Invite");
            badge.set_visible(true);
            badge.remove_css_class("muted");
        } else if row.unread > 0 {
            badge.set_label(&if row.unread > 99 { "99+".to_string() } else { row.unread.to_string() });
            badge.set_visible(true);
            if row.highlight { badge.remove_css_class("muted") } else { badge.add_css_class("muted") }
        } else {
            badge.set_visible(false);
        }
    }
}
