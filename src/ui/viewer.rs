// SPDX-License-Identifier: GPL-3.0-only
//! Full-screen pictures and videos (MediaViewer.kt): pinch or double-tap to zoom a picture;
//! videos play with the phone's GStreamer, with play/pause and a seek bar. Save and Open with
//! are in the header.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gst::prelude::*;
use gtk::{gdk, glib};
use matrix_sdk::ruma::events::room::MediaSource;
use matrix_sdk::Client;

use crate::i18n::t;
use crate::rt;
use crate::ui::{hand::Hand, hwseek, media, still::Still, window::Window};

fn shell(win: &Window, title: &str, content: &impl IsA<gtk::Widget>, client: &Client, source: &MediaSource, name: &str) -> (adw::NavigationPage, adw::ToolbarView) {
    let tv = adw::ToolbarView::new();
    let hb = adw::HeaderBar::new();
    hb.set_title_widget(Some(&adw::WindowTitle::new(title, "")));
    let save = gtk::Button::builder().icon_name("folder-download-symbolic").tooltip_text(t("Save to Downloads")).build();
    let open = gtk::Button::builder().icon_name("send-to-symbolic").tooltip_text(t("Open with another app")).build();
    hb.pack_end(&open);
    hb.pack_end(&save);
    {
        let (w, c, s, n) = (win.clone(), client.clone(), source.clone(), name.to_string());
        save.connect_clicked(move |_| media::save(&w, &c, s.clone(), n.clone()));
        let (w, c, s, n) = (win.clone(), client.clone(), source.clone(), name.to_string());
        open.connect_clicked(move |_| media::open(&w, &c, s.clone(), n.clone()));
    }
    tv.add_top_bar(&hb);
    tv.set_content(Some(content));
    tv.set_extend_content_to_top_edge(false);
    tv.add_css_class("viewer");
    (adw::NavigationPage::builder().title(title).child(&tv).build(), tv)
}

/// What was written with the picture or video, over its lower edge.
fn caption_label(caption: Option<&str>) -> Option<gtk::Label> {
    let c = caption.map(str::trim).filter(|c| !c.is_empty())?;
    let l = gtk::Label::builder().label(c).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).lines(6).ellipsize(gtk::pango::EllipsizeMode::End).xalign(0.0).css_classes(["viewer-caption"]).valign(gtk::Align::End).can_target(false).build();
    Some(l)
}

/// Said in place of a picture that doesn't open (taps go through it).
fn cant_show() -> gtk::Label {
    let text = t("This picture can't be shown here. It couldn't be loaded, is damaged, has too many pixels or is of a kind that isn't shown, such as JPEG XL. Saving it may still work.");
    gtk::Label::builder().label(text).wrap(true).justify(gtk::Justification::Center).halign(gtk::Align::Center).valign(gtk::Align::Center).margin_start(32).margin_end(32).can_target(false).css_classes(["cant-show"]).build()
}

/// A picture, full screen. A tap hides the bar and the caption, a double tap or a pinch zooms where it's made.
pub fn image(win: &Window, client: &Client, source: MediaSource, name: String, caption: Option<String>) {
    let pic = gtk::Picture::builder().content_fit(gtk::ContentFit::Contain).can_shrink(true).hexpand(true).vexpand(true).build();
    let scroll = gtk::ScrolledWindow::builder().child(&pic).build();
    let stack = gtk::Stack::new();
    stack.add_named(&crate::ui::util::loading_page(t("Loading…")), Some("loading"));
    let over = gtk::Overlay::builder().child(&scroll).build();
    let cap = caption_label(caption.as_deref());
    if let Some(c) = &cap {
        over.add_overlay(c);
    }
    stack.add_named(&over, Some("pic"));
    let (page, tv) = shell(win, &name, &stack, client, &source, &name);
    let zoom = Rc::new(Cell::new(1.0f64));
    let natural: Rc<RefCell<(i32, i32)>> = Rc::new(RefCell::new((0, 0)));
    // Zooms to `z` with the spot of the picture at (x, y) staying there.
    let apply = {
        // Weak: the gestures on these widgets hold this, and the picture would never be freed.
        let (pic, scroll, zoom, natural) = (pic.downgrade(), scroll.downgrade(), zoom.clone(), natural.clone());
        move |z: f64, x: f64, y: f64| {
            let (Some(pic), Some(scroll)) = (pic.upgrade(), scroll.upgrade()) else { return };
            let (w, h) = *natural.borrow();
            let (sw, sh) = (scroll.width().max(1) as f64, scroll.height().max(1) as f64);
            let base = (sw / w.max(1) as f64).min(sh / h.max(1) as f64);
            let (old, new) = (zoom.get(), z);
            zoom.set(z);
            if z <= 1.01 {
                pic.set_size_request(-1, -1);
                scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Never);
                return;
            }
            scroll.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Automatic);
            pic.set_size_request((w as f64 * base * z) as i32, (h as f64 * base * z) as i32);
            for (adj, at, view, side) in [(scroll.hadjustment(), x, sw, w as f64 * base), (scroll.vadjustment(), y, sh, h as f64 * base)] {
                // The picture is centred along a side where it is smaller than the screen.
                let pad = |z: f64| ((view - side * z) / 2.0).max(0.0);
                let spot = (adj.value() + at - pad(old)) / (side * old);
                adj.set_upper((side * new).max(view));
                adj.set_value(spot * side * new + pad(new) - at);
            }
        }
    };
    let gz = gtk::GestureZoom::new();
    {
        let apply = apply.clone();
        let start = Rc::new(Cell::new(1.0));
        let s2 = start.clone();
        let z2 = zoom.clone();
        gz.connect_begin(move |_, _| s2.set(z2.get()));
        gz.connect_scale_changed(move |g, scale| {
            let (x, y) = g.bounding_box_center().unwrap_or_default();
            apply((start.get() * scale).clamp(1.0, 6.0), x, y);
        });
    }
    scroll.add_controller(gz.clone());
    crate::ui::pinch::in_scroller(&scroll, &gz);
    let dbl = gtk::GestureClick::new();
    {
        let (zoom, apply) = (zoom.clone(), apply.clone());
        let (tv, cap) = (tv.downgrade(), cap.as_ref().map(|c| c.downgrade()));
        let wait: Rc<RefCell<Option<glib::SourceId>>> = Default::default();
        dbl.connect_released(move |_, n, x, y| {
            if let Some(id) = wait.take() {
                id.remove();
            }
            if n == 2 {
                apply(if zoom.get() > 1.01 { 1.0 } else { 2.5 }, x, y);
            } else if n == 1 {
                // One tap, once it's clear that no second one follows.
                let (wait2, tv, cap) = (wait.clone(), tv.clone(), cap.clone());
                wait.replace(Some(glib::timeout_add_local_once(std::time::Duration::from_millis(300), move || {
                    wait2.take();
                    let Some(tv) = tv.upgrade() else { return };
                    let show = !tv.reveals_top_bars();
                    tv.set_reveal_top_bars(show);
                    if let Some(c) = cap.as_ref().and_then(|c| c.upgrade()) {
                        c.set_visible(show);
                    }
                })));
            }
        });
    }
    scroll.add_controller(dbl);
    let weak = pic.downgrade();
    media::load(client, source, 4096, move |d| {
        stack.set_visible_child_name("pic");
        if d.is_none() {
            over.add_overlay(&cant_show());
        }
        if let (Some(p), Some(d)) = (weak.upgrade(), d) {
            let first = d.first();
            natural.replace((first.width(), first.height()));
            media::show(&p, &d);
        }
    });
    win.push(&page);
}

/// What the button does, seen and read aloud: play (or, false, pause).
fn shows_play(b: &gtk::Button, on: bool) {
    let icon = if on { "media-playback-start-symbolic" } else { "media-playback-pause-symbolic" };
    if b.icon_name().as_deref() != Some(icon) {
        b.set_icon_name(icon);
        b.set_tooltip_text(Some(if on { t("Play") } else { t("Pause") }));
    }
}

/// A film that is open.
struct Film {
    hand: Hand,
    /// Something went wrong with it: seen by the watch on what playbin says.
    failed: Rc<Cell<bool>>,
    /// The film itself, only to ask it how far it is: every order goes through [hand].
    playbin: gst::Element,
    still: Still,
    /// Opened without the phone's video decoder.
    software: bool,
    _watch: gst::bus::BusWatchGuard,
}

/// For how long playbin may be at one thing; then the film hangs (the phone's video decoder can, at a jump).
const HANGS_MS: i64 = 10_000;

impl Film {
    /// `software`: without the phone's video decoder.
    fn new(tx: async_channel::Sender<gdk::Texture>, software: bool) -> Option<Film> {
        let playbin = gst::ElementFactory::make("playbin").build().ok()?;
        hwseek::watch(&playbin, software);
        // Frames come to us as RGBA and are drawn into the window.
        let sink = gst_app::AppSink::builder().caps(&gst::Caps::builder("video/x-raw").field("format", "RGBA").build()).max_buffers(2).drop(true).build();
        let convert = gst::parse::bin_from_description("videoconvert ! videoscale", true).ok();
        if let Some(bin) = convert {
            let full = gst::Bin::new();
            let _ = full.add_many([bin.upcast_ref::<gst::Element>(), sink.upcast_ref()]);
            let _ = bin.link(&sink);
            if let Some(pad) = bin.static_pad("sink") {
                if let Ok(g) = gst::GhostPad::with_target(&pad) {
                    let _ = full.add_pad(&g);
                }
            }
            playbin.set_property("video-sink", &full);
        }
        let show = move |sample: gst::Sample| {
            let Some(caps) = sample.caps() else { return };
            let Some(st) = caps.structure(0) else { return };
            let (Ok(wd), Ok(ht)) = (st.get::<i32>("width"), st.get::<i32>("height")) else { return };
            let Some(buf) = sample.buffer() else { return };
            let Ok(map) = buf.map_readable() else { return };
            let bytes = glib::Bytes::from(map.as_slice());
            let tex = gdk::MemoryTexture::new(wd, ht, gdk::MemoryFormat::R8g8b8a8, &bytes, (wd * 4) as usize);
            let _ = tx.try_send(tex.upcast());
        };
        let first = show.clone();
        sink.set_callbacks(
            gst_app::AppSinkCallbacks::builder()
                // (After a jump while it's paused, this is all that comes.)
                .new_preroll(move |s| {
                    first(s.pull_preroll().map_err(|_| gst::FlowError::Eos)?);
                    Ok(gst::FlowSuccess::Ok)
                })
                .new_sample(move |s| {
                    show(s.pull_sample().map_err(|_| gst::FlowError::Eos)?);
                    Ok(gst::FlowSuccess::Ok)
                })
                .build(),
        );
        let failed: Rc<Cell<bool>> = Default::default();
        let f = failed.clone();
        let watch = playbin
            .bus()?
            .add_watch_local(move |_, msg| {
                if let gst::MessageView::Error(_) = msg.view() {
                    f.set(true);
                }
                glib::ControlFlow::Continue
            })
            .ok()?;
        Some(Film { hand: Hand::new(&playbin)?, failed, playbin, still: Still::default(), software, _watch: watch })
    }

    /// Every jump goes through here.
    fn jump(&self, ms: i64) {
        self.still.jump(ms.max(0) as u64);
        self.hand.seek(ms);
    }

    /// The phone's video decoder was sent somewhere and no picture came from there: broken from now on. Where that was.
    fn never(&self, front: bool) -> Option<i64> {
        if self.software {
            return None;
        }
        let to = self.still.never(&self.playbin, front)?;
        self.failed.set(true);
        Some(to as i64)
    }

    fn is_broken(&self) -> bool {
        self.failed.get() || self.hand.stuck_ms() > HANGS_MS
    }
}

/// Test builds only (CHATCTRL_TEST_FILM=hang or error): the first film goes wrong as the phone's video decoder can.
#[cfg(feature = "testhooks")]
fn goes_wrong(hand: &Hand) {
    static ONCE: std::sync::Once = std::sync::Once::new();
    let how = std::env::var("CHATCTRL_TEST_FILM").unwrap_or_default();
    if how.is_empty() {
        return;
    }
    ONCE.call_once(|| {
        hand.run(move |pb| match (how.as_str(), pb.bus()) {
            ("hang", _) => std::thread::sleep(std::time::Duration::from_secs(90)),
            (_, Some(bus)) => drop(bus.post(gst::message::Error::builder(gst::CoreError::Failed, "Resource busy").src(pb).build())),
            _ => {}
        });
    });
}

/// A video, played with GStreamer into the window.
pub fn video(win: &Window, client: &Client, source: MediaSource, name: String, caption: Option<String>) {
    let pic = gtk::Picture::builder().content_fit(gtk::ContentFit::Contain).hexpand(true).vexpand(true).build();
    let play = gtk::Button::builder().icon_name("media-playback-pause-symbolic").css_classes(["circular", "osd"]).tooltip_text(t("Pause")).build();
    let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 1.0, 0.001);
    scale.set_hexpand(true);
    let time = gtk::Label::builder().label("0:00").css_classes(["numeric", "caption"]).build();
    let controls = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    controls.add_css_class("ctrl-island");
    controls.set_margin_start(12);
    controls.set_margin_end(12);
    controls.append(&play);
    controls.append(&scale);
    controls.append(&time);
    controls.set_valign(gtk::Align::End);
    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(&pic));
    let foot = gtk::Box::new(gtk::Orientation::Vertical, 0);
    foot.set_valign(gtk::Align::End);
    if let Some(c) = caption_label(caption.as_deref()) {
        foot.append(&c);
    }
    foot.append(&controls);
    overlay.add_overlay(&foot);
    let stack = gtk::Stack::new();
    stack.add_named(&crate::ui::util::loading_page(t("Loading…")), Some("loading"));
    stack.add_named(&overlay, Some("video"));
    let (page, _) = shell(win, &name, &stack, client, &source, &name);
    win.push(&page);
    crate::ui::room::voice::stop();
    // Only here: when the page goes, the player is stopped, on its own thread.
    let pipeline: Rc<RefCell<Option<Film>>> = Default::default();
    // Whether it is to play; and whether it waits for that, because the page can't be seen now.
    let (playing, away) = (Rc::new(Cell::new(true)), Rc::new(Cell::new(false)));
    // Closed while the video was still coming in: it must not start playing out of sight.
    let closed = Rc::new(Cell::new(false));
    {
        let (p, closed) = (pipeline.clone(), closed.clone());
        page.connect_hidden(move |_| {
            closed.set(true);
            p.borrow_mut().take();
        });
        // The lock over it: paused, and on from there after unlocking.
        // (Also when it comes in only then.)
        let (p, p2, playing, away, away2) = (pipeline.clone(), pipeline.clone(), playing.clone(), away.clone(), away.clone());
        crate::ui::covered::watch(
            &page,
            move || {
                away.set(true);
                if let Some(pb) = p.borrow().as_ref().map(|f| &f.hand) {
                    pb.set_state(gst::State::Paused);
                }
            },
            move || {
                away2.set(false);
                if let Some(pb) = p2.borrow().as_ref().filter(|_| playing.get()).map(|f| &f.hand) {
                    pb.set_state(gst::State::Playing);
                }
            },
        );
    }
    let (w, c) = (win.clone(), client.clone());
    rt::spawn_local(async move {
        let dir = media::open_dir().join(uuid::Uuid::new_v4().to_string());
        let path = match rt::run(media::download_to(c, source, dir, if name.is_empty() { "video.mp4".into() } else { name })).await {
            Ok(p) => p,
            Err(e) => {
                w.toast(&crate::ui::util::humanize(&e));
                return;
            }
        };
        if closed.get() {
            return;
        }
        if !crate::ui::room::voice::init() {
            w.toast(t("Couldn't play this"));
            return;
        }
        let Ok(uri) = glib::filename_to_uri(&path, None) else {
            w.toast(t("Couldn't play this"));
            return;
        };
        let (tx, rx) = async_channel::bounded::<gdk::Texture>(2);
        {
            let pic = pic.clone();
            rt::spawn_local(async move {
                while let Ok(tex) = rx.recv().await {
                    pic.set_paintable(Some(&tex));
                }
            });
        }
        let Some(film) = Film::new(tx.clone(), false) else {
            w.toast(t("Couldn't play this"));
            return;
        };
        film.hand.load(uri.to_string(), if away.get() { gst::State::Paused } else { gst::State::Playing });
        stack.set_visible_child_name("video");
        pipeline.replace(Some(film));
        {
            let (pb, playing) = (pipeline.clone(), playing.clone());
            play.connect_clicked(move |p| {
                let pb = pb.borrow();
                let Some(film) = pb.as_ref() else { return };
                let pb = &film.hand;
                // At the end: from the start again.
                let end = matches!((pb.place.position(playing.get()), pb.place.duration()), (Some(pos), Some(d)) if pos + 300 >= d);
                if end {
                    film.jump(0);
                }
                let on = end || !playing.get();
                pb.set_state(if on { gst::State::Playing } else { gst::State::Paused });
                playing.set(on);
                shows_play(p, !on);
            });
        }
        {
            let pb = pipeline.clone();
            scale.connect_change_value(move |_, _, v| {
                if let Some(film) = pb.borrow().as_ref() {
                    if let Some(d) = film.hand.place.duration() {
                        film.jump((d as f64 * v) as i64);
                    }
                }
                glib::Propagation::Proceed
            });
        }
        // It hangs, or can't go on: a button opens it again where it was, without the phone's video decoder.
        let at = Rc::new(Cell::new(0));
        let again = gtk::Button::builder().label(t("Try again")).css_classes(["pill"]).halign(gtk::Align::Center).build();
        stack.add_named(&adw::StatusPage::builder().icon_name("dialog-warning-symbolic").title(t("The video stopped.")).child(&again).build(), Some("stopped"));
        {
            let (st, p, at, playing, away) = (stack.downgrade(), pipeline.clone(), at.clone(), playing.clone(), away.clone());
            again.connect_clicked(move |_| {
                // (The one that hangs is let go of on its own thread, however long that takes.)
                let (Some(st), Some(film)) = (st.upgrade(), Film::new(tx.clone(), true)) else { return };
                // (A film that was paused stays paused.)
                film.hand.load(uri.to_string(), if away.get() || !playing.get() { gst::State::Paused } else { gst::State::Playing });
                if at.get() > 0 {
                    film.jump(at.get());
                }
                p.replace(Some(film));
                st.set_visible_child_name("video");
            });
        }
        glib::timeout_add_local(std::time::Duration::from_millis(250), move || {
            let film = pipeline.borrow();
            let Some(film) = film.as_ref() else { return glib::ControlFlow::Break };
            if film.is_broken() {
                stack.set_visible_child_name("stopped");
                return glib::ControlFlow::Continue;
            }
            let front = stack.is_mapped() && stack.root().and_downcast::<gtk::Window>().is_some_and(|w| w.is_active() && !w.is_suspended());
            if let Some(to) = film.never(front) {
                // "Try again" goes on from there.
                at.set(to);
                return glib::ControlFlow::Continue;
            }
            let pb = &film.hand;
            #[cfg(feature = "testhooks")]
            if at.get() > 3000 {
                goes_wrong(pb);
            }
            if let (Some(pos), Some(d)) = (pb.place.position(playing.get()), pb.place.duration()) {
                let pos = pos.min(d);
                at.set(pos);
                scale.set_value(pos as f64 / d as f64);
                time.set_label(&format!("{} / {}", media::duration(pos as u64), media::duration(d as u64)));
                shows_play(&play, !(playing.get() && pos + 300 < d));
            }
            glib::ControlFlow::Continue
        });
    });
}
