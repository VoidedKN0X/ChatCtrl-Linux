// SPDX-License-Identifier: GPL-3.0-only
//! QR codes (Qr.kt): drawing one, and reading one from the camera (GStreamer) or from a picture
//! of the code (a screenshot, or a photo taken with another app). With CameraCtrl installed, also
//! from a photo taken there for this (`cameractrl --take-photo FILE`), for phones whose camera
//! GStreamer can't open.

use std::cell::RefCell;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use adw::prelude::*;
use gst::prelude::*;
use gtk::{gdk, gio, glib};

use crate::i18n::t;
use crate::ui::{widgets::*, window::Window};

/// The QR code for [data] as a picture (black on white, with a quiet zone).
pub fn texture(data: &[u8]) -> Option<gdk::Texture> {
    let (size, px) = pixels(data)?;
    Some(gdk::MemoryTexture::new(size as i32, size as i32, gdk::MemoryFormat::G8, &glib::Bytes::from_owned(px), size).upcast())
}

/// The QR code for [data] as greyscale pixels: (width and height, one byte per pixel).
fn pixels(data: &[u8]) -> Option<(usize, Vec<u8>)> {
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
    Some((size, px))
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

/// A picture's longest side above which a smaller copy is read first (a camera's photo).
const LARGE: i32 = 2000;

fn decode_file(path: &Path) -> Option<Vec<u8>> {
    crate::picsize::file_opens(path, crate::picsize::OWN).then_some(())?;
    let pb = gtk::gdk_pixbuf::Pixbuf::from_file(path).ok()?;
    let pb = pb.apply_embedded_orientation().unwrap_or(pb);
    // A photo of many megapixels: the code reads quicker, and more often, from a smaller copy.
    let longest = pb.width().max(pb.height());
    if longest > LARGE {
        let (w, h) = (pb.width() * 1600 / longest, pb.height() * 1600 / longest);
        if let Some(code) = pb.scale_simple(w.max(1), h.max(1), gtk::gdk_pixbuf::InterpType::Bilinear).and_then(|small| decode_pixbuf(&small)) {
            return Some(code);
        }
    }
    decode_pixbuf(&pb)
}

fn decode_pixbuf(pb: &gtk::gdk_pixbuf::Pixbuf) -> Option<Vec<u8>> {
    let (w, h, n, stride) = (pb.width() as usize, pb.height() as usize, pb.n_channels() as usize, pb.rowstride() as usize);
    let bytes = pb.read_pixel_bytes();
    let grey: Vec<u8> = (0..h).flat_map(|y| (0..w).map(move |x| (y, x))).map(|(y, x)| {
        let i = y * stride + x * n;
        ((bytes[i] as u32 * 30 + bytes[i + 1] as u32 * 59 + bytes[i + 2] as u32 * 11) / 100) as u8
    }).collect();
    decode_grey(w, h, &grey, w)
}

/// CameraCtrl, when it is installed: it takes one photo for another app (`--take-photo FILE`).
fn camera_program() -> Option<PathBuf> {
    glib::find_program_in_path("cameractrl")
}

/// The command that has CameraCtrl take one photo into [file].
fn photo_command(program: &Path, file: &Path) -> Vec<OsString> {
    vec![program.into(), "--take-photo".into(), file.into()]
}

/// Where the photo of a code is kept while it is read: ChatCtrl's own cache folder.
fn photo_dir() -> PathBuf {
    glib::user_cache_dir().join("chatctrl").join("qr")
}

/// The file CameraCtrl writes the photo of a code to: for this user only (0600, in a 0700 folder),
/// empty until a photo is taken, and deleted when this goes away, whatever happened.
struct TempPhoto {
    path: PathBuf,
}

impl TempPhoto {
    fn new_in(dir: &Path) -> std::io::Result<TempPhoto> {
        use std::os::unix::fs::OpenOptionsExt;
        crate::data::guard::private_dir(dir)?;
        // A photo left by a run that was stopped halfway.
        for old in std::fs::read_dir(dir)?.flatten() {
            if old.file_name().to_string_lossy().starts_with("code-") {
                let _ = std::fs::remove_file(old.path());
            }
        }
        let path = dir.join(format!("code-{}.jpg", uuid::Uuid::new_v4()));
        std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path)?;
        Ok(TempPhoto { path })
    }

    /// Whether a photo was taken (nothing is written when it is cancelled there).
    fn taken(&self) -> bool {
        std::fs::metadata(&self.path).is_ok_and(|m| m.len() > 0)
    }

    /// The QR code in the photo, read the same way as a picture you open.
    fn decode(&self) -> Option<Vec<u8>> {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&self.path, std::fs::Permissions::from_mode(0o600));
        decode_file(&self.path)
    }
}

impl Drop for TempPhoto {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// A page that reads a QR code: the camera when there is one, a photo taken with CameraCtrl when
/// that is installed, or a picture of the code.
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
    let photo_b = pill(t("Take a picture of the code"), false, |_| {});
    photo_b.set_halign(gtk::Align::Center);
    let camera_app = camera_program();
    photo_b.set_visible(camera_app.is_some());
    content.append(&photo_b);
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
        // The lock over it: the camera stops, and films again after unlocking.
        let (p, p2) = (pipeline.clone(), pipeline.clone());
        crate::ui::covered::watch(
            &page,
            move || {
                if let Some(pl) = p.borrow().as_ref() {
                    let _ = pl.set_state(gst::State::Null);
                }
            },
            move || {
                if let Some(pl) = p2.borrow().as_ref() {
                    let _ = pl.set_state(gst::State::Playing);
                }
            },
        );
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
            crate::data::away::expect_return();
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
    // A photo from CameraCtrl: it opens for one photo ("Use photo" or "Retake" there), the photo goes
    // to ChatCtrl's own cache folder only, and is deleted once it has been read.
    if let Some(program) = camera_app {
        let (w, done, pipeline, p, pic, status) = (win.clone(), done.clone(), pipeline.clone(), page.clone(), pic.clone(), status.clone());
        photo_b.connect_clicked(move |b| {
            let Ok(photo) = TempPhoto::new_in(&photo_dir()) else {
                w.toast(t("Couldn't open the camera"));
                return;
            };
            // CameraCtrl needs the camera: the live view here lets go of it.
            if let Some(pl) = pipeline.borrow_mut().take() {
                let _ = pl.set_state(gst::State::Null);
                pic.set_paintable(gdk::Paintable::NONE);
            }
            status.set_label(t("Take a picture of the code, or open one."));
            status.set_visible(true);
            let command = photo_command(&program, &photo.path);
            let args: Vec<&std::ffi::OsStr> = command.iter().map(|a| a.as_os_str()).collect();
            let Ok(child) = gio::Subprocess::newv(&args, gio::SubprocessFlags::NONE) else {
                w.toast(t("Couldn't open the camera"));
                return;
            };
            crate::data::away::expect_return();
            b.set_sensitive(false);
            let (w, done, p, b) = (w.clone(), done.clone(), p.clone(), b.clone());
            crate::rt::spawn_local(async move {
                let _ = child.wait_future().await;
                b.set_sensitive(true);
                // No photo: it was cancelled there. The file goes away with [photo] either way.
                if !photo.taken() {
                    return;
                }
                let code = gio::spawn_blocking(move || photo.decode()).await.ok().flatten();
                // This page was closed meanwhile: nothing to continue.
                if p.parent().is_none() {
                    return;
                }
                match code {
                    Some(c) => done(c),
                    None => w.toast(t("No QR code found in that picture")),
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

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    /// A folder of this test's own, under the build's temporary folder.
    fn test_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("chatctrl-qr-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    /// A picture as PNG. None where GTK's picture writer doesn't start: it works in a sandbox, which root in a
    /// container doesn't get.
    fn saved(pb: &gtk::gdk_pixbuf::Pixbuf) -> Option<Vec<u8>> {
        pb.save_to_bufferv("png", &[]).inspect_err(|e| eprintln!("no PNG here, skipped: {e}")).ok()
    }

    /// A PNG of the QR code for [data], [scale] times the size [pixels] draws it at.
    fn png(data: &[u8], scale: usize) -> Option<Vec<u8>> {
        let (size, px) = pixels(data).expect("code");
        let big = size * scale;
        let mut rgb = Vec::with_capacity(big * big * 3);
        for y in 0..big {
            for x in 0..big {
                rgb.extend_from_slice(&[px[(y / scale) * size + x / scale]; 3]);
            }
        }
        let pb = gtk::gdk_pixbuf::Pixbuf::from_bytes(&glib::Bytes::from_owned(rgb), gtk::gdk_pixbuf::Colorspace::Rgb, false, 8, big as i32, big as i32, (big * 3) as i32);
        saved(&pb)
    }

    #[test]
    fn photo_command_line() {
        let cmd = photo_command(Path::new("/usr/bin/cameractrl"), Path::new("/home/alice/.cache/chatctrl/qr/code-1.jpg"));
        assert_eq!(cmd, vec![OsString::from("/usr/bin/cameractrl"), OsString::from("--take-photo"), OsString::from("/home/alice/.cache/chatctrl/qr/code-1.jpg")]);
    }

    #[test]
    fn photo_stays_in_the_apps_cache() {
        let dir = photo_dir();
        assert!(dir.starts_with(glib::user_cache_dir()));
        assert!(dir.ends_with("chatctrl/qr"));
    }

    #[test]
    fn temp_photo_is_private_and_removed() {
        let dir = test_dir("life");
        let photo = TempPhoto::new_in(&dir).expect("temp photo");
        let path = photo.path.clone();
        assert_eq!(path.parent(), Some(dir.as_path()));
        assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        // Nothing taken yet (as when the photo is cancelled in the camera app).
        assert!(!photo.taken());
        assert_eq!(photo.decode(), None);
        drop(photo);
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn temp_photo_clears_leftovers_only() {
        let dir = test_dir("left");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("code-old.jpg"), b"x").unwrap();
        std::fs::write(dir.join("other.txt"), b"x").unwrap();
        let photo = TempPhoto::new_in(&dir).expect("temp photo");
        assert!(!dir.join("code-old.jpg").exists());
        assert!(dir.join("other.txt").exists());
        assert!(photo.path.exists());
        drop(photo);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reads_the_code_from_a_taken_photo() {
        let dir = test_dir("read");
        let text = b"https://example.org/sign-in?device=alice-phone";
        let Some(code) = png(text, 1) else { return };
        let photo = TempPhoto::new_in(&dir).expect("temp photo");
        // The camera app writes the photo next to the file and renames it over it, readable by more.
        let tmp = dir.join("incoming.tmp");
        std::fs::write(&tmp, code).unwrap();
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o644)).unwrap();
        std::fs::rename(&tmp, &photo.path).unwrap();
        assert!(photo.taken());
        assert_eq!(photo.decode().as_deref(), Some(&text[..]));
        assert_eq!(std::fs::metadata(&photo.path).unwrap().permissions().mode() & 0o777, 0o600);
        let path = photo.path.clone();
        drop(photo);
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reads_the_code_from_a_large_photo() {
        let dir = test_dir("large");
        let text = b"example.org test code";
        let Some(bytes) = png(text, 10) else { return };
        let photo = TempPhoto::new_in(&dir).expect("temp photo");
        std::fs::write(&photo.path, &bytes).unwrap();
        let pb = gtk::gdk_pixbuf::Pixbuf::from_file(&photo.path).expect("picture");
        assert!(pb.width() > LARGE);
        assert_eq!(photo.decode().as_deref(), Some(&text[..]));
        drop(photo);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_photo_without_a_code() {
        let dir = test_dir("none");
        let pb = gtk::gdk_pixbuf::Pixbuf::new(gtk::gdk_pixbuf::Colorspace::Rgb, false, 8, 64, 64).expect("picture");
        pb.fill(0xffffffff);
        let Some(white) = saved(&pb) else { return };
        let photo = TempPhoto::new_in(&dir).expect("temp photo");
        std::fs::write(&photo.path, white).unwrap();
        assert!(photo.taken());
        assert_eq!(photo.decode(), None);
        let path = photo.path.clone();
        drop(photo);
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
