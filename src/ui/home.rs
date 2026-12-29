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
    static LATER: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    static WIDE: RefCell<Option<(adw::Clamp, gtk::Box, adw::NavigationView)>> = const { RefCell::new(None) };
    static BREAKPOINT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// "Pick a chat" for the empty right-hand pane.
pub fn empty_pane() -> adw::NavigationPage {
    let s = adw::StatusPage::builder().icon_name("chat-bubbles-text-symbolic").title(t("Pick a chat")).description(t("Choose a conversation on the left to open it here.")).build();
    adw::NavigationPage::builder().title("ChatCtrl").child(&s).build()
}

/// The chats show again, maybe turned meanwhile.
pub fn shown(win: &Window) {
    if let Some(wide) = LATER.take() {
        set_wide(win, wide);
    }
}

fn set_wide(win: &Window, wide: bool) {
    // Turned under the app lock: once the chats show again (what isn't on screen has no size to lay a chat out in).
    let hidden = !win.nav().is_mapped();
    LATER.set(hidden.then_some(wide));
    if hidden {
        return;
    }
    // Already so, or the chats aren't there (locked with the account closed): a new list looks at the width itself.
    if wide == win.pane().is_some() || win.nav().find_page("home").is_none() {
        return;
    }
    // Cloned out first: the calls below run handlers that may come back here.
    let parts = WIDE.with(|w| w.borrow().clone());
    if let Some((list, pane_box, pane)) = parts {
        // On a phone the chat list takes the whole width; beside the pane it keeps its own.
        list.set_hexpand(!wide);
        list.set_maximum_size(if wide { 380 } else { i32::MAX });
        list.set_tightening_threshold(if wide { 380 } else { i32::MAX });
        pane_box.set_visible(wide);
        win.set_halves(&pane, wide);
    }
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
        // Shrinks (ellipsized) when a long name in large text would make the bar wider than the screen.
        let label = gtk::Label::builder().label(*title).css_classes(["ctrl-tab-label"]).ellipsize(gtk::pango::EllipsizeMode::End).build();
        let inner = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        inner.set_halign(gtk::Align::Center);
        inner.append(&img);
        inner.append(&label);
        let b = gtk::Button::builder().child(&inner).css_classes(["ctrl-tab"]).tooltip_text(*title).build();
        b.update_property(&[gtk::accessible::Property::Label(title)]);
        let (st, n) = (stack.clone(), *name);
        b.connect_clicked(move |_| {
            if st.visible_child_name().as_deref() != Some(n) {
                crate::ui::util::haptic(crate::haptic::TOUCH);
            } else if let Some(page) = st.visible_child() {
                // The tab you are on: back to the top of its list.
                to_top(&page);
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
    // (Each tab as high as it needs to be, not as the highest of them: with the keyboard open there is little height.)
    let stack = adw::ViewStack::builder().vhomogeneous(false).build();
    let chats = room_list::view(win, session.clone());
    stack.add_titled_with_icon(&chats, Some("chats"), t("Chats"), "chat-bubbles-text-symbolic");
    let ex = explore::view(win, session.clone());
    stack.add_titled_with_icon(&ex, Some("explore"), t("Explore"), "system-search-symbolic");

    let tabbar = tab_bar(&stack, &[("chats", t("Chats"), "chat-bubbles-text-symbolic"), ("explore", t("Explore"), "system-search-symbolic")]);

    // Your profile picture in the Ctrl square (ProfileButton) opens the You page.
    let me = adw::Avatar::new(42, Some(&session.user_id()), true);
    let me_button = gtk::Button::builder().child(&me).css_classes(["profile-button"]).valign(gtk::Align::Center).tooltip_text(t("You")).build();
    // (Read aloud as its first letter otherwise.)
    me_button.update_property(&[gtk::accessible::Property::Label(t("You"))]);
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
    let new_chat_text = gtk::Label::new(Some(t("New chat")));
    let new_chat_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    new_chat_box.set_halign(gtk::Align::Center);
    new_chat_box.append(&gtk::Image::from_icon_name("document-edit-symbolic"));
    new_chat_box.append(&new_chat_text);
    new_chat.set_child(Some(&new_chat_box));
    new_chat.update_property(&[gtk::accessible::Property::Label(t("New chat"))]);
    {
        let (win, session) = (win.clone(), session.clone());
        new_chat.connect_clicked(move |_| win.push(&crate::ui::new_chat::page(&win, session.clone())));
    }
    {
        let nc = new_chat.clone();
        stack.connect_visible_child_name_notify(move |s| nc.set_visible(s.visible_child_name().as_deref() != Some("explore")));
    }

    // CHATCTRL_TAB=explore opens that tab at start (for checking screens on a device).
    if let Ok(tab) = crate::hook!("CHATCTRL_TAB") {
        stack.set_visible_child_name(&tab);
    }

    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(&stack));
    // The bar floats over the list in the 42% bar tone, unblurred, as on Android (ChatCtrl's
    // islandBar has no haze source there).
    tabbar.set_halign(gtk::Align::Center);
    tabbar.set_valign(gtk::Align::End);
    overlay.add_overlay(&tabbar);
    crate::ui::low_window::bar(win.widget(), &tabbar);
    overlay.add_overlay(&new_chat);
    crate::ui::low_window::bar(win.widget(), &new_chat);
    // A phone on its side: the title's room is for the list (the tab bar says it too), and "New chat" stands beside the
    // tab bar as its icon, where it doesn't cover the chats.
    overlay.connect_realize(move |o| {
        let Some(surface) = o.native().and_then(|n| n.surface()) else { return };
        let show = |o: &gtk::Overlay, title: &gtk::Label, text: &gtk::Label, height: i32| {
            let low = height != 0 && height < 500;
            title.set_visible(!low);
            text.set_visible(!low);
            if low {
                o.add_css_class("low");
            } else {
                o.remove_css_class("low");
            }
        };
        show(o, &title, &new_chat_text, surface.height());
        let (o, title, text) = (o.downgrade(), title.downgrade(), new_chat_text.downgrade());
        surface.connect_height_notify(move |s| {
            let (o, title, text, height) = (o.clone(), title.clone(), text.clone(), s.height());
            gtk::glib::idle_add_local_once(move || {
                if let (Some(o), Some(title), Some(text)) = (o.upgrade(), title.upgrade(), text.upgrade()) {
                    show(&o, &title, &text, height);
                }
            });
        });
    });
    // CHATCTRL_TEST_FRAMES=12 (test instances): after 12 s, scrolls the list for 4 s and prints the
    // frame times (with or without blur: CTRL_BLUR=0).
    #[cfg(feature = "testhooks")]
    if crate::test_mode() {
        crate::ui::frametest::schedule(&stack, "CHATCTRL_TEST_FRAMES");
    }

    // CHATCTRL_TEST_SOAK=<secs> (test builds): every few seconds the next tab or screen, for long runs.
    #[cfg(feature = "testhooks")]
    if crate::test_mode() {
        use crate::ui::soak::Step;
        use std::rc::Rc;
        let mut steps: Vec<Step> = vec![];
        for tab in ["chats", "explore"] {
            let s = stack.clone();
            steps.push((tab, Rc::new(move || s.set_visible_child_name(tab))));
        }
        for p in ["room:!room1:mock", "you", "settings", "room:!room2:mock", "security", "devices", "new-chat", "bubbles", "profile", "room:!room3:mock"] {
            let (w, s, st) = (win.clone(), session.clone(), stack.clone());
            steps.push((p, Rc::new(move || {
                st.set_visible_child_name("chats");
                if !crate::data::lock::is_locked() {
                    crate::ui::you::open_named(&w, s.clone(), p);
                }
            })));
        }
        crate::ui::soak::start(win.widget(), "CHATCTRL_TEST_SOAK", "CHATCTRL_TEST_FONT", steps);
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
    // (In a clamp: beside the pane it took two thirds of the width when a banner had a long text.)
    let list = adw::Clamp::builder().maximum_size(i32::MAX).tightening_threshold(i32::MAX).child(&toolbar).hexpand(true).build();
    let split = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    split.append(&list);
    split.append(&pane_box);
    WIDE.with(|w| w.replace(Some((list.clone(), pane_box.clone(), pane.clone()))));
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
        // (In sp as well, like the breakpoint above: at a large text size it never closed the pane again.)
        let wide = f64::from(w.widget().width()) >= adw::LengthUnit::Sp.to_px(840.0, gtk::Settings::default().as_ref());
        if wide && w.pane().is_none() {
            set_wide(&w, true);
        }
    });
    adw::NavigationPage::builder().title("ChatCtrl").tag("home").child(&split).build()
}

/// Scrolls the tab's main list back to its top (a tap on the tab that is already open): the first
/// scrolled list on screen under `page` that isn't at its top. Animated over a quarter of a second;
/// at once when animations are off or the way is long. At the top already: nothing happens.
fn to_top(page: &gtk::Widget) {
    use adw::prelude::*;
    let mut queue = std::collections::VecDeque::from([page.clone()]);
    while let Some(w) = queue.pop_front() {
        if !w.is_mapped() {
            continue;
        }
        if let Some(sc) = w.downcast_ref::<gtk::ScrolledWindow>() {
            let adj = sc.vadjustment();
            let from = adj.value();
            if from > adj.lower() {
                let animate = gtk::Settings::default().is_none_or(|s| s.is_gtk_enable_animations()) && from - adj.lower() < 20.0 * adj.page_size().max(1.0);
                if animate {
                    let (a2, to) = (adj.clone(), adj.lower());
                    let target = adw::CallbackAnimationTarget::new(move |v| a2.set_value(v));
                    adw::TimedAnimation::builder().widget(sc).value_from(from).value_to(to).duration(250).easing(adw::Easing::EaseOutCubic).target(&target).build().play();
                } else {
                    adj.set_value(adj.lower());
                }
                return;
            }
        }
        let mut c = w.first_child();
        while let Some(x) = c {
            c = x.next_sibling();
            queue.push_back(x);
        }
    }
}
