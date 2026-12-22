// SPDX-License-Identifier: GPL-3.0-only
//! The call screen around Element Call: ChatCtrl's own header (who, how long, whether it is
//! encrypted), its own buttons (microphone, camera, sound output, hang up) and the small call bar
//! the screen folds into while you look at something else. Element Call draws the people and
//! carries the sound and picture; its own header and buttons are switched off.
//!
//! The screen lies over the window's pages (it is not one of them), so a chat opened from a
//! notification, the app lock or Back never take the call's page away: Back folds the call into
//! its bar, and the call ends only with the hang-up button, when the other side ends it, or when
//! the call page stops.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
use gtk::{gio, glib};
use matrix_sdk::widget::{WidgetDriver, WidgetSettings};
use matrix_sdk::Room;
use webkit6::prelude::*;

use super::audio;
use crate::i18n::{f, t};
use crate::rt;
use crate::ui::window::Window;

thread_local! {
    pub(super) static ACTIVE: RefCell<Option<Rc<Call>>> = const { RefCell::new(None) };
}

/// What the connection to the call's media server does.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Link {
    Connecting,
    Up,
    Lost,
}

/// What a call is, decided before its page loads.
#[derive(Clone, Debug)]
pub struct Meta {
    pub encrypted: bool,
    pub direct: bool,
    /// Nobody was in the call when it was opened: this side started it.
    pub outgoing: bool,
    pub audio_only: bool,
}

/// The widgets of the call screen.
pub(super) struct Ui {
    pub root: gtk::Box,
    full: gtk::Box,
    holder: gtk::Box,
    wait: gtk::Box,
    bar: gtk::Box,
    slot: gtk::Box,
    status: gtk::Label,
    bar_status: gtk::Label,
    lock: gtk::Image,
    mic: gtk::Button,
    bar_mic: gtk::Button,
    cam: gtk::Button,
    out: gtk::Button,
    mini: Cell<bool>,
    /// Hung up before the call page was there.
    pub cancelled: Rc<Cell<bool>>,
}

fn round(icon: &str, tip: &str, classes: &[&str]) -> gtk::Button {
    let b = gtk::Button::builder().icon_name(icon).tooltip_text(tip).valign(gtk::Align::Center).build();
    b.add_css_class("circular");
    for c in classes {
        b.add_css_class(c);
    }
    b.update_property(&[gtk::accessible::Property::Label(tip)]);
    b
}

impl Ui {
    pub fn new(win: &Window, title: &str, meta_audio_only: bool) -> Rc<Self> {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("call-screen");
        // ---- the whole screen
        let full = gtk::Box::new(gtk::Orientation::Vertical, 0);
        full.set_vexpand(true);
        let fold = round("go-down-symbolic", t("Back to ChatCtrl"), &["flat", "call-fold"]);
        let name = gtk::Label::builder().label(title).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["call-title"]).build();
        let lock = gtk::Image::from_icon_name("channel-secure-symbolic");
        lock.add_css_class("call-lock");
        let status = gtk::Label::builder().label(t("Connecting…")).css_classes(["call-status", "numeric"]).build();
        let sub = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        sub.set_halign(gtk::Align::Center);
        sub.append(&lock);
        sub.append(&status);
        let who = gtk::Box::new(gtk::Orientation::Vertical, 2);
        who.set_hexpand(true);
        who.set_valign(gtk::Align::Center);
        who.append(&name);
        who.append(&sub);
        let head = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        head.add_css_class("call-head");
        head.append(&fold);
        head.append(&who);
        // The same width as the fold button on the other side keeps the name centred.
        let pad = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        pad.set_size_request(44, 44);
        head.append(&pad);

        let holder = gtk::Box::new(gtk::Orientation::Vertical, 0);
        holder.set_vexpand(true);
        holder.set_hexpand(true);
        let wait = gtk::Box::new(gtk::Orientation::Vertical, 14);
        wait.add_css_class("call-wait");
        wait.set_valign(gtk::Align::Fill);
        wait.set_halign(gtk::Align::Fill);
        let inner = gtk::Box::new(gtk::Orientation::Vertical, 14);
        inner.set_valign(gtk::Align::Center);
        inner.set_vexpand(true);
        let face = adw::Avatar::new(112, Some(title), true);
        face.set_halign(gtk::Align::Center);
        inner.append(&face);
        inner.append(&crate::ui::widgets::spinner());
        wait.append(&inner);
        let body = gtk::Overlay::new();
        body.set_child(Some(&holder));
        body.add_overlay(&wait);
        body.set_vexpand(true);

        let mic = round("audio-input-microphone-symbolic", t("Mute"), &["call-button"]);
        let cam = round("camera-video-symbolic", t("Turn the camera off"), &["call-button"]);
        let out = round("audio-speakers-symbolic", t("Audio output"), &["call-button"]);
        let hang = round("call-stop-symbolic", t("Hang up"), &["call-button", "call-hang"]);
        out.set_visible(audio::available());
        let island = gtk::Box::new(gtk::Orientation::Horizontal, 14);
        island.add_css_class("call-island");
        island.set_halign(gtk::Align::Center);
        for b in [&mic, &cam, &out, &hang] {
            island.append(b);
        }
        full.append(&head);
        full.append(&body);
        full.append(&island);

        // ---- the bar it folds into
        let bar = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        bar.add_css_class("call-bar");
        bar.set_visible(false);
        let slot = gtk::Box::new(gtk::Orientation::Vertical, 0);
        slot.add_css_class("call-slot");
        slot.set_size_request(42, 56);
        slot.set_overflow(gtk::Overflow::Hidden);
        slot.set_valign(gtk::Align::Center);
        let bar_name = gtk::Label::builder().label(title).xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["call-bar-title"]).build();
        let bar_status = gtk::Label::builder().label(t("Connecting…")).xalign(0.0).css_classes(["call-status", "numeric"]).build();
        let bar_who = gtk::Box::new(gtk::Orientation::Vertical, 0);
        bar_who.set_hexpand(true);
        bar_who.set_valign(gtk::Align::Center);
        bar_who.append(&bar_name);
        bar_who.append(&bar_status);
        let bar_mic = round("audio-input-microphone-symbolic", t("Mute"), &["call-button", "small"]);
        let bar_hang = round("call-stop-symbolic", t("Hang up"), &["call-button", "call-hang", "small"]);
        bar.append(&slot);
        bar.append(&bar_who);
        bar.append(&bar_mic);
        bar.append(&bar_hang);
        root.append(&full);
        root.append(&bar);

        let ui = Rc::new(Self { root, full, holder, wait, bar, slot, status, bar_status, lock, mic, bar_mic, cam, out, mini: Cell::new(false), cancelled: Rc::new(Cell::new(false)) });
        let _ = meta_audio_only;

        hang.connect_clicked(|_| super::hang_up());
        bar_hang.connect_clicked(|_| super::hang_up());
        ui.mic.connect_clicked(|_| super::toggle_mute());
        ui.bar_mic.connect_clicked(|_| super::toggle_mute());
        ui.cam.connect_clicked(|_| super::toggle_camera());
        ui.out.connect_clicked(|_| choose_output());
        fold.connect_clicked(|_| super::fold(true));
        // A tap on the bar (not on its buttons) opens the call again.
        let tap = gtk::GestureClick::new();
        tap.connect_released(|g, _, _, _| {
            g.set_state(gtk::EventSequenceState::Claimed);
            super::fold(false);
        });
        bar_who.add_controller(tap);
        let tap = gtk::GestureClick::new();
        tap.set_propagation_phase(gtk::PropagationPhase::Capture);
        tap.connect_released(|g, _, _, _| {
            g.set_state(gtk::EventSequenceState::Claimed);
            super::fold(false);
        });
        ui.slot.add_controller(tap);
        // Back (Escape, Alt+Left, the phone's back gesture) folds the call instead of leaving a page under it.
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(&ui);
        keys.connect_key_pressed(move |_, key, _, mods| {
            let Some(ui) = weak.upgrade() else { return glib::Propagation::Proceed };
            let back = key == gtk::gdk::Key::Escape || key == gtk::gdk::Key::Back || (key == gtk::gdk::Key::Left && mods.contains(gtk::gdk::ModifierType::ALT_MASK));
            if back && !ui.mini.get() && ui.root.parent().is_some() {
                super::fold(true);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        win.widget().add_controller(keys.clone());
        let w = win.widget().downgrade();
        ui.root.connect_destroy(move |_| {
            if let Some(w) = w.upgrade() {
                w.remove_controller(&keys);
            }
        });
        ui.set_encrypted(true);
        ui
    }

    pub fn set_encrypted(&self, on: bool) {
        self.lock.set_icon_name(Some(if on { "channel-secure-symbolic" } else { "channel-insecure-symbolic" }));
        self.lock.set_tooltip_text(Some(if on { t("End-to-end encrypted") } else { t("Not encrypted") }));
        if on {
            self.lock.remove_css_class("warning");
        } else {
            self.lock.add_css_class("warning");
        }
    }

    fn set_status(&self, text: &str) {
        if self.status.label() != text {
            self.status.set_label(text);
            self.bar_status.set_label(text);
        }
    }

    fn set_mic(&self, on: bool) {
        for b in [&self.mic, &self.bar_mic] {
            b.set_icon_name(if on { "audio-input-microphone-symbolic" } else { "microphone-disabled-symbolic" });
            let tip = if on { t("Mute") } else { t("Unmute") };
            b.set_tooltip_text(Some(tip));
            b.update_property(&[gtk::accessible::Property::Label(tip)]);
            if on {
                b.remove_css_class("off");
            } else {
                b.add_css_class("off");
            }
        }
    }

    fn set_cam(&self, on: bool) {
        self.cam.set_icon_name(if on { "camera-video-symbolic" } else { "camera-disabled-symbolic" });
        let tip = if on { t("Turn the camera off") } else { t("Turn the camera on") };
        self.cam.set_tooltip_text(Some(tip));
        self.cam.update_property(&[gtk::accessible::Property::Label(tip)]);
        if on {
            self.cam.remove_css_class("off");
        } else {
            self.cam.add_css_class("off");
        }
    }

    /// Takes the screen off the window.
    pub fn close(&self, win: &Window) {
        if self.root.parent().is_some() {
            win.fx().remove_overlay(&self.root);
        }
    }
}

pub(super) struct Call {
    pub widget_id: String,
    pub room_id: String,
    pub title: String,
    pub view: webkit6::WebView,
    pub win: Window,
    pub ui: Rc<Ui>,
    pub meta: Meta,
    audio_on: Cell<bool>,
    video_on: Cell<bool>,
    /// When Element Call said it joined (monotonic µs).
    joined: Cell<Option<i64>>,
    /// When somebody else was first in the call with us.
    talking: Cell<Option<i64>>,
    others: Cell<usize>,
    link: Cell<Link>,
    ending: Cell<bool>,
    router: audio::Router,
    tick: RefCell<Option<glib::SourceId>>,
    _tasks: Vec<rt::TaskGuard>,
    /// What keeps the phone awake for the length of the call.
    awake: u32,
    noted: Cell<bool>,
    voice_forced: Cell<bool>,
}

impl Drop for Call {
    fn drop(&mut self) {
        if self.awake != 0 {
            self.win.app().uninhibit(self.awake);
        }
        if let Some(id) = self.tick.take() {
            id.remove();
        }
        self.router.finish();
        // The output sheet belongs to the call: it goes with it.
        if let Some(d) = OUT_SHEET.with(|o| o.take()).and_then(|w| w.upgrade()) {
            d.close();
        }
    }
}

thread_local! {
    static OUT_SHEET: RefCell<Option<glib::WeakRef<adw::Dialog>>> = const { RefCell::new(None) };
}

/// While a call runs the phone neither blanks and locks its screen for lack of touches nor goes to
/// sleep (the screen after five minutes without a touch, on battery sleep after fifteen): a call
/// can't survive its page being put to sleep or the network going down.
pub(super) fn stay_awake(win: &Window) -> u32 {
    win.app().inhibit(Some(win.widget()), gtk::ApplicationInhibitFlags::IDLE | gtk::ApplicationInhibitFlags::SUSPEND, Some(t("A call is running")))
}

/// Runs in the bundled call page before its own code: every connection it makes bundles its
/// streams on one transport (see inside), and ChatCtrl hears how the connections do, for
/// "Reconnecting…".
const WATCH: &str = r#"
(function() {
  if (window.__chatCtrlPcs) return;
  var O = window.RTCPeerConnection; if (!O) return;
  window.__chatCtrlPcs = [];
  var last = '';
  function tell() {
    var s = 'connecting', up = false, lost = false;
    window.__chatCtrlPcs.forEach(function(pc) {
      if (pc.connectionState === 'connected') up = true;
      if (pc.connectionState === 'failed' || pc.connectionState === 'disconnected') lost = true;
    });
    s = lost ? 'lost' : (up ? 'up' : 'connecting');
    if (s !== last) { last = s; try { window.webkit.messageHandlers.chatctrl.postMessage(JSON.stringify({chatctrl: 'link', state: s})); } catch (e) {} }
  }
  // The media sections of a session description: [lines before the first m=], [section], …
  function sections(sdp) {
    var out = [[]];
    sdp.split(/\r?\n/).forEach(function(l) { if (l.indexOf('m=') === 0) out.push([]); if (l !== '') out[out.length - 1].push(l); });
    return out;
  }
  function has(sec, start) { return sec.some(function(l) { return l.indexOf(start) === 0; }); }
  function mid(sec) { var m = sec.filter(function(l) { return l.indexOf('a=mid:') === 0; })[0]; return m ? m.slice(6) : null; }
  function sending(sec) { return /^m=(audio|video)/.test(sec[0] || '') && (has(sec, 'a=sendonly') || has(sec, 'a=sendrecv')) && !/^m=\S+ 0 /.test(sec[0]); }
  // `offer` with the stream ids (a=ssrc) that `later` knows and it doesn't; `complete` when every sending section has them.
  function named(offer, later) {
    var a = sections(offer), b = sections(later), complete = true;
    a.forEach(function(sec, i) {
      if (i === 0 || !sending(sec) || has(sec, 'a=ssrc:')) return;
      var other = b.filter(function(x, j) { return j > 0 && mid(x) === mid(sec); })[0];
      var ids = other ? other.filter(function(l) { return l.indexOf('a=ssrc:') === 0 || l.indexOf('a=ssrc-group:') === 0; }) : [];
      if (ids.length) Array.prototype.push.apply(sec, ids); else complete = false;
    });
    return { sdp: a.map(function(sec) { return sec.join('\r\n'); }).join('\r\n') + '\r\n', complete: complete };
  }
  window.__chatCtrlNamed = named;
  // The three workarounds below are for WebKitGTK 2.54's GStreamer WebRTC only; libwebrtc needs none.
  if (!OLD_ENGINE) { window.RTCPeerConnection = function(a, b) { var pc = new O(a, b); window.__chatCtrlPcs.push(pc); pc.addEventListener('connectionstatechange', function() { if (pc.connectionState === 'closed') { var i = window.__chatCtrlPcs.indexOf(pc); if (i >= 0) window.__chatCtrlPcs.splice(i, 1); } tell(); }); return pc; }; window.RTCPeerConnection.prototype = O.prototype; Object.setPrototypeOf(window.RTCPeerConnection, O); return; }
  var createOffer = O.prototype.createOffer, setLocal = O.prototype.setLocalDescription, addTransceiver = O.prototype.addTransceiver;
  window.RTCPeerConnection = function(a, b) {
    // This WebKit's WebRTC knows no "balanced" bundling (the default) and then offers every
    // stream on a transport of its own, which LiveKit turns down: nothing would be sent.
    a = Object.assign({}, a || {});
    if (!a.bundlePolicy || a.bundlePolicy === 'balanced') a.bundlePolicy = 'max-bundle';
    var pc = new O(a, b);
    window.__chatCtrlPcs.push(pc);
    pc.addEventListener('connectionstatechange', function() {
      if (pc.connectionState === 'closed') { var i = window.__chatCtrlPcs.indexOf(pc); if (i >= 0) window.__chatCtrlPcs.splice(i, 1); }
      tell();
    });
    // The media server tells what a connection sends apart by the stream ids (SSRCs) its offer
    // names, or by an id inside each packet. This WebKit does neither for a new stream: its
    // packets carry no id, and the offer is written before the stream has its SSRC. Right after
    // the offer is set the SSRC exists, so the offer is read once more and the ids it now names
    // are added to the one that goes to the server. Without this nobody hears or sees this side.
    pc.setLocalDescription = function(d) {
      var p = setLocal.apply(pc, arguments);
      if (!d || d.type !== 'offer' || typeof d.sdp !== 'string') return p;
      return p.then(function() {
        return new Promise(function(resolve) {
          var tries = 0;
          (function again() {
            createOffer.call(pc).then(function(later) {
              var n = named(d.sdp, (later && later.sdp) || '');
              if (n.complete || ++tries >= 8) { try { d.sdp = n.sdp; } catch (e) {} resolve(); } else setTimeout(again, 60);
            }, function() { resolve(); });
          })();
        });
      });
    };
    // One picture stream, not three sizes of it: the sizes are told apart by an id in each
    // packet, which this WebKit doesn't write either.
    pc.addTransceiver = function(t, init) {
      if (init && init.sendEncodings && init.sendEncodings.length > 1) {
        var e = Object.assign({}, init.sendEncodings[init.sendEncodings.length - 1]);
        delete e.rid; delete e.scaleResolutionDownBy;
        init = Object.assign({}, init, { sendEncodings: [e] });
      }
      return addTransceiver.call(pc, t, init);
    };
    return pc;
  };
  window.RTCPeerConnection.prototype = O.prototype;
  Object.setPrototypeOf(window.RTCPeerConnection, O);
})();
"#;


impl Call {
    #[allow(clippy::too_many_arguments)]
    pub fn start(win: &Window, ui: Rc<Ui>, room: Room, title: String, meta: Meta, settings: WidgetSettings, url: &str, domains: &[String]) -> anyhow::Result<Rc<Self>> {
        let widget_id = settings.widget_id().to_owned();
        let room_id = room.room_id().to_string();
        let (view, content) = super::make_view(super::assets_dir(), domains);
        let watch = WATCH.replace("OLD_ENGINE", if super::libwebrtc_engine() { "false" } else { "true" });
        content.add_script(&webkit6::UserScript::new(&watch, webkit6::UserContentInjectedFrames::TopFrame, webkit6::UserScriptInjectionTime::Start, &[], &[]));

        #[cfg(feature = "testhooks")]
        if super::hooks::console_wanted() {
            content.add_script(&webkit6::UserScript::new(super::hooks::CONSOLE_WATCH, webkit6::UserContentInjectedFrames::TopFrame, webkit6::UserScriptInjectionTime::Start, &[], &[]));
        }
        #[cfg(feature = "testhooks")]
        if super::hooks::sdp_wanted() {
            content.add_script(&webkit6::UserScript::new(super::hooks::SDP_WATCH, webkit6::UserContentInjectedFrames::TopFrame, webkit6::UserScriptInjectionTime::Start, &[], &[]));
        }
        // Microphone and camera, asked by the bundled call page only; nothing else, nobody else.
        let audio_only = meta.audio_only;
        view.connect_permission_request(move |v, req| {
            let ours = v.uri().is_some_and(|u| u.starts_with(&format!("{}://app/", super::SCHEME)));
            if let Some(m) = req.downcast_ref::<webkit6::UserMediaPermissionRequest>() {
                // A voice call never gets the camera by itself: turning it on in the call asks again.
                let _ = audio_only;
                if ours && (m.is_for_audio_device() || m.is_for_video_device()) {
                    req.allow();
                } else {
                    req.deny();
                }
            } else if ours && req.is::<webkit6::DeviceInfoPermissionRequest>() {
                req.allow();
            } else {
                req.deny();
            }
            true
        });
        // The call page never navigates anywhere else; links open in the browser.
        view.connect_decide_policy(|_, decision, kind| {
            if kind != webkit6::PolicyDecisionType::NavigationAction && kind != webkit6::PolicyDecisionType::NewWindowAction {
                return false;
            }
            let Some(nav) = decision.downcast_ref::<webkit6::NavigationPolicyDecision>() else { return false };
            let uri = nav.navigation_action().and_then(|a| a.request()).and_then(|r| r.uri()).map(|u| u.to_string()).unwrap_or_default();
            if uri.starts_with(&format!("{}:", super::SCHEME)) && kind == webkit6::PolicyDecisionType::NavigationAction {
                return false;
            }
            if uri.starts_with("https://") {
                let _ = gio::AppInfo::launch_default_for_uri(&uri, gio::AppLaunchContext::NONE);
            }
            decision.ignore();
            true
        });
        // A crashed page ends the call.
        view.connect_web_process_terminated(|_, _| {
            if ACTIVE.with(|a| a.borrow().as_ref().is_some_and(|c| !c.ending.get())) {
                end(Some(t("The call ended unexpectedly")));
            }
        });

        // The SDK's widget driver, on Tokio.
        let (driver, handle) = WidgetDriver::new(settings);
        let handle = Arc::new(handle);
        let driver_room = room.clone();
        let driver_task = rt::rt().spawn(async move {
            let _ = driver.run(driver_room, super::Grant).await;
        });
        let (to_driver, from_page) = async_channel::unbounded::<String>();
        {
            let handle = handle.clone();
            rt::rt().spawn(async move {
                while let Ok(msg) = from_page.recv().await {
                    if !handle.send(msg) {
                        break;
                    }
                }
            });
        }
        // Driver → Element Call: passed as a JSON string literal and parsed in the page, so it can
        // only ever be data.
        let recv_handle = handle.clone();
        let to_page = {
            let view = view.clone();
            rt::forward(
                move || futures_util::stream::unfold(recv_handle, |h| async move { h.recv().await.map(|m| (m, h)) }),
                move |msg: String| super::post_to_page(&view, &msg),
            )
        };
        // Who is in the call, from the room's state.
        let people = {
            let me = room.own_user_id().to_owned();
            let r = room.clone();
            rt::forward(
                move || {
                    let (r, me) = (r.clone(), me.clone());
                    futures_util::stream::unfold((r.subscribe_info(), r, me, true), |(mut sub, r, me, first)| async move {
                        if !first {
                            sub.next().await?;
                        }
                        let n = r.active_room_call_participants().iter().filter(|u| **u != me).count();
                        Some((n, (sub, r, me, false)))
                    })
                },
                |n: usize| {
                    if let Some(c) = current() {
                        c.set_others(n);
                    }
                },
            )
        };

        // Element Call → ChatCtrl and the driver.
        content.connect_script_message_received(Some("chatctrl"), move |_, value| {
            let json = value.to_str().to_string();
            let msg = serde_json::from_str::<serde_json::Value>(&json).unwrap_or_default();
            let Some(call) = current() else { return };
            if let Some(kind) = msg.get("chatctrl").and_then(|k| k.as_str()) {
                #[cfg(feature = "testhooks")]
                if kind == "sdp" {
                    super::hooks::sdp(&msg);
                }
                #[cfg(feature = "testhooks")]
                if kind == "stats" {
                    super::hooks::stats_answer(&msg);
                }
                if kind == "link" {
                    call.set_link(match msg.get("state").and_then(|s| s.as_str()) {
                        Some("up") => Link::Up,
                        Some("lost") => Link::Lost,
                        _ => Link::Connecting,
                    });
                }
                return;
            }
            let action = msg.get("action").and_then(|a| a.as_str()).unwrap_or("");
            let from_widget = msg.get("api").and_then(|a| a.as_str()) == Some("fromWidget") && msg.get("response").is_none();
            let our_reply = msg.get("response").is_some() && msg.get("requestId").and_then(|r| r.as_str()).is_some_and(|r| r.starts_with("chatctrl-"));
            if our_reply {
                // The answer to something ChatCtrl asked (mute, camera): the state it resulted in.
                if action == "io.element.device_mute" {
                    call.mute_state(msg.get("response"));
                }
                return;
            }
            // Element Call's own notices are ChatCtrl's to answer: the driver doesn't know them.
            if from_widget && matches!(action, "io.element.join" | "im.vector.hangup" | "io.element.close" | "io.element.device_mute") {
                let mut reply = msg.clone();
                reply["response"] = serde_json::json!({});
                super::post_to_page(&call.view, &reply.to_string());
                match action {
                    "io.element.join" => call.on_joined(),
                    "io.element.device_mute" => call.mute_state(msg.get("data")),
                    _ => {
                        // Hung up or closed inside Element Call (the other side ended a one-to-one
                        // call, nobody picked up): the screen closes once the page has left.
                        if !call.ending.replace(true) {
                            call.refresh();
                            glib::timeout_add_local_once(std::time::Duration::from_millis(900), || end(None));
                        }
                    }
                }
                return;
            }
            let _ = to_driver.try_send(json);
        });

        ui.set_encrypted(meta.encrypted);
        ui.set_cam(!meta.audio_only);
        ui.holder.append(&view);
        view.load_uri(url);
        let call = Rc::new(Self {
            widget_id,
            room_id,
            title,
            view,
            win: win.clone(),
            ui,
            audio_on: Cell::new(true),
            video_on: Cell::new(!meta.audio_only),
            meta,
            joined: Cell::new(None),
            talking: Cell::new(None),
            others: Cell::new(0),
            link: Cell::new(Link::Connecting),
            ending: Cell::new(false),
            router: audio::Router::default(),
            tick: RefCell::new(None),
            _tasks: vec![to_page, people, rt::TaskGuard::from_handle(driver_task)],
            awake: stay_awake(win),
            noted: Cell::new(false),
            voice_forced: Cell::new(false),
        });
        // The time on screen, once a second, only while it shows.
        let weak = Rc::downgrade(&call);
        let id = glib::timeout_add_seconds_local(1, move || {
            let Some(c) = weak.upgrade() else { return glib::ControlFlow::Break };
            if c.ui.status.is_mapped() || c.ui.bar_status.is_mapped() {
                c.refresh();
            }
            glib::ControlFlow::Continue
        });
        call.tick.replace(Some(id));
        Ok(call)
    }

    fn on_joined(&self) {
        if self.joined.get().is_none() {
            self.joined.set(Some(glib::monotonic_time()));
            self.ui.wait.set_visible(false);
            if self.others.get() > 0 {
                self.talking.set(Some(glib::monotonic_time()));
            }
            self.route_soon();
        }
        self.refresh();
        super::hooks::event("joined");
    }

    fn set_others(&self, n: usize) {
        let before = self.others.replace(n);
        if n > 0 && self.joined.get().is_some() && self.talking.get().is_none() {
            self.talking.set(Some(glib::monotonic_time()));
        }
        if n > before {
            // Somebody joined: their sound is a new stream.
            self.route_soon();
        }
        self.refresh();
    }

    fn set_link(&self, l: Link) {
        if self.link.replace(l) != l {
            self.refresh();
            super::hooks::event(match l {
                Link::Up => "link up",
                Link::Lost => "link lost",
                Link::Connecting => "link connecting",
            });
        }
    }

    /// The call's streams to the output picked and the echo canceller, once they exist.
    fn route_soon(&self) {
        for secs in [2, 6] {
            glib::timeout_add_seconds_local_once(secs, || {
                if let Some(c) = current() {
                    glib::spawn_future_local(async move { c.router.apply().await });
                }
            });
        }
    }

    fn mute_state(&self, state: Option<&serde_json::Value>) {
        let Some(s) = state else { return };
        if let Some(a) = s.get("audio_enabled").and_then(|v| v.as_bool()) {
            self.audio_on.set(a);
            self.ui.set_mic(a);
        }
        if let Some(v) = s.get("video_enabled").and_then(|v| v.as_bool()) {
            // A voice call in a group: Element Call knows "voice only" for one-to-one calls alone,
            // so the camera it would start with is turned off here, once.
            if v && self.meta.audio_only && !self.voice_forced.replace(true) {
                self.ask_mute(None, Some(false));
                return;
            }
            self.video_on.set(v);
            self.ui.set_cam(v);
        }
        self.background_note();
    }

    /// Asks Element Call for a microphone or camera state; its answer sets the buttons.
    fn ask_mute(&self, audio: Option<bool>, video: Option<bool>) {
        let mut data = serde_json::Map::new();
        if let Some(a) = audio {
            data.insert("audio_enabled".into(), a.into());
        }
        if let Some(v) = video {
            data.insert("video_enabled".into(), v.into());
        }
        let msg = serde_json::json!({
            "api": "toWidget", "widgetId": self.widget_id,
            "requestId": format!("chatctrl-{}", glib::monotonic_time()),
            "action": "io.element.device_mute", "data": data
        });
        super::post_to_page(&self.view, &msg.to_string());
    }

    pub fn toggle_mute(&self) {
        self.ask_mute(Some(!self.audio_on.get()), None);
    }

    pub fn toggle_camera(&self) {
        self.ask_mute(None, Some(!self.video_on.get()));
    }

    pub fn status_text(&self) -> String {
        if self.ending.get() {
            return t("Call ended").to_string();
        }
        if self.joined.get().is_none() {
            return t("Connecting…").to_string();
        }
        if self.link.get() == Link::Lost {
            return t("Reconnecting…").to_string();
        }
        match self.talking.get() {
            Some(since) if self.others.get() > 0 || !self.meta.direct => {
                let s = ((glib::monotonic_time() - since) / 1_000_000).max(0);
                let time = if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{:02}:{:02}", s / 60, s % 60) };
                if self.others.get() > 1 { format!("{time} · {}", crate::i18n::plural(self.others.get() as i64 + 1, "{n} person", "{n} people", &[("n", &(self.others.get() + 1))])) } else { time }
            }
            _ if self.meta.outgoing && self.meta.direct => t("Calling…").to_string(),
            _ => t("Waiting for others…").to_string(),
        }
    }

    fn refresh(&self) {
        self.ui.set_status(&self.status_text());
    }

    /// Folds the call into its bar (or opens it again).
    pub fn fold(&self, mini: bool) {
        let ui = &self.ui;
        // With ChatCtrl locked the call stays in its bar: the lock screen comes first.
        if !mini && crate::data::lock::is_locked() {
            self.win.toast(t("Unlock ChatCtrl to open the call"));
            return;
        }
        if ui.mini.replace(mini) == mini {
            return;
        }
        if let Some(p) = self.view.parent().and_downcast::<gtk::Box>() {
            p.remove(&self.view);
        }
        if mini {
            ui.slot.append(&self.view);
            ui.root.remove_css_class("call-screen");
            ui.root.add_css_class("call-mini");
            ui.root.set_valign(gtk::Align::Start);
        } else {
            ui.holder.append(&self.view);
            ui.root.remove_css_class("call-mini");
            ui.root.add_css_class("call-screen");
            ui.root.set_valign(gtk::Align::Fill);
        }
        ui.full.set_visible(!mini);
        ui.bar.set_visible(mini);
        // In the bar a tap on the picture opens the call; the page's own buttons there are out of reach.
        self.view.set_can_target(!mini);
        // Element Call's small layout (one tile) for the bar's picture.
        let js = format!("try {{ if (window.controls) {{ controls.{}(); }} }} catch (e) {{}}", if mini { "enablePip" } else { "disablePip" });
        self.view.evaluate_javascript(&js, None, None, gio::Cancellable::NONE, |_| {});
        self.refresh();
    }

    /// The notification that stands for the call while ChatCtrl isn't in front.
    pub fn background_note(&self) {
        let w = self.win.widget();
        let away = !(w.is_visible() && w.is_active());
        if !away || self.ending.get() {
            if self.noted.replace(false) {
                self.win.app().withdraw_notification("call");
            }
            return;
        }
        let private = !crate::data::prefs::load().show_notification_content();
        let n = gio::Notification::new(&if private { t("Ongoing call").to_string() } else { f("Call with {name}", &[("name", &self.title)]) });
        n.set_body(Some(t("Tap to return to the call")));
        n.set_icon(&gio::ThemedIcon::new("com.vknxworks.ChatCtrl"));
        n.set_category(Some("call.ongoing"));
        n.set_priority(gio::NotificationPriority::Low);
        n.set_default_action("app.call-show");
        n.add_button(if self.audio_on.get() { t("Mute") } else { t("Unmute") }, "app.call-mute");
        n.add_button(t("Hang up"), "app.call-hangup");
        self.win.app().send_notification(Some("call"), &n);
        self.noted.set(true);
    }

    /// Element Call leaves the call, then the screen closes.
    pub fn hang_up(&self) {
        if self.ending.replace(true) {
            return;
        }
        self.refresh();
        let msg = serde_json::json!({
            "api": "toWidget", "widgetId": self.widget_id,
            "requestId": format!("chatctrl-{}", glib::monotonic_time()),
            "action": "im.vector.hangup", "data": {}
        });
        super::post_to_page(&self.view, &msg.to_string());
        // Give Element Call a moment to leave the call (its notice ends the screen sooner).
        glib::timeout_add_local_once(std::time::Duration::from_secs(2), || end(None));
    }

    #[cfg(feature = "testhooks")]
    pub fn flags(&self) -> String {
        format!("audio={} video={} others={} link={:?} mini={} joined={}", self.audio_on.get(), self.video_on.get(), self.others.get(), self.link.get(), self.ui.mini.get(), self.joined.get().is_some())
    }
}

pub(super) fn current() -> Option<Rc<Call>> {
    ACTIVE.with(|a| a.borrow().clone())
}

/// The call is over: the page stops (camera and microphone off), the screen goes.
pub(super) fn end(message: Option<&str>) {
    let Some(call) = ACTIVE.with(|a| a.borrow_mut().take()) else { return };
    call.ending.set(true);
    call.view.terminate_web_process();
    call.ui.close(&call.win);
    if call.noted.replace(false) {
        call.win.app().withdraw_notification("call");
    }
    if let Some(m) = message {
        call.win.toast(m);
    }
    call.win.call_ended();
    super::hooks::event("ended");
}

/// The sheet with the sound outputs.
fn choose_output() {
    let Some(call) = current() else { return };
    glib::spawn_future_local(async move {
        let outs = call.router.outputs().await;
        let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).margin_start(16).margin_end(16).margin_top(8).margin_bottom(20).build();
        let dialog = crate::ui::widgets::sheet(call.win.widget(), t("Audio output"), &list);
        OUT_SHEET.with(|o| o.replace(Some(dialog.downgrade())));
        if outs.is_empty() {
            list.append(&adw::ActionRow::builder().title(t("No audio outputs found.")).build());
        }
        for o in outs {
            let row = adw::ActionRow::builder().title(o.label()).activatable(true).build();
            row.add_prefix(&gtk::Image::from_icon_name(o.icon()));
            if o.active {
                row.add_suffix(&gtk::Image::from_icon_name("object-select-symbolic"));
            }
            let (d, c) = (dialog.clone(), call.clone());
            row.connect_activated(move |_| {
                let (o, c) = (o.clone(), c.clone());
                c.ui.out.set_icon_name(o.icon());
                glib::spawn_future_local(async move { c.router.choose(&o).await });
                d.close();
            });
            list.append(&row);
        }
    });
}
