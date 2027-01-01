// SPDX-License-Identifier: GPL-3.0-only
//! Room and chat info (RoomDetailsScreen.kt): notifications, media and files, favourite and
//! low priority, people and moderation, pinned messages, encryption, the room's name, topic,
//! picture, who can join and read history, its address and link, and Leave. Also someone's
//! profile (UserScreen) and the member list.

use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
use gtk::{gio, glib};
use matrix_sdk::notification_settings::RoomNotificationMode;
use matrix_sdk::ruma::events::room::history_visibility::HistoryVisibility;
use matrix_sdk::ruma::events::room::join_rules::JoinRule;
use matrix_sdk::ruma::{OwnedUserId, UserId};
use matrix_sdk::{Room, RoomMemberships, RoomState};

use super::Ctx;
use crate::i18n::{f, t};
use crate::matrix::{session::Session, whole};
use crate::rt;
use crate::ui::{avatar, util, widgets::*, window::Window};

fn mode_label(m: Option<RoomNotificationMode>) -> &'static str {
    match m {
        None => t("Default"),
        Some(RoomNotificationMode::AllMessages) => t("All messages"),
        Some(RoomNotificationMode::MentionsAndKeywordsOnly) => t("Mentions and keywords"),
        Some(RoomNotificationMode::Mute) => t("Off"),
    }
}

/// The row says what a tap does now.
fn name_ignore(r: &adw::ActionRow, ignored: bool) {
    r.set_title(if ignored { t("Unignore") } else { t("Ignore") });
    r.set_subtitle(if ignored { t("You'll see their messages again.") } else { t("Hide their messages and invites everywhere.") });
}

fn join_rule_label(r: Option<JoinRule>) -> String {
    match r {
        Some(JoinRule::Public) => t("Anyone").into(),
        Some(JoinRule::Invite) => t("Only people who are invited").into(),
        Some(JoinRule::Knock) => t("Ask to join").into(),
        Some(JoinRule::Restricted(_)) | Some(JoinRule::KnockRestricted(_)) => t("Members of a space").into(),
        Some(JoinRule::Private) => t("Only people who are invited").into(),
        _ => t("Unknown").into(),
    }
}

fn history_label(h: HistoryVisibility) -> &'static str {
    match h {
        HistoryVisibility::WorldReadable => t("Anyone"),
        HistoryVisibility::Shared => t("Members (all of the history)"),
        HistoryVisibility::Invited => t("Members since they were invited"),
        HistoryVisibility::Joined => t("Members since they joined"),
        _ => t("Unknown"),
    }
}

fn push(win: &Window, page: &adw::NavigationPage) {
    win.push_of_chat(page);
}

pub fn open(ctx: &Rc<Ctx>) {
    let content = column();
    let (page, _, _) = page(if ctx.is_dm.get() { t("Chat info") } else { t("Room info") }, &scrolled(&content));
    fill(ctx, &content, &page);
    // (Without the focus anywhere on it, the page doesn't hear the Escape key.)
    page.connect_shown(|p| {
        if p.root().is_some_and(|r| r.focus().is_none()) {
            p.child_focus(gtk::DirectionType::TabForward);
        }
    });
    push(&ctx.win, &page);
}

fn fill(ctx: &Rc<Ctx>, content: &gtk::Box, page: &adw::NavigationPage) {
    clear(content);
    let room = ctx.room.clone();
    let name = ctx.name.borrow().clone();
    let perms = ctx.perms.borrow().clone();
    let is_dm = ctx.is_dm.get();

    // Header.
    let head = vbox(6);
    head.set_halign(gtk::Align::Center);
    let av = adw::Avatar::new(96, Some(&name), true);
    avatar::set(&av, &ctx.session.client, room.avatar_url());
    head.append(&av);
    head.append(&para(&name, &["title-2"]));
    if let Some(alias) = room.canonical_alias() {
        head.append(&para(alias.as_str(), &["dim-label", "monospace", "caption"]));
    }
    if let Some(topic) = room.topic().filter(|t| !t.is_empty()) {
        let l = para(&topic, &["dim-label"]);
        l.set_selectable(true);
        head.append(&l);
    }
    let buttons = hbox(8);
    buttons.set_halign(gtk::Align::Center);
    if perms.can_invite && !is_dm {
        let c = ctx.clone();
        buttons.append(&button(t("Invite"), Some("contact-new-symbolic"), move |_| invite(&c)));
    }
    {
        let r = room.clone();
        let c = ctx.clone();
        buttons.append(&button(t("Share"), Some("send-to-symbolic"), move |_| {
            let (r, c) = (r.clone(), c.clone());
            rt::spawn_local(async move {
                if let Ok(l) = rt::run(async move { r.matrix_to_permalink().await }).await {
                    copy(&l.to_string());
                    c.toast(t("Link copied"));
                }
            });
        }));
    }
    head.append(&buttons);
    content.append(&head);

    let g = group(None, None);
    if is_dm {
        let me = ctx.me();
        let other = ctx.members.borrow().keys().find(|u| Some(*u) != me.as_ref()).cloned();
        if let Some(uid) = other {
            let c = ctx.clone();
            let u2 = uid.clone();
            g.add(&nav_row(t("View profile"), Some(uid.as_str()), Some("avatar-default-symbolic"), move || open_user(&c, &u2)));
        }
    }
    // Notifications for this chat.
    let notif = nav_row(t("Notifications"), Some(t("Default")), Some("preferences-system-notifications-symbolic"), || {});
    {
        let (client, rid, n2) = (ctx.session.client.clone(), room.room_id().to_owned(), notif.clone());
        rt::spawn_local(async move {
            let m = rt::run(async move { client.notification_settings().await.get_user_defined_room_notification_mode(&rid).await }).await;
            n2.set_subtitle(mode_label(m));
        });
        let (c, n3) = (ctx.clone(), notif.clone());
        notif.connect_activated(move |_| notification_mode(&c, &n3));
    }
    g.add(&notif);
    {
        let c = ctx.clone();
        g.add(&nav_row(t("Media and files"), Some(t("Photos, videos, files and voice messages shared here")), Some("folder-pictures-symbolic"), move || super::gallery::open(&c)));
    }
    {
        let r = room.clone();
        tag_switch(ctx, &g, t("Favourite"), "emblem-favorite-symbolic", room.is_favourite(), move |on| {
            let r = r.clone();
            async move { r.set_is_favourite(on, None).await }
        });
        let r = room.clone();
        tag_switch(ctx, &g, t("Low priority"), "go-down-symbolic", room.is_low_priority(), move |on| {
            let r = r.clone();
            async move { r.set_is_low_priority(on, None).await }
        });
    }
    if !is_dm {
        let joined = room.joined_members_count();
        let invited = room.invited_members_count();
        let sub = if invited > 0 { f("{joined} joined, {invited} invited", &[("joined", &joined), ("invited", &invited)]) } else { f("{joined} joined", &[("joined", &joined)]) };
        let c = ctx.clone();
        g.add(&nav_row(t("People"), Some(&sub), Some("system-users-symbolic"), move || members_page(&c)));
    }
    let pinned = room.pinned_event_ids().unwrap_or_default();
    if !pinned.is_empty() {
        let c = ctx.clone();
        let p2 = page.clone();
        g.add(&nav_row(t("Pinned messages"), Some(&f("{n} pinned", &[("n", &pinned.len())])), Some("view-pin-symbolic"), move || {
            c.win.close_page(&p2);
            if let Some(last) = c.room.pinned_event_ids().unwrap_or_default().last() {
                c.jump_to(last.as_str());
            }
        }));
    }
    content.append(&g);

    // Security.
    let sec = group(Some(t("Security")), None);
    if ctx.encrypted.get() {
        sec.add(&row(t("Encrypted"), Some(t("Messages here are end-to-end encrypted. Only the people in the chat can read them.")), Some("channel-secure-symbolic")));
    } else {
        let public = room.is_public().unwrap_or(false);
        let r = row(t("Not encrypted"), Some(if public { t("Public rooms aren't encrypted.") } else { t("Turn on encryption so only members can read new messages. This can't be turned off.") }), Some("channel-insecure-symbolic"));
        if !public && perms.can_encrypt {
            r.set_activatable(true);
            let c = ctx.clone();
            let (content2, page2) = (content.clone(), page.clone());
            r.connect_activated(move |_| {
                let (c2, content3, page3) = (c.clone(), content2.clone(), page2.clone());
                confirm(c.win.widget(), t("Turn on encryption?"), t("Once on, encryption can't be turned off. Bots and bridges that don't support encryption may stop working."), t("Turn on"), false, move || {
                    let (c3, content4, page4, room) = (c2.clone(), content3.clone(), page3.clone(), c2.room.clone());
                    rt::spawn_local(async move {
                        match rt::run(async move { room.enable_encryption().await }).await {
                            Ok(()) => {
                                c3.encrypted.set(true);
                                fill(&c3, &content4, &page4);
                            }
                            Err(e) => c3.toast(&util::humanize(&e.into())),
                        }
                    });
                });
            });
        }
        sec.add(&r);
    }
    content.append(&sec);

    // Settings.
    let set = group(Some(t("Settings")), None);
    if perms.can_name && !is_dm {
        let (c, content2, page2) = (ctx.clone(), content.clone(), page.clone());
        set.add(&nav_row(t("Room name"), Some(&name), Some("document-edit-symbolic"), move || {
            let (c2, content3, page3) = (c.clone(), content2.clone(), page2.clone());
            let cur = c.name.borrow().clone();
            text_input(c.win.widget(), t("Room name"), &cur, None, t("Save"), false, move |v| {
                let (c3, content4, page4, room) = (c2.clone(), content3.clone(), page3.clone(), c2.room.clone());
                let v2 = v.trim().to_string();
                rt::spawn_local(async move {
                    let v3 = v2.clone();
                    match rt::run(async move { room.set_name(v3).await }).await {
                        Ok(_) => {
                            c3.name.replace(v2.clone());
                            c3.title.set_title(&v2);
                            fill(&c3, &content4, &page4);
                        }
                        Err(e) => c3.toast(&util::humanize(&e.into())),
                    }
                });
            });
        }));
    }
    if perms.can_topic && !is_dm {
        let topic = room.topic().unwrap_or_default();
        let (c, content2, page2) = (ctx.clone(), content.clone(), page.clone());
        set.add(&nav_row(t("Topic"), Some(if topic.is_empty() { t("Add a topic") } else { &topic }), Some("document-edit-symbolic"), move || {
            let (c2, content3, page3) = (c.clone(), content2.clone(), page2.clone());
            text_input(c.win.widget(), t("Topic"), &c.room.topic().unwrap_or_default(), None, t("Save"), true, move |v| {
                let (c3, content4, page4, room) = (c2.clone(), content3.clone(), page3.clone(), c2.room.clone());
                rt::spawn_local(async move {
                    let v = v.trim().to_string();
                    match rt::run(async move { room.set_room_topic(&v).await }).await {
                        Ok(_) => fill(&c3, &content4, &page4),
                        Err(e) => c3.toast(&util::humanize(&e.into())),
                    }
                });
            });
        }));
    }
    if perms.can_avatar && !is_dm {
        let c = ctx.clone();
        set.add(&nav_row(t("Room picture"), Some(t("Change the room's picture")), Some("insert-image-symbolic"), move || {
            let c2 = c.clone();
            crate::ui::you::pick_picture(&c.win, move |data, mime| {
                let (c3, room) = (c2.clone(), c2.room.clone());
                rt::spawn_local(async move {
                    let res = rt::run(async move {
                        let m: mime::Mime = mime.parse()?;
                        room.upload_avatar(&m, data, None).await?;
                        anyhow::Ok(())
                    })
                    .await;
                    if let Err(e) = res {
                        c3.toast(&util::humanize(&e));
                    }
                });
            });
        }));
    }
    set.add(&row(t("Who can join"), Some(&join_rule_label(room.join_rule())), Some("system-search-symbolic")));
    set.add(&row(t("Who can read history"), Some(history_label(room.history_visibility_or_default())), Some("document-open-recent-symbolic")));
    if let Some(alias) = room.canonical_alias() {
        let (c, a) = (ctx.clone(), alias.to_string());
        set.add(&action_row(t("Address"), Some(&a.clone()), Some("insert-link-symbolic"), move || {
            copy(&a);
            c.toast(t("Copied"));
        }));
    }
    {
        let (c, id) = (ctx.clone(), room.room_id().to_string());
        set.add(&action_row(t("Copy room ID"), Some(&id.clone()), Some("edit-copy-symbolic"), move || {
            copy(&id);
            c.toast(t("Room ID copied"));
        }));
    }
    {
        let (c, r) = (ctx.clone(), room.clone());
        set.add(&action_row(t("Copy link"), None, Some("insert-link-symbolic"), move || {
            let (c, r) = (c.clone(), r.clone());
            rt::spawn_local(async move {
                if let Ok(l) = rt::run(async move { r.matrix_to_permalink().await }).await {
                    copy(&l.to_string());
                    c.toast(t("Link copied"));
                }
            });
        }));
    }
    content.append(&set);

    // Leave.
    let lg = group(None, None);
    let public = room.is_public().unwrap_or(false);
    let (c, p2) = (ctx.clone(), page.clone());
    lg.add(&danger_row(if is_dm { t("Leave chat") } else { t("Leave room") }, None, "application-exit-symbolic", move || {
        let (c2, p3) = (c.clone(), p2.clone());
        confirm(c.win.widget(), t("Leave?"), if public { t("You can rejoin later.") } else { t("If this room is private you'll need a new invite to come back.") }, t("Leave"), true, move || {
            let (c3, room) = (c2.clone(), c2.room.clone());
            let _ = &p3;
            rt::spawn_local(async move {
                match rt::run(async move { crate::matrix::whole::leave(&room).await }).await {
                    Ok(()) => {
                        c3.win.nav().pop_to_tag("home");
                        if let Some(p) = c3.win.pane() {
                            p.replace(&[crate::ui::home::empty_pane()]);
                        }
                    }
                    Err(e) => c3.toast(&util::humanize(&e)),
                }
            });
        });
    }));
    content.append(&lg);
}

/// This chat's notifications: Default (match my settings), All messages, Mentions and keywords only, Off.
fn notification_mode(ctx: &Rc<Ctx>, row: &adw::ActionRow) {
    let list = gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).margin_start(12).margin_end(12).margin_bottom(18).build();
    let options: [(Option<RoomNotificationMode>, &str); 4] = [
        (None, t("Default (match my settings)")),
        (Some(RoomNotificationMode::AllMessages), t("All messages")),
        (Some(RoomNotificationMode::MentionsAndKeywordsOnly), t("Mentions and keywords only")),
        (Some(RoomNotificationMode::Mute), t("Off")),
    ];
    let (d, _) = sheet_h(ctx.win.widget(), t("Notifications"), &list);
    let mut group: Option<gtk::CheckButton> = None;
    let current = row.subtitle().map(|s| s.to_string()).unwrap_or_default();
    for (mode, text) in options {
        let r = adw::ActionRow::builder().title(text).activatable(true).build();
        let check = gtk::CheckButton::new();
        if let Some(g) = &group {
            check.set_group(Some(g));
        } else {
            group = Some(check.clone());
        }
        check.set_active(mode_label(mode) == current);
        r.add_prefix(&check);
        r.set_activatable_widget(Some(&check));
        let (c, row2, d2) = (ctx.clone(), row.clone(), d.clone());
        check.connect_toggled(move |b| {
            if !b.is_active() {
                return;
            }
            row2.set_subtitle(mode_label(mode));
            let (client, rid, c2, row3) = (c.session.client.clone(), c.room.room_id().to_owned(), c.clone(), row2.clone());
            rt::spawn_local(async move {
                let (client2, rid2) = (client.clone(), rid.clone());
                let res = rt::run(async move {
                    let ns = client.notification_settings().await;
                    match mode {
                        Some(m) => ns.set_room_notification_mode(&rid, m).await,
                        None => ns.delete_user_defined_room_rules(&rid).await,
                    }
                })
                .await;
                if let Err(e) = res {
                    c2.toast(&crate::ui::util::humanize(&anyhow::Error::from(e)));
                    // Not taken: the row shows again what applies.
                    row3.set_subtitle(mode_label(rt::run(async move { client2.notification_settings().await.get_user_defined_room_notification_mode(&rid2).await }).await));
                }
            });
            d2.close();
        });
        list.append(&r);
    }
}

/// "Invite people": search by name or type a full Matrix ID.
pub fn invite(ctx: &Rc<Ctx>) {
    let c = ctx.clone();
    crate::ui::new_chat::pick_user(&ctx.win, &ctx.session, t("Invite people"), t("Invite"), move |uid| {
        let (c2, room) = (c.clone(), c.room.clone());
        rt::spawn_local(async move {
            let u2 = uid.clone();
            match rt::run(async move { room.invite_user_by_id(&u2).await }).await {
                Ok(()) => c2.toast(&f("Invited {name}", &[("name", &uid)])),
                Err(e) => c2.toast(&util::humanize(&e.into())),
            }
        });
    });
}

pub fn members_page(ctx: &Rc<Ctx>) {
    let content = column();
    let search = gtk::SearchEntry::builder().placeholder_text(t("Search people")).build();
    search.update_property(&[gtk::accessible::Property::Label(t("Search people"))]);
    crate::ui::hint::fits(&search);
    content.append(&search);
    let lists = vbox(12);
    content.append(&lists);
    let (page, header, _) = page(t("People"), &scrolled(&content));
    if ctx.perms.borrow().can_invite {
        let b = gtk::Button::builder().icon_name("contact-new-symbolic").tooltip_text(t("Invite")).build();
        let c = ctx.clone();
        b.connect_clicked(move |_| invite(&c));
        header.pack_end(&b);
    }
    let all: Rc<std::cell::RefCell<Vec<matrix_sdk::room::RoomMember>>> = Default::default();
    let render = {
        let (all, lists, search, ctx) = (all.clone(), lists.clone(), search.clone(), ctx.clone());
        Rc::new(move || {
            clear(&lists);
            let q = search.text().to_lowercase();
            use matrix_sdk::ruma::events::room::member::MembershipState as M;
            for (state, title) in [(M::Join, t("Joined")), (M::Invite, t("Invited")), (M::Knock, t("Asking to join")), (M::Ban, t("Banned"))] {
                let mut ms: Vec<_> = all.borrow().iter().filter(|m| *m.membership() == state).filter(|m| q.is_empty() || m.name().to_lowercase().contains(&q) || m.user_id().as_str().contains(&q)).cloned().collect();
                if ms.is_empty() {
                    continue;
                }
                ms.sort_by_key(|m| (std::cmp::Reverse(m.normalized_power_level()), m.name().to_lowercase()));
                let g = group(Some(&format!("{title} · {}", ms.len())), None);
                for m in ms.into_iter().take(500) {
                    let name = m.name().to_string();
                    let level = match m.normalized_power_level() {
                        matrix_sdk::ruma::events::room::power_levels::UserPowerLevel::Infinite => Some(t("Owner")),
                        matrix_sdk::ruma::events::room::power_levels::UserPowerLevel::Int(i) if i64::from(i) >= 100 => Some(t("Admin")),
                        matrix_sdk::ruma::events::room::power_levels::UserPowerLevel::Int(i) if i64::from(i) >= 50 => Some(t("Moderator")),
                        _ => None,
                    };
                    let r = row(&name, Some(m.user_id().as_str()), None);
                    let av = adw::Avatar::new(36, Some(&name), true);
                    avatar::set(&av, &ctx.session.client, m.avatar_url().map(|a| a.to_owned()));
                    r.add_prefix(&av);
                    if let Some(l) = level {
                        r.add_suffix(&gtk::Label::builder().label(l).css_classes(["caption", "dim-label"]).build());
                    }
                    r.set_activatable(true);
                    let (c, uid) = (ctx.clone(), m.user_id().to_owned());
                    r.connect_activated(move |_| open_user(&c, &uid));
                    g.add(&r);
                }
                lists.append(&g);
            }
        })
    };
    {
        let r = render.clone();
        search.connect_search_changed(move |_| r());
    }
    let room = ctx.room.clone();
    rt::spawn_local(async move {
        let ms = rt::run(async move { room.members(RoomMemberships::all()).await.unwrap_or_default() }).await;
        all.replace(ms);
        render();
    });
    push(&ctx.win, &page);
}

/// Someone's profile in a chat: message them, verify, ignore, or moderate them here.
pub fn open_user(ctx: &Rc<Ctx>, uid: &OwnedUserId) {
    user_page(&ctx.win, ctx.session.clone(), uid.clone(), Some(ctx.clone()));
}

/// Someone's profile (also your own, "How others see you").
pub fn user_page(win: &Window, session: Arc<Session>, uid: OwnedUserId, ctx: Option<Rc<Ctx>>) {
    let content = column();
    let (page, _, _) = page(t("Profile"), &scrolled(&content));
    let head = vbox(6);
    head.set_halign(gtk::Align::Center);
    let member = ctx.as_ref().map(|c| c.member(&uid));
    let name0 = member.as_ref().map(|m| m.name.clone()).unwrap_or_else(|| uid.localpart().to_string());
    let av = adw::Avatar::new(96, Some(&name0), true);
    avatar::set(&av, &session.client, member.as_ref().and_then(|m| m.avatar.clone()));
    head.append(&av);
    let name_l = para(&name0, &["title-2"]);
    head.append(&name_l);
    let id_l = para(uid.as_str(), &["dim-label", "monospace", "caption"]);
    id_l.set_selectable(true);
    head.append(&id_l);
    let verified_l = para(t("Verified"), &["accent"]);
    verified_l.set_visible(false);
    head.append(&verified_l);
    content.append(&head);
    {
        let (client, u2, av, name_l) = (session.client.clone(), uid.clone(), av.clone(), name_l.clone());
        let c3 = client.clone();
        rt::spawn_local(async move {
            let p = rt::run(async move { client.account().fetch_user_profile_of(&u2).await.ok() }).await;
            if let Some(p) = p {
                if let Some(n) = p.get_static::<matrix_sdk::ruma::profile::DisplayName>().ok().flatten() {
                    name_l.set_label(&n);
                    av.set_text(Some(&n));
                }
                avatar::set(&av, &c3, p.get_static::<matrix_sdk::ruma::profile::AvatarUrl>().ok().flatten());
            }
        });
    }
    let me = session.client.user_id().map(|u| u.to_owned());
    let is_me = me.as_ref() == Some(&uid);
    let g = group(None, None);
    if !is_me {
        let msg = pill(t("Send message"), true, {
            let (w, s, u) = (win.clone(), session.clone(), uid.clone());
            move |b| crate::ui::new_chat::start_dm(&w, &s, &u, Some(b))
        });
        msg.set_halign(gtk::Align::Center);
        content.append(&msg);
        {
            let (client, u2, v) = (session.client.clone(), uid.clone(), verified_l.clone());
            rt::spawn_local(async move {
                let ok = rt::run(async move { client.encryption().get_user_identity(&u2).await.ok().flatten().is_some_and(|i| i.is_verified()) }).await;
                v.set_visible(ok);
            });
        }
        let (w, s, u) = (win.clone(), session.clone(), uid.clone());
        g.add(&nav_row(&f("Verify {name}", &[("name", &name0)]), Some(t("Compare emojis to make sure you're talking to the right person.")), Some("security-high-symbolic"), move || crate::ui::security::verify_user(&w, s.clone(), u.clone())));
    }
    {
        let (w, u) = (win.clone(), uid.to_string());
        g.add(&action_row(t("Copy Matrix ID"), Some(&u.clone()), Some("edit-copy-symbolic"), move || {
            copy(&u);
            w.toast(t("Copied"));
        }));
        let (w, u) = (win.clone(), uid.clone());
        g.add(&action_row(t("Share profile link"), None, Some("send-to-symbolic"), move || {
            copy(&format!("https://matrix.to/#/{u}"));
            w.toast(t("Link copied"));
        }));
    }
    if !is_me {
        let (w, s, u) = (win.clone(), session.clone(), uid.clone());
        let r = row(t("Ignore"), Some(t("Hide their messages and invites everywhere.")), Some("action-unavailable-symbolic"));
        r.set_activatable(true);
        let ignored_cell = Rc::new(std::cell::Cell::new(false));
        {
            let (client, u2, r2, ic) = (session.client.clone(), uid.clone(), r.clone(), ignored_cell.clone());
            rt::spawn_local(async move {
                let ig = rt::run(async move { whole::ignored(&client).await }).await.is_ok_and(|l| l.iter().any(|x| x == u2.as_str()));
                ic.set(ig);
                name_ignore(&r2, ig);
            });
        }
        r.connect_activated(move |r| {
            let ignored = ignored_cell.get();
            let (w, s, u, r, ic) = (w.clone(), s.clone(), u.clone(), r.clone(), ignored_cell.clone());
            rt::spawn_local(async move {
                let u2 = u.clone();
                let client = s.client.clone();
                let res = rt::run(async move { whole::ignore(&client, &u2, !ignored).await }).await;
                match res {
                    Ok(()) => {
                        ic.set(!ignored);
                        name_ignore(&r, !ignored);
                        w.toast(if ignored { t("You'll see their messages again.") } else { t("Ignored") });
                    }
                    Err(e) => w.toast(&util::humanize(&e)),
                }
            });
        });
        g.add(&r);
    }
    content.append(&g);
    // Moderation in the room you came from.
    if let (Some(c), false) = (ctx, is_me) {
        let perms = c.perms.borrow().clone();
        if perms.can_kick || perms.can_ban {
            let mg = group(Some(t("In this room")), None);
            for (action, title, can) in [("kick", t("Remove from room"), perms.can_kick), ("ban", t("Ban from room"), perms.can_ban)] {
                if !can {
                    continue;
                }
                let (c2, u, p) = (c.clone(), uid.clone(), page.clone());
                mg.add(&danger_row(title, None, if action == "kick" { "list-remove-symbolic" } else { "action-unavailable-symbolic" }, move || {
                    let (c3, u2, p2) = (c2.clone(), u.clone(), p.clone());
                    text_input(c2.win.widget(), title, "", Some(t("Reason (optional)")), if action == "kick" { t("Remove") } else { t("Ban") }, false, move |reason| {
                        let (c4, u3, room, p3) = (c3.clone(), u2.clone(), c3.room.clone(), p2.clone());
                        rt::spawn_local(async move {
                            let reason = Some(reason.trim().to_string()).filter(|r| !r.is_empty());
                            let res = rt::run(async move {
                                if action == "kick" { room.kick_user(&u3, reason.as_deref()).await } else { room.ban_user(&u3, reason.as_deref()).await }
                            })
                            .await;
                            match res {
                                Ok(()) => c4.win.close_page(&p3),
                                Err(e) => c4.toast(&util::humanize(&e.into())),
                            }
                        });
                    });
                }));
            }
            // A banned person can be let back in.
            let banned = c.room.clone();
            let (c5, u5) = (c.clone(), uid.clone());
            let mg2 = mg.clone();
            rt::spawn_local(async move {
                let u6 = u5.clone();
                let is_banned = rt::run(async move { banned.get_member_no_sync(&u6).await.ok().flatten().is_some_and(|m| *m.membership() == matrix_sdk::ruma::events::room::member::MembershipState::Ban) }).await;
                if is_banned && c5.perms.borrow().can_ban {
                    let (c6, u7) = (c5.clone(), u5.clone());
                    mg2.add(&action_row(t("Unban"), None, Some("object-select-symbolic"), move || {
                        let (c7, u8, room) = (c6.clone(), u7.clone(), c6.room.clone());
                        rt::spawn_local(async move {
                            if let Err(e) = rt::run(async move { room.unban_user(&u8, None).await }).await {
                                c7.toast(&util::humanize(&e.into()));
                            }
                        });
                    }));
                }
            });
            content.append(&mg);
        }
    }
    push(win, &page);
}

/// For pages without a chat open (You page, links): someone's profile.
pub fn open_user_global(win: &Window, session: Arc<Session>, uid: &UserId) {
    user_page(win, session, uid.to_owned(), None);
}

#[allow(dead_code)]
fn _room_state(r: &Room) -> RoomState {
    r.state()
}
#[allow(dead_code)]
fn _g(_: gio::Cancellable, _: glib::Bytes) {}

/// Favourite and Low priority: a switch the server has to agree with. If it doesn't, it goes back.
fn tag_switch<F>(ctx: &Rc<Ctx>, g: &adw::PreferencesGroup, title: &str, icon: &str, active: bool, save: impl Fn(bool) -> F + 'static)
where
    F: std::future::Future<Output = matrix_sdk::Result<()>> + Send + 'static,
{
    let row: Rc<std::cell::OnceCell<glib::WeakRef<adw::SwitchRow>>> = Rc::default();
    let (c, r2) = (ctx.clone(), row.clone());
    let r = switch_row(title, None, Some(icon), active, move |on| {
        let (work, c, r2) = (save(on), c.clone(), r2.clone());
        rt::spawn_local(async move {
            if let Err(e) = rt::run(work).await {
                if let Some(r) = r2.get().and_then(|r| r.upgrade()).filter(|r| r.is_active() == on) {
                    set_quietly(&r, !on);
                }
                // (A refusal here has nothing to do with the password, which the usual text would say.)
                c.toast(&match e.as_client_api_error() {
                    Some(_) => t("Something went wrong").to_string(),
                    None => util::humanize(&e.into()),
                });
            }
        });
    });
    let _ = row.set(r.downgrade());
    g.add(&r);
}
