// SPDX-License-Identifier: GPL-3.0-only
//! Search inside a chat (SearchScreen.kt), including encrypted ones: messages are searched on
//! this phone, after decryption. While the search is open, older history is loaded in the
//! background so more of it becomes searchable.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
use gtk::glib;
use matrix_sdk_ui::timeline::{RoomExt, Timeline, TimelineItemKind};

use super::pieces::{self, Pieces};
use super::Ctx;
use crate::i18n::{f, t};
use crate::rt;
use crate::ui::{util, widgets::*};

#[derive(Clone)]
struct Hit {
    event_id: String,
    sender: String,
    ts: u64,
    text: String,
}

fn highlight(text: &str, q: &str) -> String {
    let lower = text.to_lowercase();
    let ql = q.to_lowercase();
    let mut out = String::new();
    let mut last = 0;
    if !ql.is_empty() {
        let mut from = 0;
        while let Some(i) = lower[from..].find(&ql) {
            let s = from + i;
            let e = s + ql.len();
            if !text.is_char_boundary(s) || !text.is_char_boundary(e) {
                break;
            }
            out.push_str(&glib::markup_escape_text(&text[last..s]));
            out.push_str(&format!("<b>{}</b>", glib::markup_escape_text(&text[s..e])));
            last = e;
            from = e;
        }
    }
    out.push_str(&glib::markup_escape_text(&text[last..]));
    out
}

pub fn open(ctx: &Rc<Ctx>) {
    let root = vbox(0);
    let name = ctx.name.borrow().clone();
    let entry = gtk::SearchEntry::builder().placeholder_text(f("Search {name}", &[("name", &name)])).hexpand(true).max_width_chars(60).build();
    entry.update_property(&[gtk::accessible::Property::Label(&f("Search {name}", &[("name", &name)]))]);
    crate::ui::hint::fits(&entry);
    let results = gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).margin_start(crate::ui::widgets::GUTTER).margin_end(crate::ui::widgets::GUTTER).margin_top(8).margin_bottom(12).build();
    let status = adw::StatusPage::builder()
        .icon_name("system-search-symbolic")
        .title(t("Search messages"))
        .description(t("Searches messages stored on this phone, including encrypted chats. Older history is added in the background while you search."))
        .vexpand(true)
        .build();
    let progress = gtk::Label::builder().css_classes(["caption", "dim-label"]).margin_top(6).margin_start(12).margin_end(12).wrap(true).justify(gtk::Justification::Center).build();
    let stack = gtk::Stack::new();
    stack.add_named(&status, Some("empty"));
    stack.add_named(&scrolled(&results), Some("results"));
    root.append(&progress);
    root.append(&stack);
    let (page, header, _) = crate::ui::widgets::page_bare(t("Search messages"), &root);
    header.set_title_widget(Some(&entry));
    // The field takes the whole width beside the back button.
    header.set_centering_policy(adw::CenteringPolicy::Loose);
    results.set_valign(gtk::Align::Start);

    let hits: Rc<RefCell<Vec<Hit>>> = Default::default();
    let alive = Rc::new(Cell::new(true));
    let render = {
        let (hits, results, stack, status, entry, ctx, page) = (hits.clone(), results.clone(), stack.clone(), status.clone(), entry.clone(), ctx.clone(), page.clone());
        Rc::new(move || {
            let q = entry.text().trim().to_string();
            while let Some(c) = results.first_child() {
                results.remove(&c);
            }
            if q.is_empty() {
                status.set_title(t("Search messages"));
                status.set_description(Some(t("Searches messages stored on this phone, including encrypted chats. Older history is added in the background while you search.")));
                stack.set_visible_child_name("empty");
                return;
            }
            let ql = q.to_lowercase();
            let mut found: Vec<Hit> = hits.borrow().iter().filter(|h| h.text.to_lowercase().contains(&ql)).cloned().collect();
            found.sort_by(|a, b| b.ts.cmp(&a.ts));
            if found.is_empty() {
                status.set_title(t("No results"));
                status.set_description(Some(t("Older messages may still be indexing. Try again in a moment.")));
                stack.set_visible_child_name("empty");
                return;
            }
            for h in found.into_iter().take(200) {
                let snippet: String = h.text.replace('\n', " ");
                let row = adw::ActionRow::builder().title(highlight(&snippet, &q)).use_markup(true).subtitle(glib::markup_escape_text(&format!("{} · {}", h.sender, util::short_time(h.ts)))).activatable(true).build();
                row.set_title_lines(3);
                let (c, id, p) = (ctx.clone(), h.event_id.clone(), page.clone());
                row.connect_activated(move |_| {
                    c.win.close_page(&p);
                    c.jump_to(&id);
                });
                results.append(&row);
            }
            stack.set_visible_child_name("results");
        })
    };
    {
        let r = render.clone();
        entry.connect_search_changed(move |_| r());
    }
    // A timeline of our own, paged back while the search is open.
    let room = ctx.room.clone();
    let members = ctx.members.borrow().clone();
    let kept: Rc<RefCell<Option<(Rc<Pieces>, rt::TaskGuard)>>> = Default::default();
    {
        let (a, k) = (alive.clone(), kept.clone());
        let win = ctx.win.clone();
        page.connect_unrealize(move |_| {
            if !win.moving() {
                a.set(false);
                k.replace(None);
            }
        });
    }
    let (session, front) = (ctx.session.clone(), stack.downgrade());
    rt::spawn_local(async move {
        let Ok(tl) = rt::run(async move { room.timeline().await.map(Arc::new) }).await else { return };
        let Some(front) = front.upgrade().filter(|_| alive.get()) else { return };
        let (came, news) = async_channel::bounded::<()>(1);
        let _ = came.try_send(());
        // (At most this many pieces: a long chat isn't loaded whole for one search.)
        let count = Rc::new(Cell::new(0));
        let c = count.clone();
        let older = Pieces::new(&session, &front, tl.clone(), true, 50, 10, Default::default(), move || count.get() <= 60, move |p| {
            if !p.stuck() {
                c.set(c.get() + 1);
            }
            let _ = came.try_send(());
        });
        let weak = Rc::downgrade(&older);
        let k = Rc::downgrade(&kept);
        let guard = pieces::follow(&session, &front, move || k.upgrade().and_then(|k| k.borrow().as_ref().map(|k| k.0.clone())).into_iter().collect());
        kept.replace(Some((older.clone(), guard)));
        older.go();
        drop((older, front, kept));
        while news.recv().await.is_ok() && alive.get() {
            let t2: Arc<Timeline> = tl.clone();
            let items = rt::run(async move { t2.items().await }).await;
            let list: Vec<Hit> = items
                .iter()
                .filter_map(|it| match it.kind() {
                    TimelineItemKind::Event(ev) => {
                        let id = ev.event_id()?.to_string();
                        ev.content().as_msglike()?;
                        let text = super::message::plain_text(ev);
                        let sender = match ev.sender_profile() {
                            matrix_sdk_ui::timeline::TimelineDetails::Ready(p) => p.display_name.clone().unwrap_or_default(),
                            _ => members.get(ev.sender()).map(|m| m.name.clone()).unwrap_or_else(|| ev.sender().localpart().to_string()),
                        };
                        Some(Hit { event_id: id, sender, ts: u64::from(ev.timestamp().0), text })
                    }
                    _ => None,
                })
                .collect();
            let n = list.len();
            hits.replace(list);
            render();
            // (Only when its first message was reached: not when the server doesn't answer, nor after the last piece asked for.)
            let all = weak.upgrade().is_some_and(|p| p.at_end());
            progress.set_label(&f(if all { "All {n} messages on this phone searched" } else { "{n} messages searched" }, &[("n", &n)]));
        }
    });
    // Once the page is there: the switch of pages takes the focus away.
    let e = entry.downgrade();
    page.connect_shown(move |_| {
        if let Some(e) = e.upgrade().filter(|e| e.text().is_empty()) {
            e.grab_focus();
        }
    });
    ctx.win.push_of_chat(&page);
}
