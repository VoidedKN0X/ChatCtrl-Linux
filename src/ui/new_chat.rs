// SPDX-License-Identifier: GPL-3.0-only
//! Starting something (NewChatScreens.kt): a direct chat with someone, a new room, joining a
//! room by its address, and the people search used for invites.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
use matrix_sdk::ruma::api::client::room::create_room::v3::{Request as CreateRoomRequest, RoomPreset};
use matrix_sdk::ruma::api::client::room::Visibility;
use matrix_sdk::ruma::events::room::encryption::RoomEncryptionEventContent;
use matrix_sdk::ruma::events::InitialStateEvent;
use matrix_sdk::ruma::{OwnedRoomOrAliasId, OwnedUserId};

use crate::i18n::{f, t};
use crate::matrix::session::Session;
use crate::rt;
use crate::ui::{avatar, util, widgets::*, window::Window};

/// Searches the server's user directory; a full Matrix ID is always offered too.
fn search_users(win: &Window, session: &Arc<Session>, entry: &gtk::SearchEntry, list: &gtk::ListBox, on_pick: Rc<dyn Fn(OwnedUserId)>) {
    let (list, client, on_pick) = (list.clone(), session.client.clone(), on_pick.clone());
    let _ = win;
    let generation = Rc::new(std::cell::Cell::new(0u32));
    entry.connect_search_changed(move |e| {
        let q = e.text().trim().to_string();
        let g = generation.get() + 1;
        generation.set(g);
        while let Some(c) = list.first_child() {
            list.remove(&c);
        }
        if q.is_empty() {
            list.set_visible(false);
            return;
        }
        let (list, client, on_pick, generation) = (list.clone(), client.clone(), on_pick.clone(), generation.clone());
        rt::spawn_local(async move {
            let c2 = client.clone();
            let q2 = q.clone();
            let found = rt::run(async move { c2.search_users(&q2, 20).await.map(|r| r.results).unwrap_or_default() }).await;
            if generation.get() != g {
                return;
            }
            let mut ids: Vec<(OwnedUserId, String, Option<matrix_sdk::ruma::OwnedMxcUri>)> = found.into_iter().map(|u| (u.user_id.clone(), u.display_name.unwrap_or_else(|| u.user_id.localpart().to_string()), u.avatar_url)).collect();
            if let Ok(full) = OwnedUserId::try_from(q.as_str()) {
                if !ids.iter().any(|(i, _, _)| *i == full) {
                    ids.insert(0, (full.clone(), full.localpart().to_string(), None));
                }
            }
            if ids.is_empty() {
                list.append(&gtk::Label::builder().label(t("No one found. Try their full Matrix ID.")).css_classes(["dim-label"]).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).justify(gtk::Justification::Center).margin_top(12).margin_bottom(12).margin_start(12).margin_end(12).build());
            }
            for (id, name, av_url) in ids {
                let row = adw::ActionRow::builder().title(gtk::glib::markup_escape_text(&name)).subtitle(id.as_str()).activatable(true).build();
                let av = adw::Avatar::new(36, Some(&name), true);
                avatar::set(&av, &client, av_url);
                row.add_prefix(&av);
                let on_pick = on_pick.clone();
                row.connect_activated(move |_| on_pick(id.clone()));
                list.append(&row);
            }
            list.set_visible(true);
        });
    });
}

/// "Invite people" / "Add people": pick someone by name or Matrix ID.
pub fn pick_user(win: &Window, session: &Arc<Session>, title: &str, _confirm_label: &str, on_pick: impl Fn(OwnedUserId) + 'static) {
    let col = vbox(8);
    col.set_margin_start(12);
    col.set_margin_end(12);
    col.set_margin_bottom(18);
    let entry = gtk::SearchEntry::builder().placeholder_text(t("Name or @user:server")).build();
    entry.update_property(&[gtk::accessible::Property::Label(t("Name or @user:server"))]);
    crate::ui::hint::fits(&entry);
    col.append(&entry);
    let list = gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).visible(false).build();
    col.append(&list);
    let d = sheet(win.widget(), title, &col);
    let d2 = d.clone();
    let on_pick = Rc::new(on_pick);
    search_users(win, session, &entry, &list, Rc::new(move |u| {
        d2.close();
        on_pick(u);
    }));
    entry.grab_focus();
}

/// Opens the direct chat with [uid], creating it (encrypted) when there's none yet.
pub fn start_dm(win: &Window, session: &Arc<Session>, uid: &OwnedUserId, button: Option<&gtk::Button>) {
    if let Some(room) = session.client.get_dm_room(uid) {
        win.open_room_at(room.room_id().as_str(), None);
        return;
    }
    if let Some(b) = button {
        b.set_sensitive(false);
    }
    let (w, client, uid, b) = (win.clone(), session.client.clone(), uid.clone(), button.cloned());
    rt::spawn_local(async move {
        let res = rt::run(async move { crate::matrix::whole::create_dm(&client, &uid).await }).await;
        if let Some(b) = b {
            b.set_sensitive(true);
        }
        match res {
            Ok(room) => w.open_room_at(room.room_id().as_str(), None),
            Err(e) => w.toast(&util::humanize(&e)),
        }
    });
}

/// Joins a room by its address (#room:server) or ID.
pub fn join_by_address(win: &Window) {
    let w = win.clone();
    text_input(win.widget(), t("Join a room"), "", Some("#room:server.org"), t("Join"), false, move |addr| {
        let addr = addr.trim().to_string();
        let Ok(target) = OwnedRoomOrAliasId::try_from(addr.as_str()) else {
            w.toast(t("That isn't a room address"));
            return;
        };
        let Some(session) = w.session() else { return };
        let w2 = w.clone();
        rt::spawn_local(async move {
            let client = session.client.clone();
            let t2 = target.clone();
            let preview = rt::run(async move { client.get_room_preview(&t2, vec![]).await.ok() }).await;
            crate::ui::links::join_dialog(&w2, target, preview, None);
        });
    });
}

pub fn page(win: &Window, session: Arc<Session>) -> adw::NavigationPage {
    let content = column();
    let entry = gtk::SearchEntry::builder().placeholder_text(t("Name or @user:server")).build();
    crate::ui::hint::fits(&entry);
    entry.update_property(&[gtk::accessible::Property::Label(t("Search by name or @user:server"))]);
    content.append(&entry);
    let results = gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).visible(false).build();
    content.append(&results);
    let g = group(None, None);
    {
        let (w, s) = (win.clone(), session.clone());
        g.add(&nav_row(t("Create a room"), Some(t("A group chat for a team, friends or a topic")), Some("system-users-symbolic"), move || w.push(&create_room_page(&w, s.clone()))));
        let w = win.clone();
        g.add(&nav_row(t("Join with an address"), Some(t("#room:server or a room ID")), Some("insert-link-symbolic"), move || join_by_address(&w)));
        let (w, s) = (win.clone(), session.clone());
        g.add(&nav_row(t("Explore public rooms"), Some(t("Browse the room directory")), Some("system-search-symbolic"), move || {
            let (p, _, _) = crate::ui::widgets::page(t("Explore"), &crate::ui::explore::view(&w, s.clone()));
            w.push(&p);
        }));
    }
    content.append(&g);
    content.append(&label(t("Search for someone to start an encrypted direct chat. Use their full Matrix ID (like @alice:matrix.org) if they're on another server."), &["dim-label", "caption"]));
    let (w, s) = (win.clone(), session.clone());
    search_users(win, &session, &entry, &results, Rc::new(move |u| start_dm(&w, &s, &u, None)));
    let (p, _, _) = crate::ui::widgets::page(t("New chat"), &scrolled(&content));
    p
}

fn create_room_page(win: &Window, session: Arc<Session>) -> adw::NavigationPage {
    let content = column();
    let g = group(None, None);
    let name = adw::EntryRow::builder().title(t("Room name")).build();
    crate::ui::hint::fits(&name);
    let topic = adw::EntryRow::builder().title(t("Topic (optional)")).build();
    crate::ui::hint::fits(&topic);
    g.add(&name);
    g.add(&topic);
    content.append(&g);
    let g2 = group(None, None);
    let public = adw::SwitchRow::builder().title(t("Public room")).subtitle(t("Anyone can find and join. Public rooms aren't encrypted.")).build();
    public.set_subtitle_lines(0);
    let alias = adw::EntryRow::builder().title(t("Address")).visible(false).build();
    crate::ui::hint::fits(&alias);
    let e2ee = adw::SwitchRow::builder().title(t("End-to-end encryption")).subtitle(t("Recommended. Can't be turned off later.")).active(true).build();
    e2ee.set_subtitle_lines(0);
    {
        let (alias, e2ee) = (alias.clone(), e2ee.clone());
        public.connect_active_notify(move |p| {
            alias.set_visible(p.is_active());
            e2ee.set_visible(!p.is_active());
        });
    }
    g2.add(&public);
    g2.add(&alias);
    g2.add(&e2ee);
    content.append(&g2);
    let invites: Rc<RefCell<Vec<OwnedUserId>>> = Default::default();
    let g3 = group(Some(t("Invite people")), None);
    let chips = gtk::FlowBox::builder().selection_mode(gtk::SelectionMode::None).build();
    g3.add(&chips);
    let render: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Default::default();
    let do_render: Rc<dyn Fn()> = {
        let (chips, invites, render) = (chips.clone(), invites.clone(), render.clone());
        Rc::new(move || {
            while let Some(c) = chips.first_child() {
                chips.remove(&c);
            }
            for (i, id) in invites.borrow().iter().enumerate() {
                let b = gtk::Button::builder().css_classes(["pill", "small"]).build();
                let c = adw::ButtonContent::builder().label(id.as_str()).icon_name("window-close-symbolic").build();
                b.set_child(Some(&c));
                b.set_tooltip_text(Some(t("Remove")));
                let (invites, render) = (invites.clone(), render.clone());
                b.connect_clicked(move |_| {
                    invites.borrow_mut().remove(i);
                    if let Some(r) = render.borrow().clone() {
                        r();
                    }
                });
                chips.insert(&b, -1);
            }
        })
    };
    render.replace(Some(do_render.clone()));
    // The render closure holds itself (through `render`): let go when the screen closes.
    {
        let render = render.clone();
        crate::ui::release::on_close(&chips, move || drop(render.take()));
    }
    {
        let (w, s, invites, r) = (win.clone(), session.clone(), invites.clone(), do_render.clone());
        let add = flat(t("Add people"), move |_| {
            let (invites, r) = (invites.clone(), r.clone());
            pick_user(&w, &s, t("Add people"), t("Add"), move |u| {
                if !invites.borrow().contains(&u) {
                    invites.borrow_mut().push(u);
                }
                r();
            });
        });
        add.set_halign(gtk::Align::Start);
        g3.add(&add);
    }
    content.append(&g3);
    let (page, header, _) = crate::ui::widgets::page(t("Create room"), &scrolled(&content));
    let create = gtk::Button::builder().label(t("Create")).css_classes(["suggested-action"]).sensitive(false).build();
    header.pack_end(&create);
    {
        let create = create.clone();
        name.connect_changed(move |n| create.set_sensitive(!n.text().trim().is_empty()));
    }
    let w = win.clone();
    create.connect_clicked(move |b| {
        let n = name.text().trim().to_string();
        if n.is_empty() {
            name.grab_focus();
            return;
        }
        let is_public = public.is_active();
        let mut req = CreateRoomRequest::new();
        req.name = Some(n);
        let tp = topic.text().trim().to_string();
        if !tp.is_empty() {
            req.topic = Some(tp);
        }
        req.invite = invites.borrow().clone();
        if is_public {
            req.visibility = Visibility::Public;
            req.preset = Some(RoomPreset::PublicChat);
            let a = alias.text().trim().trim_start_matches('#').split(':').next().unwrap_or("").to_string();
            if !a.is_empty() {
                req.room_alias_name = Some(a);
            }
        } else {
            req.preset = Some(RoomPreset::PrivateChat);
            if e2ee.is_active() {
                let ev = InitialStateEvent::with_empty_state_key(RoomEncryptionEventContent::with_recommended_defaults());
                req.initial_state = vec![ev.to_raw_any()];
            }
        }
        b.set_sensitive(false);
        let (w, b, client) = (w.clone(), b.clone(), session.client.clone());
        rt::spawn_local(async move {
            let res = rt::run(async move { client.create_room(req).await }).await;
            b.set_sensitive(true);
            match res {
                Ok(room) => {
                    w.nav().pop_to_tag("home");
                    w.open_room_at(room.room_id().as_str(), None);
                }
                Err(e) => w.toast(&f("Couldn't create the room: {error}", &[("error", &util::humanize(&e.into()))])),
            }
        });
    });
    page
}
