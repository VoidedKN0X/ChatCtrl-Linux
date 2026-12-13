// SPDX-License-Identifier: GPL-3.0-only
//! The main window: one navigation stack (onboarding → verification → home → chats)
//! and the account that is signed in.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;

use crate::data::session_store::{self, StoredSession};
use crate::matrix::{session, verification};
use crate::rt;
use crate::ui::{home, onboarding, util, verify};

#[derive(Clone)]
pub struct Window(Rc<Inner>);

struct Inner {
    app: adw::Application,
    win: adw::ApplicationWindow,
    nav: adw::NavigationView,
    toasts: adw::ToastOverlay,
    session: RefCell<Option<Arc<session::Session>>>,
    current_room: RefCell<Option<String>>,
    notifying: std::cell::Cell<bool>,
}

thread_local! {
    static CURRENT: RefCell<Option<Window>> = const { RefCell::new(None) };
}

impl Window {
    pub fn new(app: &adw::Application) -> Self {
        let nav = adw::NavigationView::new();
        let toasts = adw::ToastOverlay::new();
        toasts.set_child(Some(&nav));
        let win = adw::ApplicationWindow::builder()
            .application(app)
            .title("ChatCtrl")
            .default_width(400)
            .default_height(800)
            .width_request(360)
            .height_request(294)
            .content(&toasts)
            .build();
        // With background mode on, closing the window only hides it: sync and notifications go on.
        win.connect_close_request(|w| {
            if crate::data::prefs::load().background {
                w.set_visible(false);
                gtk::glib::Propagation::Stop
            } else {
                gtk::glib::Propagation::Proceed
            }
        });
        let this = Self(Rc::new(Inner {
            app: app.clone(),
            win,
            nav,
            toasts,
            session: RefCell::new(None),
            current_room: RefCell::new(None),
            notifying: std::cell::Cell::new(false),
        }));
        CURRENT.with(|c| c.replace(Some(this.clone())));
        this
    }

    pub fn current() -> Option<Window> {
        CURRENT.with(|c| c.borrow().clone())
    }

    pub fn app(&self) -> &adw::Application {
        &self.0.app
    }

    /// The chat on screen (its notifications are not shown while you look at it).
    pub fn set_current_room(&self, room_id: Option<String>) {
        if let Some(id) = &room_id {
            crate::notify::withdraw(&self.0.app, id);
        }
        self.0.current_room.replace(room_id);
    }

    fn start_notifications(&self, s: Arc<session::Session>) {
        if self.0.notifying.replace(true) {
            return;
        }
        let this = self.clone();
        crate::notify::start(s, move |note| {
            let looking = this.0.win.is_visible()
                && this.0.win.is_active()
                && this.0.current_room.borrow().as_deref() == Some(note.room_id.as_str());
            if looking && !note.ring {
                return;
            }
            crate::notify::show(&this.0.app, &note);
        });
    }

    /// Opens a chat (from a notification): back to the chat list, then the chat.
    pub fn open_room(&self, room_id: &str) {
        self.present();
        let Some(s) = self.session() else { return };
        let Ok(id) = matrix_sdk::ruma::RoomId::parse(room_id) else { return };
        let Some(room) = s.client.get_room(&id) else { return };
        self.0.nav.pop_to_tag("home");
        let name = room.cached_display_name().map(|n| n.to_string()).unwrap_or_else(|| room_id.to_string());
        self.push(&crate::ui::room::page(self, s, room, name));
    }

    pub fn answer_call(&self, room_id: &str) {
        crate::notify::ring_stop();
        crate::notify::withdraw(&self.0.app, room_id);
        self.present();
        #[cfg(feature = "calls")]
        {
            let Some(s) = self.session() else { return };
            let Ok(id) = matrix_sdk::ruma::RoomId::parse(room_id) else { return };
            let Some(room) = s.client.get_room(&id) else { return };
            self.0.nav.pop_to_tag("home");
            let name = room.cached_display_name().map(|n| n.to_string()).unwrap_or_else(|| room_id.to_string());
            crate::ui::call::open(self, s, room, name, crate::ui::call::CallRequest { audio_only: false });
        }
    }

    /// Declines a ringing call: stops the ringing and tells the caller (MSC4310).
    pub fn decline_call(&self, room_id: &str, event_id: &str) {
        crate::notify::ring_stop();
        crate::notify::withdraw(&self.0.app, room_id);
        let Some(s) = self.session() else { return };
        let (Ok(rid), Ok(eid)) = (matrix_sdk::ruma::RoomId::parse(room_id), matrix_sdk::ruma::EventId::parse(event_id)) else { return };
        let Some(room) = s.client.get_room(&rid) else { return };
        rt::rt().spawn(async move {
            let content = serde_json::json!({ "m.relates_to": { "rel_type": "m.reference", "event_id": eid } });
            let _ = room.send_raw("org.matrix.msc4310.rtc.decline", content).await;
        });
    }

    pub fn present(&self) {
        self.0.win.present();
    }

    pub fn widget(&self) -> &adw::ApplicationWindow {
        &self.0.win
    }

    pub fn nav(&self) -> &adw::NavigationView {
        &self.0.nav
    }

    pub fn push(&self, page: &adw::NavigationPage) {
        self.0.nav.push(page);
    }

    pub fn toast(&self, text: &str) {
        self.0.toasts.add_toast(adw::Toast::new(text));
    }

    pub fn session(&self) -> Option<Arc<session::Session>> {
        self.0.session.borrow().clone()
    }

    fn show_only(&self, title: &str, child: &impl IsA<gtk::Widget>) {
        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&adw::HeaderBar::new());
        toolbar.set_content(Some(child));
        let page = adw::NavigationPage::builder().title(title).child(&toolbar).build();
        self.0.nav.replace(&[page]);
    }

    /// First thing after the window opens: restore the saved account, or start onboarding.
    pub fn start(&self) {
        self.show_only("ChatCtrl", &util::loading_page("Opening ChatCtrl…"));
        let this = self.clone();
        rt::spawn_local(async move {
            match rt::run(session_store::load()).await {
                Ok(Some(stored)) => this.open_session(stored, false),
                Ok(None) => this.show_onboarding(),
                Err(e) => {
                    tracing::warn!("keyring: {e:#}");
                    this.toast(&util::humanize(&e));
                    this.show_onboarding();
                }
            }
        });
    }

    pub fn show_onboarding(&self) {
        self.0.nav.replace(&[onboarding::server_page(self)]);
    }

    /// Opens a saved (or just created) session; after a fresh sign-in, asks to verify.
    pub fn open_session(&self, stored: StoredSession, fresh: bool) {
        self.show_only("ChatCtrl", &util::loading_page("Loading your chats…"));
        let this = self.clone();
        rt::spawn_local(async move {
            match rt::run(session::restore(stored)).await {
                Ok(s) => {
                    this.0.session.replace(Some(s.clone()));
                    this.start_notifications(s.clone());
                    let client = s.client.clone();
                    let verified = rt::run(async move { verification::is_verified(&client).await }).await;
                    if verified {
                        this.show_home();
                    } else {
                        this.0.nav.replace(&[verify::gate_page(&this, fresh)]);
                    }
                }
                Err(e) => {
                    tracing::warn!("restore: {e:#}");
                    this.toast("Couldn't open your saved session. Please sign in again.");
                    this.show_onboarding();
                }
            }
        });
    }

    pub fn show_home(&self) {
        if let Some(s) = self.session() {
            self.0.nav.replace(&[home::page(self, s)]);
        }
    }

    pub fn signed_out(&self) {
        self.0.session.replace(None);
        self.show_onboarding();
    }
}
