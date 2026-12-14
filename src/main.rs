// SPDX-License-Identifier: GPL-3.0-only
//! ChatCtrl for Linux phones: a Matrix chat app on GTK4/libadwaita and the Matrix Rust SDK.

mod data;
mod i18n;
mod matrix;
mod notify;
mod ntfyctrl;
mod rt;
mod theme;
mod ui;

use std::sync::atomic::{AtomicBool, Ordering};

use adw::prelude::*;
use gtk::{gio, glib};

/// Started at login with --background: sync and notify without opening the window.
static BACKGROUND: AtomicBool = AtomicBool::new(false);

const APP_ID: &str = "com.vknxworks.ChatCtrl";

/// CHATCTRL_TEST=1: a separate instance for testing (its own app ID and keyring items; point
/// XDG_DATA_HOME, XDG_CONFIG_HOME and XDG_CACHE_HOME at a temporary folder too). It never
/// touches the account of the ChatCtrl you use.
pub fn test_mode() -> bool {
    static T: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *T.get_or_init(|| std::env::var_os("CHATCTRL_TEST").is_some())
}

/// The application ID (also the keyring items' "application" attribute).
pub fn app_id() -> &'static str {
    if test_mode() { "com.vknxworks.ChatCtrl.Test" } else { APP_ID }
}

fn main() -> gtk::glib::ExitCode {
    #[cfg(feature = "calls")]
    ui::call::init_env();
    #[cfg(feature = "calls")]
    if std::env::var_os("CHATCTRL_WEBRTC_SELFTEST").is_some() {
        // A separate, non-unique app: never touches a running ChatCtrl or its account.
        let app = adw::Application::builder().flags(gio::ApplicationFlags::NON_UNIQUE).build();
        app.connect_activate(ui::call::selftest);
        return app.run_with_args::<&str>(&[]);
    }
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("CHATCTRL_LOG")
                .unwrap_or_else(|_| "warn,chatctrl=info".into()),
        )
        .init();
    // Start the runtime before any SDK call.
    let _ = rt::rt();

    let app = adw::Application::builder().application_id(app_id()).build();
    gtk::gio::resources_register_include!("chatctrl.gresource").expect("bundled resources");
    app.connect_startup(|_| {
        // Icons ship inside the binary, so the phone's icon theme needn't have them.
        gtk::IconTheme::for_display(&gtk::gdk::Display::default().expect("no display"))
            .add_resource_path("/com/vknxworks/ChatCtrl/icons");
        let p = data::prefs::load();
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
        if p.background && p.notifications {
            // Keep running (and notifying) with the window closed.
            std::mem::forget(app.hold());
            data::prefs::set_autostart(true);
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
    let answer = gio::SimpleAction::new("answer-call", Some(call_ty));
    {
        let win = win.clone();
        answer.connect_activate(move |_, p| {
            if let Some((room, _event)) = p.and_then(|v| v.get::<(String, String)>()) {
                win.answer_call(&room);
            }
        });
    }
    app.add_action(&answer);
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
