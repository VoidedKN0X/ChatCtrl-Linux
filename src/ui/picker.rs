// SPDX-License-Identifier: GPL-3.0-only
//! Pick a chat (ChatPicker.kt): for forwarding a message, with a search.

use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
use matrix_sdk::{Room, RoomState};

use crate::i18n::t;
use crate::matrix::session::Session;
use crate::ui::{avatar, widgets::*, window::Window};

pub fn pick_chat(win: &Window, session: &Arc<Session>, title: &str, on_pick: impl Fn(Room) + 'static) {
    pick_chat_where(win, session, title, |_| true, on_pick);
}

/// Pick one of the chats that [keep] lets through.
pub fn pick_chat_where(win: &Window, session: &Arc<Session>, title: &str, keep: impl Fn(&Room) -> bool, on_pick: impl Fn(Room) + 'static) {
    let col = vbox(8);
    col.set_margin_start(12);
    col.set_margin_end(12);
    col.set_margin_bottom(18);
    let search = gtk::SearchEntry::builder().placeholder_text(t("Search chats")).build();
    search.update_property(&[gtk::accessible::Property::Label(t("Search chats"))]);
    crate::ui::hint::fits(&search);
    col.append(&search);
    let list = gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).build();
    col.append(&list);
    let d = sheet(win.widget(), title, &col);
    let mut rooms: Vec<Room> = session.client.rooms().into_iter().filter(|r| r.state() == RoomState::Joined && !r.is_space() && keep(r)).collect();
    rooms.sort_by_key(|r| std::cmp::Reverse(r.recency_stamp().map(u64::from).unwrap_or(0)));
    let on_pick = Rc::new(on_pick);
    let render = {
        let (list, search, client, d) = (list.clone(), search.clone(), session.client.clone(), d.clone());
        Rc::new(move || {
            while let Some(c) = list.first_child() {
                list.remove(&c);
            }
            let q = search.text().to_lowercase();
            for r in rooms.iter().filter(|r| q.is_empty() || r.cached_display_name().map(|n| n.to_string().to_lowercase().contains(&q)).unwrap_or(false)).take(60) {
                let name = r.cached_display_name().map(|n| n.to_string()).unwrap_or_else(|| r.room_id().to_string());
                let row = adw::ActionRow::builder().title(gtk::glib::markup_escape_text(&name)).activatable(true).build();
                let av = adw::Avatar::new(36, Some(&name), true);
                avatar::set(&av, &client, r.avatar_url());
                row.add_prefix(&av);
                let (r2, on_pick, d) = (r.clone(), on_pick.clone(), d.clone());
                row.connect_activated(move |_| {
                    d.close();
                    on_pick(r2.clone());
                });
                list.append(&row);
            }
        })
    };
    render();
    search.connect_search_changed(move |_| render());
}
