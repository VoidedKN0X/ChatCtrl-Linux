// SPDX-License-Identifier: GPL-3.0-only
//! Home: Chats and Explore on a floating tab bar; your picture at the top right opens You.

use std::sync::Arc;

use adw::prelude::*;

use crate::matrix::session::Session;
use crate::ui::{avatar, explore, room_list, window::Window, you};

pub fn page(win: &Window, session: Arc<Session>) -> adw::NavigationPage {
    let stack = adw::ViewStack::new();
    let chats = room_list::view(win, session.clone());
    stack.add_titled_with_icon(&chats, Some("chats"), "Chats", "chat-bubbles-text-symbolic");
    let ex = explore::view(win, session.clone());
    stack.add_titled_with_icon(&ex, Some("explore"), "Explore", "system-search-symbolic");

    let switcher = adw::ViewSwitcher::builder().stack(&stack).policy(adw::ViewSwitcherPolicy::Narrow).build();
    let tabbar = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    tabbar.add_css_class("ctrl-tabbar");
    tabbar.set_halign(gtk::Align::Center);
    tabbar.append(&switcher);

    // Your profile picture opens the You page.
    let me = adw::Avatar::new(32, Some(&session.user_id()), true);
    let me_button = gtk::Button::builder().child(&me).css_classes(["flat", "circular"]).tooltip_text("You").build();
    {
        let (win, session) = (win.clone(), session.clone());
        me_button.connect_clicked(move |_| win.push(&you::page(&win, session.clone())));
    }
    {
        let (me, client) = (me.clone(), session.client.clone());
        crate::rt::spawn_local(async move {
            let c2 = client.clone();
            let profile = crate::rt::run(async move { c2.account().fetch_user_profile().await.ok() }).await;
            if let Some(p) = profile {
                if let Some(name) = p.get_static::<matrix_sdk::ruma::profile::DisplayName>().ok().flatten() {
                    me.set_text(Some(&name));
                }
                let url = p.get_static::<matrix_sdk::ruma::profile::AvatarUrl>().ok().flatten();
                avatar::set(&me, &client, url);
            }
        });
    }

    let title = adw::WindowTitle::new("Chats", "");
    {
        let title = title.clone();
        stack.connect_visible_child_name_notify(move |s| {
            title.set_title(if s.visible_child_name().as_deref() == Some("explore") { "Explore" } else { "Chats" });
        });
    }
    let header = adw::HeaderBar::builder().title_widget(&title).build();
    header.pack_end(&me_button);

    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(&stack));
    tabbar.set_valign(gtk::Align::End);
    overlay.add_overlay(&tabbar);

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&overlay));
    adw::NavigationPage::builder().title("ChatCtrl").tag("home").child(&toolbar).build()
}
