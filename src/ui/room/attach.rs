// SPDX-License-Identifier: GPL-3.0-only
//! Sending pictures, videos and files (AttachmentStaging.kt, AttachmentPlan.kt): up to 20 at
//! once, checked in a strip with thumbnails, names and sizes, with a caption; each goes as its
//! own message in the order shown, with its own upload progress and Retry. Files bigger than
//! the server allows are flagged before sending. Pictures lose their location data first.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};
use matrix_sdk::attachment::{AttachmentInfo, BaseAudioInfo, BaseFileInfo, BaseImageInfo, BaseVideoInfo, Thumbnail};
use matrix_sdk::ruma::events::room::message::TextMessageEventContent;
use matrix_sdk::ruma::{OwnedEventId, UInt};
use matrix_sdk_ui::timeline::AttachmentConfig;

use super::voice::VoiceClip;
use super::Ctx;
use crate::i18n::{plural, t};
use crate::rt;
use crate::ui::{media, util, widgets::*};

pub const MAX_FILES: usize = 20;

#[derive(Clone)]
struct Staged {
    path: PathBuf,
    name: String,
    size: u64,
    mime: String,
}

fn mime_of(path: &Path) -> String {
    let (ct, _) = gio::content_type_guess(Some(path), None::<&[u8]>);
    gio::content_type_get_mime_type(&ct).map(|m| m.to_string()).unwrap_or_else(|| "application/octet-stream".into())
}

fn staged(path: PathBuf) -> Staged {
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "file".into());
    let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    let mime = mime_of(&path);
    Staged { path, name, size, mime }
}

thread_local! {
    /// Files handed to ChatCtrl from outside, for the chat picked for them.
    static SHARED: RefCell<Option<(String, Vec<PathBuf>)>> = const { RefCell::new(None) };
}

/// Files another app handed over, for the chat `room_id`: its page checks them in the send strip.
pub fn share_into(room_id: &str, paths: Vec<PathBuf>) {
    SHARED.with(|s| s.replace(Some((room_id.to_string(), paths))));
}

/// The chat's page is there: files waiting for this chat go to the send strip, once (a share
/// that was cancelled there doesn't come back).
pub fn take_shared(ctx: &Rc<Ctx>) {
    let mine = SHARED.with(|s| {
        let mut s = s.borrow_mut();
        if s.as_ref().is_some_and(|(room, _)| room == ctx.room.room_id().as_str()) { s.take() } else { None }
    });
    if let Some((_, paths)) = mine {
        stage(ctx, paths);
    }
}

/// The check before sending picked files.
pub fn stage(ctx: &Rc<Ctx>, mut paths: Vec<PathBuf>) {
    if paths.is_empty() {
        return;
    }
    if paths.len() > MAX_FILES {
        let left = paths.len() - MAX_FILES;
        ctx.toast(&plural(left as i64, "{n} file was left out: at most {max} at once.", "{n} files were left out: at most {max} at once.", &[("max", &MAX_FILES)]));
        paths.truncate(MAX_FILES);
    }
    let files: Rc<RefCell<Vec<Staged>>> = Rc::new(RefCell::new(paths.into_iter().map(staged).collect()));
    let max_upload: Rc<std::cell::Cell<u64>> = Rc::new(std::cell::Cell::new(u64::MAX));

    let col = vbox(12);
    col.set_margin_start(12);
    col.set_margin_end(12);
    col.set_margin_bottom(18);
    let strip = hbox(8);
    let strip_scroll = gtk::ScrolledWindow::builder().child(&strip).vscrollbar_policy(gtk::PolicyType::Never).propagate_natural_height(true).build();
    col.append(&strip_scroll);
    let warning = label("", &["error", "caption"]);
    warning.set_visible(false);
    col.append(&warning);
    let caption = gtk::Entry::builder().placeholder_text(t("Caption (optional)")).build();
    crate::ui::hint::fits(&caption);
    col.append(&caption);
    let replying = ctx.composer.borrow().as_ref().is_some_and(|c| c.replying());
    let note = label(if replying { t("The caption and the reply go with the first one; the others follow it.") } else { t("The caption goes with the first one.") }, &["dim-label", "caption"]);
    col.append(&note);
    let order = label(t("Each one is sent as its own message, in this order. Stay in this chat until they have all been sent."), &["dim-label", "caption"]);
    col.append(&order);
    let send = gtk::Button::builder().css_classes(["suggested-action", "pill"]).halign(gtk::Align::Center).build();
    col.append(&send);
    let d = sheet(ctx.win.widget(), t("Send attachment"), &col);

    let refresh: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Default::default();
    let do_refresh = {
        let (files, strip, warning, send, max_upload, refresh, d) = (files.clone(), strip.clone(), warning.clone(), send.clone(), max_upload.clone(), refresh.clone(), d.clone());
        let client = ctx.session.client.clone();
        let _ = client;
        Rc::new(move || {
            clear(&strip);
            let list = files.borrow().clone();
            if list.is_empty() {
                d.close();
                return;
            }
            let max = max_upload.get();
            let big = list.iter().filter(|f| f.size > max).count();
            for (i, f) in list.iter().enumerate() {
                let tile = vbox(4);
                tile.add_css_class("staged-tile");
                let ov = gtk::Overlay::new();
                let thumb: gtk::Widget = if f.mime.starts_with("image/") {
                    let pic = gtk::Picture::builder().content_fit(gtk::ContentFit::Cover).build();
                    pic.set_size_request(if list.len() == 1 { 260 } else { 96 }, if list.len() == 1 { 200 } else { 96 });
                    let (p2, path) = (pic.clone(), f.path.clone());
                    rt::spawn_local(async move {
                        let raw = rt::run(async move { std::fs::read(&path).ok().and_then(|b| media::decode_own(&b, 400)) }).await;
                        match raw.and_then(|r| r.finish(400)) {
                            Some(d) => media::show(&p2, &d),
                            None => p2.add_css_class("no-picture"),
                        }
                    });
                    pic.upcast()
                } else {
                    let icon = if f.mime.starts_with("video/") { "video-x-generic-symbolic" } else if f.mime.starts_with("audio/") { "audio-x-generic-symbolic" } else { "text-x-generic-symbolic" };
                    let b = gtk::Box::new(gtk::Orientation::Vertical, 0);
                    b.set_size_request(96, 96);
                    b.add_css_class("staged-icon");
                    let img = gtk::Image::builder().icon_name(icon).pixel_size(40).vexpand(true).build();
                    b.append(&img);
                    b.upcast()
                };
                ov.set_child(Some(&thumb));
                let rm = gtk::Button::builder().icon_name("window-close-symbolic").css_classes(["circular", "osd"]).halign(gtk::Align::End).valign(gtk::Align::Start).tooltip_text(crate::i18n::f("Remove {name}", &[("name", &f.name)])).build();
                {
                    let (files, refresh) = (files.clone(), refresh.clone());
                    rm.connect_clicked(move |_| {
                        files.borrow_mut().remove(i);
                        if let Some(r) = refresh.borrow().clone() {
                            r();
                        }
                    });
                }
                ov.add_overlay(&rm);
                tile.append(&ov);
                tile.append(&gtk::Label::builder().label(&f.name).ellipsize(gtk::pango::EllipsizeMode::Middle).max_width_chars(12).css_classes(["caption"]).build());
                let size = if f.size > max { t("Too big").to_string() } else { media::human_size(f.size) };
                let sl = gtk::Label::builder().label(size).css_classes(["caption", "dim-label"]).build();
                if f.size > max {
                    sl.add_css_class("error");
                }
                tile.append(&sl);
                strip.append(&tile);
            }
            warning.set_visible(big > 0);
            warning.set_label(&plural(
                big as i64,
                "{n} file is bigger than your server allows ({max}). Remove it to send the rest.",
                "{n} files are bigger than your server allows ({max}). Remove them to send the rest.",
                &[("max", &media::human_size(max))],
            ));
            send.set_sensitive(big == 0);
            let n = list.len() as i64;
            send.set_label(&if n == 1 { t("Send").to_string() } else { plural(n, "Send {n}", "Send {n}", &[]) });
        }) as Rc<dyn Fn()>
    };
    refresh.replace(Some(do_refresh.clone()));
    // The refresh closure holds itself (through `refresh`): let go when the sheet closes.
    {
        let refresh = refresh.clone();
        crate::ui::release::on_close(&strip, move || drop(refresh.take()));
    }
    do_refresh();
    {
        let (client, max_upload, r) = (ctx.session.client.clone(), max_upload.clone(), do_refresh.clone());
        rt::spawn_local(async move {
            if let Ok(m) = rt::run(async move { client.load_or_fetch_max_upload_size().await }).await {
                max_upload.set(u64::from(m));
                r();
            }
        });
    }
    let ctx2 = ctx.clone();
    send.connect_clicked(move |_| {
        let list = files.borrow().clone();
        let cap = caption.text().trim().to_string();
        d.close();
        let reply = ctx2.composer.borrow().as_ref().and_then(|c| c.take_reply());
        send_all(&ctx2, list.into_iter().map(|f| f.path).collect(), Some(cap).filter(|c| !c.is_empty()), reply);
    });
}

/// Sends files one after the other (each through the send queue, with its own progress).
pub fn send_all(ctx: &Rc<Ctx>, paths: Vec<PathBuf>, caption: Option<String>, reply: Option<OwnedEventId>) {
    let Some(tl) = ctx.timeline() else { return };
    ctx.sending_new();
    let w = ctx.win.clone();
    rt::spawn_local(async move {
        let mut first = true;
        for path in paths {
            let s = staged(path);
            let (cap, rep) = if first { (caption.clone(), reply.clone()) } else { (None, None) };
            first = false;
            let tl = tl.clone();
            let res = rt::run(async move { send_one(&tl, s, cap, rep).await }).await;
            if let Err(e) = res {
                w.toast(&util::humanize(&e));
            }
        }
    });
}

/// A JPEG thumbnail and the size of a picture.
fn image_thumb(data: &[u8]) -> Option<(Thumbnail, u32, u32)> {
    // (One with too many pixels is sent without a small copy.)
    crate::picsize::opens(data, crate::picsize::OWN).then_some(())?;
    let _turn = crate::picsize::turn_for(data);
    let stream = gio::MemoryInputStream::from_bytes(&glib::Bytes::from(data));
    let pb = gtk::gdk_pixbuf::Pixbuf::from_stream(&stream, gio::Cancellable::NONE).ok()?;
    let pb = pb.apply_embedded_orientation().unwrap_or(pb);
    let (w, h) = (pb.width() as u32, pb.height() as u32);
    let k = (800.0 / w.max(h) as f64).min(1.0);
    let small = pb.scale_simple(((w as f64 * k) as i32).max(1), ((h as f64 * k) as i32).max(1), gtk::gdk_pixbuf::InterpType::Bilinear)?;
    let bytes = small.save_to_bufferv("jpeg", &[("quality", "80")]).ok()?;
    let thumb = Thumbnail {
        size: UInt::from(bytes.len() as u32),
        data: bytes,
        content_type: mime::IMAGE_JPEG,
        width: UInt::from(small.width() as u32),
        height: UInt::from(small.height() as u32),
    };
    Some((thumb, w, h))
}

/// The first frame of a video (JPEG) and its size and length, through GStreamer.
fn video_thumb(path: &Path) -> Option<(Thumbnail, u32, u32, std::time::Duration)> {
    use gst::prelude::*;
    if !super::voice::init() {
        return None;
    }
    let uri = glib::filename_to_uri(path, None).ok()?;
    let desc = format!("uridecodebin uri=\"{uri}\" ! videoconvert ! videoscale ! video/x-raw,format=RGB,pixel-aspect-ratio=1/1 ! appsink name=sink max-buffers=1 drop=false sync=false");
    let pipeline = gst::parse::launch(&desc).ok()?.downcast::<gst::Pipeline>().ok()?;
    let sink = pipeline.by_name("sink")?.downcast::<gst_app::AppSink>().ok()?;
    crate::ui::hwseek::watch(pipeline.upcast_ref(), true);
    pipeline.set_state(gst::State::Paused).ok()?;
    let _ = pipeline.state(gst::ClockTime::from_seconds(5));
    let duration = pipeline.query_duration::<gst::ClockTime>().map(|d| std::time::Duration::from_millis(d.mseconds())).unwrap_or_default();
    let sample = sink.try_pull_preroll(gst::ClockTime::from_seconds(5));
    let _ = pipeline.set_state(gst::State::Null);
    let sample = sample?;
    let caps = sample.caps()?;
    let s = caps.structure(0)?;
    let (w, h) = (s.get::<i32>("width").ok()?, s.get::<i32>("height").ok()?);
    let buf = sample.buffer()?.map_readable().ok()?;
    let stride = ((w * 3 + 3) / 4) * 4;
    let bytes = glib::Bytes::from(buf.as_slice());
    let pb = gtk::gdk_pixbuf::Pixbuf::from_bytes(&bytes, gtk::gdk_pixbuf::Colorspace::Rgb, false, 8, w, h, stride);
    let k = (800.0 / w.max(h) as f64).min(1.0);
    let small = pb.scale_simple(((w as f64 * k) as i32).max(1), ((h as f64 * k) as i32).max(1), gtk::gdk_pixbuf::InterpType::Bilinear)?;
    let jpeg = small.save_to_bufferv("jpeg", &[("quality", "80")]).ok()?;
    Some((
        Thumbnail { size: UInt::from(jpeg.len() as u32), data: jpeg, content_type: mime::IMAGE_JPEG, width: UInt::from(small.width() as u32), height: UInt::from(small.height() as u32) },
        w as u32,
        h as u32,
        duration,
    ))
}

async fn send_one(tl: &matrix_sdk_ui::timeline::Timeline, f: Staged, caption: Option<String>, reply: Option<OwnedEventId>) -> anyhow::Result<()> {
    let mime: mime::Mime = f.mime.parse().unwrap_or(mime::APPLICATION_OCTET_STREAM);
    let mut config = AttachmentConfig { in_reply_to: reply, caption: caption.map(TextMessageEventContent::markdown), ..Default::default() };
    // Our own copy, without location data, for pictures.
    let mut path = f.path.clone();
    let mut size = f.size;
    if f.mime.starts_with("image/") {
        let data = std::fs::read(&f.path)?;
        if let Some(clean) = crate::matrix::exif::strip(&data) {
            let dir = media::open_dir().join("send").join(uuid::Uuid::new_v4().to_string());
            std::fs::create_dir_all(&dir)?;
            path = dir.join(&f.name);
            size = clean.len() as u64;
            std::fs::write(&path, &clean)?;
        }
        let animated = f.mime == "image/gif";
        if let Some((thumb, w, h)) = image_thumb(&data) {
            config.info = Some(AttachmentInfo::Image(BaseImageInfo { width: Some(UInt::from(w)), height: Some(UInt::from(h)), size: UInt::try_from(size).ok(), blurhash: None, is_animated: Some(animated) }));
            if !animated {
                config.thumbnail = Some(thumb);
            }
        }
    } else if f.mime.starts_with("video/") {
        let p = f.path.clone();
        if let Some((thumb, w, h, d)) = tokio::task::spawn_blocking(move || video_thumb(&p)).await.ok().flatten() {
            config.info = Some(AttachmentInfo::Video(BaseVideoInfo { duration: Some(d), width: Some(UInt::from(w)), height: Some(UInt::from(h)), size: UInt::try_from(size).ok(), blurhash: None }));
            config.thumbnail = Some(thumb);
        }
    } else if f.mime.starts_with("audio/") {
        config.info = Some(AttachmentInfo::Audio(BaseAudioInfo { duration: None, size: UInt::try_from(size).ok(), waveform: None }));
    } else {
        config.info = Some(AttachmentInfo::File(BaseFileInfo { size: UInt::try_from(size).ok() }));
    }
    tl.send_attachment(path, mime, config).use_send_queue().await?;
    Ok(())
}

/// Sends a recorded voice message.
pub fn send_voice(ctx: &Rc<Ctx>, clip: VoiceClip, reply: Option<OwnedEventId>) {
    let Some(tl) = ctx.timeline() else { return };
    ctx.sending_new();
    let w = ctx.win.clone();
    rt::spawn_local(async move {
        let res = rt::run(async move {
            let size = std::fs::metadata(&clip.path).map(|m| m.len()).unwrap_or(0);
            let info = BaseAudioInfo { duration: Some(std::time::Duration::from_millis(clip.duration_ms)), size: UInt::try_from(size).ok(), waveform: Some(clip.waveform.clone()) };
            let config = AttachmentConfig { info: Some(AttachmentInfo::Voice(info)), in_reply_to: reply, ..Default::default() };
            let mime: mime::Mime = "audio/ogg".parse().unwrap();
            tl.send_attachment(clip.path.clone(), mime, config).use_send_queue().await?;
            anyhow::Ok(())
        })
        .await;
        if let Err(e) = res {
            w.toast(&util::humanize(&e));
        }
    });
}
