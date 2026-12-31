// SPDX-License-Identifier: GPL-3.0-only
//! Voice messages (Voice.kt) with the phone's GStreamer: recording as Ogg/Opus (what Element
//! uses) with the loudness sampled for the waveform, and an inline player for voice messages
//! and audio clips (one at a time): play/pause, a waveform that fills as it plays (tap to seek)
//! and the time.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use gst::prelude::*;
use gtk::{gio, glib};
use matrix_sdk::ruma::events::room::MediaSource;

use super::Ctx;
use crate::i18n::t;
use crate::rt;
use crate::ui::hand::Hand;
use crate::ui::media;

pub fn init() -> bool {
    static OK: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OK.get_or_init(|| gst::init().is_ok())
}

/// A finished recording ready to send.
pub struct VoiceClip {
    pub path: PathBuf,
    pub duration_ms: u64,
    pub waveform: Vec<f32>,
}

pub struct Recorder {
    pipeline: gst::Pipeline,
    path: PathBuf,
    started: std::time::Instant,
    levels: Rc<RefCell<Vec<f32>>>,
    last: Rc<Cell<f32>>,
    /// The microphone went away: nothing more will come out of it.
    broken: Rc<Cell<bool>>,
    _watch: gst::bus::BusWatchGuard,
}

impl Recorder {
    /// (The sound service may take its time, or not answer at all: whatever asks it is on another thread.)
    pub async fn start() -> anyhow::Result<Self> {
        if !init() {
            anyhow::bail!("GStreamer isn't available");
        }
        let dir = media::open_dir().join("voice");
        std::fs::create_dir_all(&dir)?;
        let path = dir.join(format!("voice-{}.ogg", uuid::Uuid::new_v4()));
        // Test builds can record a test tone instead of the microphone.
        let source = if crate::hook!("CHATCTRL_TEST_TONE").is_ok() { "audiotestsrc is-live=true" } else { gio::spawn_blocking(crate::ui::mic::source).await.ok().flatten().ok_or_else(|| anyhow::anyhow!(t("Another app may be using it.")))? };
        let desc = format!(
            "{source} ! audioconvert ! audioresample ! audio/x-raw,rate=48000,channels=1 ! level interval=100000000 post-messages=true ! opusenc bitrate=32000 ! oggmux ! filesink buffer-mode=unbuffered location=\"{}\"",
            path.display()
        );
        let pipeline = gst::parse::launch(&desc)?.downcast::<gst::Pipeline>().map_err(|_| anyhow::anyhow!("not a pipeline"))?;
        let levels: Rc<RefCell<Vec<f32>>> = Default::default();
        let last = Rc::new(Cell::new(0.0f32));
        let bus = pipeline.bus().ok_or_else(|| anyhow::anyhow!("no bus"))?;
        let broken = Rc::new(Cell::new(false));
        let watch = {
            let (levels, last, broken) = (levels.clone(), last.clone(), broken.clone());
            bus.add_watch_local(move |_, msg| {
                if let gst::MessageView::Error(_) = msg.view() {
                    broken.set(true);
                }
                if let gst::MessageView::Element(e) = msg.view() {
                    if let Some(s) = e.structure() {
                        if s.name() == "level" {
                            if let Ok(rms) = s.get::<glib::ValueArray>("rms") {
                                if let Some(db) = rms.iter().next().and_then(|v| v.get::<f64>().ok()) {
                                    // dB to 0–1, with a floor of -50 dB.
                                    let v = ((db + 50.0) / 50.0).clamp(0.0, 1.0) as f32;
                                    last.set(v);
                                    levels.borrow_mut().push(v);
                                }
                            }
                        }
                    }
                }
                glib::ControlFlow::Continue
            })?
        };
        let p = pipeline.clone();
        let playing = glib::future_with_timeout(std::time::Duration::from_secs(5), gio::spawn_blocking(move || p.set_state(gst::State::Playing).is_ok())).await;
        let rec = Self { pipeline, path, started: std::time::Instant::now(), levels, last, broken, _watch: watch };
        if !matches!(playing, Ok(Ok(true))) {
            rec.broken.set(true);
            rec.cancel().await;
            anyhow::bail!(t("Another app may be using it."));
        }
        Ok(rec)
    }

    pub fn elapsed_ms(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }

    pub fn level(&self) -> f32 {
        self.last.get()
    }

    /// Nothing has come from the microphone so far.
    pub fn is_empty(&self) -> bool {
        self.levels.borrow().is_empty()
    }

    async fn finish(&self) {
        let (p, whole) = (self.pipeline.clone(), !self.broken.get());
        let _ = gio::spawn_blocking(move || crate::ui::mic::finish(&p, whole)).await;
    }

    /// Stops and returns the clip, or None if it was too short to be useful.
    pub async fn stop(self) -> Option<VoiceClip> {
        let ms = self.elapsed_ms();
        self.finish().await;
        if ms < 800 {
            let _ = std::fs::remove_file(&self.path);
            return None;
        }
        let waveform = downsample(&self.levels.borrow(), 100);
        // (Ten levels a second: when the sound stopped partway, the message is as long as what was heard.)
        let ms = ms.min(self.levels.borrow().len() as u64 * 100 + 500);
        Some(VoiceClip { path: self.path.clone(), duration_ms: ms, waveform })
    }

    pub async fn cancel(self) {
        self.finish().await;
        let _ = std::fs::remove_file(&self.path);
    }
}

fn downsample(src: &[f32], n: usize) -> Vec<f32> {
    if src.is_empty() {
        return vec![0.0; n.min(30)];
    }
    if src.len() <= n {
        return src.to_vec();
    }
    (0..n)
        .map(|i| {
            let a = i * src.len() / n;
            let b = ((i + 1) * src.len() / n).max(a + 1);
            src[a..b].iter().cloned().fold(0.0, f32::max)
        })
        .collect()
}

// ---- playing

struct Playing {
    key: String,
    /// (When it goes, the player is stopped, on its own thread.)
    hand: Hand,
    /// (True: because it can't be played.)
    on_stop: Box<dyn Fn(bool)>,
}

thread_local! {
    static CURRENT: RefCell<Option<Playing>> = const { RefCell::new(None) };
}

thread_local! {
    static DROPPED: Cell<bool> = const { Cell::new(false) };
}

/// A recording was dropped because the app locked; unlocking says so. Gives what it was before.
pub fn dropped(now: bool) -> bool {
    DROPPED.replace(now)
}

/// Stops whatever voice message or clip is playing.
pub fn stop() {
    ended(false);
}

fn ended(failed: bool) {
    if let Some(p) = CURRENT.with(|c| c.borrow_mut().take()) {
        drop(p.hand);
        (p.on_stop)(failed);
    }
}

fn position() -> Option<(u64, u64)> {
    CURRENT.with(|c| {
        let c = c.borrow();
        let p = c.as_ref()?;
        let pos = p.hand.place.position(true)?;
        Some((pos as u64, p.hand.place.duration().unwrap_or(0) as u64))
    })
}

fn playing_key() -> Option<String> {
    CURRENT.with(|c| c.borrow().as_ref().map(|p| p.key.clone()))
}

fn seek(fraction: f64) {
    CURRENT.with(|c| {
        if let Some(p) = c.borrow().as_ref() {
            if let Some(d) = p.hand.place.duration() {
                p.hand.seek((d as f64 * fraction) as i64);
            }
        }
    });
}

/// Plays a local file (used by the media gallery and the staging preview too).
pub fn play_file(key: String, path: &std::path::Path, on_stop: Box<dyn Fn(bool)>) -> bool {
    stop();
    if !init() {
        return false;
    }
    let Ok(playbin) = gst::ElementFactory::make("playbin").build() else { return false };
    let Ok(uri) = glib::filename_to_uri(path, None) else { return false };
    // Audio only: no video window.
    if let Ok(fake) = gst::ElementFactory::make("fakesink").build() {
        playbin.set_property("video-sink", &fake);
    }
    if let Some(bus) = playbin.bus() {
        let k = key.clone();
        let _ = bus.add_watch_local(move |_, msg| match msg.view() {
            gst::MessageView::Eos(_) | gst::MessageView::Error(_) => {
                if playing_key().as_deref() == Some(k.as_str()) {
                    ended(matches!(msg.view(), gst::MessageView::Error(_)));
                }
                glib::ControlFlow::Break
            }
            _ => glib::ControlFlow::Continue,
        })
        .map(std::mem::forget);
    }
    let Some(hand) = Hand::new(&playbin) else { return false };
    hand.load(uri.to_string(), gst::State::Playing);
    CURRENT.with(|c| c.replace(Some(Playing { key, hand, on_stop })));
    true
}

/// The inline player in a message.
pub fn player(ctx: &Rc<Ctx>, key: String, source: MediaSource, filename: String, duration_ms: u64, wave: Vec<f32>, is_voice: bool) -> gtk::Widget {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    row.add_css_class("audio-player");
    let button = gtk::Button::builder().icon_name("media-playback-start-symbolic").css_classes(["circular", "play-button"]).valign(gtk::Align::Center).tooltip_text(t("Play")).build();
    let bars: Rc<Vec<f32>> = Rc::new(if wave.is_empty() { vec![0.3; 40] } else { wave });
    let progress = Rc::new(Cell::new(0.0f64));
    let area = gtk::DrawingArea::builder().content_height(32).content_width(150).hexpand(true).valign(gtk::Align::Center).build();
    {
        let (bars, progress) = (bars.clone(), progress.clone());
        area.set_draw_func(move |a, cr, w, h| {
            let color = a.color();
            let n = bars.len().clamp(1, 60);
            let step = w as f64 / n as f64;
            for i in 0..n {
                let v = bars[i * bars.len() / n].clamp(0.08, 1.0) as f64;
                let bh = (h as f64 * v).max(3.0);
                let played = (i as f64 + 0.5) / n as f64 <= progress.get();
                cr.set_source_rgba(color.red() as f64, color.green() as f64, color.blue() as f64, if played { 1.0 } else { 0.35 });
                cr.rectangle(i as f64 * step + 1.0, (h as f64 - bh) / 2.0, (step - 2.0).max(1.0), bh);
                let _ = cr.fill();
            }
        });
    }
    let time = gtk::Label::builder().label(media::duration(duration_ms)).css_classes(["caption", "numeric"]).build();
    row.append(&button);
    if !is_voice {
        let col = gtk::Box::new(gtk::Orientation::Vertical, 0);
        col.set_hexpand(true);
        col.append(&gtk::Label::builder().label(&filename).xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::Middle).css_classes(["caption", "heading"]).build());
        col.append(&area);
        row.append(&col);
    } else {
        row.append(&area);
    }
    row.append(&time);

    let click = gtk::GestureClick::new();
    {
        let (key, area) = (key.clone(), area.clone());
        click.connect_released(move |_, _, x, _| {
            if playing_key().as_deref() == Some(key.as_str()) {
                seek((x / area.width().max(1) as f64).clamp(0.0, 1.0));
            }
        });
    }
    area.add_controller(click);

    let client = ctx.session.client.clone();
    let w = ctx.win.clone();
    button.connect_clicked(move |b| {
        if playing_key().as_deref() == Some(key.as_str()) {
            stop();
            return;
        }
        let (b, key, area, time, progress, client, source, filename, w) = (b.clone(), key.clone(), area.clone(), time.clone(), progress.clone(), client.clone(), source.clone(), filename.clone(), w.clone());
        rt::spawn_local(async move {
            // Whether this message is there to be seen: not in another chat, behind the lock or behind another app.
            let seen = {
                let (b, w) = (b.clone(), w.clone());
                move || {
                    let win = w.widget();
                    b.is_mapped() && win.is_visible() && !win.is_suspended() && !crate::ui::cover::shown(win)
                }
            };
            let tell = {
                let (seen, w) = (seen.clone(), w.clone());
                move |text: &str| {
                    if seen() {
                        w.toast(text);
                    }
                }
            };
            let dir = media::open_dir().join("audio");
            let name = if filename.is_empty() { "audio.ogg".to_string() } else { filename.clone() };
            let path = match rt::run(media::download_to(client, source, dir.join(uuid::Uuid::new_v4().to_string()), name)).await {
                Ok(p) => p,
                Err(e) => {
                    tell(&crate::ui::util::humanize(&e));
                    return;
                }
            };
            // Out of sight by the time it came in: it doesn't start by itself then.
            if !seen() {
                return;
            }
            let on_stop = {
                let (b, area, progress, time, tell) = (b.clone(), area.clone(), progress.clone(), time.clone(), tell.clone());
                Box::new(move |failed| {
                    b.set_icon_name("media-playback-start-symbolic");
                    b.set_tooltip_text(Some(t("Play")));
                    progress.set(0.0);
                    area.queue_draw();
                    time.set_label(&media::duration(duration_ms));
                    if failed {
                        tell(t("Couldn't play this"));
                    }
                })
            };
            if !play_file(key.clone(), &path, on_stop) {
                tell(t("Couldn't play this"));
                return;
            }
            b.set_icon_name("media-playback-pause-symbolic");
            b.set_tooltip_text(Some(t("Pause")));
            glib::timeout_add_local(std::time::Duration::from_millis(200), move || {
                if playing_key().as_deref() != Some(key.as_str()) {
                    return glib::ControlFlow::Break;
                }
                if let Some((pos, dur)) = position() {
                    let dur = if dur > 0 { dur } else { duration_ms.max(1) };
                    progress.set(pos as f64 / dur as f64);
                    area.queue_draw();
                    time.set_label(&media::duration(pos));
                }
                glib::ControlFlow::Continue
            });
        });
    });
    row.upcast()
}
