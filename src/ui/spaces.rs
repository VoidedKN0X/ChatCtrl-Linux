// SPDX-License-Identifier: GPL-3.0-only
//! Spaces (SpacesSheet.kt, Spaces.kt): pick a space to show only its chats in the chat list
//! ("All chats" clears it), and look inside a space to open the rooms you're in and join the
//! ones you're not.

use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
use matrix_sdk::ruma::OwnedRoomId;
use matrix_sdk::RoomState;

use crate::i18n::{f, plural, t};
use crate::matrix::session::Session;
use crate::rt;
use crate::ui::{avatar, util, widgets::*, window::Window};

/// The spaces sheet; [on_pick] gets (space ID, name, the rooms in it) or None for all chats.
pub fn sheet(win: &Window, session: &Arc<Session>, selected: Option<String>, on_pick: impl Fn(Option<(String, String, Vec<OwnedRoomId>)>) + 'static) {
    let lb = gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).build();
    let col = vbox(10);
    col.set_margin_start(12);
    col.set_margin_end(12);
    col.set_margin_bottom(18);
    col.append(&lb);
    let d = sheet_h(win.widget(), t("Spaces"), &col).0;
    let on_pick: Rc<dyn Fn(Option<(String, String, Vec<OwnedRoomId>)>)> = Rc::new(on_pick);
    let all = adw::ActionRow::builder().title(t("All chats")).activatable(true).build();
    if selected.is_none() {
        all.add_suffix(&gtk::Image::from_icon_name("object-select-symbolic"));
    }
    {
        let (d, p) = (d.clone(), on_pick.clone());
        all.connect_activated(move |_| {
            d.close();
            p(None);
        });
    }
    lb.append(&all);
    let loading = spinner();
    col.append(&loading);
    let (w, s) = (win.clone(), session.clone());
    rt::spawn_local(async move {
        let s2 = s.clone();
        let filters = rt::run(async move { s2.spaces().await.space_filters().await }).await;
        loading.set_visible(false);
        if filters.is_empty() {
            col.append(&label(t("You're not in any space yet."), &["dim-label"]));
        }
        for sf in filters {
            let id = sf.space_room.room_id.to_string();
            let name = sf.space_room.display_name.clone();
            let count = sf.descendants.iter().filter(|r| s.client.get_room(r).is_some_and(|r| r.state() == RoomState::Joined && !r.is_space())).count();
            let row = adw::ActionRow::builder().title(glib_escape(&name)).subtitle(plural(count as i64, "{n} chat", "{n} chats", &[])).activatable(true).build();
            if sf.level > 0 {
                row.set_margin_start(16 * sf.level as i32);
            }
            let av = adw::Avatar::new(36, Some(&name), true);
            avatar::set(&av, &s.client, sf.space_room.avatar_url.clone());
            row.add_prefix(&av);
            if selected.as_deref() == Some(id.as_str()) {
                row.add_suffix(&gtk::Image::from_icon_name("object-select-symbolic"));
            }
            let look = gtk::Button::builder().icon_name("system-search-symbolic").css_classes(["flat", "circular"]).valign(gtk::Align::Center).tooltip_text(t("See what's in this space")).build();
            {
                let (w, s, rid, name, d) = (w.clone(), s.clone(), sf.space_room.room_id.clone(), name.clone(), d.clone());
                look.connect_clicked(move |_| {
                    d.close();
                    contents(&w, &s, rid.clone(), &name);
                });
            }
            row.add_suffix(&look);
            let (d, p, ids) = (d.clone(), on_pick.clone(), sf.descendants.clone());
            row.connect_activated(move |_| {
                d.close();
                p(Some((id.clone(), name.clone(), ids.clone())));
            });
            lb.append(&row);
        }
    });
}

fn glib_escape(s: &str) -> String {
    gtk::glib::markup_escape_text(s).to_string()
}

/// Everything directly inside a space: open what you're in, join what you're not.
pub fn contents(win: &Window, session: &Arc<Session>, space: OwnedRoomId, name: &str) {
    let col = vbox(10);
    col.set_margin_start(12);
    col.set_margin_end(12);
    col.set_margin_bottom(18);
    let lb = gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).build();
    let loading = spinner();
    col.append(&loading);
    col.append(&lb);
    col.append(&label(t("Tap a room you're in to open it, or a space you're in to look inside. Join adds a room to your chats."), &["dim-label", "caption"]));
    let d = crate::ui::widgets::sheet(win.widget(), name, &col);
    let (w, s) = (win.clone(), session.clone());
    rt::spawn_local(async move {
        let s2 = s.clone();
        let rooms = rt::run(async move {
            let list = s2.spaces().await.space_room_list(space).await;
            let _ = list.paginate().await;
            let _ = list.paginate().await;
            list.rooms().await
        })
        .await;
        loading.set_visible(false);
        if rooms.is_empty() {
            col.prepend(&label(t("This space has no rooms yet."), &["dim-label"]));
        }
        for r in rooms {
            let joined = s.client.get_room(&r.room_id).is_some_and(|x| x.state() == RoomState::Joined);
            let members = plural(r.num_joined_members as i64, "{n} member", "{n} members", &[]);
            let is_space = r.room_type.as_ref().is_some_and(|t| t.to_string() == "m.space");
            let sub = if is_space { f("Space · {members}", &[("members", &members)]) } else { r.topic.clone().map(|tp| format!("{members} · {tp}")).unwrap_or(members) };
            let row = adw::ActionRow::builder().title(glib_escape(&r.display_name)).subtitle(glib_escape(&sub)).subtitle_lines(2).build();
            let av = adw::Avatar::new(36, Some(&r.display_name), true);
            avatar::set(&av, &s.client, r.avatar_url.clone());
            row.add_prefix(&av);
            if joined {
                row.add_suffix(&gtk::Label::builder().label(t("Joined")).css_classes(["caption", "dim-label"]).build());
                row.set_activatable(true);
                let (w, s, id, n, d) = (w.clone(), s.clone(), r.room_id.clone(), r.display_name.clone(), d.clone());
                row.connect_activated(move |_| {
                    d.close();
                    if is_space {
                        contents(&w, &s, id.clone(), &n);
                    } else {
                        w.open_room_at(id.as_str(), None);
                    }
                });
            } else {
                let join = gtk::Button::builder().label(t("Join")).css_classes(["pill", "suggested-action"]).valign(gtk::Align::Center).build();
                let (w, client, id, via) = (w.clone(), s.client.clone(), r.room_id.clone(), r.via.clone());
                join.connect_clicked(move |b| {
                    b.set_sensitive(false);
                    let (w, client, id, via, b) = (w.clone(), client.clone(), id.clone(), via.clone(), b.clone());
                    rt::spawn_local(async move {
                        let target: matrix_sdk::ruma::OwnedRoomOrAliasId = id.clone().into();
                        match rt::run(async move { client.join_room_by_id_or_alias(&target, &via).await }).await {
                            Ok(_) => b.set_label(t("Joined")),
                            Err(e) => {
                                b.set_sensitive(true);
                                w.toast(&format!("{}: {}", t("Couldn't join"), util::humanize(&e.into())));
                            }
                        }
                    });
                });
                row.add_suffix(&join);
            }
            lb.append(&row);
        }
    });
}
