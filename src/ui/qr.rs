// SPDX-License-Identifier: GPL-3.0-only
//! QR codes (Qr.kt): drawing one, and reading one from the camera (GStreamer) or from a picture
//! of the code (a screenshot, or a photo taken with another app).

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gst::prelude::*;
use gtk::{gdk, gio, glib};

use crate::i18n::t;
use crate::ui::{widgets::*, window::Window};

/// The QR code for [data] as a picture (black on white, with a quiet zone).
pub fn texture(data: &[u8]) -> Option<gdk::Texture> {
    let code = qrcode::QrCode::with_error_correction_level(data, qrcode::EcLevel::L).ok()?;
    let n = code.width();
    let quiet = 4;
    let scale = 8;
    let size = (n + 2 * quiet) * scale;
    let colors = code.to_colors();
    let mut px = vec![255u8; size * size];
    for y in 0..n {
        for x in 0..n {
            if colors[y * n + x] == qrcode::Color::Dark {
                for dy in 0..scale {
                    let row = (y + quiet) * scale + dy;
                    let start = row * size + (x + quiet) * scale;
                    px[start..start + scale].fill(0);
                }
            }
        }
    }
    Some(gdk::MemoryTexture::new(size as i32, size as i32, gdk::MemoryFormat::G8, &glib::Bytes::from_owned(px), size).upcast())
}

/// Reads a QR code from greyscale pixels; returns its raw bytes.
pub fn decode_grey(w: usize, h: usize, px: &[u8], stride: usize) -> Option<Vec<u8>> {
    let mut img = rqrr::PreparedImage::prepare_from_greyscale(w, h, |x, y| px[y * stride + x]);
    for grid in img.detect_grids() {
        let mut out = Vec::new();
        if grid.decode_to(&mut out).is_ok() && !out.is_empty() {
            return Some(out);
        }
    }
    None
}

fn decode_file(path: &std::path::Path) -> Option<Vec<u8>> {
    let pb = gtk::gdk_pixbuf::Pixbuf::from_file(path).ok()?;
    let pb = pb.apply_embedded_orientation().unwrap_or(pb);
    let (w, h, n, stride) = (pb.width() as usize, pb.height() as usize, pb.n_channels() as usize, pb.rowstride() as usize);
    let bytes = pb.read_pixel_bytes();
    let grey: Vec<u8> = (0..h).flat_map(|y| (0..w).map(move |x| (y, x))).map(|(y, x)| {
        let i = y * stride + x * n;
        ((bytes[i] as u32 * 30 + bytes[i + 1] as u32 * 59 + bytes[i + 2] as u32 * 11) / 100) as u8
    }).collect();
    decode_grey(w, h, &grey, w)
}

/// A page that reads a QR code: the camera when there is one, or a picture of the code.
pub fn scan(win: &Window, title: &str, hint: &str, on_result: impl Fn(Vec<u8>) + 'static) {
    let content = vbox(12);
    let pic = gtk::Picture::builder().content_fit(gtk::ContentFit::Cover).vexpand(true).hexpand(true).build();
    pic.add_css_class("camera-view");
    let frame = gtk::Overlay::new();
    frame.set_child(Some(&pic));
    let status = label(t("Starting the camera…"), &["dim-label"]);
    status.set_halign(gtk::Align::Center);
    status.set_valign(gtk::Align::Center);
    frame.add_overlay(&status);
    frame.set_size_request(-1, 320);
    content.append(&frame);
    let hint_l = para(hint, &[]);
    hint_l.set_margin_start(12);
    hint_l.set_margin_end(12);
    content.append(&hint_l);
    let file_b = pill(t("Open a picture of the code"), false, |_| {});
    file_b.set_halign(gtk::Align::Center);
    file_b.set_margin_bottom(18);
    content.append(&file_b);
    let (page, _, _) = page(title, &content);
    win.push(&page);

    let on_result: Rc<dyn Fn(Vec<u8>)> = Rc::new(on_result);
    let pipeline: Rc<RefCell<Option<gst::Pipeline>>> = Default::default();
    let done = {
        let (w, p, pipeline, on_result) = (win.clone(), page.clone(), pipeline.clone(), on_result.clone());
        Rc::new(move |data: Vec<u8>| {
            if let Some(pl) = pipeline.borrow_mut().take() {
                let _ = pl.set_state(gst::State::Null);
            }
            w.close_page(&p);
            on_result(data);
        })
    };
    {
        let pipeline = pipeline.clone();
        page.connect_hidden(move |_| {
            if let Some(pl) = pipeline.borrow_mut().take() {
                let _ = pl.set_state(gst::State::Null);
            }
        });
    }
    {
        let (w, done) = (win.clone(), done.clone());
        file_b.connect_clicked(move |_| {
            let dialog = gtk::FileDialog::builder().modal(true).build();
            let filters = gio::ListStore::new::<gtk::FileFilter>();
            let f = gtk::FileFilter::new();
            f.add_mime_type("image/*");
            filters.append(&f);
            dialog.set_filters(Some(&filters));
            crate::data::lock::expect_return();
            let (w2, done) = (w.clone(), done.clone());
            dialog.open(Some(w.widget()), gio::Cancellable::NONE, move |r| {
                let Ok(file) = r else { return };
                match file.path().and_then(|p| decode_file(&p)) {
                    Some(d) => done(d),
                    None => w2.toast(t("No QR code found in that picture")),
                }
            });
        });
    }
    // The camera: frames in greyscale; every few are checked for a code on another thread.
    if !crate::ui::room::voice::init() {
        status.set_label(t("No camera found. Open a picture of the code instead."));
        return;
    }
    let mut started = None;
    for src in ["pipewiresrc", "libcamerasrc", "v4l2src", "autovideosrc"] {
        if gst::ElementFactory::find(src).is_none() {
            continue;
        }
        let desc = format!("{src} ! videoconvert ! videoscale ! video/x-raw,format=GRAY8,width=640,height=480,pixel-aspect-ratio=1/1 ! appsink name=sink max-buffers=1 drop=true sync=false");
        let Ok(pl) = gst::parse::launch(&desc) else { continue };
        let Ok(pl) = pl.downcast::<gst::Pipeline>() else { continue };
        if pl.set_state(gst::State::Playing).is_err() {
            let _ = pl.set_state(gst::State::Null);
            continue;
        }
        let (res, _, _) = pl.state(gst::ClockTime::from_seconds(4));
        if res.is_err() {
            let _ = pl.set_state(gst::State::Null);
            continue;
        }
        started = Some(pl);
        break;
    }
    let Some(pl) = started else {
        status.set_label(t("No camera found. Open a picture of the code instead."));
        return;
    };
    status.set_visible(false);
    let sink = pl.by_name("sink").and_then(|s| s.downcast::<gst_app::AppSink>().ok());
    pipeline.replace(Some(pl));
    let Some(sink) = sink else { return };
    let (tx, rx) = async_channel::bounded::<(gdk::Texture, Option<Vec<u8>>)>(2);
    let counter = std::sync::atomic::AtomicU32::new(0);
    sink.set_callbacks(
        gst_app::AppSinkCallbacks::builder()
            .new_sample(move |s| {
                let sample = s.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                let (Some(caps), Some(buf)) = (sample.caps(), sample.buffer()) else { return Ok(gst::FlowSuccess::Ok) };
                let Some(st) = caps.structure(0) else { return Ok(gst::FlowSuccess::Ok) };
                let (Ok(w), Ok(h)) = (st.get::<i32>("width"), st.get::<i32>("height")) else { return Ok(gst::FlowSuccess::Ok) };
                let Ok(map) = buf.map_readable() else { return Ok(gst::FlowSuccess::Ok) };
                let stride = ((w + 3) / 4 * 4) as usize;
                let data = map.as_slice();
                let tex: gdk::Texture = gdk::MemoryTexture::new(w, h, gdk::MemoryFormat::G8, &glib::Bytes::from(data), stride).upcast();
                let n = counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let code = if n % 3 == 0 { decode_grey(w as usize, h as usize, data, stride) } else { None };
                let _ = tx.try_send((tex, code));
                Ok(gst::FlowSuccess::Ok)
            })
            .build(),
    );
    crate::rt::spawn_local(async move {
        while let Ok((tex, code)) = rx.recv().await {
            pic.set_paintable(Some(&tex));
            if let Some(c) = code {
                done(c);
                break;
            }
        }
    });
}
