// SPDX-License-Identifier: GPL-3.0-only
//! Voice and video calls: the same Element Call as the Android app (and Element X),
//! bundled with ChatCtrl, talking to the Matrix Rust SDK's widget driver
//! (CallActivity.kt / CallWeb.kt). The call screen itself is `chatctrl-call`, a small
//! QtWebEngine helper: this phone's WebKitGTK is built without WebRTC. MatrixRTC media
//! goes through the LiveKit service your homeserver announces; nothing else is contacted.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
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

/// Where the bundled Element Call lives: installed next to the app, or in the source tree.
fn assets_dir() -> PathBuf {
    let installed = glib::user_data_dir().join("chatctrl").join("element-call");
    if installed.join("index.html").exists() {
        return installed;
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("data").join("element-call")
}

/// The call screen helper, installed next to the app.
fn helper() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("chatctrl-call")))
        .filter(|p| p.exists())
        .unwrap_or_else(|| PathBuf::from("chatctrl-call"))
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
        win.toast("You're already in a call");
        return;
    }
    let status = adw::StatusPage::builder()
        .icon_name("call-start-symbolic")
        .title(&title)
        .description("Joining the call…")
        .build();
    let hang = gtk::Button::builder().label("Hang up").css_classes(["destructive-action", "pill"]).halign(gtk::Align::Center).build();
    status.set_child(Some(&hang));
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());
    toolbar.set_content(Some(&status));
    let page = adw::NavigationPage::builder().title(&title).child(&toolbar).build();
    win.push(&page);

    {
        let (win, status, title) = (win.clone(), status.clone(), title.clone());
        rt::spawn_local(async move {
            let r = room.clone();
            let s = session.clone();
            let prepared = rt::run(async move { prepare(&s, &r, req.audio_only).await }).await;
            let (url, settings, domains) = match prepared {
                Ok(p) => p,
                Err(e) => {
                    win.toast(&format!("Couldn't start the call: {}", util::humanize(&e)));
                    win.nav().pop();
                    return;
                }
            };
            match Call::start(&win, room, settings, &url, &domains, &title) {
                Ok(call) => {
                    status.set_description(Some("Call in progress"));
                    ACTIVE.with(|a| a.replace(Some(call)));
                }
                Err(e) => {
                    win.toast(&format!("Couldn't open the call screen: {e}"));
                    win.nav().pop();
                }
            }
        });
    }
    hang.connect_clicked(|_| hang_up());
    // Leaving this screen hangs up.
    page.connect_hidden(|_| hang_up());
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
    to_helper: async_channel::Sender<String>,
    process: gio::Subprocess,
    _tasks: Vec<rt::TaskGuard>,
}

impl Call {
    fn start(win: &Window, room: Room, settings: WidgetSettings, url: &str, domains: &[String], title: &str) -> anyhow::Result<Rc<Self>> {
        let widget_id = settings.widget_id().to_owned();
        let assets = assets_dir();
        let helper = helper();
        let args: Vec<std::ffi::OsString> = vec![
            helper.into(),
            "--url".into(), url.into(),
            "--assets".into(), assets.into(),
            "--title".into(), title.into(),
            "--allow".into(), domains.join(",").into(),
        ];
        let argv: Vec<&std::ffi::OsStr> = args.iter().map(|a| a.as_os_str()).collect();
        let process = gio::Subprocess::newv(&argv, gio::SubprocessFlags::STDIN_PIPE | gio::SubprocessFlags::STDOUT_PIPE)?;

        // The SDK's widget driver, on Tokio.
        let (driver, handle) = WidgetDriver::new(settings);
        let handle = Arc::new(handle);
        let driver_task = rt::rt().spawn(async move {
            let _ = driver.run(room, Grant).await;
        });
        let (to_driver, from_helper) = async_channel::unbounded::<String>();
        {
            let handle = handle.clone();
            rt::rt().spawn(async move {
                while let Ok(msg) = from_helper.recv().await {
                    if !handle.send(msg) {
                        break;
                    }
                }
            });
        }

        // Writes to the helper, one line at a time.
        let (to_helper, lines) = async_channel::unbounded::<String>();
        let stdin = process.stdin_pipe().ok_or_else(|| anyhow::anyhow!("no stdin pipe"))?;
        rt::spawn_local(async move {
            while let Ok(line) = lines.recv().await {
                let mut bytes = line.into_bytes();
                bytes.push(b'\n');
                if stdin.write_all_future(bytes, glib::Priority::DEFAULT).await.is_err() {
                    break;
                }
            }
        });

        // Driver → Element Call.
        let recv_handle = handle.clone();
        let to_page = {
            let to_helper = to_helper.clone();
            rt::forward(
                move || futures_util::stream::unfold(recv_handle, |h| async move { h.recv().await.map(|m| (m, h)) }),
                move |msg: String| {
                    let _ = to_helper.try_send(format!("T {}", msg.replace('\n', " ")));
                },
            )
        };

        // Element Call → driver; the screen closing ends the call here too.
        let stdout = process.stdout_pipe().ok_or_else(|| anyhow::anyhow!("no stdout pipe"))?;
        let reader = gio::DataInputStream::new(&stdout);
        {
            let win = win.clone();
            let to_helper = to_helper.clone();
            rt::spawn_local(async move {
                loop {
                    let line = match reader.read_line_utf8_future(glib::Priority::DEFAULT).await {
                        Ok(Some(l)) => l.to_string(),
                        _ => break,
                    };
                    if let Some(json) = line.strip_prefix("W ") {
                        let action = serde_json::from_str::<serde_json::Value>(json)
                            .ok()
                            .and_then(|v| v.get("action").and_then(|a| a.as_str()).map(str::to_owned));
                        let _ = to_driver.try_send(json.to_string());
                        // Hung up or closed inside Element Call: close the call screen.
                        if matches!(action.as_deref(), Some("im.vector.hangup") | Some("io.element.close")) {
                            let to_helper = to_helper.clone();
                            glib::timeout_add_local_once(std::time::Duration::from_millis(800), move || {
                                let _ = to_helper.try_send("Q".into());
                            });
                        }
                    } else if line == "C" {
                        break;
                    }
                }
                // The call screen closed (hung up, or its window was closed).
                ACTIVE.with(|a| a.borrow_mut().take());
                if win.nav().visible_page().is_some_and(|p| p.child().is_some_and(|c| c.downcast_ref::<adw::ToolbarView>().and_then(|t| t.content()).is_some_and(|c| c.is::<adw::StatusPage>()))) {
                    win.nav().pop();
                }
            });
        }
        Ok(Rc::new(Self { widget_id, to_helper, process, _tasks: vec![to_page, rt::TaskGuard::from_handle(driver_task)] }))
    }

    fn hang_up(&self) {
        let msg = serde_json::json!({
            "api": "toWidget", "widgetId": self.widget_id,
            "requestId": format!("widgetapi-{}", glib::monotonic_time()),
            "action": "im.vector.hangup", "data": {}
        });
        let _ = self.to_helper.try_send(format!("T {msg}"));
        // Give Element Call a moment to leave the call, then close the screen.
        let (to_helper, process) = (self.to_helper.clone(), self.process.clone());
        glib::timeout_add_local_once(std::time::Duration::from_secs(2), move || {
            let _ = to_helper.try_send("Q".into());
            glib::timeout_add_local_once(std::time::Duration::from_secs(3), move || process.force_exit());
        });
    }
}
