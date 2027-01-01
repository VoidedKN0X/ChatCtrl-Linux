// SPDX-License-Identifier: GPL-3.0-only
//! A chat's messages come from the server in pieces (KeepLoading.kt). A piece can hold only entries that aren't shown, and it
//! can fail: so one piece after the other is asked for as long as more is wanted, slowly after a failure (after 5 s, then
//! every 30 s, and at once when the connection is back), and only while the page is in front.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use adw::prelude::*;
use futures_util::future::{select, FutureExt};
use gtk::glib;
use matrix_sdk_ui::sync_service::State;
use matrix_sdk_ui::timeline::Timeline;

use crate::i18n::t;
use crate::matrix::session::Session;
use crate::rt;

pub struct Pieces {
    timeline: Arc<Timeline>,
    /// Older messages, or newer ones (beside a search result).
    older: bool,
    size: u16,
    /// Between two pieces: what came shows up a moment later, and then no more may be wanted.
    pause: Duration,
    /// Newer ones only once the reader scrolled down to them: the end of them leaves the search result.
    asked: Cell<bool>,
    /// Whether the page wants more: what it has doesn't fill it, or the reader is near the end.
    wanted: Box<dyn Fn() -> bool>,
    /// A piece came or failed, or the connection came or went.
    told: Box<dyn Fn(&Pieces)>,
    /// The page these are for.
    page: glib::WeakRef<gtk::Widget>,
    running: Cell<bool>,
    /// The timeline takes one question at a time.
    busy: Rc<Cell<bool>>,
    failed: Cell<bool>,
    offline: Cell<bool>,
    end: Cell<bool>,
    again: Rc<tokio::sync::Notify>,
}

impl Pieces {
    #[allow(clippy::too_many_arguments)]
    pub fn new(session: &Session, page: &impl IsA<gtk::Widget>, timeline: Arc<Timeline>, older: bool, size: u16, pause: u64, busy: Rc<Cell<bool>>, wanted: impl Fn() -> bool + 'static, told: impl Fn(&Pieces) + 'static) -> Rc<Self> {
        Rc::new(Self {
            timeline,
            older,
            size,
            pause: Duration::from_millis(pause),
            asked: Cell::new(older),
            wanted: Box::new(wanted),
            told: Box::new(told),
            page: page.upcast_ref().downgrade(),
            running: Cell::new(false),
            busy,
            failed: Cell::new(false),
            offline: Cell::new(matches!(session.sync.state().get(), State::Offline)),
            end: Cell::new(false),
            again: Default::default(),
        })
    }

    /// There is no more.
    pub fn at_end(&self) -> bool {
        self.end.get()
    }

    /// More can't be loaded now.
    pub fn stuck(&self) -> bool {
        !self.end.get() && (self.failed.get() || self.offline.get())
    }

    fn wants(&self) -> bool {
        let Some(page) = self.page.upgrade().filter(|p| p.is_mapped()) else { return false };
        if self.end.get() || !self.asked.get() || !(self.wanted)() {
            return false;
        }
        // (The first try also brings what is on the phone.)
        !self.failed.get() || !self.offline.get() && page.root().and_downcast::<gtk::Window>().is_some_and(|w| w.is_active())
    }

    /// The reader came to the end of what is there.
    pub fn ask(self: &Rc<Self>) {
        self.asked.set(true);
        self.go();
    }

    /// Loads as long as more is wanted. Does nothing while it does so already.
    pub fn go(self: &Rc<Self>) {
        if self.running.get() || !self.wants() {
            return;
        }
        self.running.set(true);
        let weak = Rc::downgrade(self);
        rt::spawn_local(async move {
            loop {
                let Some(me) = weak.upgrade() else { return };
                if !me.wants() {
                    me.running.set(false);
                    return;
                }
                let mut wait = me.pause;
                if !me.busy.replace(true) {
                    let (tl, older, size) = (me.timeline.clone(), me.older, me.size);
                    let piece = rt::run(async move { if older { tl.paginate_backwards(size).await } else { tl.paginate_forwards(size).await } }).await;
                    me.busy.set(false);
                    match piece {
                        Ok(end) => {
                            me.failed.set(false);
                            me.end.set(end);
                        }
                        Err(_) => wait = Duration::from_secs(if me.failed.replace(true) { 30 } else { 5 }),
                    }
                    (me.told)(&me);
                }
                let again = me.again.clone();
                drop(me);
                select(glib::timeout_future(wait).boxed_local(), again.notified().boxed_local()).await;
            }
        });
    }

    /// At once, also when the last try failed just now.
    pub fn retry(self: &Rc<Self>) {
        if self.running.get() {
            self.again.notify_one();
        } else {
            self.go();
        }
    }
}

/// Goes on when `page` is in front again or the connection is back, as long as the answer is kept.
pub fn follow(session: &Session, page: &impl IsA<gtk::Widget>, get: impl Fn() -> Vec<Rc<Pieces>> + 'static) -> rt::TaskGuard {
    let get = Rc::new(get);
    let g = get.clone();
    page.as_ref().connect_map(move |_| g().iter().for_each(Pieces::go));
    // (The window lives longer than the page: the page's own end takes this away.)
    let g = get.clone();
    let seen: RefCell<Option<(gtk::Window, glib::SignalHandlerId)>> = RefCell::default();
    page.as_ref().connect_root_notify(move |p| {
        if let Some((w, id)) = seen.take() {
            w.disconnect(id);
        }
        let Some(w) = p.root().and_downcast::<gtk::Window>() else { return };
        let g = g.clone();
        let id = w.connect_is_active_notify(move |w| {
            if w.is_active() {
                g().iter().for_each(Pieces::go);
            }
        });
        seen.replace(Some((w, id)));
    });
    let states = session.sync.state();
    rt::forward(
        move || states,
        move |state| {
            let offline = matches!(state, State::Offline);
            for p in get() {
                p.offline.set(offline);
                if matches!(state, State::Running) {
                    p.retry();
                } else if offline {
                    // (A page first gets a moment to show what is on the phone.)
                    let p = Rc::downgrade(&p);
                    glib::timeout_add_local_once(Duration::from_secs(1), move || {
                        if let Some(p) = p.upgrade().filter(|p| p.offline.get()) {
                            (p.told)(&p);
                        }
                    });
                }
            }
        },
    )
}

/// Instead of an empty page: nothing is there to show, and it can't be loaded now.
pub fn not_loaded(body: &str, again: impl Fn() + 'static) -> adw::StatusPage {
    let b = gtk::Button::builder().label(t("Try again")).css_classes(["pill"]).halign(gtk::Align::Center).build();
    b.connect_clicked(move |b| {
        // (So that one sees that it is tried.)
        b.set_sensitive(false);
        let b = b.clone();
        glib::timeout_add_local_once(Duration::from_secs(1), move || b.set_sensitive(true));
        again();
    });
    let page = crate::ui::widgets::empty("network-offline-symbolic", t("Messages not loaded"), body);
    page.set_child(Some(&b));
    page
}
