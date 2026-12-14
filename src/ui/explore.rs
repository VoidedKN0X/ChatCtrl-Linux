// SPDX-License-Identifier: GPL-3.0-only
//! The Explore tab: search public rooms on your server (or another) and join them.

use std::sync::Arc;

use adw::prelude::*;
use matrix_sdk::ruma::api::client::directory::get_public_rooms_filtered::v3::Request;
use matrix_sdk::ruma::directory::{Filter, PublicRoomsChunk};
use matrix_sdk::ruma::{OwnedRoomOrAliasId, OwnedServerName};

use crate::matrix::session::Session;
use crate::rt;
use crate::ui::{avatar, util, widgets::GUTTER, window::Window};

pub fn view(win: &Window, session: Arc<Session>) -> gtk::Widget {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let search = gtk::SearchEntry::builder().placeholder_text(crate::i18n::t("Search rooms")).margin_start(GUTTER).margin_end(GUTTER).margin_top(6).build();
    let server = gtk::Entry::builder().placeholder_text(crate::i18n::t("Server (blank for yours), e.g. matrix.org")).margin_start(GUTTER).margin_end(GUTTER).margin_top(6).build();
    let results = gtk::ListBox::builder().css_classes(["boxed-list"]).margin_start(GUTTER).margin_end(GUTTER).margin_top(12).margin_bottom(88).selection_mode(gtk::SelectionMode::None).build();
    let empty = adw::StatusPage::builder()
        .icon_name("system-search-symbolic")
        .title(crate::i18n::t("Explore public rooms"))
        .description(crate::i18n::t("Search for rooms to join."))
        .build();
    let stack = gtk::Stack::new();
    stack.add_named(&empty, Some("empty"));
    let scrolled = gtk::ScrolledWindow::builder().child(&results).vexpand(true).build();
    stack.add_named(&scrolled, Some("results"));
    stack.set_vexpand(true);
    root.append(&search);
    root.append(&server);
    root.append(&stack);

    let run = {
        let (win, session, results, stack, empty, search, server) =
            (win.clone(), session.clone(), results.clone(), stack.clone(), empty.clone(), search.clone(), server.clone());
        move || {
            let term = search.text().trim().to_string();
            let srv = server.text().trim().to_string();
            let client = session.client.clone();
            let (win, session, results, stack, empty) = (win.clone(), session.clone(), results.clone(), stack.clone(), empty.clone());
            rt::spawn_local(async move {
                let res = rt::run(async move {
                    let mut req = Request::new();
                    let mut filter = Filter::new();
                    if !term.is_empty() {
                        filter.generic_search_term = Some(term);
                    }
                    req.filter = filter;
                    req.limit = Some(30u32.into());
                    if !srv.is_empty() {
                        req.server = Some(OwnedServerName::try_from(srv)?);
                    }
                    Ok::<_, anyhow::Error>(client.public_rooms_filtered(req).await?.chunk)
                })
                .await;
                while let Some(c) = results.first_child() {
                    results.remove(&c);
                }
                match res {
                    Ok(chunk) if !chunk.is_empty() => {
                        for r in chunk {
                            results.append(&result_row(&win, &session, r));
                        }
                        stack.set_visible_child_name("results");
                    }
                    Ok(_) => {
                        empty.set_title(crate::i18n::t("No rooms found"));
                        empty.set_description(Some(crate::i18n::t("Try another search, or look on another server such as matrix.org.")));
                        stack.set_visible_child_name("empty");
                    }
                    Err(e) => win.toast(&util::humanize(&e)),
                }
            });
        }
    };
    {
        let run = run.clone();
        search.connect_activate(move |_| run());
    }
    server.connect_activate(move |_| run());
    root.upcast()
}

fn result_row(win: &Window, session: &Arc<Session>, r: PublicRoomsChunk) -> adw::ActionRow {
    let name = r.name.clone().or_else(|| r.canonical_alias.as_ref().map(|a| a.to_string())).unwrap_or_else(|| r.room_id.to_string());
    let row = adw::ActionRow::builder()
        .title(glib_escape(&name))
        .subtitle(glib_escape(&crate::i18n::f("{a0} members{a1}", &[("a0", &r.num_joined_members as &dyn std::fmt::Display), ("a1", &r.topic.as_deref().map(|t| format!(" · {t}")).unwrap_or_default() as &dyn std::fmt::Display)])))
        .subtitle_lines(2)
        .activatable(true)
        .build();
    let av = adw::Avatar::new(40, Some(&name), true);
    avatar::set(&av, &session.client, r.avatar_url.clone());
    row.add_prefix(&av);
    let join = gtk::Button::builder().label("Join").valign(gtk::Align::Center).css_classes(["pill", "suggested-action"]).build();
    row.add_suffix(&join);
    let target: OwnedRoomOrAliasId = r.canonical_alias.clone().map(Into::into).unwrap_or_else(|| r.room_id.clone().into());
    let (win, session) = (win.clone(), session.clone());
    join.connect_clicked(move |b| {
        b.set_sensitive(false);
        let (win, session, target, name, b) = (win.clone(), session.clone(), target.clone(), name.clone(), b.clone());
        rt::spawn_local(async move {
            let client = session.client.clone();
            let joined = rt::run(async move { client.join_room_by_id_or_alias(&target, &[]).await.map_err(anyhow::Error::from) }).await;
            b.set_sensitive(true);
            match joined {
                Ok(room_obj) => win.open_room_at(room_obj.room_id().as_str(), None),
                Err(e) => win.toast(&util::humanize(&e)),
            }
        });
    });
    row
}

fn glib_escape(s: &str) -> String {
    gtk::glib::markup_escape_text(s).to_string()
}
