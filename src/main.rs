// SPDX-License-Identifier: GPL-3.0-only
//! ChatCtrl for Linux phones: a Matrix chat app on GTK4/libadwaita and the Matrix Rust SDK.

mod data;
mod matrix;
mod notify;
mod rt;
mod theme;
mod ui;

use std::sync::atomic::{AtomicBool, Ordering};

use adw::prelude::*;
use gtk::{gio, glib};

/// Started at login with --background: sync and notify without opening the window.
static BACKGROUND: AtomicBool = AtomicBool::new(false);

const APP_ID: &str = "com.vknxworks.ChatCtrl";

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

    let app = adw::Application::builder().application_id(APP_ID).build();
    gtk::gio::resources_register_include!("chatctrl.gresource").expect("bundled resources");
    app.connect_startup(|_| {
        // Icons ship inside the binary, so the phone's icon theme needn't have them.
        gtk::IconTheme::for_display(&gtk::gdk::Display::default().expect("no display"))
            .add_resource_path("/com/vknxworks/ChatCtrl/icons");
        theme::init("/com/vknxworks/ChatCtrl", &data::prefs::load().theme);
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
        if data::prefs::load().background {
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
