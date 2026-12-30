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
    // A plain column rather than a status page: inside a group, a status page's own scrolling cut its
    // second line of text off on phones.
    let status = gtk::Box::new(gtk::Orientation::Vertical, 12);
    status.set_margin_top(24);
    status.set_margin_bottom(12);
    status.append(&gtk::Image::builder().icon_name("com.vknxworks.ChatCtrl").pixel_size(96).margin_bottom(12).build());
    status.append(&gtk::Label::builder().label(crate::i18n::t("Welcome to ChatCtrl")).wrap(true).justify(gtk::Justification::Center).css_classes(["title-2"]).build());
    status.append(&gtk::Label::builder().label(crate::i18n::t("A Matrix chat app for matrix.org and your own server.")).wrap(true).justify(gtk::Justification::Center).build());
    intro.add(&status);
    page.add(&intro);

    let qr = adw::PreferencesGroup::new();
    {
        let w = win.clone();
        let row = adw::ActionRow::builder().title(crate::i18n::t("Sign in with QR code")).subtitle(crate::i18n::t("Scan a code from a phone or computer that's already signed in")).activatable(true).build();
        row.add_prefix(&crate::ui::widgets::row_tile("camera-photo-symbolic"));
        row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
        row.connect_activated(move |_| qr_sign_in(&w));
        qr.add(&row);
    }
    page.add(&qr);

    let recent = crate::data::prefs::load().recent_servers;
    if !recent.is_empty() {
        let g = adw::PreferencesGroup::builder().title(crate::i18n::t("Your servers")).build();
        for address in recent {
            let row = adw::ActionRow::builder().title(gtk::glib::markup_escape_text(&address)).subtitle(crate::i18n::t("Signed in here before")).activatable(true).build();
            row.add_prefix(&crate::ui::widgets::row_tile("document-open-recent-symbolic"));
            row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
            let win = win.clone();
            row.connect_activated(move |row| choose(&win, row.upcast_ref(), address.clone()));
            g.add(&row);
        }
        page.add(&g);
    }

    let popular = adw::PreferencesGroup::builder().title(crate::i18n::t("Popular servers")).build();
    for s in servers::STANDARD {
        let row = adw::ActionRow::builder()
            .title(s.name)
            .subtitle(crate::i18n::t(s.description))
            .activatable(true)
            .build();
        row.add_prefix(&crate::ui::widgets::row_tile("web-browser-symbolic"));
        row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
        let win = win.clone();
        let address = s.address.to_string();
        row.connect_activated(move |row| choose(&win, row.upcast_ref(), address.clone()));
        popular.add(&row);
    }
    page.add(&popular);

    let own = adw::PreferencesGroup::builder()
        .title(crate::i18n::t("Self-hosted or other server"))
        .description(crate::i18n::t("Your server needs Simplified Sliding Sync (built into Synapse 1.114+)."))
        .build();
    let entry = adw::EntryRow::builder().title(crate::i18n::t("Server address")).show_apply_button(true).build();
    crate::ui::hint::fits(&entry);
    entry.set_input_purpose(gtk::InputPurpose::Url);
    {
        let win = win.clone();
        entry.connect_apply(move |e| {
            let address = servers::normalise(&e.text());
            if address.is_empty() {
                util::toast(e, crate::i18n::t("That isn't a valid server address."));
            } else {
                choose(&win, e.upcast_ref(), address);
            }
        });
    }
    own.add(&entry);
    page.add(&own);

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&crate::ui::widgets::BackBar::new("", None, None).hb);
    toolbar.set_content(Some(&page));
    crate::ui::widgets::wrap_title(page.upcast_ref());
    adw::NavigationPage::builder().title("ChatCtrl").child(&toolbar).build()
}

pub fn choose(win: &Window, from: &gtk::Widget, address: String) {
    from.set_sensitive(false);
    let win = win.clone();
    let from = from.clone();
    rt::spawn_local(async move {
        let result = rt::run(auth::discover(address)).await;
        from.set_sensitive(true);
        match result {
            Ok(pending) => {
                // Plain http to a server on the internet: refused (N1). Your password and messages
                // would cross networks you don't control, readable.
                if pending.details.url.starts_with("http://") && !crate::data::guard::plain_http_ok(&pending.details.url) {
                    auth::abandon(pending);
                    let d = adw::AlertDialog::new(Some(crate::i18n::t("Not encrypted")), Some(crate::i18n::t("This server only answers over plain http. ChatCtrl connects that way only to a server on your own network; a server on the internet needs https.")));
                    d.add_responses(&[("ok", crate::i18n::t("OK"))]);
                    d.present(Some(win.widget()));
                // Plain http at home: warn first (only for servers on a network you trust).
                } else if pending.details.url.starts_with("http://") {
                    let d = adw::AlertDialog::new(
                        Some(crate::i18n::t("Not encrypted")),
                        Some(&crate::i18n::f("{server} uses plain http. Your password, access token and messages would travel over the network unencrypted, so anyone on the same network could read them or take over your account. Only continue for a server on a network you trust.", &[("server", &pending.details.url)])),
                    );
                    d.add_responses(&[("cancel", crate::i18n::t("Cancel")), ("go", crate::i18n::t("Connect anyway"))]);
                    d.set_response_appearance("go", adw::ResponseAppearance::Destructive);
                    let pending = std::cell::RefCell::new(Some(pending));
                    let w2 = win.clone();
                    d.connect_response(None, move |_, r| {
                        let Some(p) = pending.borrow_mut().take() else { return };
                        if r == "go" {
                            w2.push(&sign_in_page(&w2, p));
                        } else {
                            auth::abandon(p);
                        }
                    });
                    d.connect_map(|d| crate::ui::widgets::whole_buttons(d.upcast_ref()));
                    d.present(Some(win.widget()));
                } else {
                    win.push(&sign_in_page(&win, pending));
                }
            }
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
            .description(crate::i18n::t("This server signs you in through its own secure page."))
            .build();
        let cont = gtk::Button::builder().label(crate::i18n::t("Continue to sign in")).css_classes(["suggested-action", "pill"]).build();
        group.add(&cont);
        if d.can_register {
            let create = gtk::Button::builder().label(crate::i18n::t("Create an account")).css_classes(["pill"]).margin_top(12).build();
            group.add(&create);
            connect_browser(win, &create, &pending, &busy, Method::OAuth { register: true });
        }
        connect_browser(win, &cont, &pending, &busy, Method::OAuth { register: false });
        page.add(&group);
    }
    if d.supports_password && !d.supports_oauth {
        let group = adw::PreferencesGroup::new();
        let user = adw::EntryRow::builder().title(crate::i18n::t("Username or Matrix ID")).build();
        crate::ui::hint::fits(&user);
        let pass = adw::PasswordEntryRow::builder().title(crate::i18n::t("Password")).build();
        crate::ui::hint::fits(&pass);
        group.add(&user);
        group.add(&pass);
        page.add(&group);
        let button_group = adw::PreferencesGroup::new();
        let sign_in = gtk::Button::builder().label(crate::i18n::t("Sign in")).css_classes(["suggested-action", "pill"]).build();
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
        let sso = gtk::Button::builder().label(crate::i18n::t("Continue with single sign-on")).css_classes(["pill"]).build();
        group.add(&sso);
        connect_browser(win, &sso, &pending, &busy, Method::Sso);
        page.add(&group);
    }
    if !any {
        let group = adw::PreferencesGroup::builder()
            .description(crate::i18n::t("This server doesn't offer a sign-in method ChatCtrl supports."))
            .build();
        page.add(&group);
    }

    let toolbar = adw::ToolbarView::new();
    let header = crate::ui::widgets::BackBar::new(crate::i18n::t("Sign in"), None, None).hb;
    header.pack_end(&busy);
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&page));
    crate::ui::widgets::wrap_title(page.upcast_ref());
    let nav_page = adw::NavigationPage::builder().title(crate::i18n::t("Sign in")).child(&toolbar).build();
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
        win.toast(crate::i18n::t("Finish signing in in the browser. You'll come back here automatically."));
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

/// "Sign in with QR code": read the code another signed-in device shows; the server comes from it.
fn qr_sign_in(win: &Window) {
    use crate::i18n::t;
    let w = win.clone();
    crate::ui::qr::scan(win, t("Sign in with QR code"), t("1. On a phone or computer where you're signed in (Element X, Element Web or ChatCtrl), open the device settings and choose Link new device.\n2. Choose to show a QR code there.\n3. Point the camera at it, or open a picture of it."), move |bytes| {
        let data = match matrix_sdk::authentication::oauth::qrcode::QrCodeData::from_bytes(&bytes) {
            Ok(d) => d,
            Err(_) => {
                w.toast(t("That isn't a Matrix sign-in QR code."));
                return;
            }
        };
        let holder = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let (page, _, _) = crate::ui::widgets::page(t("Sign in with QR code"), &crate::ui::widgets::scrolled(&holder));
        w.push(&page);
        let (tx, rx) = async_channel::unbounded::<auth::QrStep>();
        let (w2, h2) = (w.clone(), holder.clone());
        rt::spawn_local(async move {
            while let Ok(step) = rx.recv().await {
                use crate::ui::link_device::{show, Step};
                match step {
                    auth::QrStep::Connecting => show(&w2, &h2, Step::Starting),
                    auth::QrStep::CheckCode(c) => show(&w2, &h2, Step::ShowCode(c)),
                    auth::QrStep::Approve(code) => {
                        crate::ui::widgets::clear(&h2);
                        let b = crate::ui::widgets::centred();
                        b.append(&crate::ui::widgets::para(t("Approve the sign-in on your other device"), &["title-2"]));
                        b.append(&crate::ui::widgets::para(t("Check that the other device shows this code:"), &["dim-label"]));
                        b.append(&crate::ui::widgets::para(&code, &["check-code"]));
                        h2.append(&b);
                    }
                    auth::QrStep::Syncing => {
                        crate::ui::widgets::clear(&h2);
                        let b = crate::ui::widgets::centred();
                        b.append(&crate::ui::widgets::spinner());
                        b.append(&crate::ui::widgets::para(t("Signed in. Getting your encryption keys from your other device…"), &[]));
                        h2.append(&b);
                    }
                }
            }
        });
        let w3 = w.clone();
        rt::spawn_local(async move {
            let res = rt::run(async move {
                auth::login_qr(data, move |s| {
                    let _ = tx.try_send(s);
                })
                .await
            })
            .await;
            match res {
                Ok(p) => finish(&w3, p),
                Err(e) => {
                    w3.toast(&util::humanize(&e));
                    w3.close_page(&page);
                }
            }
        });
    });
}

fn finish(win: &Window, p_login: PendingLogin) {
    crate::data::prefs::remember_server(&p_login.details.address);
    let win = win.clone();
    rt::spawn_local(async move {
        match rt::run(auth::finish(p_login)).await {
            Ok(stored) => win.open_session(stored, true),
            Err(e) => win.toast(&util::humanize(&e)),
        }
    });
}
