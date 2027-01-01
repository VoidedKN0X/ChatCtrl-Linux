// SPDX-License-Identifier: GPL-3.0-only
//! The main window: one navigation stack (onboarding → verification → home → chats), the
//! account that is signed in, and the app lock (MainActivity.kt, MainNav.kt).

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;

use crate::data::{lock, reset};
use crate::data::session_store::{self, Loaded, StoredSession};
use crate::i18n::t;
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
    /// The last message shown.
    said: RefCell<Option<(String, adw::Toast)>>,
    /// Over everything: the easter eggs' confetti.
    fx: gtk::Overlay,
    session: RefCell<Option<Arc<session::Session>>>,
    current_room: RefCell<Option<String>>,
    notifying: Cell<bool>,
    /// The right-hand pane for chats on wide screens (tablets), when shown.
    pane: RefCell<Option<adw::NavigationView>>,
    /// The open chat goes from one half to the other now: it isn't closed.
    moving: Cell<bool>,
    /// The account was closed while locked (its sign-in is sealed): open it again after unlocking.
    closed_by_lock: Cell<bool>,
    /// What to do once unlocked (open a chat from a notification).
    after_unlock: RefCell<Vec<Box<dyn FnOnce(&Window)>>>,
}

thread_local! {
    static CURRENT: RefCell<Option<Window>> = const { RefCell::new(None) };
}

impl Window {
    pub fn new(app: &adw::Application) -> Self {
        let nav = adw::NavigationView::new();
        let toasts = adw::ToastOverlay::new();
        let fx = gtk::Overlay::new();
        fx.set_child(Some(&nav));
        toasts.set_child(Some(&fx));
        let win = adw::ApplicationWindow::builder()
            .application(app)
            .title("ChatCtrl")
            .default_width(400)
            .default_height(800)
            .width_request(360)
            // (Sideways with the keyboard open there is no more: else the message field lay below the edge.)
            .height_request(120)
            .build();
        crate::ui::calm::dialogs(&win);
        crate::ui::inview::pages(&win);
        crate::ui::touchtext::install(&win);
        crate::ui::cover::install(&win, &toasts);
        crate::ui::widgets::watch_press(&win);
        // No text field takes the focus by itself (that pops up the phone's keyboard when a page
        // or tab opens): only after you touch the window or use its keys. (In a question it may.)
        {
            let touched = std::rc::Rc::new(std::cell::Cell::new(false));
            let click = gtk::GestureClick::new();
            click.set_propagation_phase(gtk::PropagationPhase::Capture);
            let t = touched.clone();
            click.connect_pressed(move |_, _, _, _| t.set(true));
            win.add_controller(click);
            let keys = gtk::EventControllerKey::new();
            keys.set_propagation_phase(gtk::PropagationPhase::Capture);
            let t = touched.clone();
            keys.connect_key_pressed(move |_, _, _, _| {
                t.set(true);
                gtk::glib::Propagation::Proceed
            });
            win.add_controller(keys);
            win.connect_focus_widget_notify(move |w| {
                if !touched.get() && w.visible_dialog().is_none() && gtk::prelude::GtkWindowExt::focus(w).is_some_and(|f| f.is::<gtk::Text>()) {
                    gtk::prelude::GtkWindowExt::set_focus(w, None::<&gtk::Widget>);
                }
            });
        }
        // Closed screens are freed (release.rs).
        crate::ui::release::watch(&win, &nav);
        #[cfg(feature = "testhooks")]
        if crate::test_mode() {
            win.set_title(Some("ChatCtrl (test)"));
        }
        // With background mode on, closing the window only hides it: sync and notifications go on.
        win.connect_close_request(|w| {
            let p = crate::data::prefs::load();
            if p.background && p.notifications {
                w.set_visible(false);
                #[cfg(feature = "calls")]
                crate::ui::call::window_active();
                crate::data::away::left();
                if let Some(s) = Window::current().and_then(|w| w.session()) {
                    crate::notify::push::window_hidden(&s);
                }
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
            said: RefCell::default(),
            fx,
            session: RefCell::new(None),
            current_room: RefCell::new(None),
            notifying: Cell::new(false),
            pane: RefCell::new(None),
            moving: Cell::new(false),
            closed_by_lock: Cell::new(false),
            after_unlock: RefCell::new(Vec::new()),
        }));
        // The app lock: leaving the window counts as leaving the app.
        {
            let me = this.clone();
            this.0.win.connect_is_active_notify(move |w| {
                #[cfg(feature = "calls")]
                crate::ui::call::window_active();
                if !w.is_active() {
                    crate::data::away::left();
                } else {
                    if let Some(s) = me.session() {
                        if crate::notify::push::status() == crate::notify::push::Status::Active {
                            crate::notify::push::wake(&s);
                        }
                    }
                    if lock::needs_unlock() {
                        me.show_lock();
                    }
                    crate::data::away::here();
                }
            });
        }
        {
            let me = Rc::downgrade(&this.0);
            this.0.nav.connect_map(move |_| {
                if let Some(me) = me.upgrade() {
                    crate::ui::home::shown(&Self(me));
                }
            });
        }
        CURRENT.with(|c| c.replace(Some(this.clone())));
        crate::ui::media::clear_open_dir(false);
        crate::ui::media::clear_voice();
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

    pub fn current_room(&self) -> Option<String> {
        self.0.current_room.borrow().clone()
    }

    fn start_notifications(&self, s: Arc<session::Session>) {
        if self.0.notifying.replace(true) {
            return;
        }
        let this = self.clone();
        crate::notify::start(s, move |note| {
            if !crate::data::prefs::load().notifications && !note.ring {
                return;
            }
            let looking = this.0.win.is_visible()
                && this.0.win.is_active()
                && !lock::is_locked()
                && this.0.current_room.borrow().as_deref() == Some(note.room_id.as_str());
            if looking && !note.ring {
                return;
            }
            // A call that rings: the ringing screen, the notification and the ringtone.
            #[cfg(feature = "calls")]
            if note.ring {
                crate::ui::call::ring::incoming(&this, &note);
                return;
            }
            crate::notify::show(&this.0.app, &note);
        });
    }

    /// Runs [f] now, or after the app lock is unlocked.
    fn when_unlocked(&self, f: impl FnOnce(&Window) + 'static) {
        if lock::is_locked() || self.session().is_none() {
            self.0.after_unlock.borrow_mut().push(Box::new(f));
        } else {
            f(self);
        }
    }

    /// Opens a chat (from a notification or a link): back to the chat list, then the chat.
    pub fn open_room(&self, room_id: &str) {
        self.present();
        let id = room_id.to_string();
        self.when_unlocked(move |w| w.open_room_at(&id, None));
    }

    /// Opens a chat, scrolled to [event] when given.
    pub fn open_room_at(&self, room_id: &str, event: Option<String>) {
        let Some(s) = self.session() else { return };
        let Ok(id) = matrix_sdk::ruma::RoomId::parse(room_id) else { return };
        let Some(room) = s.client.get_room(&id) else {
            self.toast(t("This room isn't available yet. It may still be syncing."));
            return;
        };
        // (With two halves too: from a notification while the settings lay over them, the chat opened where nobody saw it.)
        self.0.nav.pop_to_tag("home");
        let name = room.cached_display_name().map(|n| n.to_string()).unwrap_or_else(|| room_id.to_string());
        let page = crate::ui::room::page(self, s, room, name, crate::ui::room::Focus { event, thread: None });
        self.show_room_page(&page);
    }

    /// A chat page: in the right-hand pane on wide screens, pushed on phones.
    pub fn show_room_page(&self, page: &adw::NavigationPage) {
        // Cloned out first: replacing pages runs handlers that may set the pane again.
        let pane = self.0.pane.borrow().clone();
        page.add_css_class("of-chat");
        if let Some(pane) = pane {
            pane.replace(&[page.clone()]);
            return;
        }
        self.0.nav.push(page);
    }

    /// What opens from a chat and stays with it (a thread, its info): over the chat, wherever that is.
    pub fn push_of_chat(&self, page: &adw::NavigationPage) {
        page.add_css_class("of-chat");
        self.pane().unwrap_or_else(|| self.0.nav.clone()).push(page);
    }

    /// The window has room for two halves now, or no longer (the phone is turned): the open chat, with what is open from it,
    /// goes along as it is, half-typed words and all.
    pub fn set_halves(&self, pane: &adw::NavigationView, wide: bool) {
        let pages = |v: &adw::NavigationView| v.navigation_stack().iter::<adw::NavigationPage>().flatten().collect::<Vec<_>>();
        let focus = gtk::prelude::GtkWindowExt::focus(&self.0.win);
        let (mut chat, mut rest): (Vec<_>, Vec<_>) = pages(&self.0.nav).into_iter().partition(|p| p.has_css_class("of-chat"));
        self.0.moving.set(true);
        if wide {
            self.set_pane(Some(pane.clone()));
            self.0.nav.replace(&rest);
            pane.replace(&if chat.is_empty() { vec![crate::ui::home::empty_pane()] } else { chat.clone() });
        } else {
            chat = pages(pane).into_iter().filter(|p| p.has_css_class("of-chat")).collect();
            pane.replace(&[]);
            self.set_pane(None);
            // On the list, under what covers the whole window (a picture, the settings).
            rest.splice(1..1, chat.clone());
            self.0.nav.replace(&rest);
        }
        self.0.moving.set(false);
        // What had the keyboard keeps it: the field you were writing in, or the PIN when the app is locked.
        gtk::prelude::GtkWindowExt::set_focus(&self.0.win, focus.as_ref());
    }

    /// The open chat only changes places (see [set_halves]).
    pub fn moving(&self) -> bool {
        self.0.moving.get()
    }

    pub fn set_pane(&self, pane: Option<adw::NavigationView>) {
        self.0.pane.replace(pane);
    }

    pub fn pane(&self) -> Option<adw::NavigationView> {
        self.0.pane.borrow().clone()
    }

    /// Files handed to ChatCtrl by another app (`chatctrl FILE…`, "Open with"): pick the chat,
    /// then check them in the send strip before anything is sent. Behind the app lock.
    pub fn share(&self, paths: Vec<std::path::PathBuf>) {
        self.present();
        self.when_unlocked(move |w| w.share_pick(paths, 0));
    }

    /// The chat picker for [share]. Right after a start the chats may not be there yet (the first
    /// sync is still running): it waits for them, ten seconds at most.
    fn share_pick(&self, paths: Vec<std::path::PathBuf>, waited: u32) {
        let Some(s) = self.session() else { return };
        if waited < 20 && s.client.rooms().is_empty() {
            let w = self.clone();
            gtk::glib::timeout_add_local_once(std::time::Duration::from_millis(500), move || w.share_pick(paths, waited + 1));
            return;
        }
        let w2 = self.clone();
        crate::ui::picker::pick_chat(self, &s, t("Send to"), move |room| {
            crate::ui::room::attach::share_into(room.room_id().as_str(), paths.clone());
            w2.open_room_at(room.room_id().as_str(), None);
        });
    }

    pub fn answer_call(&self, room_id: &str, audio_only: bool) {
        crate::notify::ring_stop();
        crate::notify::withdraw(&self.0.app, room_id);
        #[cfg(feature = "calls")]
        crate::ui::call::ring::stop(crate::ui::call::ring::Outcome::Answered);
        #[cfg(not(feature = "calls"))]
        let _ = audio_only;
        self.present();
        #[cfg(feature = "calls")]
        {
            let id = room_id.to_string();
            self.when_unlocked(move |w| {
                let Some(s) = w.session() else { return };
                let Ok(id) = matrix_sdk::ruma::RoomId::parse(&id) else { return };
                let Some(room) = s.client.get_room(&id) else { return };
                let name = room.cached_display_name().map(|n| n.to_string()).unwrap_or_else(|| id.to_string());
                crate::ui::call::open(w, s, room, name, crate::ui::call::CallRequest { audio_only });
            });
        }
    }

    /// Declines a ringing call: stops the ringing and tells the caller (MSC4310).
    pub fn decline_call(&self, room_id: &str, event_id: &str) {
        crate::notify::ring_stop();
        crate::notify::withdraw(&self.0.app, room_id);
        #[cfg(feature = "calls")]
        crate::ui::call::ring::stop(crate::ui::call::ring::Outcome::Declined);
        let Some(s) = self.session() else { return };
        let (Ok(rid), Ok(eid)) = (matrix_sdk::ruma::RoomId::parse(room_id), matrix_sdk::ruma::EventId::parse(event_id)) else { return };
        let Some(room) = s.client.get_room(&rid) else { return };
        rt::rt().spawn(async move {
            let content = serde_json::json!({ "m.relates_to": { "rel_type": "m.reference", "event_id": eid } });
            crate::matrix::again::soon(|| async { room.send_raw("org.matrix.msc4310.rtc.decline", content.clone()).await }).await;
        });
    }

    /// "Mark as read" from a notification.
    pub fn mark_read(&self, room_id: &str) {
        crate::notify::withdraw(&self.0.app, room_id);
        let Some(s) = self.session() else { return };
        let Ok(rid) = matrix_sdk::ruma::RoomId::parse(room_id) else { return };
        let Some(room) = s.client.get_room(&rid) else { return };
        let private = crate::data::prefs::load().private_read_receipts;
        rt::rt().spawn(async move {
            use matrix_sdk_ui::timeline::RoomExt;
            if let Ok(t) = room.timeline().await {
                crate::matrix::again::read(&t, crate::ui::room::receipt_type(private)).await;
            }
        });
    }

    pub fn present(&self) {
        // Locked before it's on the screen again, not once it is.
        if lock::enabled() && lock::needs_unlock() {
            self.show_lock();
        }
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

    /// Closes [page] whether it's on top or not.
    pub fn close_page(&self, page: &adw::NavigationPage) {
        for nav in [Some(self.0.nav.clone()), self.pane()].into_iter().flatten() {
            if nav.visible_page().as_ref() == Some(page) {
                nav.pop();
                return;
            }
            if nav.navigation_stack().iter::<adw::NavigationPage>().flatten().any(|p| &p == page) {
                nav.remove(page);
                return;
            }
        }
    }

    /// The overlay over the whole window (easter eggs).
    pub fn fx(&self) -> gtk::Overlay {
        self.0.fx.clone()
    }

    /// Messages sit above the floating tab bar while the tabs show, and in a chat above the field where you write, not on it.
    fn lift_toasts(&self) {
        if self.0.nav.visible_page().is_some_and(|p| p.widget_name() == "chat" || p.tag().is_some_and(|t| t == "home")) {
            self.0.toasts.add_css_class("above-bar");
        } else {
            self.0.toasts.remove_css_class("above-bar");
        }
    }
    pub fn toast(&self, text: &str) {
        self.lift_toasts();
        let (me, win, text) = (Rc::downgrade(&self.0), self.0.win.clone(), text.to_string());
        crate::ui::says::say(&self.0.win, &self.0.toasts, move || {
            let toast = message(&text, win.width());
            // The same message again: once, or they wait for each other for as long as there are.
            if let Some((_, old)) = me.upgrade().and_then(|w| w.said.replace(Some((text.clone(), toast.clone()))).filter(|(s, _)| *s == text)) {
                old.dismiss();
            }
            toast
        });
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
        let me = self.clone();
        crate::saved::on_failure(move || {
            let now = me.0.win.is_visible() && !crate::ui::cover::shown(&me.0.win) && !lock::needs_unlock();
            if now {
                me.toast(t("This couldn't be saved. Is this phone's storage full?"));
            }
            now
        });
        gtk::glib::idle_add_local_once(crate::saved::later);
        tell_unreadable(self.widget());
        if reset::pending() {
            // A "Forgot PIN?" that was cut off: finished before anything is opened or shown.
            self.reset(None);
            return;
        }
        self.show_only("ChatCtrl", &util::loading_page(t("Opening ChatCtrl…")));
        let this = self.clone();
        rt::spawn_local(async move {
            // (While the keyring's own question is open there is no answer: said after three seconds, and it goes on
            // by itself.)
            let mut first = Box::pin(rt::run(session_store::load()));
            match gtk::glib::future_with_timeout(std::time::Duration::from_secs(3), &mut first).await {
                Ok(Ok(l)) => this.loaded(l),
                Ok(Err(e)) => {
                    tracing::warn!("keyring: {e:#}");
                    this.wait_for_keyring(async { None }).await;
                }
                Err(_) => this.wait_for_keyring(async { first.await.ok() }).await,
            }
        });
    }

    fn loaded(&self, l: Loaded) {
        match l {
            Loaded::Session(stored) => {
                self.open_session(stored, false);
                if lock::enabled() && lock::needs_unlock() {
                    self.show_lock();
                }
            }
            // The lock's key is gone from the keyring (see lock::lost), and only that opened it.
            Loaded::Sealed if !lock::enabled() => self.show_damaged(),
            Loaded::Sealed => {
                // It was sealed because notifications were off. Settings that couldn't be read say they are
                // on, and the sign-in would be saved without the PIN: they stay off until you turn them on.
                if !session_store::seal_policy() && lock::enabled() && !crate::data::prefs::complete() {
                    crate::data::prefs::update(|p| p.notifications = false);
                }
                self.0.closed_by_lock.set(true);
                self.show_lock();
            }
            #[cfg(feature = "testhooks")]
            Loaded::None if crate::test_mode() && crate::hook!("CHATCTRL_TEST_LOGIN").is_ok() => self.test_login(),
            Loaded::None => self.show_onboarding(),
            Loaded::Gone(server) => {
                self.show_gone(server);
                if lock::enabled() && lock::needs_unlock() {
                    self.show_lock();
                }
            }
            Loaded::Damaged => self.show_damaged(),
        }
    }

    /// The keyring answers, and holds no sign-in any more. The button goes on at the server you were signed in to.
    fn show_gone(&self, server: String) {
        let anew = gtk::Button::builder().label(t("Sign in again")).css_classes(["pill", "suggested-action"]).halign(gtk::Align::Center).build();
        let about = crate::i18n::f("Your sign-in to {server} isn't in this phone's keyring any more. Sign in again.", &[("server", &server as &dyn std::fmt::Display)]);
        let this = self.clone();
        anew.connect_clicked(move |_| {
            this.show_onboarding();
            onboarding::choose(&this, this.0.nav.upcast_ref(), server.clone());
        });
        let page = adw::StatusPage::builder()
            .icon_name("system-lock-screen-symbolic")
            .title(t("Sign in again"))
            .description(gtk::glib::markup_escape_text(&about))
            .child(&anew)
            .build();
        self.show_only("ChatCtrl", &page);
    }

    /// A sign-in is saved, but it can't be read. Signing in again puts it aside (session_store).
    fn show_damaged(&self) {
        let again = gtk::Button::builder().label(t("Try again")).css_classes(["pill", "suggested-action"]).build();
        let this = self.clone();
        again.connect_clicked(move |_| this.start());
        let anew = gtk::Button::builder().label(t("Sign in again")).css_classes(["pill"]).build();
        let this = self.clone();
        anew.connect_clicked(move |_| this.show_onboarding());
        let buttons = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).halign(gtk::Align::Center).build();
        buttons.append(&again);
        buttons.append(&anew);
        let page = adw::StatusPage::builder()
            .icon_name("system-lock-screen-symbolic")
            .title(t("Your sign-in can't be read"))
            .description(t("This phone can't open your saved sign-in right now. Nothing was deleted: your messages and keys are still here, and ChatCtrl tries again at every start. Restart the phone first. If that doesn't help, sign in again; the old sign-in stays beside the new one."))
            .child(&buttons)
            .build();
        self.show_only("ChatCtrl", &page);
    }

    /// The keyring doesn't answer, so whether you're signed in isn't known: never the welcome page
    /// (signing in there would replace the sign-in that is still kept). Asks again after 5, 10, …
    /// 60 s, and at once with "Try again"; only that button makes the keyring's own prompt come back.
    /// [asked]: a question that is already on its way.
    async fn wait_for_keyring(&self, asked: impl std::future::Future<Output = Option<Loaded>>) {
        let (go, now) = async_channel::bounded::<()>(1);
        let again = gtk::Button::builder().label(t("Try again")).css_classes(["pill", "suggested-action"]).halign(gtk::Align::Center).build();
        again.connect_clicked(move |_| {
            crate::data::guard::ask_again();
            let _ = go.try_send(());
        });
        let page = adw::StatusPage::builder()
            .icon_name("system-lock-screen-symbolic")
            .title(t("Your sign-in can't be read now"))
            .description(t("This phone's keyring isn't answering, and it keeps your sign-in. You're not signed out: ChatCtrl goes on by itself when the keyring answers."))
            .child(&again)
            .build();
        self.show_only("ChatCtrl", &page);
        if let Some(l) = asked.await {
            self.loaded(l);
            return;
        }
        let mut wait = 5;
        loop {
            let _ = gtk::glib::future_with_timeout(std::time::Duration::from_secs(wait), now.recv()).await;
            wait = (wait * 2).min(60);
            if let Ok(l) = rt::run(session_store::load()).await {
                self.loaded(l);
                return;
            }
        }
    }

    /// Test instances only (CHATCTRL_TEST=1): CHATCTRL_TEST_LOGIN="server user password" signs in
    /// with a password, for checking screens against a local test homeserver.
    #[cfg(feature = "testhooks")]
    fn test_login(&self) {
        let v = crate::hook!("CHATCTRL_TEST_LOGIN").unwrap_or_default();
        let parts: Vec<String> = v.split_whitespace().map(str::to_string).collect();
        if parts.len() != 3 {
            self.show_onboarding();
            return;
        }
        let this = self.clone();
        rt::spawn_local(async move {
            let res = rt::run(async move {
                let p = crate::matrix::auth::discover(parts[0].clone()).await?;
                crate::matrix::auth::login_password(&p, &parts[1], &parts[2]).await?;
                crate::matrix::auth::finish(p).await
            })
            .await;
            match res {
                Ok(stored) => this.open_session(stored, false),
                Err(e) => {
                    this.toast(&util::humanize(&e));
                    this.show_onboarding();
                }
            }
        });
    }

    pub fn show_onboarding(&self) {
        self.set_pane(None);
        self.0.nav.replace(&[onboarding::server_page(self)]);
    }

    /// Opens a saved (or just created) session; after a fresh sign-in, asks to verify.
    pub fn open_session(&self, stored: StoredSession, fresh: bool) {
        self.show_only("ChatCtrl", &util::loading_page(t("Loading your chats…")));
        let this = self.clone();
        rt::spawn_local(async move {
            match rt::run(session::restore(stored)).await {
                Ok(s) => {
                    this.0.session.replace(Some(s.clone()));
                    this.start_notifications(s.clone());
                    // The network came back: sync again now rather than after the retry pause.
                    {
                        let weak = std::sync::Arc::downgrade(&s);
                        gtk::gio::NetworkMonitor::default().connect_network_changed(move |_, up| {
                            use matrix_sdk_ui::sync_service::State;
                            let Some(s) = weak.upgrade() else { return };
                            if up && !matches!(s.sync.state().get(), State::Idle | State::Terminated) {
                                // What waits to be sent, too.
                                let client = s.client.clone();
                                rt::rt().spawn(async move { client.send_queue().set_enabled(true).await });
                            }
                            if up && matches!(s.sync.state().get(), State::Error(_) | State::Offline) {
                                rt::rt().spawn(async move { s.sync.start().await });
                            }
                        });
                    }
                    // The server answers again: the pictures that didn't come are asked for once more.
                    let mut states = s.sync.state();
                    rt::spawn_local(async move {
                        while let Some(state) = states.next().await {
                            if matches!(state, matrix_sdk_ui::sync_service::State::Running) {
                                crate::ui::media::back();
                            }
                        }
                    });
                    crate::ui::verify::listen_incoming(&this, &s);
                    crate::notify::push::start(&s);
                    let client = s.client.clone();
                    let verified = rt::run(async move { verification::is_verified(&client).await }).await;
                    if verified || !fresh {
                        this.show_home();
                    } else {
                        this.0.nav.replace(&[verify::gate_page(&this, fresh)]);
                    }
                    if lock::is_locked() {
                        // Opened behind the lock screen (notifications keep the account available).
                        this.show_lock();
                    } else {
                        this.run_after_unlock();
                    }
                }
                Err(e) => {
                    tracing::warn!("restore: {e:#}");
                    this.toast(t("Couldn't open your saved session. Please sign in again."));
                    this.show_onboarding();
                }
            }
        });
    }

    fn run_after_unlock(&self) {
        let jobs: Vec<_> = self.0.after_unlock.borrow_mut().drain(..).collect();
        for j in jobs {
            j(self);
        }
    }

    pub fn show_home(&self) {
        if let Some(s) = self.session() {
            self.0.nav.replace(&[home::page(self, s)]);
            self.open_test_page();
            #[cfg(feature = "calls")]
            crate::ui::call::run_test(self);
        }
    }

    /// CHATCTRL_PAGE=settings|you|security|devices|link|new-chat|create-room|bubbles|lock-setup:
    /// opens that screen at start (for checking screens on a device).
    fn open_test_page(&self) {
        // CHATCTRL_ROOM=<room id>: opens that chat a few seconds after the start (test builds).
        if let Ok(room) = crate::hook!("CHATCTRL_ROOM") {
            let w = self.clone();
            gtk::glib::timeout_add_local_once(std::time::Duration::from_secs(5), move || w.open_room(&room));
        }
        let Ok(page) = crate::hook!("CHATCTRL_PAGE") else { return };
        let Some(s) = self.session() else { return };
        let w = self.clone();
        gtk::glib::timeout_add_local_once(std::time::Duration::from_millis(800), move || {
            crate::ui::you::open_named(&w, s, &page);
        });
    }

    /// The server ended the sign-in: stop syncing, forget it and sign in again.
    pub fn session_ended(&self) {
        if let Some(s) = self.session() {
            let s2 = s.clone();
            rt::rt().spawn(async move {
                s2.sync.stop().await;
                s2.paths.delete_all();
            });
        }
        self.signed_out();
        self.toast(t("You were signed out. Please sign in again."));
    }

    pub fn signed_out(&self) {
        if let Some(s) = self.0.session.replace(None) {
            crate::notify::push::stop(&s);
        }
        crate::notify::push::forget();
        crate::notify::stop();
        self.0.notifying.set(false);
        self.show_onboarding();
    }

    /// "Forgot PIN?" confirmed (`session`: the open account, if any), or cut off earlier and now
    /// finished: signs out, erases this phone's copy and takes the lock off, in that order. Until
    /// it's done, only its own page shows.
    pub fn reset(&self, session: Option<std::sync::Arc<session::Session>>) {
        #[cfg(feature = "calls")]
        if crate::ui::call::is_active() {
            crate::ui::call::hang_up();
        }
        // From "Forgot PIN?": what was open under the lock goes, and this shows instead of the lock.
        while let Some(d) = self.0.win.visible_dialog() {
            d.force_close();
        }
        self.set_pane(None);
        self.show_only("ChatCtrl", &util::loading_page(t("Signing out and erasing…")));
        crate::ui::cover::hide(&self.0.win);
        self.0.closed_by_lock.set(false);
        let resumed = reset::pending();
        let this = self.clone();
        rt::spawn_local(async move {
            let res = rt::run(async move { if resumed { reset::finish().await } else { reset::run(session).await } }).await;
            match res {
                Ok(at_server) => {
                    this.signed_out();
                    if !at_server {
                        util::notice(this.widget(), t("Erased from this phone"), t("Your chats and keys are gone from this phone, but the server didn't confirm the sign-out. This phone may still be listed as a signed-in device of your account. You can sign it out from another device, or here after signing in again, under Devices."));
                    }
                }
                Err(e) if reset::pending() => {
                    tracing::warn!("reset: {e:#}");
                    this.reset_failed();
                }
                Err(e) => {
                    tracing::warn!("reset: {e:#}");
                    if lock::enabled() {
                        crate::ui::lock::say_next(t("Couldn't start the reset. Nothing was erased."));
                        this.show_lock();
                    } else {
                        this.toast(t("Couldn't start the reset. Nothing was erased."));
                    }
                }
            }
        });
    }

    /// The erasing stopped halfway (the keyring didn't answer, a folder wouldn't go): nothing else
    /// shows until it is finished, now or at the next start.
    fn reset_failed(&self) {
        let again = gtk::Button::builder().label(t("Try again")).css_classes(["pill", "suggested-action"]).halign(gtk::Align::Center).build();
        let w = self.clone();
        again.connect_clicked(move |_| w.reset(None));
        let page = adw::StatusPage::builder()
            .icon_name("dialog-warning-symbolic")
            .title(t("Not everything is erased yet"))
            .description(t("ChatCtrl couldn't erase all of its data on this phone. It stays closed until that's done, and tries again at every start."))
            .child(&again)
            .build();
        self.show_only("ChatCtrl", &page);
    }

    /// Shows the lock screen (and closes the account when its sign-in is sealed).
    pub fn show_lock(&self) {
        if !lock::enabled() || reset::pending() {
            return;
        }
        if crate::ui::cover::shown(&self.0.win) {
            return;
        }
        lock::lock();
        crate::ui::media::clear_open_dir(true);
        // A call that's running keeps going while ChatCtrl locks.
        #[cfg(feature = "calls")]
        let in_call = {
            // Its screen folds into the call bar, so the lock screen shows; opening it again needs the PIN.
            crate::ui::call::fold(true);
            crate::ui::call::is_active()
        };
        #[cfg(not(feature = "calls"))]
        let in_call = false;
        if session_store::seal_policy() && !in_call {
            self.seal_session();
        }
        crate::ui::lock::lock_screen(self);
    }

    /// The running client is shut down while locked (its sign-in is sealed). True when there was one.
    fn seal_session(&self) -> bool {
        let Some(s) = self.0.session.replace(None) else { return false };
        self.0.closed_by_lock.set(true);
        self.0.notifying.set(false);
        crate::notify::push::stop(&s);
        rt::rt().spawn(async move {
            s.sync.stop().await;
            drop(s);
        });
        self.set_pane(None);
        self.show_only("ChatCtrl", &gtk::Box::new(gtk::Orientation::Vertical, 0));
        true
    }

    /// A call ended. ChatCtrl locked while it ran: the account is closed now, as it would have been.
    #[cfg(feature = "calls")]
    pub fn call_ended(&self) {
        if lock::is_locked() && session_store::seal_policy() && self.seal_session() {
            crate::ui::lock::lock_screen(self);
        }
    }

    /// After unlocking.
    pub fn unlocked(&self) {
        rt::rt().spawn(session_store::apply_sealing());
        crate::saved::later();
        if self.0.closed_by_lock.replace(false) {
            self.start();
        } else {
            self.run_after_unlock();
        }
    }
}

/// Says once what of the app's own files couldn't be read.
pub fn tell_unreadable(win: &impl IsA<gtk::Widget>) {
    let mut settings = t("Settings: some are back to what they were at the start. Check them.").to_string();
    if crate::data::prefs::verified_in_doubt() {
        settings = format!("{settings} {}", t("Whether \"Verified devices only\" was on isn't known, so it is on now."));
    }
    crate::ui::unreadable::tell(win, &[
        (crate::data::prefs::config_dir().join("settings.json"), settings.as_str()),
        (crate::data::lock::lost_file(), t("App lock: what it saved was damaged, so the lock is off now. Set a PIN again.")),
    ]);
}

/// A message: long text on several lines, never wider than the screen.
fn message(text: &str, width: i32) -> adw::Toast {
    let toast = adw::Toast::new("");
    toast.set_custom_title(Some(&message_label(text, width, 30)));
    toast
}

/// A message's words: a long text wraps instead of being cut off at the edge. No more characters a line than there is
/// room for beside the close button, in a narrow window or with large text, or the message is measured too low for its
/// lines and the first and last line are cut off. `width`: the window's, `most`: characters a line at most.
fn message_label(text: &str, width: i32, most: i32) -> gtk::Label {
    let label = gtk::Label::builder().label(text).wrap_mode(gtk::pango::WrapMode::WordChar).justify(gtk::Justification::Center).build();
    let m = label.pango_context().metrics(None, None);
    let letter = m.approximate_char_width().max(m.approximate_digit_width()).max(1) as f64 / gtk::pango::SCALE as f64;
    let fit = |beside: i32| ((if width == 0 { 360 } else { width } - beside) as f64 / letter) as i32;
    let chars = fit(136).clamp(8, most);
    // (But as many as its longest word has, up to 19: a word stays whole where there is room.)
    let chars = text.split_whitespace().map(|w| w.chars().count() as i32).max().unwrap_or(0).min(19).min(fit(96)).max(chars);
    label.set_wrap(text.chars().count() as i32 > chars);
    label.set_max_width_chars(chars);
    label
}
