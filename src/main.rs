// SPDX-License-Identifier: GPL-3.0-only
//! ChatCtrl for Linux phones: a Matrix chat app on GTK4/libadwaita and the Matrix Rust SDK.

/// A test or debug hook from the environment (`CHATCTRL_PAGE`, …): only in builds with the
/// `testhooks` feature; release builds neither read nor contain them.
#[macro_export]
macro_rules! hook {
    ($name:literal) => {{
        #[cfg(feature = "testhooks")]
        let v = std::env::var($name);
        #[cfg(not(feature = "testhooks"))]
        let v: Result<String, std::env::VarError> = Err(std::env::VarError::NotPresent);
        v
    }};
}

mod data;
mod haptic;
mod i18n;
mod intact;
mod matrix;
mod notify;
mod ntfyctrl;
mod picsize;
mod rt;
mod saved;
mod theme;
mod ui;

use std::sync::atomic::{AtomicBool, Ordering};

use adw::prelude::*;
use gtk::{gio, glib};

/// Started at login with --background: sync and notify without opening the window.
static BACKGROUND: AtomicBool = AtomicBool::new(false);

const APP_ID: &str = "com.vknxworks.ChatCtrl";

/// CHATCTRL_TEST=1 (`testhooks` builds only): a separate instance for testing (its own app ID and
/// keyring items; point HOME and the XDG folders at a temporary folder too). It never touches the
/// account of the ChatCtrl you use.
pub fn test_mode() -> bool {
    static T: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *T.get_or_init(|| hook!("CHATCTRL_TEST").is_ok())
}

/// The command that starts ChatCtrl, for autostart and NtfyCtrl: the installed
/// ~/.local/bin/chatctrl when it's there (never "/path (deleted)", which /proc/self/exe gives
/// while an update replaces the binary), otherwise this binary.
pub fn exe_path() -> String {
    let installed = glib::home_dir().join(".local/bin/chatctrl");
    if installed.is_file() && !test_mode() {
        return installed.display().to_string();
    }
    let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_else(|_| "chatctrl".into());
    exe.strip_suffix(" (deleted)").unwrap_or(&exe).to_string()
}

/// The application ID (also the keyring items' "application" attribute).
pub fn app_id() -> &'static str {
    #[cfg(feature = "testhooks")]
    if test_mode() {
        return "com.vknxworks.ChatCtrl.Test";
    }
    APP_ID
}

/// What the keyring said about the app lock.
pub fn lock_settled(s: data::lock::Settled) {
    use data::lock::Settled;
    match (s, ui::window::Window::current()) {
        (Settled::Nothing, _) => {}
        (Settled::TurnedOn, Some(w)) => {
            if !ui::lock::answered(&w) {
                w.show_lock();
            }
        }
        (Settled::TurnedOn, None) => data::lock::lock(),
        (Settled::Open, Some(w)) => {
            ui::lock::answered(&w);
            // (The lock's file may have turned out to be damaged only now.)
            if data::lock::lost() {
                ui::window::tell_unreadable(w.widget());
            }
        }
        (Settled::Open, None) => {}
    }
}

fn main() -> gtk::glib::ExitCode {
    // The main thread owns the main context from here on: a thread that is ready before run() starts would take it otherwise, and the app
    // wouldn't open.
    let context = gtk::glib::MainContext::default();
    let _main = context.acquire();
    #[cfg(feature = "calls")]
    ui::call::init_env();
    #[cfg(all(feature = "calls", feature = "testhooks"))]
    if hook!("CHATCTRL_WEBRTC_SELFTEST").is_ok() {
        // A separate, non-unique app: never touches a running ChatCtrl or its account.
        let app = adw::Application::builder().flags(gio::ApplicationFlags::NON_UNIQUE).build();
        app.connect_activate(ui::call::selftest);
        return app.run_with_args::<&str>(&[]);
    }
    // Quiet by default: only warnings and errors (RUST_LOG=chatctrl=debug for more).
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| {
            // The SDK logs expected answers (404 for account data not set yet, …) as errors.
            "warn,matrix_sdk=off,matrix_sdk_base=off,matrix_sdk_ui=off,matrix_sdk_crypto=off,matrix_sdk_common=off".into()
        }))
        .init();
    // Start the runtime before any SDK call.
    data::guard::harden_process();
    let _ = rt::rt();
    // How the lock's file is, before anything is written.
    data::lock::init();
    // The app lock's state in the keyring and in the app's files are brought in line, off the start
    // path (it asks the keyring). A lock that was taken off by deleting a file comes back on.
    // Not during a "Forgot PIN?" that was cut off: that one is finished first, lock included.
    std::thread::spawn(|| {
        if !data::reset::pending() {
            let settled = data::lock::reconcile();
            gtk::glib::MainContext::default().invoke(move || {
                data::prefs::repair();
                lock_settled(settled);
            });
        }
    });

    let app = adw::Application::builder().application_id(app_id()).flags(gio::ApplicationFlags::HANDLES_OPEN).build();
    // Files handed over by another app (`chatctrl FILE…`): to the chat you pick, checked first.
    app.connect_open(|app, files, _| {
        let paths: Vec<std::path::PathBuf> = files.iter().filter_map(|f| f.path()).filter(|p| p.is_file()).collect();
        app.activate();
        if !paths.is_empty() {
            if let Some(w) = ui::window::Window::current() {
                w.share(paths);
            }
        }
    });
    gtk::gio::resources_register_include!("chatctrl.gresource").expect("bundled resources");
    app.connect_startup(|_| {
        // The phone locks its screen or goes to sleep: ChatCtrl locks with it.
        data::guard::on_screen_lock(|| {
            if data::lock::enabled() {
                match ui::window::Window::current() {
                    Some(w) => w.show_lock(),
                    None => data::lock::lock(),
                }
            }
        });
        // Icons ship inside the binary, so the phone's icon theme needn't have them.
        gtk::IconTheme::for_display(&gtk::gdk::Display::default().expect("no display"))
            .add_resource_path("/com/vknxworks/ChatCtrl/icons");
        let p = data::prefs::load();
        #[cfg(feature = "testhooks")]
        ui::soak::font("CHATCTRL_TEST_FONT");
        theme::init("/com/vknxworks/ChatCtrl", &p.theme, p.wallpaper_colour, p.reduce_transparency);
    });
    // NtfyCtrl holds ChatCtrl's ntfy stream (only that: sync and notifications stay ChatCtrl's own)
    // and hands it each push. Started by NtfyCtrl for a push, ChatCtrl starts as at login with
    // --background, and the sync then brings the message.
    ntfyctrl::install_action(&app, |trigger, work| {
        if let ntfyctrl::Trigger::Push { message, .. } = trigger {
            if !notify::push::pushed(&message) {
                if let Some(app) = gio::Application::default() {
                    BACKGROUND.store(true, Ordering::SeqCst);
                    app.activate();
                }
            }
        }
        work.finish();
    });
    app.connect_activate(|app| {
        let background = BACKGROUND.swap(false, Ordering::SeqCst);
        if let Some(win) = ui::window::Window::current() {
            if !background {
                win.present();
            }
            return;
        }
        let win = ui::window::Window::new(app);
        install_actions(app, &win);
        let p = data::prefs::load();
        // Keep running (and notifying) with the window closed; the login entry is rewritten too,
        // so a stale one (an old path) is fixed at every start.
        set_resident(p.background && p.notifications);
        data::prefs::set_autostart(p.background && p.notifications);
        if background && !(p.background && p.notifications) {
            // Started in the background (an old login entry, a push) with "Run in the background"
            // off: nothing to do without a window.
            app.quit();
            return;
        }
        if !background {
            win.present();
        }
        win.start();
    });
    let mut args: Vec<String> = std::env::args().collect();
    if let Some(i) = args.iter().position(|a| a == "--background") {
        args.remove(i);
        BACKGROUND.store(true, Ordering::SeqCst);
    }
    app.run_with_args(&args)
}

thread_local! {
    static HOLD: std::cell::RefCell<Option<gio::ApplicationHoldGuard>> = const { std::cell::RefCell::new(None) };
}

/// "Run in the background": on, ChatCtrl stays running with its window closed; off, it quits
/// when the window is closed (or right away, when the window is already closed).
pub fn set_resident(on: bool) {
    let Some(app) = gio::Application::default() else { return };
    let old = HOLD.with(|h| {
        let mut h = h.borrow_mut();
        if on && h.is_none() {
            *h = Some(app.hold());
            None
        } else if !on {
            h.take()
        } else {
            None
        }
    });
    // Dropped outside the borrow: releasing the last hold can quit the app.
    drop(old);
}

fn install_actions(app: &adw::Application, win: &ui::window::Window) {
    let open = gio::SimpleAction::new("open-room", Some(glib::VariantTy::STRING));
    {
        let win = win.clone();
        open.connect_activate(move |_, p| {
            if let Some(id) = p.and_then(|v| v.str().map(str::to_owned)) {
                win.open_room(&id);
            }
        });
    }
    app.add_action(&open);
    let call_ty = glib::VariantTy::new("(ss)").unwrap();
    for (name, audio_only) in [("answer-call", false), ("answer-call-voice", true)] {
        let answer = gio::SimpleAction::new(name, Some(call_ty));
        let win = win.clone();
        answer.connect_activate(move |_, p| {
            if let Some((room, _event)) = p.and_then(|v| v.get::<(String, String)>()) {
                win.answer_call(&room, audio_only);
            }
        });
        app.add_action(&answer);
    }
    // The running call's notification: back to it, microphone, hang up.
    #[cfg(feature = "calls")]
    for name in ["call-show", "call-mute", "call-hangup"] {
        let a = gio::SimpleAction::new(name, None);
        let win = win.clone();
        a.connect_activate(move |_, _| match name {
            "call-show" => {
                win.present();
                ui::call::fold(false);
            }
            "call-mute" => ui::call::toggle_mute(),
            _ => ui::call::hang_up(),
        });
        app.add_action(&a);
    }
    let decline = gio::SimpleAction::new("decline-call", Some(call_ty));
    {
        let win = win.clone();
        decline.connect_activate(move |_, p| {
            if let Some((room, event)) = p.and_then(|v| v.get::<(String, String)>()) {
                win.decline_call(&room, &event);
            }
        });
    }
    app.add_action(&decline);
    for (name, reply) in [("mark-read", false), ("reply", true)] {
        let a = gio::SimpleAction::new(name, Some(glib::VariantTy::STRING));
        let win = win.clone();
        a.connect_activate(move |_, p| {
            if let Some(id) = p.and_then(|v| v.str().map(str::to_owned)) {
                if reply {
                    win.open_room(&id);
                } else {
                    win.mark_read(&id);
                }
            }
        });
        app.add_action(&a);
    }
    let quit = gio::SimpleAction::new("quit", None);
    {
        let app = app.clone();
        quit.connect_activate(move |_, _| {
            notify::ring_stop();
            app.quit();
        });
    }
    app.add_action(&quit);
}

#[cfg(test)]
mod tests {
    /// ChatCtrl offers itself for sending files ("Open with ChatCtrl") but must never become the
    /// default app of a file type: the desktop entry names only types for which GNOME's and Phosh's
    /// gnome-mimeapps.list already names a default (a type without one would fall to the first app
    /// that lists it).
    #[test]
    fn open_with_only_types_that_have_a_default() {
        let entry = include_str!("../data/com.vknxworks.ChatCtrl.desktop");
        let with_default = [
            "image/png", "image/jpeg", "image/gif", "image/webp", "image/heic", "image/avif", "image/bmp", "video/mp4", "video/webm", "video/quicktime", "video/x-matroska",
            "audio/mpeg", "application/pdf", "text/plain",
        ];
        let line = entry.lines().find_map(|l| l.strip_prefix("MimeType=")).expect("MimeType line");
        let types: Vec<&str> = line.split(';').filter(|t| !t.is_empty()).collect();
        assert!(!types.is_empty());
        for t in &types {
            assert!(with_default.contains(t), "{t} has no default app on Phosh: ChatCtrl could become it");
            assert!(!t.starts_with("x-scheme-handler/") && *t != "inode/directory");
        }
        assert!(entry.lines().any(|l| l == "Exec=chatctrl %F"), "files are handed over on the command line");
    }
}
