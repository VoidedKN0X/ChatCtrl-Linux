// SPDX-License-Identifier: GPL-3.0-only
//! The Explore tab: search public rooms on your server (or another) and join them.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
use matrix_sdk::ruma::api::client::directory::get_public_rooms_filtered::v3::Request;
use matrix_sdk::ruma::directory::{Filter, PublicRoomsChunk};
use matrix_sdk::ruma::{OwnedRoomOrAliasId, OwnedServerName};

use crate::i18n::{plural, t};
use crate::matrix::session::Session;
use crate::rt;
use crate::ui::{avatar, util, widgets::GUTTER, window::Window};

pub fn view(win: &Window, session: Arc<Session>) -> gtk::Widget {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let search = gtk::SearchEntry::builder().placeholder_text(t("Search rooms")).margin_start(GUTTER).margin_end(GUTTER).margin_top(6).build();
    search.update_property(&[gtk::accessible::Property::Label(t("Search rooms"))]);
    crate::ui::hint::fits(&search);
    let server = gtk::Entry::builder().placeholder_text(t("Server")).margin_start(GUTTER).margin_end(GUTTER).margin_top(6).build();
    crate::ui::hint::fits(&server);
    server.update_property(&[gtk::accessible::Property::Label(t("Server (blank for yours), e.g. matrix.org"))]);
    let which = gtk::Label::builder().label(t("Another server, e.g. matrix.org. Empty: your own.")).wrap(true).xalign(0.0).margin_start(GUTTER + 4).margin_end(GUTTER + 4).margin_top(4).css_classes(["dim-label", "caption"]).build();
    let results = gtk::ListBox::builder().css_classes(["boxed-list"]).margin_start(GUTTER).margin_end(GUTTER).margin_top(12).margin_bottom(72).valign(gtk::Align::Start).selection_mode(gtk::SelectionMode::None).build();
    let empty = adw::StatusPage::builder()
        .icon_name("system-search-symbolic")
        .title(t("Explore public rooms"))
        .description(t("Search for rooms to join."))
        .build();
    let stack = gtk::Stack::new();
    stack.add_named(&empty, Some("empty"));
    let scrolled = gtk::ScrolledWindow::builder().child(&results).vexpand(true).build();
    stack.add_named(&scrolled, Some("results"));
    stack.set_vexpand(true);
    root.append(&search);
    root.append(&server);
    root.append(&which);
    root.append(&stack);

    let list = Rc::new(List { win: win.clone(), session, results, stack, empty, search: search.clone(), server: server.clone(), state: Default::default() });
    // As on Android: the server's public rooms are there when the page opens, and typing searches
    // (a moment after the last key). Asked for the first time when the page is first looked at.
    {
        let (l, asked) = (list.clone(), Cell::new(false));
        root.connect_map(move |_| {
            if !asked.replace(true) {
                l.query();
            }
        });
    }
    search.set_search_delay(400);
    {
        let l = list.clone();
        search.connect_search_changed(move |_| l.query());
    }
    {
        let l = list.clone();
        search.connect_activate(move |_| l.query());
    }
    {
        let l = list.clone();
        server.connect_activate(move |_| l.query());
    }
    {
        // The next page when the end of the list comes near.
        let l = list.clone();
        scrolled.vadjustment().connect_value_changed(move |a| {
            if a.value() + a.page_size() > a.upper() - 300.0 {
                l.more();
            }
        });
    }
    root.upcast()
}

struct List {
    win: Window,
    session: Arc<Session>,
    results: gtk::ListBox,
    stack: gtk::Stack,
    empty: adw::StatusPage,
    search: gtk::SearchEntry,
    server: gtk::Entry,
    state: RefCell<State>,
}

#[derive(Default)]
struct State {
    /// Counts the questions asked: the answer to an earlier one is dropped.
    asked: u64,
    /// What is on the screen, and where its next page starts.
    shown: Option<(String, String)>,
    next: Option<String>,
    busy: bool,
}

impl List {
    /// Asks again when what's typed differs from what is shown.
    fn query(self: &Rc<Self>) {
        let q = (self.search.text().trim().to_string(), self.server.text().trim().to_string());
        {
            let mut st = self.state.borrow_mut();
            if st.shown.as_ref() == Some(&q) {
                return;
            }
            st.shown = Some(q.clone());
            st.next = None;
            st.asked += 1;
            st.busy = true;
        }
        self.fetch(q, None);
    }

    fn more(self: &Rc<Self>) {
        let (q, since) = {
            let mut st = self.state.borrow_mut();
            if st.busy {
                return;
            }
            let (Some(q), Some(since)) = (st.shown.clone(), st.next.take()) else { return };
            st.busy = true;
            (q, since)
        };
        self.fetch(q, Some(since));
    }

    fn fetch(self: &Rc<Self>, (term, server): (String, String), since: Option<String>) {
        let (me, asked, first) = (self.clone(), self.state.borrow().asked, since.is_none());
        let (client, srv, searched) = (self.session.client.clone(), server.clone(), !term.is_empty());
        rt::spawn_local(async move {
            let res = rt::run(async move {
                let mut req = Request::new();
                let mut filter = Filter::new();
                if !term.is_empty() {
                    filter.generic_search_term = Some(term);
                }
                req.filter = filter;
                req.limit = Some(30u32.into());
                req.since = since;
                if !srv.is_empty() {
                    req.server = Some(OwnedServerName::try_from(srv)?);
                }
                let r = client.public_rooms_filtered(req).await?;
                Ok::<_, anyhow::Error>((r.chunk, r.next_batch))
            })
            .await;
            {
                let mut st = me.state.borrow_mut();
                if st.asked != asked {
                    return;
                }
                st.busy = false;
                match &res {
                    Ok((_, next)) => st.next = next.clone(),
                    // The same question can be asked again.
                    Err(_) => st.shown = None,
                }
            }
            match res {
                Ok((chunk, _)) => {
                    if first {
                        me.results.remove_all();
                    }
                    for r in chunk {
                        me.results.append(&result_row(&me.win, &me.session, r, &server));
                    }
                    if me.results.first_child().is_some() {
                        me.stack.set_visible_child_name("results");
                    } else {
                        me.empty.set_title(if searched { t("No rooms found") } else { t("Explore public rooms") });
                        me.empty.set_description(Some(if searched { t("Try another search, or look on another server such as matrix.org.") } else { t("Search for rooms to join.") }));
                        me.stack.set_visible_child_name("empty");
                    }
                }
                Err(e) => me.win.toast(&util::humanize(&e)),
            }
        });
    }
}

/// One public room: picture, name, address and members, topic. A tap joins it (or opens it when you're in it).
fn result_row(win: &Window, session: &Arc<Session>, r: PublicRoomsChunk, server: &str) -> adw::ActionRow {
    let name = r.name.clone().or_else(|| r.canonical_alias.as_ref().map(|a| a.to_string())).unwrap_or_else(|| r.room_id.to_string());
    let members = plural(u64::from(r.num_joined_members) as i64, "{n} member", "{n} members", &[]).replace(' ', "\u{a0}");
    let mut sub = r.canonical_alias.as_ref().map(|a| format!("{a} · {members}")).unwrap_or(members);
    if let Some(topic) = r.topic.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        sub = format!("{sub}\n{topic}");
    }
    let row = adw::ActionRow::builder().title(glib_escape(&name)).subtitle(glib_escape(&sub)).title_lines(1).subtitle_lines(3).activatable(true).build();
    let av = adw::Avatar::new(40, Some(&name), true);
    avatar::set(&av, &session.client, r.avatar_url.clone());
    row.add_prefix(&av);
    let joined = session.client.get_room(&r.room_id).is_some_and(|x| x.state() == matrix_sdk::RoomState::Joined);
    let go = gtk::Button::builder().label(if joined { t("Open") } else { t("Join") }).valign(gtk::Align::Center).css_classes(["pill", "small"]).build();
    if !joined {
        go.add_css_class("suggested-action");
    }
    row.add_suffix(&go);
    row.set_activatable_widget(Some(&go));
    let target: OwnedRoomOrAliasId = r.canonical_alias.clone().map(Into::into).unwrap_or_else(|| r.room_id.clone().into());
    // A room without an address on another server is only found through that server.
    let via: Vec<OwnedServerName> = OwnedServerName::try_from(server).into_iter().collect();
    let (win, session, id) = (win.clone(), session.clone(), r.room_id.clone());
    go.connect_clicked(move |b| {
        if session.client.get_room(&id).is_some_and(|x| x.state() == matrix_sdk::RoomState::Joined) {
            win.open_room_at(id.as_str(), None);
            return;
        }
        b.set_sensitive(false);
        let (win, session, target, via, b) = (win.clone(), session.clone(), target.clone(), via.clone(), b.clone());
        rt::spawn_local(async move {
            let client = session.client.clone();
            let joined = rt::run(async move { crate::matrix::whole::join(&client, &target, &via).await }).await;
            b.set_sensitive(true);
            match joined {
                Ok(room_obj) => {
                    b.set_label(t("Open"));
                    b.remove_css_class("suggested-action");
                    win.open_room_at(room_obj.room_id().as_str(), None);
                }
                Err(e) => win.toast(&util::humanize(&e)),
            }
        });
    });
    row
}

fn glib_escape(s: &str) -> String {
    gtk::glib::markup_escape_text(s).to_string()
}
