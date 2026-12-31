// SPDX-License-Identifier: GPL-3.0-only
//! Pictures and files from the homeserver (MediaFetcher.kt): thumbnails for the chat, full
//! pictures for the viewer, and attachments to open or save. Decrypted copies handed to other
//! apps live in ChatCtrl's own cache for up to a day, and are deleted when the app locks.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use matrix_sdk::media::{MediaFormat, MediaRequestParameters, MediaThumbnailSettings};
use matrix_sdk::ruma::events::room::MediaSource;
use matrix_sdk::ruma::UInt;
use matrix_sdk::Client;

use crate::i18n::{f, t};
use crate::{picsize, rt};

/// Downloads (or reads from the SDK's media cache) a file or a thumbnail of it. Encrypted files
/// have no server thumbnails, so for those the whole file comes.
pub async fn bytes(client: Client, source: MediaSource, thumb: Option<u32>) -> anyhow::Result<Vec<u8>> {
    let format = match (&source, thumb) {
        (MediaSource::Plain(_), Some(px)) => MediaFormat::Thumbnail(MediaThumbnailSettings::new(UInt::from(px), UInt::from(px))),
        _ => MediaFormat::File,
    };
    let req = MediaRequestParameters { source: source.clone(), format };
    match client.media().get_media_content(&req, true).await {
        Ok(b) => Ok(b),
        // Some servers can't thumbnail every type: fall back to the file.
        Err(_) if thumb.is_some() => Ok(client.media().get_media_content(&MediaRequestParameters { source, format: MediaFormat::File }, true).await?),
        Err(e) => Err(e.into()),
    }
}

fn source_key(source: &MediaSource, px: u32) -> String {
    match source {
        MediaSource::Plain(u) => format!("{u}@{px}"),
        MediaSource::Encrypted(f) => format!("{}@{px}", f.url),
    }
}

/// A decoded picture: a still, or an animated GIF/WebP.
#[derive(Clone)]
pub enum Decoded {
    Still(gdk::Texture),
    Animated(gtk::gdk_pixbuf::PixbufAnimation, i32),
}

/// What [decode] gives back from another thread: animations are opened on the main loop.
pub enum Raw {
    Still(gdk::Texture),
    Animated(Vec<u8>),
}

impl Raw {
    pub fn finish(self, max: i32) -> Option<Decoded> {
        match self {
            Raw::Still(t) => Some(Decoded::Still(t)),
            Raw::Animated(data) => {
                let stream = gio::MemoryInputStream::from_bytes(&glib::Bytes::from_owned(data));
                gtk::gdk_pixbuf::PixbufAnimation::from_stream(&stream, gio::Cancellable::NONE).ok().map(|a| Decoded::Animated(a, max))
            }
        }
    }
}

impl Decoded {
    pub fn first(&self) -> gdk::Texture {
        match self {
            Decoded::Still(t) => t.clone(),
            Decoded::Animated(a, max) => pixbuf_texture(&scale(&a.static_image().unwrap_or_else(|| a.iter(None).pixbuf()), *max)),
        }
    }
}

pub fn pixbuf_texture(p: &gtk::gdk_pixbuf::Pixbuf) -> gdk::Texture {
    let format = if p.has_alpha() { gdk::MemoryFormat::R8g8b8a8 } else { gdk::MemoryFormat::R8g8b8 };
    gdk::MemoryTexture::new(p.width(), p.height(), format, &p.read_pixel_bytes(), p.rowstride() as usize).upcast()
}

/// All frames of an animation are kept in memory, 4 bytes for each pixel: a GIF of half a megabyte took 14 GB.
/// So many pixels in all its frames may be kept; of a larger one the first frame is shown.
const KEPT: u64 = 64_000_000;

/// Whether this is an animation that may play.
fn plays(data: &[u8]) -> bool {
    let n = frames(data) as u64;
    n > 1 && picsize::size(data).is_some_and(|(w, h)| picsize::pixels(w, h).saturating_mul(n) <= KEPT)
}

/// The frames of a GIF, a WebP or a PNG; 1 for any other.
fn frames(b: &[u8]) -> u32 {
    let mut n = 0;
    if b.starts_with(b"GIF8") {
        // The palette of a part whose flags are `f`.
        let palette = |f: u8| if f & 0x80 != 0 { 3 << ((f & 7) + 1) } else { 0 };
        let mut at = 13 + b.get(10).map_or(0, |f| palette(*f));
        while let Some(kind) = b.get(at) {
            at += match kind {
                0x2C => {
                    n += 1;
                    11 + b.get(at + 9).map_or(0, |f| palette(*f))
                }
                0x21 => 2,
                _ => break,
            };
            // Its data: blocks with their length in front, up to an empty one.
            while let Some(len) = b.get(at).filter(|l| **l > 0) {
                at += 1 + *len as usize;
            }
            at += 1;
        }
    } else if b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WEBP") {
        let mut at = 12;
        while let Some(head) = b.get(at..at + 8) {
            n += head.starts_with(b"ANMF") as u32;
            let len = u32::from_le_bytes([head[4], head[5], head[6], head[7]]) as usize;
            at = at.saturating_add(8 + (len & 1)).saturating_add(len).min(b.len());
        }
    } else if b.starts_with(b"\x89PNG") {
        // (The number stands in a part before the first picture.)
        let mut at = 8;
        while let Some(head) = b.get(at..at + 12) {
            match &head[4..8] {
                b"acTL" => return u32::from_be_bytes([head[8], head[9], head[10], head[11]]),
                b"IDAT" => break,
                _ => {}
            }
            at = at.saturating_add(12 + u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize).min(b.len());
        }
    }
    n.max(1)
}

/// Decodes a picture, scaled down to at most [max] pixels on its longest side. Runs anywhere.
/// (Not one with too many pixels, or a drawing: a small file can take all the phone's memory.)
pub fn decode(data: &[u8], max: i32) -> Option<Raw> {
    picsize::sent_opens(data).then_some(())?;
    decode_own(data, max)
}

/// [decode] for a picture of the user's own.
pub fn decode_own(data: &[u8], max: i32) -> Option<Raw> {
    picsize::opens(data, picsize::OWN).then_some(())?;
    let _turn = picsize::turn_for(data);
    let bytes = glib::Bytes::from(data);
    if plays(data) {
        let stream = gio::MemoryInputStream::from_bytes(&bytes);
        if gtk::gdk_pixbuf::PixbufAnimation::from_stream(&stream, gio::Cancellable::NONE).is_ok_and(|a| !a.is_static_image()) {
            return Some(Raw::Animated(data.to_vec()));
        }
    }
    let stream = gio::MemoryInputStream::from_bytes(&bytes);
    let pb = gtk::gdk_pixbuf::Pixbuf::from_stream_at_scale(&stream, max, max, true, gio::Cancellable::NONE).ok()?;
    let pb = pb.apply_embedded_orientation().unwrap_or(pb);
    Some(Raw::Still(pixbuf_texture(&pb)))
}

fn scale(pb: &gtk::gdk_pixbuf::Pixbuf, max: i32) -> gtk::gdk_pixbuf::Pixbuf {
    let (w, h) = (pb.width(), pb.height());
    if w <= max && h <= max {
        return pb.clone();
    }
    let k = max as f64 / w.max(h) as f64;
    pb.scale_simple(((w as f64 * k) as i32).max(1), ((h as f64 * k) as i32).max(1), gtk::gdk_pixbuf::InterpType::Bilinear).unwrap_or_else(|| pb.clone())
}

thread_local! {
    static CACHE: RefCell<HashMap<String, Decoded>> = RefCell::new(HashMap::new());
    static ORDER: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

fn remember(key: String, d: Decoded) {
    CACHE.with(|c| c.borrow_mut().insert(key.clone(), d));
    ORDER.with(|o| {
        let mut o = o.borrow_mut();
        o.push(key);
        if o.len() > 150 {
            let old = o.remove(0);
            CACHE.with(|c| c.borrow_mut().remove(&old));
        }
    });
}

/// Loads a picture (thumbnail of [px] or the file) and calls [done] on the main loop.
pub fn load(client: &Client, source: MediaSource, px: u32, done: impl FnOnce(Option<Decoded>) + 'static) {
    load_or(client, source, px, move |r| done(r.ok()));
}

/// Why a picture doesn't show.
enum Failed {
    /// It didn't come: another try may bring it.
    Later,
    /// The server doesn't have it (any more) or keeps it to itself, or it can't be shown.
    Never,
}

fn failed(e: &anyhow::Error) -> Failed {
    use matrix_sdk::ruma::api::error::ErrorKind;
    match e.downcast_ref::<matrix_sdk::Error>().and_then(|e| e.client_api_error_kind()) {
        Some(ErrorKind::NotFound | ErrorKind::Forbidden { .. }) => Failed::Never,
        _ => Failed::Later,
    }
}

fn load_or(client: &Client, source: MediaSource, px: u32, done: impl FnOnce(Result<Decoded, Failed>) + 'static) {
    let key = source_key(&source, px);
    if let Some(d) = CACHE.with(|c| c.borrow().get(&key).cloned()) {
        done(Ok(d));
        return;
    }
    let client = client.clone();
    rt::spawn_local(async move {
        let thumb = (px <= 800).then_some(px);
        let decoded = rt::run(async move {
            let data = bytes(client, source, thumb).await.map_err(|e| failed(&e))?;
            let max = (px as i32).max(64);
            decode(&data, max.max(320)).ok_or(Failed::Never)
        })
        .await
        .and_then(|r| r.finish(px.max(320) as i32).ok_or(Failed::Never));
        if let Ok(d) = &decoded {
            // (Large ones aren't kept: they are made again from the downloaded file.)
            if px <= 800 {
                remember(key, d.clone());
            }
        }
        done(decoded);
    });
}

/// Shows [d] in [pic], playing it when animated (while the picture is on screen).
pub fn show(pic: &gtk::Picture, d: &Decoded) {
    match d {
        Decoded::Still(t) => pic.set_paintable(Some(t)),
        Decoded::Animated(anim, max) => {
            let iter = anim.iter(None);
            pic.set_paintable(Some(&pixbuf_texture(&scale(&iter.pixbuf(), *max))));
            fn tick(weak: glib::WeakRef<gtk::Picture>, iter: gtk::gdk_pixbuf::PixbufAnimationIter, max: i32) {
                let delay = iter.delay_time().map(|d| d.as_millis() as u64).unwrap_or(100).max(20);
                glib::timeout_add_local_once(std::time::Duration::from_millis(delay), move || {
                    let Some(p) = weak.upgrade() else { return };
                    if p.is_mapped() && iter.advance(std::time::SystemTime::now()) {
                        p.set_paintable(Some(&pixbuf_texture(&scale(&iter.pixbuf(), max))));
                    }
                    tick(weak, iter, max);
                });
            }
            tick(pic.downgrade(), iter, *max);
        }
    }
}

/// A picture that fills itself from the homeserver. [px] is the wanted size.
pub fn picture(client: &Client, source: MediaSource, px: u32) -> gtk::Picture {
    let pic = gtk::Picture::builder().content_fit(gtk::ContentFit::Cover).can_shrink(true).build();
    fill(&pic, client, source, px, show);
    pic
}

/// Fills [pic] from the homeserver; `put` shows what came. One that didn't come is asked for again
/// when it comes into view and when the server is back.
pub fn fill(pic: &gtk::Picture, client: &Client, source: MediaSource, px: u32, put: fn(&gtk::Picture, &Decoded)) {
    pic.add_css_class("media-loading");
    ask(pic, client, source, px, put, 0);
}

fn ask(pic: &gtk::Picture, client: &Client, source: MediaSource, px: u32, put: fn(&gtk::Picture, &Decoded), times: u32) {
    // (Weak: a session that was closed isn't kept by a picture that waits.)
    let (weak, again) = (pic.downgrade(), client.downgrade());
    load_or(client, source.clone(), px, move |r| {
        let Some(p) = weak.upgrade() else { return };
        p.remove_css_class("media-loading");
        match r {
            Ok(d) => {
                p.remove_css_class("no-picture");
                put(&p, &d);
            }
            Err(why) => {
                p.add_css_class("no-picture");
                if matches!(why, Failed::Later) {
                    let ask = move |p: &gtk::Picture| {
                        if let Some(c) = again.get() {
                            ask(p, &c, source, px, put, times + 1);
                        }
                    };
                    wait(&p, times, Box::new(ask));
                }
            }
        }
    });
}

/// A picture that didn't come.
struct Missing {
    pic: glib::WeakRef<gtk::Picture>,
    ask: Box<dyn FnOnce(&gtk::Picture)>,
    /// Not before this, or a server that is down is asked at every scroll.
    from: std::time::Instant,
}

thread_local! {
    static MISSING: RefCell<Vec<Missing>> = const { RefCell::new(Vec::new()) };
    /// The scrolled pages that are watched.
    static WATCHED: RefCell<Vec<glib::WeakRef<gtk::Adjustment>>> = const { RefCell::new(Vec::new()) };
    static LOOKING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The pause before a picture that failed [times] times before is asked for again: 5 s up to 5 minutes.
fn pause(times: u32) -> std::time::Duration {
    std::time::Duration::from_secs((5u64 << times.min(6)).min(300))
}

fn wait(pic: &gtk::Picture, times: u32, ask: Box<dyn FnOnce(&gtk::Picture)>) {
    MISSING.with(|m| m.borrow_mut().push(Missing { pic: pic.downgrade(), ask, from: std::time::Instant::now() + pause(times) }));
    if times > 0 {
        return;
    }
    pic.connect_map(|p| {
        watch(p);
        look_soon();
    });
    if pic.is_mapped() {
        watch(pic);
    }
}

fn scroller(w: &impl IsA<gtk::Widget>) -> Option<gtk::ScrolledWindow> {
    w.ancestor(gtk::ScrolledWindow::static_type()).and_downcast()
}

fn watch(pic: &gtk::Picture) {
    let Some(adj) = scroller(pic).map(|s| s.vadjustment()) else { return };
    let new = WATCHED.with(|w| {
        let mut w = w.borrow_mut();
        w.retain(|a| a.upgrade().is_some());
        let new = !w.iter().any(|a| a.upgrade().as_ref() == Some(&adj));
        if new {
            w.push(adj.downgrade());
        }
        new
    });
    if new {
        adj.connect_value_changed(|_| look_soon());
    }
}

fn look_soon() {
    if MISSING.with(|m| m.borrow().is_empty()) || LOOKING.with(|l| l.replace(true)) {
        return;
    }
    glib::timeout_add_local_once(std::time::Duration::from_millis(300), || {
        LOOKING.with(|l| l.set(false));
        look();
    });
}

/// Asks again for the missing pictures that are in view.
fn look() {
    let now = std::time::Instant::now();
    let in_view = |p: &gtk::Picture| {
        p.is_mapped() && scroller(p).is_none_or(|s| p.compute_bounds(&s).is_some_and(|b| b.y() + b.height() > 0.0 && b.y() < s.height() as f32))
    };
    let mut due = vec![];
    MISSING.with(|m| {
        let mut m = m.borrow_mut();
        for x in std::mem::take(&mut *m) {
            match x.pic.upgrade() {
                None => {}
                Some(p) if x.from <= now && in_view(&p) => due.push((p, x.ask)),
                Some(_) => m.push(x),
            }
        }
    });
    for (p, ask) in due {
        ask(&p);
    }
}

/// The server answers again: the pictures in view now, the others as soon as they come into view.
pub fn back() {
    let now = std::time::Instant::now();
    MISSING.with(|m| m.borrow_mut().iter_mut().for_each(|x| x.from = now));
    look_soon();
}

/// Where decrypted copies handed to other apps go (cleared when ChatCtrl locks).
pub fn open_dir() -> PathBuf {
    gtk::glib::user_cache_dir().join("chatctrl").join("open")
}

/// Deletes the decrypted copies (on lock, and those older than a day at start).
pub fn clear_open_dir(all: bool) {
    let dir = open_dir();
    let Ok(entries) = std::fs::read_dir(&dir) else { return };
    for e in entries.flatten() {
        let old = e.metadata().ok().and_then(|m| m.modified().ok()).and_then(|m| m.elapsed().ok()).is_some_and(|age| age.as_secs() > 86400);
        if all || old {
            let _ = std::fs::remove_dir_all(e.path());
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Deletes the voice messages an earlier run left behind: what was sent, or still waits to be sent, is kept by the
/// Matrix store. Once a run, before anything can be recorded in it.
pub fn clear_voice() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| clear_voice_in(&open_dir().join("voice")));
}

fn clear_voice_in(dir: &std::path::Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let ours = e.file_name().to_str().and_then(|n| n.strip_prefix("voice-")?.strip_suffix(".ogg")).is_some_and(|id| uuid::Uuid::parse_str(id).is_ok());
        // (Not a link, nor a folder.)
        if ours && e.file_type().is_ok_and(|t| t.is_file()) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

fn safe_name(name: &str) -> String {
    let n: String = name.chars().map(|c| if c == '/' || c == '\\' || c.is_control() { '_' } else { c }).collect();
    let n = n.trim_start_matches('.').to_string();
    if n.is_empty() { "file".into() } else { n }
}

/// Downloads [source] into a file named [name] in a fresh folder of [dir].
pub async fn download_to(client: Client, source: MediaSource, dir: PathBuf, name: String) -> anyhow::Result<PathBuf> {
    let data = bytes(client, source, None).await?;
    std::fs::create_dir_all(&dir)?;
    let mut path = dir.join(safe_name(&name));
    // Don't overwrite: "name (2).ext".
    let mut n = 2;
    while path.exists() {
        let p = std::path::Path::new(&name);
        let stem = p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "file".into());
        let ext = p.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
        path = dir.join(safe_name(&format!("{stem} ({n}){ext}")));
        n += 1;
    }
    std::fs::write(&path, data)?;
    Ok(path)
}

/// Opens an attachment in the app the phone uses for its type.
pub fn open(win: &crate::ui::window::Window, client: &Client, source: MediaSource, name: String) {
    win.toast(&f("Downloading {name}…", &[("name", &name)]));
    let (client, w) = (client.clone(), win.clone());
    rt::spawn_local(async move {
        let dir = open_dir().join(uuid::Uuid::new_v4().to_string());
        match rt::run(download_to(client, source, dir, name)).await {
            Ok(path) => {
                crate::data::away::expect_return();
                gtk::FileLauncher::new(Some(&gio::File::for_path(&path))).launch(Some(w.widget()), gio::Cancellable::NONE, {
                    let w = w.clone();
                    move |r| {
                        if let Err(e) = r {
                            if !e.matches(gtk::DialogError::Dismissed) {
                                w.toast(&f("Couldn't open: {error}", &[("error", &e.message())]));
                            }
                        }
                    }
                });
            }
            Err(e) => w.toast(&f("Couldn't open: {error}", &[("error", &crate::ui::util::humanize(&e))])),
        }
    });
}

/// Saves an attachment to Downloads/ChatCtrl.
pub fn save(win: &crate::ui::window::Window, client: &Client, source: MediaSource, name: String) {
    let (client, w) = (client.clone(), win.clone());
    rt::spawn_local(async move {
        let dir = glib::user_special_dir(glib::UserDirectory::Downloads).unwrap_or_else(|| glib::home_dir().join("Downloads")).join("ChatCtrl");
        match rt::run(download_to(client, source, dir, name)).await {
            Ok(_) => w.toast(t("Saved to Downloads/ChatCtrl")),
            Err(e) => w.toast(&f("Couldn't save: {error}", &[("error", &crate::ui::util::humanize(&e))])),
        }
    });
}

/// "1.2 MB" (AttachmentPlan.formatSize).
pub fn human_size(bytes: u64) -> String {
    let b = bytes as f64;
    if b < 1024.0 {
        format!("{bytes} B")
    } else if b < 1024.0 * 1024.0 {
        format!("{:.0} KB", b / 1024.0)
    } else if b < 1024.0 * 1024.0 * 1024.0 {
        format!("{:.1} MB", b / 1024.0 / 1024.0)
    } else {
        format!("{:.1} GB", b / 1024.0 / 1024.0 / 1024.0)
    }
}

/// "1:05" for a duration in milliseconds.
pub fn duration(ms: u64) -> String {
    let s = ms / 1000;
    format!("{}:{:02}", s / 60, s % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_left_over_voice_messages_go() {
        let dir = std::env::temp_dir().join(format!("chatctrl-voice-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir.join(format!("voice-{}.ogg", uuid::Uuid::nil()))).unwrap();
        let left = dir.join(format!("voice-{}.ogg", uuid::Uuid::new_v4()));
        let keep = ["voice-note.ogg", "voice-.ogg", "holiday.ogg", "voice-6b7a1c5e-0000-4000-8000-000000000000.ogg.part"].map(|n| dir.join(n));
        for f in keep.iter().chain([&left]) {
            std::fs::write(f, "x").unwrap();
        }
        let link = dir.join(format!("voice-{}.ogg", uuid::Uuid::max()));
        std::os::unix::fs::symlink(&keep[0], &link).unwrap();
        clear_voice_in(&dir);
        assert!(!left.exists());
        assert!(keep.iter().all(|f| f.exists()) && link.exists());
        assert!(dir.join(format!("voice-{}.ogg", uuid::Uuid::nil())).is_dir());
        // (No folder yet: nothing to do.)
        clear_voice_in(&dir.join("none"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A GIF of w x h with n frames of one pixel, with a palette and an extension before each.
    fn gif(w: u16, h: u16, n: u32) -> Vec<u8> {
        let mut b = b"GIF89a".to_vec();
        b.extend(w.to_le_bytes());
        b.extend(h.to_le_bytes());
        b.extend([0x80, 0, 0, 0, 0, 0, 255, 255, 255]);
        for _ in 0..n {
            b.extend([0x21, 0xF9, 4, 0, 10, 0, 0, 0, 0x2C, 0, 0, 0, 0, 1, 0, 1, 0, 0x80, 1, 2, 3, 4, 5, 6, 2, 2, 0x44, 1, 0]);
        }
        b.push(0x3B);
        b
    }

    fn webp(w: u32, h: u32, n: u32) -> Vec<u8> {
        let mut b = b"RIFF\0\0\0\0WEBPVP8X".to_vec();
        b.extend([10, 0, 0, 0, 2, 0, 0, 0]);
        b.extend(&(w - 1).to_le_bytes()[..3]);
        b.extend(&(h - 1).to_le_bytes()[..3]);
        b.extend(b"ANIM\x06\0\0\0\0\0\0\0\0\0");
        for _ in 0..n {
            b.extend(b"ANMF\x03\0\0\0abc\0");
        }
        b
    }

    fn png(w: u32, h: u32, n: Option<u32>) -> Vec<u8> {
        let mut b = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        b.extend(w.to_be_bytes());
        b.extend(h.to_be_bytes());
        b.extend([8, 2, 0, 0, 0, 0, 0, 0, 0]);
        if let Some(n) = n {
            b.extend(b"\0\0\0\x08acTL");
            b.extend(n.to_be_bytes());
            b.extend([0; 8]);
        }
        b.extend(b"\0\0\0\x01IDATx\0\0\0\0");
        b
    }

    /// A picture that keeps failing is asked for less and less often, and never less than every 5 minutes.
    #[test]
    fn pauses_grow() {
        let secs: Vec<u64> = (0..9).map(|n| super::pause(n).as_secs()).collect();
        assert_eq!(secs, [5, 10, 20, 40, 80, 160, 300, 300, 300]);
        assert_eq!(super::pause(u32::MAX).as_secs(), 300);
    }

    #[test]
    fn a_large_animation_shows_its_first_frame() {
        assert_eq!((frames(&gif(9, 9, 1)), frames(&gif(9, 9, 7)), frames(&webp(9, 9, 7)), frames(&png(9, 9, Some(7))), frames(&png(9, 9, None))), (1, 7, 7, 7, 1));
        // Ten seconds of 500 x 500 play, 6000 x 6000 doesn't.
        assert!(plays(&gif(500, 500, 100)) && plays(&webp(500, 500, 100)) && plays(&png(500, 500, Some(100))));
        assert!(!plays(&gif(6000, 6000, 100)) && !plays(&webp(6000, 6000, 100)) && !plays(&png(6000, 6000, Some(100))));
        assert!(!plays(&gif(500, 500, 1)) && !plays(&png(500, 500, None)) && !plays(b"") && !plays(b"GIF89a"));
        // Cut off anywhere: counted as far as it goes, and never past the end.
        for whole in [gif(9, 9, 3), webp(9, 9, 3), png(9, 9, Some(3))] {
            for end in 0..whole.len() {
                assert!(frames(&whole[..end]) <= 3);
            }
        }
        // Lengths that point past the end.
        assert_eq!(frames(b"RIFF\0\0\0\0WEBPANMF\xFF\xFF\xFF\xFF"), 1);
        assert_eq!(frames(b"\x89PNG\r\n\x1a\n\xFF\xFF\xFF\xFFIHDR0000"), 1);
    }
}
