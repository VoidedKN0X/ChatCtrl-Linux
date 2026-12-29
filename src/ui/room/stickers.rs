// SPDX-License-Identifier: GPL-3.0-only
//! The sticker picker (StickerSheet.kt): your own pack first, then the packs you turned on from
//! rooms and this room's packs. Tap a sticker to send it; hold one of your own to remove it;
//! "Add" puts a picture from the phone in your pack.

use std::rc::Rc;

use adw::prelude::*;
use gtk::gio;
use matrix_sdk::ruma::events::relation::{Reply, Thread};
use matrix_sdk::ruma::events::sticker::StickerEventContent;
use matrix_sdk::ruma::events::room::message::Relation;
use matrix_sdk::ruma::events::AnyMessageLikeEventContent;
use matrix_sdk::ruma::events::room::MediaSource;

use super::Ctx;
use crate::i18n::{f, t};
use crate::matrix::stickers::{self, Pack, Sticker};
use crate::rt;
use crate::ui::{media, util, widgets::*};

pub fn open(ctx: &Rc<Ctx>) {
    let col = vbox(10);
    col.set_margin_start(12);
    col.set_margin_end(12);
    col.set_margin_bottom(18);
    let content = vbox(10);
    content.append(&crate::ui::util::loading_page(t("Loading…")));
    col.append(&content);
    let (d, hb) = sheet_h(ctx.win.widget(), t("Stickers"), &col);
    let add = gtk::Button::builder().icon_name("list-add-symbolic").tooltip_text(t("Add")).build();
    hb.pack_start(&add);
    let reload: Rc<dyn Fn()> = {
        let (ctx, content, d) = (ctx.clone(), content.clone(), d.clone());
        Rc::new(move || {
            let (ctx, content, d) = (ctx.clone(), content.clone(), d.clone());
            rt::spawn_local(async move {
                let (client, room) = (ctx.session.client.clone(), ctx.room.clone());
                let (packs, unread) = rt::run(async move { stickers::packs(&client, Some(&room)).await }).await;
                fill(&ctx, &content, &d, packs, unread);
            });
        })
    };
    reload();
    let ctx2 = ctx.clone();
    add.connect_clicked(move |_| add_from_file(&ctx2, reload.clone()));
}

fn fill(ctx: &Rc<Ctx>, content: &gtk::Box, d: &adw::Dialog, packs: Vec<Pack>, unread: Option<String>) {
    clear(content);
    let total: usize = packs.iter().map(|p| p.stickers.len()).sum();
    if let Some(why) = &unread {
        content.append(&label(&f("Your own stickers couldn't be loaded: {reason}", &[("reason", why)]), &["dim-label"]));
    }
    if total == 0 {
        if unread.is_some() {
            return;
        }
        content.append(&label(t("No stickers yet. Tap Add to put a picture from your phone in your own pack, or hold a sticker someone sent and choose Add to my stickers. Packs you made or turned on in FluffyChat, Cinny or Nheko show up here too."), &["dim-label"]));
        return;
    }
    for p in packs {
        if p.stickers.is_empty() {
            continue;
        }
        content.append(&label(if p.own { t("My stickers") } else if p.name.is_empty() { t("Room stickers") } else { &p.name }, &["heading"]));
        let flow = gtk::FlowBox::builder().selection_mode(gtk::SelectionMode::None).min_children_per_line(4).max_children_per_line(8).homogeneous(true).column_spacing(4).row_spacing(4).build();
        for s in p.stickers {
            let pic = media::picture(&ctx.session.client, MediaSource::Plain(s.url.as_str().into()), 128);
            pic.set_content_fit(gtk::ContentFit::Contain);
            pic.set_size_request(72, 72);
            let b = gtk::Button::builder().child(&pic).css_classes(["flat", "sticker-cell"]).tooltip_text(&s.body).build();
            {
                let (ctx, d, s) = (ctx.clone(), d.clone(), s.clone());
                b.connect_clicked(move |_| {
                    d.close();
                    send(&ctx, &s);
                });
            }
            if p.own {
                let press = gtk::GestureLongPress::new();
                let (ctx, d, code) = (ctx.clone(), d.clone(), s.shortcode.clone());
                press.connect_pressed(move |g, _, _| {
                    // The button doesn't get this one: letting go would send the sticker to the chat.
                    g.set_state(gtk::EventSequenceState::Claimed);
                    crate::haptic::haptic(crate::app_id(), crate::haptic::FIRM);
                    let (ctx2, d, code) = (ctx.clone(), d.clone(), code.clone());
                    confirm(ctx.win.widget(), t("Remove this sticker?"), t("It's taken out of your own pack. Stickers you already sent stay visible."), t("Remove"), true, move || {
                        d.close();
                        let (c, code) = (ctx2.clone(), code.clone());
                        rt::spawn_local(async move {
                            let client = c.session.client.clone();
                            if let Err(e) = rt::run(async move { stickers::remove(&client, &code).await }).await {
                                c.toast(&util::humanize(&e));
                            }
                        });
                    });
                });
                b.add_controller(press);
            }
            flow.insert(&b, -1);
        }
        content.append(&flow);
    }
    content.append(&label(t("Tap a sticker to send it. Hold one of your own to remove it. Sticker pictures are kept on your homeserver without encryption, like profile pictures; the message that sends one is encrypted like any other."), &["dim-label", "caption"]));
}

/// Sends [s] (encrypted like any other message when the room is), as a reply or in the thread.
pub fn send(ctx: &Rc<Ctx>, s: &Sticker) {
    let Ok(mut content): anyhow::Result<StickerEventContent> = stickers::content(s) else { return };
    let reply = ctx.composer.borrow().as_ref().and_then(|c| c.take_reply());
    if let Some(root) = &ctx.thread {
        let latest = reply.clone().unwrap_or_else(|| root.clone());
        content.relates_to = Some(Relation::Thread(Thread::plain(root.clone(), latest)));
    } else if let Some(r) = reply {
        content.relates_to = Some(Relation::Reply(Reply::with_event_id(r)));
    }
    let Some(tl) = ctx.timeline() else { return };
    ctx.sending_new();
    let c = ctx.clone();
    rt::spawn_local(async move {
        if let Err(e) = rt::run(async move { tl.send(AnyMessageLikeEventContent::Sticker(content)).await }).await {
            c.toast(&format!("{}: {}", t("Couldn't send the sticker"), util::humanize(&e.into())));
        }
    });
}

fn add_from_file(ctx: &Rc<Ctx>, reload: Rc<dyn Fn()>) {
    let dialog = gtk::FileDialog::builder().modal(true).build();
    let filters = gio::ListStore::new::<gtk::FileFilter>();
    let pictures = gtk::FileFilter::new();
    pictures.add_mime_type("image/*");
    filters.append(&pictures);
    dialog.set_filters(Some(&filters));
    crate::data::away::expect_return();
    let c = ctx.clone();
    dialog.open(Some(ctx.win.widget()), gio::Cancellable::NONE, move |r| {
        let Ok(file) = r else { return };
        let Some(path) = file.path() else { return };
        let (c, reload) = (c.clone(), reload.clone());
        rt::spawn_local(async move {
            let client = c.session.client.clone();
            let res = rt::run(async move {
                let data = std::fs::read(&path)?;
                let (ct, _) = gio::content_type_guess(Some(&path), Some(&data[..data.len().min(4096)]));
                let mime = gio::content_type_get_mime_type(&ct).map(|m| m.to_string()).unwrap_or_default();
                let data = crate::matrix::exif::strip(&data).unwrap_or(data);
                let (w, h) = crate::picsize::size(&data).unwrap_or((0, 0));
                let name = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "sticker".into());
                stickers::add_file(&client, data, &mime, &name, w, h).await
            })
            .await;
            match res {
                Ok(()) => {
                    c.toast(t("Added to your stickers"));
                    reload();
                }
                Err(e) => c.toast(&format!("{}: {}", t("Couldn't add the sticker"), util::humanize(&e))),
            }
        });
    });
}
