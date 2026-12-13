// SPDX-License-Identifier: GPL-3.0-only
//! Home (HomeScreen.kt, MainNav.kt): Chats and Explore on a floating glass tab bar, your picture
//! at the top right opens You, and New chat. On wide screens (tablets, 840 sp and wider) the
//! chat opens in a second pane beside the list.

use std::cell::RefCell;
use std::sync::Arc;

use adw::prelude::*;

use crate::i18n::t;
use crate::matrix::session::Session;
use crate::ui::{avatar, explore, room_list, window::Window, you};

thread_local! {
    static WIDE: RefCell<Option<(gtk::Box, adw::NavigationView)>> = const { RefCell::new(None) };
    static BREAKPOINT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// "Pick a chat" for the empty right-hand pane.
pub fn empty_pane() -> adw::NavigationPage {
    let s = adw::StatusPage::builder().icon_name("chat-bubbles-text-symbolic").title(t("Pick a chat")).description(t("Choose a conversation on the left to open it here.")).build();
    adw::NavigationPage::builder().title("ChatCtrl").child(&s).build()
}

fn set_wide(win: &Window, wide: bool) {
    WIDE.with(|w| {
        if let Some((pane_box, pane)) = w.borrow().as_ref() {
            pane_box.set_visible(wide);
            win.set_pane(if wide { Some(pane.clone()) } else { None });
            if wide {
                pane.replace(&[empty_pane()]);
            }
        }
    });
}

pub fn page(win: &Window, session: Arc<Session>) -> adw::NavigationPage {
    let stack = adw::ViewStack::new();
    let chats = room_list::view(win, session.clone());
    stack.add_titled_with_icon(&chats, Some("chats"), t("Chats"), "chat-bubbles-text-symbolic");
    let ex = explore::view(win, session.clone());
    stack.add_titled_with_icon(&ex, Some("explore"), t("Explore"), "system-search-symbolic");

    let switcher = adw::ViewSwitcher::builder().stack(&stack).policy(adw::ViewSwitcherPolicy::Narrow).build();
    let tabbar = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    tabbar.add_css_class("ctrl-tabbar");
    tabbar.set_halign(gtk::Align::Center);
    tabbar.append(&switcher);

    // Your profile picture opens the You page.
    let me = adw::Avatar::new(32, Some(&session.user_id()), true);
    let me_button = gtk::Button::builder().child(&me).css_classes(["flat", "circular"]).tooltip_text(t("You")).build();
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

    let title = adw::WindowTitle::new(t("Chats"), "");
    let search_b = gtk::Button::builder().icon_name("system-search-symbolic").tooltip_text(t("Search")).build();
    {
        let chats = chats.clone();
        search_b.connect_clicked(move |_| room_list::toggle_search(&chats));
    }
    {
        let (title, search_b) = (title.clone(), search_b.clone());
        stack.connect_visible_child_name_notify(move |s| {
            let explore = s.visible_child_name().as_deref() == Some("explore");
            title.set_title(if explore { t("Explore") } else { t("Chats") });
            search_b.set_visible(!explore);
        });
    }
    let header = adw::HeaderBar::builder().title_widget(&title).build();
    header.pack_end(&me_button);
    header.pack_end(&search_b);

    // "New chat", floating above the tab bar.
    let new_chat = gtk::Button::builder().css_classes(["suggested-action", "new-chat"]).halign(gtk::Align::End).valign(gtk::Align::End).tooltip_text(t("New chat")).build();
    new_chat.set_child(Some(&adw::ButtonContent::builder().icon_name("list-add-symbolic").label(t("New chat")).build()));
    {
        let (win, session) = (win.clone(), session.clone());
        new_chat.connect_clicked(move |_| win.push(&crate::ui::new_chat::page(&win, session.clone())));
    }
    {
        let nc = new_chat.clone();
        stack.connect_visible_child_name_notify(move |s| nc.set_visible(s.visible_child_name().as_deref() != Some("explore")));
    }

    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(&stack));
    tabbar.set_valign(gtk::Align::End);
    overlay.add_overlay(&tabbar);
    overlay.add_overlay(&new_chat);

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&overlay));

    // Two panes on wide screens.
    let pane = adw::NavigationView::new();
    let pane_box = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    pane_box.append(&gtk::Separator::new(gtk::Orientation::Vertical));
    pane.set_hexpand(true);
    pane_box.append(&pane);
    pane_box.set_hexpand(true);
    pane_box.set_visible(false);
    toolbar.set_width_request(340);
    let split = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    split.append(&toolbar);
    split.append(&pane_box);
    WIDE.with(|w| w.replace(Some((pane_box.clone(), pane.clone()))));
    if !BREAKPOINT.with(|b| b.replace(true)) {
        let bp = adw::Breakpoint::new(adw::BreakpointCondition::new_length(adw::BreakpointConditionLengthType::MinWidth, 840.0, adw::LengthUnit::Sp));
        let (w1, w2) = (win.clone(), win.clone());
        bp.connect_apply(move |_| set_wide(&w1, true));
        bp.connect_unapply(move |_| set_wide(&w2, false));
        win.widget().add_breakpoint(bp);
    }
    // Starting wide (a tablet): show the pane straight away.
    let w = win.clone();
    gtk::glib::idle_add_local_once(move || {
        let wide = w.widget().width() >= 840 * 1;
        if wide && w.pane().is_none() {
            set_wide(&w, true);
        }
    });
    adw::NavigationPage::builder().title("ChatCtrl").tag("home").child(&split).build()
}
