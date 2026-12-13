// SPDX-License-Identifier: GPL-3.0-only
//! "Confirm it's you": verify this device with another one or the recovery key (VerifyGate.kt).

use adw::prelude::*;

use crate::matrix::verification;
use crate::rt;
use crate::ui::{util, window::Window};

pub fn gate_page(win: &Window, _fresh: bool) -> adw::NavigationPage {
    let page = adw::PreferencesPage::new();
    let status = adw::StatusPage::builder()
        .icon_name("security-high-symbolic")
        .title("Confirm it's you")
        .description("Verify this device to read your encrypted messages and so others can trust it. Choose how:")
        .build();
    status.add_css_class("compact");
    let g0 = adw::PreferencesGroup::new();
    g0.add(&status);
    page.add(&g0);

    let group = adw::PreferencesGroup::new();
    let other = adw::ButtonRow::builder().title("Use another device").start_icon_name("phone-symbolic").build();
    let key = adw::ButtonRow::builder().title("Use your recovery key").start_icon_name("key-symbolic").build();
    group.add(&other);
    group.add(&key);
    page.add(&group);

    let skip_group = adw::PreferencesGroup::builder()
        .title("Can't confirm?")
        .description("If you skip, encrypted messages won't decrypt on this device. You'll be asked again next time you open the app.")
        .build();
    let skip = adw::ButtonRow::builder().title("Skip for now").build();
    skip_group.add(&skip);
    page.add(&skip_group);

    {
        let win = win.clone();
        key.connect_activated(move |_| win.push(&recovery_page(&win)));
    }
    {
        let win = win.clone();
        other.connect_activated(move |_| win.push(&other_device_page(&win)));
    }
    {
        let win = win.clone();
        skip.connect_activated(move |_| win.show_home());
    }

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());
    toolbar.set_content(Some(&page));
    adw::NavigationPage::builder().title("Verify").child(&toolbar).build()
}

fn recovery_page(win: &Window) -> adw::NavigationPage {
    let page = adw::PreferencesPage::new();
    let group = adw::PreferencesGroup::builder()
        .title("Recovery key")
        .description("Enter the recovery key you saved when you set up key storage. It looks like groups of four letters and numbers. A recovery passphrase works too.")
        .build();
    let entry = adw::PasswordEntryRow::builder().title("Recovery key or passphrase").build();
    group.add(&entry);
    page.add(&group);
    let bg = adw::PreferencesGroup::new();
    let confirm = gtk::Button::builder().label("Continue").css_classes(["suggested-action", "pill"]).build();
    bg.add(&confirm);
    page.add(&bg);

    let go = {
        let (win, entry) = (win.clone(), entry.clone());
        move |button: &gtk::Widget| {
            let key = entry.text().to_string();
            let Some(session) = win.session() else { return };
            if key.trim().is_empty() {
                return;
            }
            button.set_sensitive(false);
            let (win, button) = (win.clone(), button.clone());
            rt::spawn_local(async move {
                let client = session.client.clone();
                let res = rt::run(async move { verification::recover(&client, key).await }).await;
                button.set_sensitive(true);
                match res {
                    Ok(()) => {
                        win.toast("Your encrypted messages will start decrypting here.");
                        win.show_home();
                    }
                    Err(e) => win.toast(&format!("That recovery key didn't work ({})", util::humanize(&e))),
                }
            });
        }
    };
    let g2 = go.clone();
    confirm.connect_clicked(move |b| g2(b.upcast_ref()));
    entry.connect_entry_activated(move |e| go(e.upcast_ref()));

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());
    toolbar.set_content(Some(&page));
    adw::NavigationPage::builder().title("Recovery key").child(&toolbar).build()
}

fn other_device_page(win: &Window) -> adw::NavigationPage {
    let stack = gtk::Stack::new();
    let waiting = adw::StatusPage::builder()
        .icon_name("phone-symbolic")
        .title("Open your other device")
        .description("Accept the verification request in Element, Element X or ChatCtrl on a device that's already signed in.")
        .build();
    let spinner = adw::Spinner::new();
    spinner.set_size_request(32, 32);
    waiting.set_child(Some(&spinner));
    stack.add_named(&waiting, Some("waiting"));

    let compare = gtk::Box::new(gtk::Orientation::Vertical, 18);
    compare.set_margin_top(24);
    compare.set_margin_start(12);
    compare.set_margin_end(12);
    let title = gtk::Label::builder().label("Compare the emoji").css_classes(["title-2"]).build();
    let desc = gtk::Label::builder()
        .label("Check that these emoji appear in the same order on your other device.")
        .wrap(true)
        .justify(gtk::Justification::Center)
        .build();
    let grid = gtk::FlowBox::builder().max_children_per_line(4).min_children_per_line(4).selection_mode(gtk::SelectionMode::None).homogeneous(true).build();
    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    buttons.set_halign(gtk::Align::Center);
    let no = gtk::Button::builder().label("They don't match").css_classes(["destructive-action", "pill"]).build();
    let yes = gtk::Button::builder().label("They match").css_classes(["suggested-action", "pill"]).build();
    buttons.append(&no);
    buttons.append(&yes);
    compare.append(&title);
    compare.append(&desc);
    compare.append(&grid);
    compare.append(&buttons);
    stack.add_named(&compare, Some("compare"));

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());
    toolbar.set_content(Some(&stack));
    let page = adw::NavigationPage::builder().title("Use another device").child(&toolbar).build();

    let Some(session) = win.session() else { return page };
    let sas_cell: std::rc::Rc<std::cell::RefCell<Option<matrix_sdk::encryption::verification::SasVerification>>> = Default::default();
    {
        let (win, stack, grid, sas_cell) = (win.clone(), stack.clone(), grid.clone(), sas_cell.clone());
        let client = session.client.clone();
        rt::spawn_local(async move {
            match rt::run(async move { verification::start_with_other_device(&client).await }).await {
                Ok(sas) => {
                    for e in sas.emoji().into_iter().flatten() {
                        let cell = gtk::Box::new(gtk::Orientation::Vertical, 2);
                        cell.append(&gtk::Label::builder().label(e.symbol).css_classes(["sas-emoji"]).build());
                        cell.append(&gtk::Label::builder().label(e.description).css_classes(["sas-name"]).build());
                        grid.append(&cell);
                    }
                    sas_cell.replace(Some(sas));
                    stack.set_visible_child_name("compare");
                }
                Err(e) => {
                    win.toast(&util::humanize(&e));
                    win.nav().pop();
                }
            }
        });
    }
    {
        let (win, sas_cell) = (win.clone(), sas_cell.clone());
        yes.connect_clicked(move |b| {
            let Some(sas) = sas_cell.borrow_mut().take() else { return };
            b.set_sensitive(false);
            let win = win.clone();
            rt::spawn_local(async move {
                match rt::run(verification::confirm(sas)).await {
                    Ok(()) => {
                        win.toast("This device is verified.");
                        win.show_home();
                    }
                    Err(e) => {
                        win.toast(&util::humanize(&e));
                        win.nav().pop();
                    }
                }
            });
        });
    }
    {
        let win = win.clone();
        no.connect_clicked(move |_| {
            if let Some(sas) = sas_cell.borrow_mut().take() {
                rt::rt().spawn(async move {
                    let _ = sas.mismatch().await;
                });
            }
            win.toast("Verification cancelled: the emoji didn't match.");
            win.nav().pop();
        });
    }
    page
}
