// SPDX-License-Identifier: GPL-3.0-only
//! Voice and video calls: the same Element Call as the Android app (and Element X),
//! bundled with ChatCtrl, talking to the Matrix Rust SDK's widget driver
//! (CallActivity.kt / CallWeb.kt). It runs inside ChatCtrl's window in ChatCtrl's own
//! WebKitGTK (in /opt/chatctrl/webkit, built with WebRTC: the system one has none).
//! MatrixRTC media goes through the LiveKit service your homeserver announces; a Content
//! Security Policy keeps the page from contacting anything else.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
use webkit6::prelude::*;
use gtk::{gio, glib};
use matrix_sdk::widget::{
    Capabilities, CapabilitiesProvider, ClientProperties, EncryptionSystem, Intent, VirtualElementCallWidgetConfig,
    VirtualElementCallWidgetProperties, WidgetDriver, WidgetSettings,
};
use matrix_sdk::Room;

use crate::matrix::session::Session;
use crate::rt;
use crate::ui::{util, window::Window};

const CALL_URL: &str = "chatctrl-call://app/element-call/index.html";

/// Where the bundled Element Call lives: next to the app's share folder (the chatctrl package puts
/// it in /usr/share/chatctrl), in ~/.local/share/chatctrl (install.sh), or in the source tree.
fn assets_dir() -> PathBuf {
    let mut dirs = vec![];
    if let Some(bin) = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())) {
        dirs.push(bin.join("../share/chatctrl/element-call"));
    }
    dirs.push(glib::user_data_dir().join("chatctrl").join("element-call"));
    dirs.into_iter()
        .find(|d| d.join("index.html").exists())
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("data").join("element-call"))
}

const SCHEME: &str = "chatctrl-call";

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
    // CHATCTRL_CALL_NAVTEST (test builds): once the window is there.
    #[cfg(feature = "testhooks")]
    if crate::hook!("CHATCTRL_CALL_NAVTEST").is_ok() {
        glib::timeout_add_local_once(std::time::Duration::from_secs(3), || match Window::current() {
            Some(w) => navtest(&w),
            None => println!("navtest: no window"),
        });
    }
}

/// Grants the bundled Element Call what it asks for: it's our own trusted code (the
/// Android app grants the SDK's list of Element Call permissions; same effect).
struct Grant;
impl CapabilitiesProvider for Grant {
    async fn acquire_capabilities(&self, capabilities: Capabilities) -> Capabilities {
        capabilities
    }
}

pub struct CallRequest {
    pub audio_only: bool,
}

thread_local! {
    static ACTIVE: RefCell<Option<Rc<Call>>> = const { RefCell::new(None) };
}

/// Opens the call screen for `room`: starts a call or joins the one in progress.
pub fn open(win: &Window, session: Arc<Session>, room: Room, title: String, req: CallRequest) {
    crate::notify::ring_stop();
    if ACTIVE.with(|a| a.borrow().is_some()) {
        win.toast(crate::i18n::t("You're already in a call"));
        return;
    }
    let status = adw::StatusPage::builder()
        .icon_name("call-start-symbolic")
        .title(&title)
        .description(crate::i18n::t("Joining the call…"))
        .build();
    let stack = gtk::Stack::new();
    stack.add_named(&status, Some("wait"));
    let hang = gtk::Button::builder()
        .icon_name("call-stop-symbolic")
        .tooltip_text(crate::i18n::t("Hang up"))
        .css_classes(["destructive-action", "circular"])
        .build();
    let header = adw::HeaderBar::new();
    header.pack_end(&hang);
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&stack));
    toolbar.add_css_class("call-screen");
    let page = adw::NavigationPage::builder().title(&title).tag("call").child(&toolbar).build();
    win.push(&page);

    {
        let (win, stack) = (win.clone(), stack.clone());
        rt::spawn_local(async move {
            let r = room.clone();
            let s = session.clone();
            let prepared = rt::run(async move { prepare(&s, &r, req.audio_only).await }).await;
            let (url, settings, domains) = match prepared {
                Ok(p) => p,
                Err(e) => {
                    win.toast(&format!("{}: {}", crate::i18n::t("Couldn't start the call"), util::humanize(&e)));
                    win.nav().pop();
                    return;
                }
            };
            match Call::start(&win, room, settings, &url, &domains) {
                Ok(call) => {
                    stack.add_named(&call.view, Some("call"));
                    stack.set_visible_child_name("call");
                    ACTIVE.with(|a| a.replace(Some(call)));
                }
                Err(e) => {
                    win.toast(&format!("{}: {e}", crate::i18n::t("Couldn't open the call screen")));
                    win.nav().pop();
                }
            }
        });
    }
    hang.connect_clicked(|_| hang_up());
    // Leaving this screen hangs up.
    when_left(win, &page, hang_up);
}

/// Runs [left] when [page] is taken off the window's pages (Back, or closed): not when another
/// page comes to lie on top of it. The app lock's screen, a chat opened from a notification or a
/// picture viewer cover the call screen; hanging up for those ended calls in the middle (with the
/// app lock on, whenever ChatCtrl locked).
fn when_left(win: &Window, page: &adw::NavigationPage, left: impl Fn() + 'static) {
    let nav = win.nav().clone();
    page.connect_hidden(move |p| {
        let stack = nav.navigation_stack();
        let still_there = (0..stack.n_items()).any(|i| stack.item(i).and_downcast::<adw::NavigationPage>().as_ref() == Some(p));
        if !still_there {
            left();
        }
    });
}

/// `CHATCTRL_CALL_NAVTEST=1` (test builds): a stand-in call screen is covered by another page,
/// uncovered and then left, and what [when_left] made of each step is printed.
#[cfg(feature = "testhooks")]
pub fn navtest(win: &Window) {
    if crate::hook!("CHATCTRL_CALL_NAVTEST").is_err() {
        return;
    }
    let mk = |tag: &str| adw::NavigationPage::builder().title(tag).tag(tag).child(&gtk::Label::new(Some(tag))).build();
    let call = mk("call");
    let left = Rc::new(std::cell::Cell::new(0u32));
    {
        let left = left.clone();
        when_left(win, &call, move || left.set(left.get() + 1));
    }
    let awake = stay_awake(win);
    println!("navtest: inhibitor cookie {}", if awake != 0 { "taken" } else { "NOT taken" });
    let nav = win.nav().clone();
    nav.set_animate_transitions(false);
    nav.push(&call);
    let step = |ms: u64, f: Box<dyn Fn()>| glib::timeout_add_local_once(std::time::Duration::from_millis(ms), move || f());
    let (n, l) = (nav.clone(), left.clone());
    step(600, Box::new(move || {
        n.push(&adw::NavigationPage::builder().title("cover").tag("cover").child(&gtk::Label::new(Some("cover"))).build());
        println!("navtest: covered, hung up {} times (want 0)", l.get());
    }));
    let (n, l) = (nav.clone(), left.clone());
    step(1200, Box::new(move || {
        n.pop();
        println!("navtest: uncovered, hung up {} times (want 0), call screen showing: {}", l.get(), n.visible_page().and_then(|p| p.tag()).as_deref() == Some("call"));
    }));
    let (n, l) = (nav.clone(), left.clone());
    let w = win.clone();
    step(1800, Box::new(move || {
        n.pop();
        let l = l.clone();
        let w = w.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(300), move || {
            use gtk::prelude::*;
            println!("navtest: left, hung up {} times (want 1)", l.get());
            w.app().uninhibit(awake);
            w.app().quit();
        });
    }));
}

/// Ends the current call (if any): Element Call leaves the call, then the screen closes.
pub fn hang_up() {
    if let Some(call) = ACTIVE.with(|a| a.borrow_mut().take()) {
        call.hang_up();
    }
}

async fn prepare(session: &Session, room: &Room, audio_only: bool) -> anyhow::Result<(String, WidgetSettings, Vec<String>)> {
    let encrypted = room.latest_encryption_state().await.map(|s| s.is_encrypted()).unwrap_or(false);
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
    let config = VirtualElementCallWidgetConfig { intent: Some(intent), ..Default::default() };
    let settings = WidgetSettings::new_virtual_element_call_widget(props, config)?;
    let lang = glib::language_names().first().and_then(|l| l.split(['.', '@']).next().map(|s| s.replace('_', "-")));
    let url = settings
        .generate_webview_url(room, ClientProperties::new("com.vknxworks.ChatCtrl", lang.and_then(|l| l.parse().ok()), Some("dark".into())))
        .await?;
    // The hosts the page may load from: the homeserver, its domain and the MatrixRTC service it announces.
    let mut domains = vec![];
    if let Some(u) = session.client.user_id() {
        domains.push(u.server_name().host().to_lowercase());
    }
    if let Some(h) = session.client.homeserver().host_str() {
        domains.push(h.to_lowercase());
    }
    domains.extend(rtc_foci_hosts(session).await);
    Ok((format!("{url}&allowIceFallback=false"), settings, domains))
}

/// The LiveKit (MatrixRTC) services the homeserver's .well-known announces (MSC4143).
async fn rtc_foci_hosts(session: &Session) -> Vec<String> {
    let Some(server) = session.client.user_id().map(|u| u.server_name().to_string()) else { return vec![] };
    let url = format!("https://{server}/.well-known/matrix/client");
    let Ok(resp) = matrix_sdk::reqwest::get(&url).await else { return vec![] };
    let Ok(bytes) = resp.bytes().await else { return vec![] };
    let Ok(json) = serde_json::from_slice::<serde_json::Value>(&bytes) else { return vec![] };
    json.get("org.matrix.msc4143.rtc_foci")
        .and_then(|v| v.as_array())
        .into_iter()
        .flatten()
        .filter_map(|f| f.get("livekit_service_url").and_then(|u| u.as_str()))
        .filter_map(|u| url::Url::parse(u).ok().and_then(|u| u.host_str().map(|h| h.to_lowercase())))
        .collect()
}

struct Call {
    widget_id: String,
    view: webkit6::WebView,
    win: Window,
    _tasks: Vec<rt::TaskGuard>,
    /// What keeps the phone awake for the length of the call ([stay_awake]).
    awake: u32,
}

/// While a call runs the phone neither blanks and locks its screen for lack of touches nor goes to
/// sleep: both happened in the middle of calls (the screen after five minutes without a touch, with
/// it the lock, and on battery sleep after fifteen), and a call can't survive its page being put
/// away or the network going down. The cookie is given back when the call ends ([Call]'s drop).
fn stay_awake(win: &Window) -> u32 {
    use gtk::prelude::*;
    win.app().inhibit(Some(win.widget()), gtk::ApplicationInhibitFlags::IDLE | gtk::ApplicationInhibitFlags::SUSPEND, Some(crate::i18n::t("A call is running")))
}

impl Drop for Call {
    fn drop(&mut self) {
        use gtk::prelude::*;
        if self.awake != 0 {
            self.win.app().uninhibit(self.awake);
        }
    }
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
        net.push_str(&format!(" https://{d} https://*.{d} wss://{d} wss://*.{d}"));
    }
    format!(
        "default-src {SCHEME}: blob: data:; script-src {SCHEME}: 'unsafe-inline' 'unsafe-eval' 'wasm-unsafe-eval' blob:; \
         style-src {SCHEME}: 'unsafe-inline'; img-src {SCHEME}: blob: data:{net}; media-src {SCHEME}: blob: mediastream:; \
         connect-src {SCHEME}: blob: data:{net}; worker-src {SCHEME}: blob:; frame-src 'none'; object-src 'none'"
    )
}

/// The call page's web view: ChatCtrl's own scheme with the bundled Element Call, the bridge
/// script, WebRTC on, nothing stored.
fn make_view(assets: PathBuf, domains: &[String]) -> (webkit6::WebView, webkit6::UserContentManager) {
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
    wk.set_enable_media_stream(true);
    wk.set_enable_mediasource(true);
    wk.set_media_playback_requires_user_gesture(false);
    wk.set_javascript_can_open_windows_automatically(false);
    wk.set_enable_developer_extras(crate::hook!("CHATCTRL_CALL_DEBUG").is_ok());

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

impl Call {
    fn start(win: &Window, room: Room, settings: WidgetSettings, url: &str, domains: &[String]) -> anyhow::Result<Rc<Self>> {
        let widget_id = settings.widget_id().to_owned();
        let assets = assets_dir();

        let (view, content) = make_view(assets, domains);

        // Microphone and camera for the call; nothing else.
        view.connect_permission_request(|_, req| {
            if req.is::<webkit6::UserMediaPermissionRequest>() {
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
            if uri.starts_with(&format!("{SCHEME}:")) && kind == webkit6::PolicyDecisionType::NavigationAction {
                return false;
            }
            if uri.starts_with("https://") {
                let _ = gio::AppInfo::launch_default_for_uri(&uri, gio::AppLaunchContext::NONE);
            }
            decision.ignore();
            true
        });
        // A crashed page ends the call screen.
        {
            let win = win.clone();
            view.connect_web_process_terminated(move |_, _| {
                win.toast(crate::i18n::t("The call ended unexpectedly"));
                close_screen();
            });
        }

        // The SDK's widget driver, on Tokio.
        let (driver, handle) = WidgetDriver::new(settings);
        let handle = Arc::new(handle);
        let driver_task = rt::rt().spawn(async move {
            let _ = driver.run(room, Grant).await;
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

        // Driver → Element Call: passed as a JSON string literal and parsed in the page, so
        // it can only ever be data.
        let recv_handle = handle.clone();
        let to_page = {
            let view = view.clone();
            rt::forward(
                move || futures_util::stream::unfold(recv_handle, |h| async move { h.recv().await.map(|m| (m, h)) }),
                move |msg: String| post_to_page(&view, &msg),
            )
        };

        // Element Call → driver.
        content.connect_script_message_received(Some("chatctrl"), move |_, value| {
            let json = value.to_str().to_string();
            let action = serde_json::from_str::<serde_json::Value>(&json)
                .ok()
                .and_then(|v| v.get("action").and_then(|a| a.as_str()).map(str::to_owned));
            let _ = to_driver.try_send(json);
            // Hung up or closed inside Element Call: close the call screen.
            if matches!(action.as_deref(), Some("im.vector.hangup") | Some("io.element.close")) {
                glib::timeout_add_local_once(std::time::Duration::from_millis(800), close_screen);
            }
        });

        view.load_uri(url);
        Ok(Rc::new(Self { widget_id, view, win: win.clone(), _tasks: vec![to_page, rt::TaskGuard::from_handle(driver_task)], awake: stay_awake(win) }))
    }

    fn hang_up(&self) {
        let msg = serde_json::json!({
            "api": "toWidget", "widgetId": self.widget_id,
            "requestId": format!("widgetapi-{}", glib::monotonic_time()),
            "action": "im.vector.hangup", "data": {}
        });
        post_to_page(&self.view, &msg.to_string());
        // Give Element Call a moment to leave the call, then stop the page (camera and mic off).
        let (view, win) = (self.view.clone(), self.win.clone());
        glib::timeout_add_local_once(std::time::Duration::from_secs(2), move || {
            view.terminate_web_process();
            if win.nav().visible_page().and_then(|p| p.tag()).as_deref() == Some("call") {
                win.nav().pop();
            }
        });
    }
}

fn post_to_page(view: &webkit6::WebView, msg: &str) {
    let lit = serde_json::to_string(msg).unwrap_or_else(|_| "\"\"".into());
    let js = format!("window.postMessage(JSON.parse({lit}), location.origin);");
    view.evaluate_javascript(&js, None, None, gio::Cancellable::NONE, |_| {});
}

/// Ends the call screen (Element Call already left the call).
fn close_screen() {
    if let Some(call) = ACTIVE.with(|a| a.borrow_mut().take()) {
        call.view.terminate_web_process();
        if call.win.nav().visible_page().and_then(|p| p.tag()).as_deref() == Some("call") {
            call.win.nav().pop();
        }
    }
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
