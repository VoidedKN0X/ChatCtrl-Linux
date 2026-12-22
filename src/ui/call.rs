// SPDX-License-Identifier: GPL-3.0-only
//! Voice and video calls: the same Element Call as the Android app (and Element X),
//! bundled with ChatCtrl, talking to the Matrix Rust SDK's widget driver
//! (CallActivity.kt / CallWeb.kt). It runs inside ChatCtrl's window in ChatCtrl's own
//! WebKitGTK (in /opt/chatctrl/webkit, built with WebRTC: the system one has none).
//! MatrixRTC media goes through the LiveKit service your homeserver announces; a Content
//! Security Policy keeps the page from contacting anything else.
//! Around it everything is ChatCtrl's own: the call screen with its header and buttons
//! (call/screen.rs), ringing (call/ring.rs) and where the sound goes (call/audio.rs).

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
use webkit6::prelude::*;
use gtk::{gio, glib};
use matrix_sdk::widget::{
    Capabilities, CapabilitiesProvider, ClientProperties, EncryptionSystem, Intent, VirtualElementCallWidgetConfig,
    VirtualElementCallWidgetProperties, WidgetSettings,
};
use matrix_sdk::Room;

use crate::matrix::session::Session;
use crate::rt;
use crate::ui::{util, window::Window};

const CALL_URL: &str = "chatctrl-call://app/element-call/index.html";

/// Where the bundled Element Call lives: next to the app's share folder (the chatctrl package puts
/// it in /usr/share/chatctrl), in ~/.local/share/chatctrl (install.sh), or in the source tree.
pub(crate) fn assets_dir() -> PathBuf {
    let mut dirs = vec![];
    if let Some(bin) = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())) {
        dirs.push(bin.join("../share/chatctrl/element-call"));
    }
    dirs.push(glib::user_data_dir().join("chatctrl").join("element-call"));
    dirs.into_iter()
        .find(|d| d.join("index.html").exists())
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("data").join("element-call"))
}

pub(crate) const SCHEME: &str = "chatctrl-call";

/// WebKit's name for the switch of RTCRtpScriptTransform (UnifiedWebPreferences.yaml).
const ENCODED_TRANSFORM: &str = "WebRTCEncodedTransform";

/// ChatCtrl's WebKit finds its WebRTC GStreamer parts (webrtcbin, libnice 0.1.24) next to
/// itself. Called at startup, before any thread or GStreamer exists.
pub fn init_env() {
    let dir = "/opt/chatctrl/webkit/lib/gstreamer-1.0";
    let path = match std::env::var("GST_PLUGIN_PATH") {
        Ok(p) if !p.is_empty() => format!("{dir}:{p}"),
        _ => dir.to_string(),
    };
    // SAFETY: called first thing in main, while the process has a single thread.
    unsafe { std::env::set_var("GST_PLUGIN_PATH", path) };
}

/// Grants the bundled Element Call what it asks for: it's our own trusted code (the
/// Android app grants the SDK's list of Element Call permissions; same effect).
pub(crate) struct Grant;
impl CapabilitiesProvider for Grant {
    async fn acquire_capabilities(&self, capabilities: Capabilities) -> Capabilities {
        capabilities
    }
}

pub mod audio;
mod hooks;
pub mod ring;
mod screen;

pub struct CallRequest {
    pub audio_only: bool,
}

pub fn is_active() -> bool {
    screen::ACTIVE.with(|a| a.borrow().is_some())
}

/// Whether the call that's on is the one in this room.
pub fn is_in(room_id: &str) -> bool {
    screen::current().is_some_and(|c| c.room_id == room_id)
}

/// Opens the call screen for `room`: starts a call or joins the one in progress.
pub fn open(win: &Window, session: Arc<Session>, room: Room, title: String, req: CallRequest) {
    if ring::room().is_some_and(|(r, _, _)| r == room.room_id().as_str()) {
        ring::stop(ring::Outcome::Answered);
    }
    crate::notify::ring_stop();
    if let Some(call) = screen::current() {
        if call.room_id == room.room_id().as_str() {
            call.fold(false);
        } else {
            win.toast(crate::i18n::t("You're already in a call. End it first to start another one."));
        }
        return;
    }
    if PENDING.with(|p| p.get()) {
        return;
    }
    PENDING.with(|p| p.set(true));
    let ui = screen::Ui::new(win, &title, req.audio_only);
    win.fx().add_overlay(&ui.root);
    PENDING_UI.with(|p| p.replace(Some(ui.clone())));
    let win = win.clone();
    rt::spawn_local(async move {
        let (r, s) = (room.clone(), session.clone());
        let prepared = rt::run(async move { prepare(&s, &r, req.audio_only).await }).await;
        PENDING.with(|p| p.set(false));
        PENDING_UI.with(|p| p.replace(None));
        if ui.cancelled.get() {
            return;
        }
        let (url, settings, domains, meta) = match prepared {
            Ok(p) => p,
            Err(e) => {
                ui.close(&win);
                if e.downcast_ref::<NoFrameEncryption>().is_some() {
                    no_frame_encryption(&win);
                    return;
                }
                match e.downcast_ref::<NotSetUp>() {
                    Some(n) => not_set_up(&win, &n.0),
                    None => win.toast(&format!("{}: {}", crate::i18n::t("The call couldn't start"), util::humanize(&e))),
                }
                return;
            }
        };
        match screen::Call::start(&win, ui.clone(), room, title, meta, settings, &url, &domains) {
            Ok(call) => {
                screen::ACTIVE.with(|a| a.replace(Some(call)));
                hooks::event("opened");
            }
            Err(e) => {
                ui.close(&win);
                win.toast(&format!("{}: {e}", crate::i18n::t("The call couldn't start")));
            }
        }
    });
}

thread_local! {
    static PENDING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static PENDING_UI: RefCell<Option<Rc<screen::Ui>>> = const { RefCell::new(None) };
}

/// Whether the call engine (ChatCtrl's own WebKitGTK in /opt/chatctrl/webkit) is the one with
/// libwebrtc (WebKitGTK from 2.55 on). Only that one can encrypt and decrypt a call's sound and
/// picture, which every call in an encrypted chat needs (Element Call does it with
/// RTCRtpScriptTransform). WebKitGTK 2.54's GStreamer WebRTC has that interface as an empty stub
/// (GStreamerRtpSenderTransformBackend.cpp: notImplemented): measured on the test bench, a call
/// in an encrypted chat connected there, but this side's sound went out without frame encryption,
/// so the others heard nothing. The answer comes from the library that is really loaded, so an
/// old engine left on a phone can never carry a call that claims to be encrypted and isn't.
pub(crate) fn libwebrtc_engine() -> bool {
    (webkit6::functions::major_version(), webkit6::functions::minor_version()) >= (2, 55)
}

#[derive(Debug)]
struct NoFrameEncryption;
impl std::fmt::Display for NoFrameEncryption {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the call engine can't encrypt calls")
    }
}
impl std::error::Error for NoFrameEncryption {}

fn no_frame_encryption(win: &Window) {
    let d = adw::AlertDialog::new(
        Some(crate::i18n::t("Calls in encrypted chats don't work on this phone yet")),
        Some(crate::i18n::t("The call would connect, but the others couldn't hear or see you: ChatCtrl's call engine on Linux can't encrypt a call's sound and picture yet. Calls work in chats without encryption; for this chat, use ChatCtrl on Android, Element X or Element Web.")),
    );
    d.add_responses(&[("ok", crate::i18n::t("OK"))]);
    d.present(Some(win.widget()));
}

/// The homeserver announces no MatrixRTC (LiveKit) service: calls can't work there.
#[derive(Debug)]
struct NotSetUp(String);
impl std::fmt::Display for NotSetUp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "calls are not set up on {}", self.0)
    }
}
impl std::error::Error for NotSetUp {}

fn not_set_up(win: &Window, server: &str) {
    let d = adw::AlertDialog::new(
        Some(crate::i18n::t("Calls aren't set up on your server")),
        Some(&crate::i18n::f("Calls in ChatCtrl, Element X and Element Web go through a MatrixRTC (LiveKit) service that your homeserver has to announce. {server} doesn't announce one yet, so calls can't connect.", &[("server", &server)])),
    );
    d.add_responses(&[("ok", crate::i18n::t("OK"))]);
    d.present(Some(win.widget()));
}

/// Ends the current call (if any): Element Call leaves the call, then the screen closes.
pub fn hang_up() {
    if let Some(call) = screen::current() {
        call.hang_up();
    } else if let Some(ui) = PENDING_UI.with(|p| p.borrow_mut().take()) {
        // Hung up before the call page was there.
        ui.cancelled.set(true);
        if let Some(w) = Window::current() {
            ui.close(&w);
        }
    }
}

pub fn toggle_mute() {
    if let Some(call) = screen::current() {
        call.toggle_mute();
    }
}

pub fn toggle_camera() {
    if let Some(call) = screen::current() {
        call.toggle_camera();
    }
}

/// Folds the call into its bar (true) or opens it again.
pub fn fold(mini: bool) {
    if let Some(call) = screen::current() {
        call.fold(mini);
    }
}

/// The window came to the front or left it: the call's notification stands in while it is away.
pub fn window_active() {
    if let Some(call) = screen::current() {
        call.background_note();
    }
}

/// The test script, once the account is open (test builds).
pub fn run_test(_win: &Window) {
    #[cfg(feature = "testhooks")]
    hooks::run(_win);
}

async fn prepare(session: &Session, room: &Room, audio_only: bool) -> anyhow::Result<(String, WidgetSettings, Vec<String>, screen::Meta)> {
    // Calls need the MatrixRTC (LiveKit) service the homeserver announces; there is no fallback.
    let foci = rtc_foci(session).await;
    if foci.is_empty() {
        let server = session.client.user_id().map(|u| u.server_name().to_string()).unwrap_or_default();
        return Err(NotSetUp(server).into());
    }
    let encrypted = room.latest_encryption_state().await.map(|s| s.is_encrypted()).unwrap_or(false);
    // (Test builds: CHATCTRL_CALL_ENCRYPTED=1 tries it anyway, to measure an engine on the bench.)
    if encrypted && !libwebrtc_engine() && crate::hook!("CHATCTRL_CALL_ENCRYPTED").is_err() {
        return Err(NoFrameEncryption.into());
    }
    let is_dm = room.is_direct().await.unwrap_or(false);
    let has_call = room.has_active_room_call();
    let intent = match (is_dm, has_call) {
        (true, true) if audio_only => Intent::JoinExistingDmVoice,
        (true, true) => Intent::JoinExistingDm,
        (false, true) => Intent::JoinExisting,
        (true, false) if audio_only => Intent::StartCallDmVoice,
        (true, false) => Intent::StartCallDm,
        (false, false) => Intent::StartCall,
    };
    let props = VirtualElementCallWidgetProperties {
        element_call_url: CALL_URL.to_string(),
        widget_id: uuid::Uuid::new_v4().to_string(),
        encryption: if encrypted { EncryptionSystem::PerParticipantKeys } else { EncryptionSystem::Unencrypted },
        ..Default::default()
    };
    // ChatCtrl draws the header and the buttons itself: Element Call shows the people only.
    let config = VirtualElementCallWidgetConfig { intent: Some(intent), hide_screensharing: Some(true), skip_lobby: Some(true), ..Default::default() };
    let settings = WidgetSettings::new_virtual_element_call_widget(props, config)?;
    let lang = glib::language_names().first().and_then(|l| l.split(['.', '@']).next().map(|s| s.replace('_', "-")));
    let url = settings
        .generate_webview_url(room, ClientProperties::new("com.vknxworks.ChatCtrl", lang.and_then(|l| l.parse().ok()), Some("dark".into())))
        .await?;
    // The hosts the page may load from: the homeserver, its domain and the MatrixRTC service it announces.
    let mut domains = vec![];
    if let Some(u) = session.client.user_id() {
        domains.push(u.server_name().as_str().to_lowercase());
    }
    domains.extend(authority(session.client.homeserver().as_str()));
    domains.extend(foci.iter().filter_map(|u| authority(u)));
    domains.sort();
    domains.dedup();
    let meta = screen::Meta { encrypted, direct: is_dm, outgoing: !has_call, audio_only };
    // Element Call's own header and buttons are off, and it plays the call's sound itself (on a
    // phone it would otherwise wait for the app to pick the output, as the Android app does):
    // ChatCtrl moves that sound to the output picked (call/audio.rs).
    Ok((format!("{url}&allowIceFallback=false&header=none&showControls=false&controlledAudioDevices=false"), settings, domains, meta))
}

/// "host" or "host:port" of a URL, lower case (what a Content Security Policy source is made of).
fn authority(u: &str) -> Option<String> {
    let u = url::Url::parse(u).ok()?;
    let host = u.host_str()?.to_lowercase();
    Some(match u.port() {
        Some(p) => format!("{host}:{p}"),
        None => host,
    })
}

/// The LiveKit (MatrixRTC) services the homeserver announces: asked from the homeserver
/// (`/rtc/transports`, MSC4143) and read from its .well-known (`rtc_foci`), through the SDK.
async fn rtc_foci(session: &Session) -> Vec<String> {
    let mut found = vec![];
    let mut take = |v: serde_json::Value| {
        for f in v.as_array().into_iter().flatten() {
            if let Some(u) = f.get("livekit_service_url").and_then(|u| u.as_str()) {
                if u.starts_with("https://") && !found.iter().any(|x| x == u) {
                    found.push(u.to_string());
                }
            }
        }
    };
    if let Ok(Some(t)) = session.client.discover_rtc_transports().await {
        take(serde_json::to_value(&t).unwrap_or_default());
    }
    if let Ok(t) = session.client.well_known_rtc_transports().await {
        take(serde_json::to_value(&t).unwrap_or_default());
    }
    found
}

/// The bridge: Element Call's widget API messages (postMessage to its "parent", which is
/// itself here) go to ChatCtrl through a WebKit script message handler.
const BRIDGE: &str = r#"
(function() {
  if (window.__chatCtrlBridge) return; window.__chatCtrlBridge = true;
  window.addEventListener('message', function(event) {
    if (event.origin !== location.origin) return;
    var d = event.data; if (!d || typeof d !== 'object') return;
    if ((d.response && d.api == 'toWidget') || (!d.response && d.api == 'fromWidget')) {
      window.webkit.messageHandlers.chatctrl.postMessage(JSON.stringify(d));
    }
  });
})();
"#;

fn mime(path: &str) -> &'static str {
    match path.rsplit('.').next().unwrap_or("") {
        "html" => "text/html",
        "js" | "mjs" => "text/javascript",
        "css" => "text/css",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "webp" => "image/webp",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "ttf" => "font/ttf",
        "wasm" => "application/wasm",
        "mp3" => "audio/mpeg",
        "ogg" => "audio/ogg",
        "wav" => "audio/wav",
        _ => "application/octet-stream",
    }
}

/// The Content Security Policy for the call page: the bundled files, the homeserver and the
/// MatrixRTC service; nothing else (no analytics, no fallback services, no other hosts).
fn csp(domains: &[String]) -> String {
    let mut net = String::new();
    for d in domains {
        net.push_str(&format!(" https://{d} https://*.{d}"));
    }
    // The media server (LiveKit) is named by the MatrixRTC service's answer, not known beforehand:
    // encrypted web sockets are allowed to any host, as in the Android app; plain ones to none.
    format!(
        "default-src {SCHEME}: blob: data:; script-src {SCHEME}: 'unsafe-inline' 'unsafe-eval' 'wasm-unsafe-eval' blob:; \
         style-src {SCHEME}: 'unsafe-inline'; img-src {SCHEME}: blob: data:{net}; media-src {SCHEME}: blob: mediastream:; \
         connect-src {SCHEME}: blob: data:{net} wss:; worker-src {SCHEME}: blob:; frame-src 'none'; object-src 'none'"
    )
}

/// LiveKit's client asks a new enough media server for one connection for both directions. This
/// WebKit's WebRTC (GStreamer's webrtcbin) can't negotiate that: adding the microphone to the
/// connection fails ("Cannot re-use mid"), so nothing is ever sent or heard. The client's default
/// is switched back to its two connections (one to send, one to receive), which every LiveKit
/// server speaks, as the page's script is handed to the web view. A test checks the bundled
/// Element Call still holds exactly this default, so an update can't drop the fix unnoticed.
const ONE_CONNECTION: &[u8] = b"singlePeerConnection:!0}";
const TWO_CONNECTIONS: &[u8] = b"singlePeerConnection:!1}";

fn two_connections(mut script: Vec<u8>) -> Vec<u8> {
    if let Some(at) = script.windows(ONE_CONNECTION.len()).position(|w| w == ONE_CONNECTION) {
        script[at..at + ONE_CONNECTION.len()].copy_from_slice(TWO_CONNECTIONS);
    }
    script
}

/// The call page's web view: ChatCtrl's own scheme with the bundled Element Call, the bridge
/// script, WebRTC on, nothing stored.
pub(crate) fn make_view(assets: PathBuf, domains: &[String]) -> (webkit6::WebView, webkit6::UserContentManager) {
    // An ephemeral session: nothing of the call page is stored.
    let network = webkit6::NetworkSession::new_ephemeral();
    let context = webkit6::WebContext::new();
    if let Some(sec) = context.security_manager() {
        sec.register_uri_scheme_as_secure(SCHEME);
        sec.register_uri_scheme_as_cors_enabled(SCHEME);
    }
    {
        let policy = csp(domains);
        context.register_uri_scheme(SCHEME, move |req| {
            let path = req.path().map(|p| p.trim_start_matches('/').to_string()).unwrap_or_default();
            let Some(rel) = path.strip_prefix("element-call/").filter(|p| !p.contains("..")) else {
                req.finish_error(&mut glib::Error::new(gio::IOErrorEnum::NotFound, "not found"));
                return;
            };
            let data: Vec<u8> = if rel == "config.json" {
                // Only defaults: no analytics, crash reporting, rageshake or fallback LiveKit.
                b"{}".to_vec()
            } else {
                match std::fs::read(assets.join(rel)) {
                    Ok(d) if rel == "index.html" => {
                        let html = String::from_utf8_lossy(&d);
                        let meta = format!("<meta http-equiv=\"Content-Security-Policy\" content=\"{policy}\">");
                        html.replacen("<head>", &format!("<head>{meta}"), 1).into_bytes()
                    }
                    Ok(d) if rel.ends_with(".js") && !libwebrtc_engine() => two_connections(d),
                    Ok(d) => d,
                    Err(_) => {
                        req.finish_error(&mut glib::Error::new(gio::IOErrorEnum::NotFound, "not found"));
                        return;
                    }
                }
            };
            let len = data.len() as i64;
            let stream = gio::MemoryInputStream::from_bytes(&glib::Bytes::from_owned(data));
            req.finish(&stream, len, Some(mime(rel)));
        });
    }

    let content = webkit6::UserContentManager::new();
    content.add_script(&webkit6::UserScript::new(
        BRIDGE,
        webkit6::UserContentInjectedFrames::TopFrame,
        webkit6::UserScriptInjectionTime::Start,
        &[],
        &[],
    ));
    content.register_script_message_handler("chatctrl", None);

    let wk = webkit6::Settings::new();
    wk.set_enable_webrtc(true);
    // The call has its own screen in the window; the page may not take the whole display.
    wk.set_enable_fullscreen(false);
    wk.set_enable_media_stream(true);
    wk.set_enable_mediasource(true);
    wk.set_media_playback_requires_user_gesture(false);
    wk.set_javascript_can_open_windows_automatically(false);
    wk.set_enable_developer_extras(crate::hook!("CHATCTRL_CALL_DEBUG").is_ok());
    // Frame encryption (RTCRtpScriptTransform) is behind a switch that is off outside Safari.
    if let Some(features) = webkit6::Settings::all_features() {
        for i in 0..features.length() {
            if let Some(f) = features.get(i).filter(|f| f.identifier().as_deref() == Some(ENCODED_TRANSFORM)) {
                wk.set_feature_enabled(&f, true);
                hooks::event(&format!("feature {ENCODED_TRANSFORM} on={}", wk.is_feature_enabled(&f)));
            }
        }
    }
    #[cfg(feature = "testhooks")]
    hooks::view_settings(&wk, &network);

    let view = webkit6::WebView::builder()
        .network_session(&network)
        .web_context(&context)
        .user_content_manager(&content)
        .settings(&wk)
        .vexpand(true)
        .hexpand(true)
        .build();
    view.set_background_color(&gtk::gdk::RGBA::BLACK);

    (view, content)
}

pub(crate) fn post_to_page(view: &webkit6::WebView, msg: &str) {
    let lit = serde_json::to_string(msg).unwrap_or_else(|_| "\"\"".into());
    let js = format!("window.postMessage(JSON.parse({lit}), location.origin);");
    view.evaluate_javascript(&js, None, None, gio::Cancellable::NONE, |_| {});
}

/// `CHATCTRL_WEBRTC_SELFTEST=1 chatctrl`: checks the call engine without calling anyone.
/// Two peer connections in one page connect to each other (ICE, DTLS, SRTP, a data
/// channel and an audio track), the result is printed and ChatCtrl quits.
#[cfg(feature = "testhooks")]
pub fn selftest(app: &adw::Application) {
    if crate::hook!("CHATCTRL_WEBRTC_SELFTEST").as_deref() == Ok("page") {
        return page_test(app);
    }
    const PAGE: &str = r#"<!doctype html><html><body style="background:#000;color:#fff"><pre id=o></pre><script>
function say(m){ window.webkit.messageHandlers.chatctrl.postMessage(String(m)); }
(async () => {
  try {
    if (typeof RTCPeerConnection === 'undefined') { say('FAIL no RTCPeerConnection'); return; }
    const cfg = {bundlePolicy:'max-bundle'}; const a = new RTCPeerConnection(cfg), b = new RTCPeerConnection(cfg);
    a.onicecandidate = e => { if (e.candidate) { b.addIceCandidate(e.candidate); } };
    b.onicecandidate = e => e.candidate && a.addIceCandidate(e.candidate);
    say('step pc'); const ch = a.createDataChannel('t'); say('step dc');
    b.ondatachannel = e => e.channel.onmessage = m => say('DATA ' + m.data);
    ch.onopen = () => ch.send('hello');
    b.ontrack = e => say('TRACK ' + e.track.kind);
    let mic = 'none';
    try { const s = await navigator.mediaDevices.getUserMedia({audio:true}); s.getTracks().forEach(t => a.addTrack(t, s)); mic = 'ok'; }
    catch (e) { const ctx = new AudioContext(); const d = ctx.createMediaStreamDestination(); ctx.createOscillator().connect(d); d.stream.getTracks().forEach(t => a.addTrack(t, d.stream)); mic = 'denied/absent: ' + e.name; }
    say('MIC ' + mic); say('step offer');
    const o = await a.createOffer(); await a.setLocalDescription(o); await b.setRemoteDescription(o);
    say('step answer'); const r = await b.createAnswer(); await b.setLocalDescription(r); await a.setRemoteDescription(r);
    a.onconnectionstatechange = () => say('STATE ' + a.connectionState); a.oniceconnectionstatechange = () => say('ICE ' + a.iceConnectionState);
    setTimeout(() => say('END ' + a.connectionState + ' ice=' + a.iceConnectionState + ' dc=' + ch.readyState), 15000);
  } catch (e) { say('FAIL ' + e); }
})();
</script></body></html>"#;
    let content = webkit6::UserContentManager::new();
    content.register_script_message_handler("chatctrl", None);
    let wk = webkit6::Settings::new();
    wk.set_enable_webrtc(true);
    wk.set_enable_media_stream(true);
    wk.set_media_playback_requires_user_gesture(false);
    // Loopback test only: plain host candidates instead of mDNS names.
    let list = webkit6::Settings::all_features().expect("features");
    for f in (0..list.length()).filter_map(|i| list.get(i)) {
        if f.identifier().is_some_and(|i| i.contains("MDNS")) {
            println!("selftest: feature {} off", f.identifier().unwrap());
            wk.set_feature_enabled(&f, false);
        }
    }
    let view = webkit6::WebView::builder().network_session(&webkit6::NetworkSession::new_ephemeral()).user_content_manager(&content).settings(&wk).build();
    view.connect_permission_request(|_, req| {
        if req.is::<webkit6::UserMediaPermissionRequest>() { req.allow() } else { req.deny() }
        true
    });
    let app2 = app.clone();
    content.connect_script_message_received(Some("chatctrl"), move |_, v| {
        let line = v.to_str().to_string();
        println!("selftest: {line}");
        if line.starts_with("END") || line.starts_with("FAIL") {
            app2.quit();
        }
    });
    let w = gtk::Window::builder().application(app).default_width(200).default_height(200).child(&view).build();
    w.present();
    // A secure origin, as for the real call page.
    view.load_html(PAGE, Some("https://localhost/"));
}

/// `CHATCTRL_WEBRTC_SELFTEST=page`: loads the bundled Element Call the way a call does (no
/// room, no account) and prints the widget API messages it sends.
#[cfg(feature = "testhooks")]
fn page_test(app: &adw::Application) {
    let (view, content) = make_view(assets_dir(), &[]);
    let app2 = app.clone();
    let seen = Rc::new(RefCell::new(0));
    content.connect_script_message_received(Some("chatctrl"), move |_, v| {
        let line = v.to_str().to_string();
        let action = serde_json::from_str::<serde_json::Value>(&line).ok().and_then(|j| j.get("action").and_then(|a| a.as_str()).map(str::to_owned));
        println!("pagetest: fromWidget {}", action.unwrap_or_default());
        *seen.borrow_mut() += 1;
        if *seen.borrow() >= 2 {
            app2.quit();
        }
    });
    view.connect_load_changed(|v, e| {
        if e == webkit6::LoadEvent::Finished {
            println!("pagetest: loaded {}", v.uri().unwrap_or_default());
        }
    });
    let w = gtk::Window::builder().application(app).default_width(360).default_height(640).child(&view).build();
    w.present();
    let url = format!("{SCHEME}://app/element-call/index.html#?widgetId=test&parentUrl=chatctrl-call%3A%2F%2Fapp&roomId=!test%3Aexample.org&userId=%40t%3Aexample.org&deviceId=T&baseUrl=https%3A%2F%2Fexample.org&lang=en&theme=dark&intent=start_call&perParticipantE2EE=false");
    view.load_uri(&url);
    glib::timeout_add_local_once(std::time::Duration::from_secs(25), { let app = app.clone(); move || { println!("pagetest: timeout"); app.quit(); } });
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_call_page_gets_two_connections() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("data/element-call/assets");
        let mut found = 0;
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            if e.path().extension().is_some_and(|x| x == "js") {
                let d = std::fs::read(e.path()).unwrap();
                let n = d.windows(ONE_CONNECTION.len()).filter(|w| *w == ONE_CONNECTION).count();
                if n > 0 {
                    found += n;
                    let out = two_connections(d.clone());
                    assert_eq!(out.len(), d.len());
                    assert_eq!(out.windows(ONE_CONNECTION.len()).filter(|w| *w == ONE_CONNECTION).count(), 0);
                    assert_eq!(out.windows(TWO_CONNECTIONS.len()).filter(|w| *w == TWO_CONNECTIONS).count(), 1);
                }
            }
        }
        assert_eq!(found, 1, "the bundled Element Call's LiveKit default changed: check two_connections()");
    }

    #[test]
    fn policy_keeps_ports() {
        assert_eq!(authority("https://Matrix.Example.org:8448/x").as_deref(), Some("matrix.example.org:8448"));
        assert_eq!(authority("https://example.org/").as_deref(), Some("example.org"));
        let p = csp(&["example.org:8448".to_string()]);
        assert!(p.contains("https://example.org:8448 https://*.example.org:8448"));
        assert!(p.contains("connect-src") && p.contains(" wss:;") && !p.contains(" ws:"));
    }
}
