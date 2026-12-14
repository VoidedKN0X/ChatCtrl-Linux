// SPDX-License-Identifier: GPL-3.0-only
//! Home (HomeScreen.kt, MainNav.kt): Chats and Explore on the floating pill tab bar, your picture
//! at the top right opens You, and New chat. On wide screens (tablets, 840 sp and wider) the
//! chat opens in a second pane beside the list.

use std::cell::RefCell;
use std::sync::Arc;

use adw::prelude::*;

use crate::i18n::t;
use crate::matrix::session::Session;
use crate::ui::{avatar, explore, room_list, window::Window, you};

thread_local! {
    static WIDE: RefCell<Option<(adw::ToolbarView, gtk::Box, adw::NavigationView)>> = const { RefCell::new(None) };
    static BREAKPOINT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// "Pick a chat" for the empty right-hand pane.
pub fn empty_pane() -> adw::NavigationPage {
    let s = adw::StatusPage::builder().icon_name("chat-bubbles-text-symbolic").title(t("Pick a chat")).description(t("Choose a conversation on the left to open it here.")).build();
    adw::NavigationPage::builder().title("ChatCtrl").child(&s).build()
}

fn set_wide(win: &Window, wide: bool) {
    WIDE.with(|w| {
        if let Some((list, pane_box, pane)) = w.borrow().as_ref() {
            // On a phone the chat list takes the whole width; beside the pane it keeps its own.
            list.set_hexpand(!wide);
            pane_box.set_visible(wide);
            win.set_pane(if wide { Some(pane.clone()) } else { None });
            if wide {
                pane.replace(&[empty_pane()]);
            }
        }
    });
}

/// The floating tab bar (CtrlBottomBar): a pill only as wide as its tabs, centred, in the see-through
/// bar tone with a thin edge and a soft shadow. The selected tab is a soft pill of a deeper accent tone
/// with its icon and name; the others show just their icon.
fn tab_bar(stack: &adw::ViewStack, tabs: &[(&'static str, &'static str, &'static str)]) -> gtk::Box {
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    bar.add_css_class("ctrl-tabbar");
    bar.set_halign(gtk::Align::Center);
    bar.set_valign(gtk::Align::End);
    let mut parts: Vec<(&'static str, gtk::Button, gtk::Image, gtk::Label)> = vec![];
    for (name, title, icon_name) in tabs {
        let img = gtk::Image::from_icon_name(icon_name);
        let label = gtk::Label::builder().label(*title).css_classes(["ctrl-tab-label"]).build();
        let inner = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        inner.set_halign(gtk::Align::Center);
        inner.append(&img);
        inner.append(&label);
        let b = gtk::Button::builder().child(&inner).css_classes(["ctrl-tab"]).tooltip_text(*title).build();
        b.update_property(&[gtk::accessible::Property::Label(title)]);
        let (st, n) = (stack.clone(), *name);
        b.connect_clicked(move |_| {
            if st.visible_child_name().as_deref() != Some(n) {
                crate::ui::util::haptic("button-pressed");
            }
            st.set_visible_child_name(n);
        });
        bar.append(&b);
        parts.push((name, b, img, label));
    }
    let update = move |st: &adw::ViewStack| {
        let cur = st.visible_child_name();
        for (name, b, img, label) in &parts {
            let sel = cur.as_deref() == Some(*name);
            if sel {
                b.add_css_class("selected");
            } else {
                b.remove_css_class("selected");
            }
            img.set_pixel_size(if sel { 18 } else { 20 });
            label.set_visible(sel);
            b.set_has_tooltip(!sel);
        }
    };
    update(stack);
    stack.connect_visible_child_name_notify(update);
    bar
}

pub fn page(win: &Window, session: Arc<Session>) -> adw::NavigationPage {
    let stack = adw::ViewStack::new();
    let chats = room_list::view(win, session.clone());
    stack.add_titled_with_icon(&chats, Some("chats"), t("Chats"), "chat-bubbles-text-symbolic");
    let ex = explore::view(win, session.clone());
    stack.add_titled_with_icon(&ex, Some("explore"), t("Explore"), "system-search-symbolic");

    let tabbar = tab_bar(&stack, &[("chats", t("Chats"), "chat-bubbles-text-symbolic"), ("explore", t("Explore"), "system-search-symbolic")]);

    // Your profile picture in the Ctrl square (ProfileButton) opens the You page.
    let me = adw::Avatar::new(42, Some(&session.user_id()), true);
    let me_button = gtk::Button::builder().child(&me).css_classes(["profile-button"]).valign(gtk::Align::Center).tooltip_text(t("You")).build();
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

    // TabTitle: the 24 semibold title under the "ChatCtrl" wordmark.
    let title = gtk::Label::builder().label(t("Chats")).xalign(0.0).css_classes(["tab-title"]).build();
    let search_b = gtk::Button::builder().icon_name("system-search-symbolic").css_classes(["bar-button"]).valign(gtk::Align::Center).tooltip_text(t("Search")).build();
    {
        let chats = chats.clone();
        search_b.connect_clicked(move |_| room_list::toggle_search(&chats));
    }
    {
        let (title, search_b) = (title.clone(), search_b.clone());
        stack.connect_visible_child_name_notify(move |s| {
            let explore = s.visible_child_name().as_deref() == Some("explore");
            title.set_label(if explore { t("Explore") } else { t("Chats") });
            search_b.set_visible(!explore);
        });
    }
    // CtrlTopBar: the wordmark on the left, search and your picture on the right, then the tab title.
    let top = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    top.add_css_class("home-top");
    top.append(&gtk::Label::builder().label("ChatCtrl").xalign(0.0).hexpand(true).css_classes(["wordmark"]).build());
    top.append(&search_b);
    top.append(&me_button);
    let header = gtk::Box::new(gtk::Orientation::Vertical, 0);
    header.add_css_class("tab-head");
    header.append(&top);
    header.append(&title);

    // "New chat", floating above the tab bar (an accent extended FAB).
    let new_chat = gtk::Button::builder().css_classes(["new-chat"]).halign(gtk::Align::End).valign(gtk::Align::End).tooltip_text(t("New chat")).build();
    new_chat.set_child(Some(&adw::ButtonContent::builder().icon_name("document-edit-symbolic").label(t("New chat")).build()));
    {
        let (win, session) = (win.clone(), session.clone());
        new_chat.connect_clicked(move |_| win.push(&crate::ui::new_chat::page(&win, session.clone())));
    }
    {
        let nc = new_chat.clone();
        stack.connect_visible_child_name_notify(move |s| nc.set_visible(s.visible_child_name().as_deref() != Some("explore")));
    }

    // CHATCTRL_TAB=explore opens that tab at start (for checking screens on a device).
    if let Ok(tab) = std::env::var("CHATCTRL_TAB") {
        stack.set_visible_child_name(&tab);
    }

    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(&stack));
    // The bar floats over the list with the list blurred behind it (blurbar.rs).
    // What the bar blurs gets the page colour, so nothing sharp shows through the blur.
    stack.add_css_class("ctrl-blur-source");
    let bar_blur = crate::ui::blurbar::BlurBar::new(&tabbar, &stack, 999.0, false);
    bar_blur.set_halign(gtk::Align::Center);
    bar_blur.set_valign(gtk::Align::End);
    overlay.add_overlay(&bar_blur);
    overlay.add_overlay(&new_chat);
    // CHATCTRL_TEST_FRAMES=12 (test instances): after 12 s, scrolls the list for 4 s and prints the
    // frame times (with or without blur: CTRL_BLUR=0).
    if crate::test_mode() {
        if let Some(secs) = std::env::var("CHATCTRL_TEST_FRAMES").ok().and_then(|v| v.parse().ok()) {
            crate::ui::frametest::schedule(&stack, secs);
        }
    }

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
    // Without this the list only gets its natural width, and a phone wider than that shows an empty
    // strip on the right (the hidden pane beside it is what's meant to take the rest).
    toolbar.set_hexpand(true);
    let split = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    split.append(&toolbar);
    split.append(&pane_box);
    WIDE.with(|w| w.replace(Some((toolbar.clone(), pane_box.clone(), pane.clone()))));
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
