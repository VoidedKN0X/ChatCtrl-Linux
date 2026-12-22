// SPDX-License-Identifier: GPL-3.0-only
//! Spaces (SpacesSheet.kt, Spaces.kt): pick a space to show only its chats in the chat list
//! ("All chats" clears it), and look inside a space to open the rooms you're in and join the
//! ones you're not. Also making a space ("New space") and managing one you're in: its name,
//! topic and picture, inviting people, the chats in it, and leaving it.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
use matrix_sdk::ruma::events::space::parent::SpaceParentEventContent;
use matrix_sdk::ruma::{OwnedRoomId, RoomId};
use matrix_sdk::{Client, Room, RoomState};

use crate::i18n::{f, plural, t};
use crate::matrix::session::Session;
use crate::matrix::spaces::{self as logic, SpacePerms};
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
    let none = label(t("You're not in any space yet."), &["dim-label"]);
    none.set_visible(false);
    col.append(&none);
    let make = gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).build();
    {
        let (w, s, d) = (win.clone(), session.clone(), d.clone());
        make.append(&nav_row(t("New space"), Some(t("Group chats together, for a team, a family or a topic")), Some("list-add-symbolic"), move || {
            d.close();
            w.push(&create_page(&w, s.clone()));
        }));
    }
    col.append(&make);
    let (w, s) = (win.clone(), session.clone());
    let d0 = d.clone();
    rt::spawn_local(async move {
        let s2 = s.clone();
        let filters = rt::run(async move { s2.spaces().await.space_filters().await }).await;
        loading.set_visible(false);
        none.set_visible(filters.is_empty());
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
        refit(&d0);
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
    let d = crate::ui::widgets::sheet(win.widget(), name, &col);
    // "Manage space" comes first: under a long list it would be out of sight.
    if let Some(room) = session.client.get_room(&space).filter(|r| r.state() == RoomState::Joined) {
        let lb2 = gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).build();
        let (w, s, d) = (win.clone(), session.clone(), d.clone());
        lb2.append(&nav_row(t("Manage space"), Some(t("Name, picture, people, chats and leaving")), Some("document-edit-symbolic"), move || {
            d.close();
            manage(&w, &s, room.clone());
        }));
        col.append(&lb2);
    }
    col.append(&loading);
    col.append(&lb);
    col.append(&label(t("Tap a room you're in to open it, or a space you're in to look inside. Join adds a room to your chats."), &["dim-label", "caption"]));
    let (w, s) = (win.clone(), session.clone());
    let d0 = d.clone();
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
            col.insert_child_after(&label(t("This space has no rooms yet."), &["dim-label"]), Some(&loading));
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
        refit(&d0);
    });
}

/// "New space": a name, an optional topic, and who can join.
fn create_page(win: &Window, session: Arc<Session>) -> adw::NavigationPage {
    let content = column();
    let g = group(None, None);
    let name = adw::EntryRow::builder().title(t("Space name")).build();
    let topic = adw::EntryRow::builder().title(t("Topic (optional)")).build();
    g.add(&name);
    g.add(&topic);
    content.append(&g);
    let g2 = group(None, Some(t("A space groups chats. You add chats to it afterwards; only its admins and moderators can do that. Spaces aren't encrypted, the chats in them can be.")));
    let public = adw::SwitchRow::builder().title(t("Public space")).subtitle(t("Anyone who has its link can join. Off: only people who are invited.")).build();
    public.set_subtitle_lines(0);
    g2.add(&public);
    content.append(&g2);
    let (page, header, _) = crate::ui::widgets::page(t("New space"), &scrolled(&content));
    let create = gtk::Button::builder().label(t("Create")).css_classes(["suggested-action"]).build();
    header.pack_end(&create);
    let (w, p) = (win.clone(), page.clone());
    create.connect_clicked(move |b| {
        let Some(req) = logic::create_request(&name.text(), &topic.text(), public.is_active()) else {
            name.grab_focus();
            return;
        };
        b.set_sensitive(false);
        let (w, b, s, p) = (w.clone(), b.clone(), session.clone(), p.clone());
        rt::spawn_local(async move {
            let client = s.client.clone();
            let res = rt::run(async move { client.create_room(req).await }).await;
            b.set_sensitive(true);
            match res {
                Ok(room) => {
                    w.close_page(&p);
                    manage(&w, &s, room);
                }
                Err(e) => w.toast(&f("Couldn't create the space: {error}", &[("error", &util::humanize(&e.into()))])),
            }
        });
    });
    page
}

/// A chat (or a space) directly inside a space.
struct Child {
    id: OwnedRoomId,
    name: String,
    avatar: Option<matrix_sdk::ruma::OwnedMxcUri>,
    is_space: bool,
}

/// The "Manage space" page of a space you're in.
#[derive(Clone)]
struct Manage {
    win: Window,
    session: Arc<Session>,
    room: Room,
    content: gtk::Box,
    page: adw::NavigationPage,
    /// The name and topic just saved here (the server's copy arrives a moment later).
    name: Rc<RefCell<Option<String>>>,
    topic: Rc<RefCell<Option<String>>>,
}

/// Opens "Manage space": what you may change is shown, the rest is left out.
pub fn manage(win: &Window, session: &Arc<Session>, room: Room) {
    let content = column();
    let (page, _, _) = page(t("Manage space"), &scrolled(&content));
    win.push(&page);
    Manage { win: win.clone(), session: session.clone(), room, content, page, name: Default::default(), topic: Default::default() }.load();
}

/// What you may do in [room]. Right after making a space its power levels may not have arrived yet.
async fn load_perms(room: &Room) -> SpacePerms {
    let Some(me) = room.client().user_id().map(|u| u.to_owned()) else { return SpacePerms::default() };
    for _ in 0..6 {
        if let Ok(levels) = room.power_levels().await {
            return logic::perms(&levels, &me);
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
    logic::perms(&room.power_levels_or_default().await, &me)
}

/// Puts [chat] in [space]; true when the chat also got the space as its own (you may not always set that).
async fn add_chat(client: &Client, space: &Room, chat: &Room) -> anyhow::Result<bool> {
    let me = client.user_id().ok_or_else(|| anyhow::anyhow!("not signed in"))?.to_owned();
    let server = me.server_name();
    space.send_state_event_raw("m.space.child", chat.room_id().as_str(), logic::child_content(server)).await?;
    let may = chat.power_levels().await.is_ok_and(|l| logic::may_set_parent(&l, &me));
    Ok(may && chat.send_state_event_raw("m.space.parent", space.room_id().as_str(), logic::parent_content(server)).await.is_ok())
}

/// Takes [child] out of [space], on both sides where you may.
async fn remove_chat(client: &Client, space: &Room, child: &RoomId) -> anyhow::Result<()> {
    space.send_state_event_raw("m.space.child", child.as_str(), logic::removed_content()).await?;
    let (Some(chat), Some(me)) = (client.get_room(child), client.user_id()) else { return Ok(()) };
    let may = chat.power_levels().await.is_ok_and(|l| logic::may_set_parent(&l, me));
    if may && matches!(chat.get_state_event_static_for_key::<SpaceParentEventContent, _>(space.room_id()).await, Ok(Some(_))) {
        let _ = chat.send_state_event_raw("m.space.parent", space.room_id().as_str(), logic::removed_content()).await;
    }
    Ok(())
}

impl Manage {
    fn load(&self) {
        clear(&self.content);
        self.content.append(&spinner());
        let m = self.clone();
        rt::spawn_local(async move {
            let (room, s) = (m.room.clone(), m.session.clone());
            let (perms, children) = rt::run(async move {
                let perms = load_perms(&room).await;
                let list = s.spaces().await.space_room_list(room.room_id().to_owned()).await;
                let _ = list.paginate().await;
                let _ = list.paginate().await;
                let children: Vec<Child> = list.rooms().await.into_iter().map(|r| Child { is_space: r.room_type.as_ref().is_some_and(|t| t.to_string() == "m.space"), id: r.room_id, name: r.display_name, avatar: r.avatar_url }).collect();
                (perms, children)
            })
            .await;
            m.fill(perms, children);
        });
    }

    fn toast_err(&self, e: anyhow::Error) {
        self.win.toast(&util::humanize(&e));
    }

    fn fill(&self, perms: SpacePerms, children: Vec<Child>) {
        let content = &self.content;
        clear(content);
        let room = &self.room;
        let name = self.name.borrow().clone().or_else(|| room.name()).or_else(|| room.cached_display_name().map(|n| n.to_string())).unwrap_or_else(|| room.room_id().to_string());
        let topic = self.topic.borrow().clone().or_else(|| room.topic()).unwrap_or_default();

        let head = vbox(6);
        head.set_halign(gtk::Align::Center);
        let av = adw::Avatar::new(96, Some(&name), true);
        avatar::set(&av, &self.session.client, room.avatar_url());
        head.append(&av);
        head.append(&para(&name, &["title-2"]));
        if !topic.is_empty() {
            head.append(&para(&topic, &["dim-label"]));
        }
        content.append(&head);
        if !perms.any() {
            content.append(&para(t("Only this space's admins and moderators can change it."), &["dim-label", "caption"]));
        }

        if perms.name || perms.topic || perms.picture || perms.invite {
            let set = group(Some(t("Settings")), None);
            if perms.name {
                let (m, cur) = (self.clone(), name.clone());
                set.add(&nav_row(t("Space name"), Some(&name), Some("document-edit-symbolic"), move || {
                    let m2 = m.clone();
                    text_input(m.win.widget(), t("Space name"), &cur, None, t("Save"), false, move |v| {
                        let v = v.trim().to_string();
                        if v.is_empty() {
                            return;
                        }
                        let (m3, room) = (m2.clone(), m2.room.clone());
                        rt::spawn_local(async move {
                            let v2 = v.clone();
                            match rt::run(async move { room.set_name(v2).await }).await {
                                Ok(_) => {
                                    m3.name.replace(Some(v));
                                    m3.load();
                                }
                                Err(e) => m3.toast_err(e.into()),
                            }
                        });
                    });
                }));
            }
            if perms.topic {
                let (m, cur) = (self.clone(), topic.clone());
                set.add(&nav_row(t("Topic"), Some(if topic.is_empty() { t("Add a topic") } else { &topic }), Some("document-edit-symbolic"), move || {
                    let m2 = m.clone();
                    text_input(m.win.widget(), t("Topic"), &cur, None, t("Save"), true, move |v| {
                        let (m3, room) = (m2.clone(), m2.room.clone());
                        rt::spawn_local(async move {
                            let v = v.trim().to_string();
                            let v2 = v.clone();
                            match rt::run(async move { room.set_room_topic(&v2).await }).await {
                                Ok(_) => {
                                    m3.topic.replace(Some(v));
                                    m3.load();
                                }
                                Err(e) => m3.toast_err(e.into()),
                            }
                        });
                    });
                }));
            }
            if perms.picture {
                let m = self.clone();
                set.add(&nav_row(t("Space picture"), Some(t("Change the space's picture")), Some("insert-image-symbolic"), move || {
                    let m2 = m.clone();
                    crate::ui::you::pick_picture(&m.win, move |data, mime| {
                        let (m3, room) = (m2.clone(), m2.room.clone());
                        rt::spawn_local(async move {
                            let res = rt::run(async move {
                                let mt: mime::Mime = mime.parse()?;
                                room.upload_avatar(&mt, data, None).await?;
                                anyhow::Ok(())
                            })
                            .await;
                            match res {
                                Ok(()) => m3.load(),
                                Err(e) => m3.toast_err(e),
                            }
                        });
                    });
                }));
            }
            if perms.invite {
                let m = self.clone();
                set.add(&nav_row(t("Invite people"), Some(t("Ask someone to join this space")), Some("contact-new-symbolic"), move || {
                    let m2 = m.clone();
                    crate::ui::new_chat::pick_user(&m.win, &m.session, t("Invite people"), t("Invite"), move |uid| {
                        let (m3, room) = (m2.clone(), m2.room.clone());
                        rt::spawn_local(async move {
                            let u2 = uid.clone();
                            match rt::run(async move { room.invite_user_by_id(&u2).await }).await {
                                Ok(()) => m3.win.toast(&f("Invited {name}", &[("name", &uid)])),
                                Err(e) => m3.toast_err(e.into()),
                            }
                        });
                    });
                }));
            }
            content.append(&set);
        }

        let chats = group(Some(t("In this space")), None);
        if children.is_empty() {
            chats.add(&row(t("This space has no rooms yet."), None, None));
        }
        let ids: Rc<Vec<OwnedRoomId>> = Rc::new(children.iter().map(|c| c.id.clone()).collect());
        for c in children {
            let r = row(&c.name, if c.is_space { Some(t("Space")) } else { None }, None);
            let av = adw::Avatar::new(36, Some(&c.name), true);
            avatar::set(&av, &self.session.client, c.avatar.clone());
            r.add_prefix(&av);
            if perms.chats {
                let b = gtk::Button::builder().icon_name("list-remove-symbolic").css_classes(["flat", "circular"]).valign(gtk::Align::Center).tooltip_text(t("Remove from this space")).build();
                let (m, id, cname) = (self.clone(), c.id.clone(), c.name.clone());
                b.connect_clicked(move |_| {
                    let (m2, id) = (m.clone(), id.clone());
                    confirm(m.win.widget(), &f("Remove {name} from this space?", &[("name", &cname)]), t("The chat itself stays as it is, with its people and messages. It just isn't listed in this space any more."), t("Remove"), true, move || {
                        let (m3, id, room, client) = (m2.clone(), id.clone(), m2.room.clone(), m2.session.client.clone());
                        rt::spawn_local(async move {
                            match rt::run(async move { remove_chat(&client, &room, &id).await }).await {
                                Ok(()) => m3.load(),
                                Err(e) => m3.toast_err(e),
                            }
                        });
                    });
                });
                r.add_suffix(&b);
            }
            chats.add(&r);
        }
        if perms.chats {
            let m = self.clone();
            chats.add(&nav_row(t("Add a chat"), Some(t("Put one of your chats in this space")), Some("list-add-symbolic"), move || {
                let (m2, ids) = (m.clone(), ids.clone());
                crate::ui::picker::pick_chat_where(&m.win, &m.session, t("Add a chat"), move |r| !ids.iter().any(|i| i == r.room_id()), move |chat| {
                    let (m3, room, client) = (m2.clone(), m2.room.clone(), m2.session.client.clone());
                    rt::spawn_local(async move {
                        match rt::run(async move { add_chat(&client, &room, &chat).await }).await {
                            Ok(_) => m3.load(),
                            Err(e) => m3.toast_err(e),
                        }
                    });
                });
            }));
        }
        content.append(&chats);

        let lg = group(None, None);
        let m = self.clone();
        lg.add(&danger_row(t("Leave space"), None, "application-exit-symbolic", move || {
            let m2 = m.clone();
            confirm(m.win.widget(), t("Leave this space?"), t("You stay in its chats. If the space is private you'll need a new invite to come back."), t("Leave"), true, move || {
                let (m3, room) = (m2.clone(), m2.room.clone());
                rt::spawn_local(async move {
                    match rt::run(async move { room.leave().await }).await {
                        Ok(()) => {
                            m3.win.close_page(&m3.page);
                            m3.win.toast(t("You left the space"));
                        }
                        Err(e) => m3.toast_err(e.into()),
                    }
                });
            });
        }));
        content.append(&lg);
    }
}
