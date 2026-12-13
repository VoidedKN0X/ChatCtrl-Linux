// SPDX-License-Identifier: GPL-3.0-only
//! The You page: your account and Sign out (YouScreen.kt).

use std::sync::Arc;

use adw::prelude::*;
use matrix_sdk::encryption::recovery::RecoveryState;

use crate::matrix::session::{self, Session};
use crate::rt;
use crate::ui::{avatar, util, window::Window};

pub fn page(win: &Window, session: Arc<Session>) -> adw::NavigationPage {
    let page = adw::PreferencesPage::new();

    let head = adw::PreferencesGroup::new();
    let box_ = gtk::Box::new(gtk::Orientation::Vertical, 8);
    box_.set_margin_top(12);
    let av = adw::Avatar::new(96, Some(&session.user_id()), true);
    let name = gtk::Label::builder().label(session.user_id()).css_classes(["title-2"]).build();
    let uid = gtk::Label::builder().label(session.user_id()).css_classes(["dim-label"]).selectable(true).build();
    box_.append(&av);
    box_.append(&name);
    box_.append(&uid);
    head.add(&box_);
    page.add(&head);
    {
        let (av, name, client) = (av.clone(), name.clone(), session.client.clone());
        rt::spawn_local(async move {
            let c2 = client.clone();
            if let Some(p) = rt::run(async move { c2.account().fetch_user_profile().await.ok() }).await {
                if let Some(n) = p.get_static::<matrix_sdk::ruma::profile::DisplayName>().ok().flatten() {
                    av.set_text(Some(&n));
                    name.set_label(&n);
                }
                avatar::set(&av, &client, p.get_static::<matrix_sdk::ruma::profile::AvatarUrl>().ok().flatten());
            }
        });
    }

    let account = adw::PreferencesGroup::builder().title("Account").build();
    let hs = adw::ActionRow::builder().title("Homeserver").subtitle(session.client.homeserver().to_string()).activatable(true).build();
    hs.add_suffix(&gtk::Image::from_icon_name("edit-copy-symbolic"));
    {
        let (win, url) = (win.clone(), session.client.homeserver().to_string());
        hs.connect_activated(move |r| {
            r.clipboard().set_text(&url);
            win.toast("Homeserver address copied");
        });
    }
    account.add(&hs);
    let device = adw::ActionRow::builder()
        .title("This device")
        .subtitle(format!("{} · {}", crate::matrix::client::device_name(), session.client.device_id().map(|d| d.to_string()).unwrap_or_default()))
        .build();
    account.add(&device);
    page.add(&account);

    let appearance = adw::PreferencesGroup::builder().title("Appearance").build();
    let theme_row = adw::ComboRow::builder().title("Theme").model(&gtk::StringList::new(&crate::theme::CHOICES.map(|c| c.1))).build();
    let current = crate::data::prefs::load().theme;
    theme_row.set_selected(crate::theme::CHOICES.iter().position(|c| c.0 == current).unwrap_or(0) as u32);
    theme_row.connect_selected_notify(|r| {
        let choice = crate::theme::CHOICES[r.selected() as usize].0;
        let mut p = crate::data::prefs::load();
        p.theme = choice.to_string();
        crate::data::prefs::save(&p);
        crate::theme::apply(choice);
    });
    appearance.add(&theme_row);
    page.add(&appearance);

    let notifications = adw::PreferencesGroup::builder().title("Notifications").build();
    let bg = adw::SwitchRow::builder()
        .title("Run in the background")
        .subtitle("Keep ChatCtrl running when its window is closed and start it at login, so messages and calls reach you")
        .active(crate::data::prefs::load().background)
        .build();
    bg.connect_active_notify(|r| {
        let mut p = crate::data::prefs::load();
        p.background = r.is_active();
        crate::data::prefs::save(&p);
    });
    let previews = adw::SwitchRow::builder()
        .title("Show message text")
        .subtitle("Show what the message says in notifications")
        .active(crate::data::prefs::load().notification_previews)
        .build();
    previews.connect_active_notify(|r| {
        let mut p = crate::data::prefs::load();
        p.notification_previews = r.is_active();
        crate::data::prefs::save(&p);
    });
    notifications.add(&bg);
    notifications.add(&previews);
    page.add(&notifications);

    let out = adw::PreferencesGroup::new();
    let quit = adw::ButtonRow::builder().title("Quit ChatCtrl").action_name("app.quit").build();
    out.add(&quit);
    let sign_out = adw::ButtonRow::builder().title("Sign out").css_classes(["destructive-action"]).build();
    {
        let (win, session) = (win.clone(), session.clone());
        sign_out.connect_activated(move |row| confirm_sign_out(&win, row.upcast_ref(), session.clone()));
    }
    out.add(&sign_out);
    page.add(&out);

    let about = adw::PreferencesGroup::builder().title("About").build();
    about.add(&adw::ActionRow::builder().title("ChatCtrl for Linux").subtitle(concat!("Version ", env!("CARGO_PKG_VERSION"), " · GPL-3.0")).build());
    page.add(&about);

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());
    toolbar.set_content(Some(&page));
    adw::NavigationPage::builder().title("You").child(&toolbar).build()
}

fn confirm_sign_out(win: &Window, parent: &gtk::Widget, session: Arc<Session>) {
    let backed_up = matches!(session.client.encryption().recovery().state(), RecoveryState::Enabled);
    let body = if backed_up {
        "Your keys are backed up. You'll need your recovery key or another device to read encrypted messages when you sign in again."
    } else {
        "Recovery isn't set up. If this is your only device, you'll lose access to your encrypted messages."
    };
    let dialog = adw::AlertDialog::new(Some("Sign out?"), Some(body));
    dialog.add_responses(&[("cancel", "Cancel"), ("out", "Sign out")]);
    dialog.set_response_appearance("out", adw::ResponseAppearance::Destructive);
    dialog.set_default_response(Some("cancel"));
    let win2 = win.clone();
    dialog.connect_response(None, move |_, r| {
        if r != "out" {
            return;
        }
        let (win, session) = (win2.clone(), session.clone());
        rt::spawn_local(async move {
            if let Err(e) = rt::run(session::sign_out(session)).await {
                win.toast(&util::humanize(&e));
            }
            win.signed_out();
        });
    });
    dialog.present(Some(parent));
}
