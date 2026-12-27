// SPDX-License-Identifier: GPL-3.0-only
//! Media and files of one chat (MediaGallery.kt): a grid of photos and videos and a list of
//! files and voice messages, newest first with a heading for every month.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
use matrix_sdk::ruma::events::room::message::MessageType;
use matrix_sdk::ruma::events::{AnySyncMessageLikeEvent, AnySyncTimelineEvent};
use matrix_sdk_ui::timeline::{RoomExt, MsgLikeKind, Timeline, TimelineFocus, TimelineItemKind};

use super::Ctx;
use crate::i18n::t;
use crate::rt;
use crate::ui::{media, widgets::*};

#[derive(Clone)]
struct Entry {
    ts: u64,
    sender: String,
    msg: MessageType,
}

fn month(ts: u64) -> String {
    gtk::glib::DateTime::from_unix_local((ts / 1000) as i64).ok().map(|d| crate::i18n::format_date(&d, "%B %Y")).map(|s| s.to_string()).unwrap_or_default()
}

pub fn open(ctx: &Rc<Ctx>) {
    let stack = adw::ViewStack::new();
    let grid = vbox(0);
    let files = vbox(0);
    let media_scroll = scrolled(&grid);
    let files_scroll = scrolled(&files);
    stack.add_titled_with_icon(&media_scroll, Some("media"), t("Media"), "image-x-generic-symbolic");
    stack.add_titled_with_icon(&files_scroll, Some("files"), t("Files"), "text-x-generic-symbolic");
    let switcher = adw::ViewSwitcher::builder().stack(&stack).policy(adw::ViewSwitcherPolicy::Wide).build();
    let (page, header, _) = crate::ui::widgets::page_bare(t("Media and files"), &stack);
    header.set_title_widget(Some(&switcher));

    let entries: Rc<RefCell<Vec<Entry>>> = Default::default();
    let render = {
        let (entries, grid, files, ctx) = (entries.clone(), grid.clone(), files.clone(), ctx.clone());
        Rc::new(move || {
            clear(&grid);
            clear(&files);
            let mut list = entries.borrow().clone();
            list.sort_by(|a, b| b.ts.cmp(&a.ts));
            let (mut gm, mut fm) = (String::new(), String::new());
            let mut flow: Option<gtk::FlowBox> = None;
            let mut flist: Option<gtk::ListBox> = None;
            let mut any_media = false;
            let mut any_file = false;
            for e in &list {
                let m = month(e.ts);
                match &e.msg {
                    MessageType::Image(_) | MessageType::Video(_) => {
                        any_media = true;
                        if m != gm || flow.is_none() {
                            gm = m.clone();
                            grid.append(&label(&m, &["grid-header"]));
                            let f = gtk::FlowBox::builder().selection_mode(gtk::SelectionMode::None).min_children_per_line(3).max_children_per_line(6).homogeneous(true).valign(gtk::Align::Start).margin_start(8).margin_end(8).column_spacing(2).row_spacing(2).build();
                            grid.append(&f);
                            flow = Some(f);
                        }
                        let (source, thumb, video) = match &e.msg {
                            MessageType::Image(i) => (i.source.clone(), i.info.as_ref().and_then(|x| x.thumbnail_source.clone()).unwrap_or_else(|| i.source.clone()), false),
                            MessageType::Video(v) => (v.source.clone(), v.info.as_ref().and_then(|x| x.thumbnail_source.clone()).unwrap_or_else(|| v.source.clone()), true),
                            _ => unreachable!(),
                        };
                        let ov = gtk::Overlay::builder().width_request(110).height_request(110).halign(gtk::Align::Center).valign(gtk::Align::Start).css_classes(["media-tile"]).overflow(gtk::Overflow::Hidden).build();
                        // The picture fills the square, cut at the long side (as on Android); as an overlay it
                        // doesn't ask for room of its own.
                        let pic = gtk::Picture::builder().content_fit(gtk::ContentFit::Cover).css_classes(["media-loading"]).build();
                        {
                            let weak = pic.downgrade();
                            media::load(&ctx.session.client, thumb, 240, move |d| {
                                let Some(p) = weak.upgrade() else { return };
                                p.remove_css_class("media-loading");
                                match d {
                                    Some(d) => p.set_paintable(Some(&d.first())),
                                    None => p.add_css_class("no-picture"),
                                }
                            });
                        }
                        ov.set_child(Some(&gtk::Box::new(gtk::Orientation::Horizontal, 0)));
                        ov.add_overlay(&pic);
                        if video {
                            let pill = crate::ui::widgets::hbox(2);
                            pill.add_css_class("video-pill");
                            pill.set_halign(gtk::Align::Start);
                            pill.set_valign(gtk::Align::End);
                            pill.append(&gtk::Image::builder().icon_name("media-playback-start-symbolic").pixel_size(12).build());
                            if let MessageType::Video(v) = &e.msg {
                                if let Some(d) = v.info.as_ref().and_then(|i| i.duration).filter(|d| !d.is_zero()) {
                                    pill.append(&gtk::Label::new(Some(&media::duration(d.as_millis() as u64))));
                                }
                            }
                            ov.add_overlay(&pill);
                        }
                        let click = gtk::GestureClick::new();
                        let (c, name, cap) = match &e.msg {
                            MessageType::Image(i) => (ctx.clone(), i.filename().to_string(), i.caption().map(str::to_string)),
                            MessageType::Video(v) => (ctx.clone(), v.filename().to_string(), v.caption().map(str::to_string)),
                            _ => unreachable!(),
                        };
                        click.connect_released(move |_, _, _, _| {
                            if video {
                                crate::ui::viewer::video(&c.win, &c.session.client, source.clone(), name.clone(), cap.clone());
                            } else {
                                crate::ui::viewer::image(&c.win, &c.session.client, source.clone(), name.clone(), cap.clone());
                            }
                        });
                        ov.add_controller(click);
                        ov.set_tooltip_text(Some(&crate::i18n::f("Photo from {name}", &[("name", &e.sender)])));
                        flow.as_ref().unwrap().insert(&ov, -1);
                    }
                    MessageType::File(_) | MessageType::Audio(_) => {
                        any_file = true;
                        if m != fm || flist.is_none() {
                            fm = m.clone();
                            files.append(&label(&m, &["grid-header"]));
                            let l = gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).margin_start(crate::ui::widgets::GUTTER).margin_end(crate::ui::widgets::GUTTER).build();
                            files.append(&l);
                            flist = Some(l);
                        }
                        let (title, icon, source, size) = match &e.msg {
                            MessageType::File(f) => (f.filename().to_string(), "text-x-generic-symbolic", f.source.clone(), f.info.as_ref().and_then(|i| i.size)),
                            MessageType::Audio(a) => (
                                if a.voice.is_some() { t("Voice message").to_string() } else { a.filename().to_string() },
                                if a.voice.is_some() { "audio-input-microphone-symbolic" } else { "audio-x-generic-symbolic" },
                                a.source.clone(),
                                a.info.as_ref().and_then(|i| i.size),
                            ),
                            _ => unreachable!(),
                        };
                        let detail = [size.map(|s| media::human_size(u64::from(s))), Some(e.sender.clone()), Some(crate::ui::util::short_time(e.ts))].into_iter().flatten().collect::<Vec<_>>().join(" · ");
                        let row = adw::ActionRow::builder().title(gtk::glib::markup_escape_text(&title)).subtitle(gtk::glib::markup_escape_text(&detail)).activatable(true).build();
                        row.add_prefix(&gtk::Image::from_icon_name(icon));
                        let (c, name) = (ctx.clone(), e.msg.body().to_string());
                        row.connect_activated(move |_| media::open(&c.win, &c.session.client, source.clone(), if name.is_empty() { "file".into() } else { name.clone() }));
                        flist.as_ref().unwrap().append(&row);
                    }
                    _ => {}
                }
            }
            if !any_media {
                grid.append(&empty("image-x-generic-symbolic", t("No photos or videos yet"), t("Photos and videos shared in this chat show up here.")));
            }
            if !any_file {
                files.append(&empty("text-x-generic-symbolic", t("No files yet"), t("Files, audio and voice messages shared in this chat show up here.")));
            }
        })
    };
    render();

    // A media-only timeline of this room, paged back as you scroll.
    let tl_cell: Rc<RefCell<Option<Arc<Timeline>>>> = Default::default();
    let busy = Rc::new(Cell::new(false));
    let done = Rc::new(Cell::new(false));
    let refresh = {
        let (tl_cell, entries, render, members) = (tl_cell.clone(), entries.clone(), render.clone(), ctx.members.borrow().clone());
        Rc::new(move || {
            let Some(tl) = tl_cell.borrow().clone() else { return };
            let (entries, render, members) = (entries.clone(), render.clone(), members.clone());
            rt::spawn_local(async move {
                let items = rt::run(async move { tl.items().await }).await;
                let list: Vec<Entry> = items
                    .iter()
                    .filter_map(|it| match it.kind() {
                        TimelineItemKind::Event(ev) => match &ev.content().as_msglike()?.kind {
                            MsgLikeKind::Message(m) if matches!(m.msgtype(), MessageType::Image(_) | MessageType::Video(_) | MessageType::File(_) | MessageType::Audio(_)) => Some(Entry {
                                ts: u64::from(ev.timestamp().0),
                                sender: members.get(ev.sender()).map(|m| m.name.clone()).unwrap_or_else(|| ev.sender().localpart().to_string()),
                                msg: m.msgtype().clone(),
                            }),
                            _ => None,
                        },
                        _ => None,
                    })
                    .collect();
                entries.replace(list);
                render();
            });
        })
    };
    let more = {
        let (tl_cell, busy, done, refresh) = (tl_cell.clone(), busy.clone(), done.clone(), refresh.clone());
        Rc::new(move || {
            if busy.get() || done.get() {
                return;
            }
            let Some(tl) = tl_cell.borrow().clone() else { return };
            busy.set(true);
            let (busy, done, refresh) = (busy.clone(), done.clone(), refresh.clone());
            rt::spawn_local(async move {
                let end = rt::run(async move { tl.paginate_backwards(100).await.unwrap_or(true) }).await;
                busy.set(false);
                done.set(end);
                refresh();
            });
        })
    };
    for s in [&media_scroll, &files_scroll] {
        let more = more.clone();
        s.vadjustment().connect_value_changed(move |a| {
            if a.value() + a.page_size() >= a.upper() - 300.0 {
                more();
            }
        });
    }
    {
        let room = ctx.room.clone();
        let (tl_cell, more) = (tl_cell.clone(), more.clone());
        rt::spawn_local(async move {
            let built = rt::run(async move {
                room.timeline_builder()
                    .with_focus(TimelineFocus::Live { hide_threaded_events: false })
                    .event_filter(|ev, _| match ev {
                        AnySyncTimelineEvent::MessageLike(AnySyncMessageLikeEvent::RoomMessage(m)) => {
                            m.as_original().is_some_and(|o| matches!(o.content.msgtype, MessageType::Image(_) | MessageType::Video(_) | MessageType::File(_) | MessageType::Audio(_)))
                        }
                        AnySyncTimelineEvent::MessageLike(AnySyncMessageLikeEvent::RoomEncrypted(_)) => true,
                        _ => false,
                    })
                    .build()
                    .await
                    .map(Arc::new)
            })
            .await;
            if let Ok(tl) = built {
                tl_cell.replace(Some(tl));
                // Fill a few screens' worth to start with.
                for _ in 0..3 {
                    more();
                }
            }
        });
    }
    match ctx.win.pane() {
        Some(p) => p.push(&page),
        None => ctx.win.push(&page),
    }
}
