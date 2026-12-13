// SPDX-License-Identifier: GPL-3.0-only
//! First start: pick a server, then sign in with what it offers (Onboarding.kt).

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;

use crate::data::servers;
use crate::matrix::auth::{self, PendingLogin};
use crate::rt;
use crate::ui::{util, window::Window};

pub fn server_page(win: &Window) -> adw::NavigationPage {
    let page = adw::PreferencesPage::new();

    let intro = adw::PreferencesGroup::new();
    let status = adw::StatusPage::builder()
        .icon_name("chat-bubbles-text-symbolic")
        .title("Welcome to ChatCtrl")
        .description("A Matrix chat app for matrix.org and your own server.")
        .build();
    status.add_css_class("compact");
    intro.add(&status);
    page.add(&intro);

    let popular = adw::PreferencesGroup::builder().title("Popular servers").build();
    for s in servers::STANDARD {
        let row = adw::ActionRow::builder()
            .title(s.name)
            .subtitle(s.description)
            .activatable(true)
            .build();
        row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
        let win = win.clone();
        let address = s.address.to_string();
        row.connect_activated(move |row| choose(&win, row.upcast_ref(), address.clone()));
        popular.add(&row);
    }
    page.add(&popular);

    let own = adw::PreferencesGroup::builder()
        .title("Self-hosted or other server")
        .description("Your server needs Simplified Sliding Sync (built into Synapse 1.114+).")
        .build();
    let entry = adw::EntryRow::builder().title("Server address").show_apply_button(true).build();
    entry.set_input_purpose(gtk::InputPurpose::Url);
    {
        let win = win.clone();
        entry.connect_apply(move |e| {
            let address = servers::normalise(&e.text());
            if address.is_empty() {
                util::toast(e, "That isn't a valid server address.");
            } else {
                choose(&win, e.upcast_ref(), address);
            }
        });
    }
    own.add(&entry);
    page.add(&own);

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());
    toolbar.set_content(Some(&page));
    adw::NavigationPage::builder().title("ChatCtrl").tag("servers").child(&toolbar).build()
}

fn choose(win: &Window, from: &gtk::Widget, address: String) {
    from.set_sensitive(false);
    let win = win.clone();
    let from = from.clone();
    rt::spawn_local(async move {
        let result = rt::run(auth::discover(address)).await;
        from.set_sensitive(true);
        match result {
            Ok(pending) => win.push(&sign_in_page(&win, pending)),
            Err(e) => win.toast(&util::humanize(&e)),
        }
    });
}

fn sign_in_page(win: &Window, pending: PendingLogin) -> adw::NavigationPage {
    let d = pending.details.clone();
    let pending = Rc::new(RefCell::new(Some(pending)));
    let page = adw::PreferencesPage::new();
    let busy = adw::Spinner::new();
    busy.set_visible(false);

    let head = adw::PreferencesGroup::builder().title(&d.address).description(&d.url).build();
    page.add(&head);

    let any = d.supports_oauth || d.supports_password || d.supports_sso;
    if d.supports_oauth {
        let group = adw::PreferencesGroup::builder()
            .description("This server signs you in through its own secure page.")
            .build();
        let cont = gtk::Button::builder().label("Continue to sign in").css_classes(["suggested-action", "pill"]).build();
        group.add(&cont);
        if d.can_register {
            let create = gtk::Button::builder().label("Create an account").css_classes(["pill"]).margin_top(12).build();
            group.add(&create);
            connect_browser(win, &create, &pending, &busy, Method::OAuth { register: true });
        }
        connect_browser(win, &cont, &pending, &busy, Method::OAuth { register: false });
        page.add(&group);
    }
    if d.supports_password && !d.supports_oauth {
        let group = adw::PreferencesGroup::new();
        let user = adw::EntryRow::builder().title("Username or Matrix ID").build();
        let pass = adw::PasswordEntryRow::builder().title("Password").build();
        group.add(&user);
        group.add(&pass);
        page.add(&group);
        let button_group = adw::PreferencesGroup::new();
        let sign_in = gtk::Button::builder().label("Sign in").css_classes(["suggested-action", "pill"]).build();
        button_group.add(&sign_in);
        page.add(&button_group);
        let submit = {
            let (win, pending, busy, user, pass) = (win.clone(), pending.clone(), busy.clone(), user.clone(), pass.clone());
            move |button: &gtk::Widget| {
                let (u, p) = (user.text().to_string(), pass.text().to_string());
                if u.trim().is_empty() || p.is_empty() {
                    return;
                }
                button.set_sensitive(false);
                busy.set_visible(true);
                let (win, pending, busy, button) = (win.clone(), pending.clone(), busy.clone(), button.clone());
                rt::spawn_local(async move {
                    let p_login = pending.borrow_mut().take();
                    let Some(p_login) = p_login else { return };
                    let (res, p_login) = rt::run(async move {
                        let r = auth::login_password(&p_login, &u, &p).await;
                        (r, p_login)
                    })
                    .await;
                    busy.set_visible(false);
                    button.set_sensitive(true);
                    match res {
                        Ok(()) => finish(&win, p_login),
                        Err(e) => {
                            pending.replace(Some(p_login));
                            win.toast(&util::humanize(&e));
                        }
                    }
                });
            }
        };
        let s1 = submit.clone();
        sign_in.connect_clicked(move |b| s1(b.upcast_ref()));
        pass.connect_entry_activated(move |e| submit(e.upcast_ref()));
    }
    if d.supports_sso && !d.supports_oauth {
        let group = adw::PreferencesGroup::new();
        let sso = gtk::Button::builder().label("Continue with single sign-on").css_classes(["pill"]).build();
        group.add(&sso);
        connect_browser(win, &sso, &pending, &busy, Method::Sso);
        page.add(&group);
    }
    if !any {
        let group = adw::PreferencesGroup::builder()
            .description("This server doesn't offer a sign-in method ChatCtrl supports.")
            .build();
        page.add(&group);
    }

    let toolbar = adw::ToolbarView::new();
    let header = adw::HeaderBar::new();
    header.pack_end(&busy);
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&page));
    let nav_page = adw::NavigationPage::builder().title("Sign in").child(&toolbar).build();
    // Leaving the page without signing in throws the half-made session away.
    nav_page.connect_hidden(move |_| {
        if let Some(p) = pending.borrow_mut().take() {
            auth::abandon(p);
        }
    });
    nav_page
}

#[derive(Clone, Copy)]
enum Method {
    OAuth { register: bool },
    Sso,
}

fn connect_browser(win: &Window, button: &gtk::Button, pending: &Rc<RefCell<Option<PendingLogin>>>, busy: &adw::Spinner, method: Method) {
    let (win, pending, busy) = (win.clone(), pending.clone(), busy.clone());
    button.connect_clicked(move |button| {
        let Some(p_login) = pending.borrow_mut().take() else { return };
        button.set_sensitive(false);
        busy.set_visible(true);
        win.toast("Finish signing in in the browser. You'll come back here automatically.");
        let (win, pending, busy, button) = (win.clone(), pending.clone(), busy.clone(), button.clone());
        rt::spawn_local(async move {
            let (res, p_login) = rt::run(async move {
                let r = match method {
                    Method::OAuth { register } => auth::login_oauth(&p_login, register, util::open_uri).await,
                    Method::Sso => auth::login_sso(&p_login, util::open_uri).await,
                };
                (r, p_login)
            })
            .await;
            busy.set_visible(false);
            button.set_sensitive(true);
            match res {
                Ok(()) => {
                    win.widget().present();
                    finish(&win, p_login);
                }
                Err(e) => {
                    pending.replace(Some(p_login));
                    win.toast(&util::humanize(&e));
                }
            }
        });
    });
}

fn finish(win: &Window, p_login: PendingLogin) {
    let win = win.clone();
    rt::spawn_local(async move {
        match rt::run(auth::finish(p_login)).await {
            Ok(stored) => win.open_session(stored, true),
            Err(e) => win.toast(&util::humanize(&e)),
        }
    });
}
