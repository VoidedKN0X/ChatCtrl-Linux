// SPDX-License-Identifier: GPL-3.0-only
//! The Ctrl building blocks (Ctrl.kt, Ui.kt): grouped rows, switches, choices, cards, chips,
//! dialogs and bottom sheets, on libadwaita.

use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;

use crate::i18n::t;

thread_local! {
    static PRESSED: std::cell::Cell<Option<std::time::Instant>> = const { std::cell::Cell::new(None) };
}

/// Sees when a finger or a mouse button goes down on the window and up again, and takes nothing.
pub fn watch_press(win: &impl IsA<gtk::Widget>) {
    use gtk::gdk::EventType::*;
    let c = gtk::EventControllerLegacy::new();
    c.set_propagation_phase(gtk::PropagationPhase::Capture);
    c.connect_event(|_, e| {
        match e.event_type() {
            ButtonPress | TouchBegin => PRESSED.set(Some(std::time::Instant::now())),
            ButtonRelease | TouchEnd | TouchCancel => PRESSED.set(None),
            _ => {}
        }
        glib::Propagation::Proceed
    });
    win.add_controller(c);
}

/// A finger is on the window. (One that never went up, as far as the window saw, counts for 15 s.)
pub fn pressed() -> bool {
    PRESSED.get().is_some_and(|t| t.elapsed().as_secs() < 15)
}

/// Goes on once no finger is on the window: for a list that changes by itself.
pub async fn no_finger() {
    // (And what the tap did a moment to be dealt with.)
    while pressed() {
        glib::timeout_future(std::time::Duration::from_millis(300)).await;
    }
}

/// A long address or code that has to break in the middle breaks without a hyphen, which would read
/// as part of it.
pub fn no_hyphens(l: &gtk::Label) {
    let a = gtk::pango::AttrList::new();
    a.insert(gtk::pango::AttrInt::new_insert_hyphens(false));
    l.set_attributes(Some(&a));
}

pub fn label(text: &str, classes: &[&str]) -> gtk::Label {
    let l = gtk::Label::builder().label(text).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).xalign(0.0).build();
    for c in classes {
        l.add_css_class(c);
    }
    l
}

pub fn vbox(spacing: i32) -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Vertical, spacing)
}

pub fn hbox(spacing: i32) -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Horizontal, spacing)
}

/// A page's scrolling column, clamped to a readable width, with room for the tab bar.
pub fn scrolled(child: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    let clamp = adw::Clamp::builder().maximum_size(640).child(child).build();
    gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).child(&clamp).build()
}

/// The space between a page's content and the screen's left and right edges (Android's Gutter).
pub const GUTTER: i32 = 20;

pub fn column() -> gtk::Box {
    let b = vbox(12);
    b.set_margin_start(GUTTER);
    b.set_margin_end(GUTTER);
    b.set_margin_top(8);
    b.set_margin_bottom(24);
    b
}

/// Before a part is built again: without this GTK gives the focus of a tapped button that goes to the first button of
/// the page, and the page jumps there.
pub fn let_go(part: &impl IsA<gtk::Widget>) {
    if let Some(root) = part.root().filter(|r| r.focus().is_some_and(|w| w.is_ancestor(part))) {
        root.set_focus(None::<&gtk::Widget>);
    }
}

pub fn clear(b: &gtk::Box) {
    let_go(b);
    while let Some(c) = b.first_child() {
        b.remove(&c);
        crate::ui::release::removed(&c);
    }
}

pub fn group(title: Option<&str>, footer: Option<&str>) -> adw::PreferencesGroup {
    let g = adw::PreferencesGroup::new();
    if let Some(t) = title {
        // CtrlSectionLabel: mono, upper case, in the muted tone.
        g.set_title(&glib::markup_escape_text(&t.to_uppercase()));
    }
    g.add_css_class("ctrl-group");
    if let Some(f) = footer {
        let l = label(f, &["dim-label", "caption"]);
        l.set_margin_top(8);
        l.set_margin_start(6);
        l.set_margin_end(6);
        g.add(&l);
    }
    wrap_title(g.upcast_ref());
    g
}

/// A long heading goes over two lines (GTK's own cuts it off with "…").
pub fn wrap_title(w: &gtk::Widget) {
    let mut c = w.first_child();
    while let Some(ch) = c {
        match ch.downcast_ref::<gtk::Label>() {
            Some(l) if l.has_css_class("heading") => {
                l.set_ellipsize(gtk::pango::EllipsizeMode::None);
                l.set_wrap(true);
                l.set_wrap_mode(gtk::pango::WrapMode::WordChar);
            }
            Some(_) => {}
            None => wrap_title(&ch),
        }
        c = ch.next_sibling();
    }
}

/// A row's icon in its small rounded tile (GroupRow: 36dp, 12dp corners, the raised tone).
pub fn row_tile(name: &str) -> gtk::Image {
    let i = gtk::Image::from_icon_name(name);
    i.add_css_class("row-tile");
    i.set_valign(gtk::Align::Center);
    i
}

fn icon(row: &adw::ActionRow, name: Option<&str>, class: Option<&str>) {
    if let Some(n) = name {
        let i = row_tile(n);
        if let Some(c) = class {
            i.add_css_class(c);
        }
        row.add_prefix(&i);
    }
}

/// At large text a long word of a row ("Zwischenablage") lost its last letter to the next line: it gets smaller letters
/// instead, and breaks only when they'd be too small.
fn whole_words(row: &impl IsA<gtk::Widget>) {
    fn look(w: &gtk::Widget) {
        if let Some(l) = w.downcast_ref::<gtk::Label>() {
            let room = l.width();
            if !(l.wraps() && room > 0 && l.wrap_mode() == gtk::pango::WrapMode::WordChar) {
                return;
            }
            l.set_attributes(None);
            l.set_wrap_mode(gtk::pango::WrapMode::Word);
            let mut scale = 1.0;
            for _ in 0..3 {
                let word = l.measure(gtk::Orientation::Horizontal, -1).0;
                if word <= room {
                    break;
                }
                // (Not in one go: the space between the letters doesn't get smaller with them.)
                scale = f64::max(scale * room as f64 / word as f64 * 0.98, 0.6);
                let small = gtk::pango::AttrList::new();
                small.insert(gtk::pango::AttrFloat::new_scale(scale));
                l.set_attributes(Some(&small));
            }
            l.set_wrap_mode(gtk::pango::WrapMode::WordChar);
            return;
        }
        let mut c = w.first_child();
        while let Some(x) = c {
            look(&x);
            c = x.next_sibling();
        }
    }
    crate::ui::fit::when_sized(row, |r, _| {
        // (On a page that was just opened the row has no width yet: one frame later.)
        r.add_tick_callback(|r, _| {
            if r.width() == 0 {
                return gtk::glib::ControlFlow::Continue;
            }
            look(r.upcast_ref());
            gtk::glib::ControlFlow::Break
        });
    });
}

/// A row: title, subtitle, optional icon; [on] makes it tappable (with a chevron when [chevron]).
pub fn row(title: &str, subtitle: Option<&str>, icon_name: Option<&str>) -> adw::ActionRow {
    let r = adw::ActionRow::builder().title(glib::markup_escape_text(title)).use_markup(true).build();
    r.set_title_lines(0);
    if let Some(s) = subtitle.filter(|s| !s.is_empty()) {
        r.set_subtitle(&glib::markup_escape_text(s));
        r.set_subtitle_lines(0);
    }
    icon(&r, icon_name, None);
    whole_words(&r);
    r
}

pub fn row_tinted(title: &str, subtitle: Option<&str>, icon_name: &str, class: &str) -> adw::ActionRow {
    let r = row(title, subtitle, None);
    icon(&r, Some(icon_name), Some(class));
    r
}

pub fn nav_row(title: &str, subtitle: Option<&str>, icon_name: Option<&str>, on: impl Fn() + 'static) -> adw::ActionRow {
    let r = row(title, subtitle, icon_name);
    r.set_activatable(true);
    r.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
    r.connect_activated(move |_| on());
    r
}

pub fn action_row(title: &str, subtitle: Option<&str>, icon_name: Option<&str>, on: impl Fn() + 'static) -> adw::ActionRow {
    let r = row(title, subtitle, icon_name);
    r.set_activatable(true);
    r.connect_activated(move |_| on());
    r
}

pub fn danger_row(title: &str, subtitle: Option<&str>, icon_name: &str, on: impl Fn() + 'static) -> adw::ActionRow {
    let r = row_tinted(title, subtitle, icon_name, "error");
    r.add_css_class("error");
    r.set_activatable(true);
    r.connect_activated(move |_| on());
    r
}

/// A switch row that only calls [on] when the user flips it (not when set from code).
pub fn switch_row(title: &str, subtitle: Option<&str>, icon_name: Option<&str>, active: bool, on: impl Fn(bool) + 'static) -> adw::SwitchRow {
    let r = adw::SwitchRow::builder().title(glib::markup_escape_text(title)).active(active).build();
    r.set_title_lines(0);
    if let Some(s) = subtitle.filter(|s| !s.is_empty()) {
        r.set_subtitle(&glib::markup_escape_text(s));
        r.set_subtitle_lines(0);
    }
    if let Some(n) = icon_name {
        r.add_prefix(&row_tile(n));
    }
    whole_words(&r);
    r.connect_active_notify(move |r| {
        if r.widget_name() != "quiet" {
            // A light tick when flipped, like the system switches (islandToggle).
            crate::ui::util::haptic(if r.is_active() { crate::haptic::ON } else { crate::haptic::OFF });
            on(r.is_active());
        }
    });
    r
}

/// Sets a switch without calling its handler.
pub fn set_quietly(r: &adw::SwitchRow, on: bool) {
    r.set_widget_name("quiet");
    r.set_active(on);
    r.set_widget_name("");
}

/// The list of a choice row: long values over more lines instead of cut off.
fn wrap_list(r: &adw::ComboRow) {
    let text = |item: &gtk::ListItem| item.item().and_downcast::<gtk::StringObject>().map(|s| s.string()).unwrap_or_default();
    let list = gtk::SignalListItemFactory::new();
    list.connect_setup(|_, i| {
        let b = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        b.append(&gtk::Label::builder().wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).xalign(0.0).hexpand(true).max_width_chars(22).build());
        b.append(&gtk::Image::from_icon_name("object-select-symbolic"));
        if let Some(i) = i.downcast_ref::<gtk::ListItem>() {
            i.set_child(Some(&b));
            i.connect_selected_notify(|i| {
                if let Some(c) = i.child().and_then(|b| b.last_child()) {
                    c.set_opacity(if i.is_selected() { 1.0 } else { 0.0 });
                }
            });
        }
    });
    list.connect_bind(move |_, i| {
        let Some(i) = i.downcast_ref::<gtk::ListItem>() else { return };
        let Some(b) = i.child() else { return };
        if let Some(l) = b.first_child().and_downcast::<gtk::Label>() {
            l.set_label(&text(i));
        }
        if let Some(c) = b.last_child() {
            c.set_opacity(if i.is_selected() { 1.0 } else { 0.0 });
        }
    });
    r.set_list_factory(Some(&list));
}

/// A choice from a list (GroupChoice): shows the current one, picks from a popover list.
pub fn choice_row<T: Clone + PartialEq + 'static>(title: &str, options: Vec<(T, String)>, selected: Option<T>, icon_name: Option<&str>, on: impl Fn(T) + 'static) -> adw::ComboRow {
    let names: Vec<&str> = options.iter().map(|(_, n)| n.as_str()).collect();
    let model = gtk::StringList::new(&names);
    // Plain text: a combo row doesn't read its texts as markup (an escaped apostrophe would show "&apos;").
    let r = adw::ComboRow::builder().title(title).use_markup(false).model(&model).build();
    r.set_title_lines(0);
    if let Some(n) = icon_name {
        r.add_prefix(&row_tile(n));
    }
    wrap_list(&r);
    // Large text: the choice below the name, where beside it nothing of it would fit.
    if gtk::Settings::default().is_some_and(|s| s.gtk_xft_dpi() > 98304 * 5 / 4) {
        r.set_use_subtitle(true);
        r.set_subtitle_lines(0);
        // The row itself fills it only when another one is chosen: not for the first in the list.
        if let Some((_, n)) = selected.as_ref().and_then(|s| options.iter().find(|(v, _)| v == s)) {
            r.set_subtitle(n);
        }
    }
    let idx = selected.and_then(|s| options.iter().position(|(v, _)| *v == s)).unwrap_or(gtk::INVALID_LIST_POSITION as usize);
    r.set_selected(idx as u32);
    // libadwaita says "selected" again when nothing was chosen, for example from set_use_subtitle: only another
    // choice counts.
    let last = std::cell::Cell::new(r.selected());
    r.connect_selected_notify(move |r| {
        if last.replace(r.selected()) == r.selected() || r.widget_name() == "quiet" {
            return;
        }
        if let Some((v, _)) = options.get(r.selected() as usize) {
            on(v.clone());
        }
    });
    r
}

/// The chips without their own scrolling.
pub fn chip_row<T: Clone + PartialEq + 'static>(items: Vec<(T, String)>, selected: Option<T>, on: impl Fn(T) + 'static) -> gtk::Box {
    let b = hbox(8);
    let on = Rc::new(on);
    let mut first: Option<gtk::ToggleButton> = None;
    for (v, name) in items {
        let tb = gtk::ToggleButton::builder().label(&name).css_classes(["chip"]).build();
        if let Some(f) = &first {
            tb.set_group(Some(f));
        } else {
            first = Some(tb.clone());
        }
        tb.set_active(selected.as_ref() == Some(&v));
        let on = on.clone();
        tb.connect_toggled(move |b| {
            if b.is_active() {
                on(v.clone());
            }
        });
        b.append(&tb);
    }
    b
}

pub fn pill(text: &str, suggested: bool, on: impl Fn(&gtk::Button) + 'static) -> gtk::Button {
    let b = gtk::Button::builder().css_classes(["pill"]).build();
    // Its text shrinks (ellipsized) rather than make a row wider than the screen (large text, long words).
    b.set_child(Some(&gtk::Label::builder().label(text).ellipsize(gtk::pango::EllipsizeMode::End).build()));
    if suggested {
        b.add_css_class("suggested-action");
    }
    b.connect_clicked(on);
    b
}

pub fn button(text: &str, icon_name: Option<&str>, on: impl Fn(&gtk::Button) + 'static) -> gtk::Button {
    let b = match icon_name {
        Some(i) => {
            let c = adw::ButtonContent::builder().label(text).icon_name(i).build();
            gtk::Button::builder().child(&c).build()
        }
        None => gtk::Button::with_label(text),
    };
    b.connect_clicked(on);
    b
}

pub fn flat(text: &str, on: impl Fn(&gtk::Button) + 'static) -> gtk::Button {
    let b = gtk::Button::builder().label(text).css_classes(["flat"]).build();
    b.connect_clicked(on);
    b
}

pub fn spinner() -> adw::Spinner {
    let s = adw::Spinner::new();
    s.set_size_request(32, 32);
    s.set_halign(gtk::Align::Center);
    s.set_margin_top(32);
    s
}

pub fn empty(icon_name: &str, title: &str, body: &str) -> adw::StatusPage {
    adw::StatusPage::builder().icon_name(icon_name).title(title).description(glib::markup_escape_text(body)).vexpand(true).build()
}

/// A confirmation dialog (ConfirmDialog in Ui.kt).
pub fn confirm(parent: &impl IsA<gtk::Widget>, title: &str, body: &str, confirm_label: &str, danger: bool, on: impl Fn() + 'static) {
    let d = adw::AlertDialog::new(Some(title), Some(body));
    d.add_responses(&[("cancel", t("Cancel")), ("ok", confirm_label)]);
    d.set_response_appearance("ok", if danger { adw::ResponseAppearance::Destructive } else { adw::ResponseAppearance::Suggested });
    d.set_default_response(Some("cancel"));
    d.connect_response(None, move |_, r| {
        if r == "ok" {
            on();
        }
    });
    d.connect_map(|d| whole_buttons(d.upcast_ref()));
    d.present(Some(parent));
    auto_respond(&d);
}

/// The buttons of a question show their whole text, on two lines when it's long in large text.
pub fn whole_buttons(w: &gtk::Widget) {
    if let Some(l) = w.downcast_ref::<gtk::Button>().and_then(|b| b.child()).and_downcast::<gtk::Label>() {
        l.set_ellipsize(gtk::pango::EllipsizeMode::None);
        l.set_wrap(true);
        l.set_justify(gtk::Justification::Center);
        // (The dialog counts with one line: the room for a second one is asked for when its width is known.)
        l.add_tick_callback(|l, _| {
            if l.width() == 0 {
                return gtk::glib::ControlFlow::Continue;
            }
            l.set_height_request(-1); // (what was asked for a longer text)
            l.set_height_request(l.measure(gtk::Orientation::Vertical, l.width()).1);
            gtk::glib::ControlFlow::Break
        });
        return;
    }
    let mut c = w.first_child();
    while let Some(ch) = c {
        whole_buttons(&ch);
        c = ch.next_sibling();
    }
}

/// A bottom sheet on the phone (CtrlSheet): a dialog with a title and scrolling content.
pub fn sheet(parent: &impl IsA<gtk::Widget>, title: &str, content: &impl IsA<gtk::Widget>) -> adw::Dialog {
    sheet_h(parent, title, content).0
}

/// The top bar of a sheet: a long title goes over two lines (GTK's own cuts it off with "…").
fn sheet_bar(title: &str) -> adw::HeaderBar {
    let l = gtk::Label::builder().label(title).justify(gtk::Justification::Center).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).natural_wrap_mode(gtk::NaturalWrapMode::None).lines(2).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["heading"]).build();
    adw::HeaderBar::builder().title_widget(&super::title_slot::Slot::around(&l)).build()
}

/// A bottom sheet, with its header bar (for extra buttons).
pub fn sheet_h(parent: &impl IsA<gtk::Widget>, title: &str, content: &impl IsA<gtk::Widget>) -> (adw::Dialog, adw::HeaderBar) {
    let tv = adw::ToolbarView::new();
    let hb = sheet_bar(title);
    tv.add_top_bar(&hb);
    let s = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).propagate_natural_height(true).child(content).build();
    tv.set_content(Some(&s));
    let d = adw::Dialog::builder().child(&tv).build();
    // Callers go on filling `content` after this: the sheet grows with it.
    crate::ui::sheet::follow(&d, 480);
    crate::ui::says::says(&d);
    d.present(Some(parent));
    (d, hb)
}

/// A multi-line text field with a title and a note below (the DNS server lists, client IDs).
pub fn text_area(text: &str, mono: bool, min_lines: i32) -> (gtk::Frame, gtk::TextView) {
    let tv = gtk::TextView::builder().wrap_mode(gtk::WrapMode::WordChar).top_margin(10).bottom_margin(10).left_margin(12).right_margin(12).accepts_tab(false).build();
    tv.buffer().set_text(text);
    if mono {
        tv.add_css_class("mono");
    }
    tv.set_input_hints(gtk::InputHints::NO_SPELLCHECK | gtk::InputHints::LOWERCASE);
    tv.set_size_request(-1, min_lines * 22 + 20);
    follows_cursor(&tv);
    let fr = gtk::Frame::builder().child(&tv).css_classes(["card"]).build();
    (fr, tv)
}

pub fn text_of(tv: &gtk::TextView) -> String {
    let b = tv.buffer();
    b.text(&b.start_iter(), &b.end_iter(), false).to_string()
}

/// Opens a link in the browser (doesn't count as leaving for the app lock).
pub fn open_uri(parent: &impl IsA<gtk::Window>, uri: &str) {
    crate::data::away::expect_return();
    gtk::UriLauncher::new(uri).launch(Some(parent), gtk::gio::Cancellable::NONE, |_| {});
}

pub fn copy(text: &str) {
    if let Some(d) = gtk::gdk::Display::default() {
        d.clipboard().set_text(text);
    }
}

thread_local! {
    static SECRET: std::cell::RefCell<Option<(gtk::gdk::ContentProvider, glib::SourceId)>> = const { std::cell::RefCell::new(None) };
}

/// Copies a secret (the recovery key): marked for clipboard histories to skip (the password-manager
/// hint) and taken off the clipboard again after a minute, if it is still what ChatCtrl put there.
pub fn copy_secret(text: &str) {
    use gtk::gdk;
    let Some(cb) = gdk::Display::default().map(|d| d.clipboard()) else { return };
    let plain = gdk::ContentProvider::for_value(&text.to_value());
    let hint = gdk::ContentProvider::for_bytes("x-kde-passwordManagerHint", &glib::Bytes::from_static(b"secret"));
    let provider = gdk::ContentProvider::new_union(&[plain, hint]);
    if cb.set_content(Some(&provider)).is_err() {
        cb.set_text(text);
    }
    let cb2 = cb.clone();
    let id = glib::timeout_add_seconds_local_once(60, move || {
        if let Some((ours, _)) = SECRET.with(|s| s.borrow_mut().take()) {
            if cb2.is_local() && cb2.content().as_ref() == Some(&ours) {
                let _ = cb2.set_content(None::<&gdk::ContentProvider>);
            }
        }
    });
    if let Some((_, old)) = SECRET.with(|s| s.replace(Some((provider, id)))) {
        old.remove();
    }
}

/// For checking flows on a device: CHATCTRL_AUTO=ok answers the next dialog with "ok" after 3 seconds.
pub fn auto_respond(d: &adw::AlertDialog) {
    if crate::hook!("CHATCTRL_AUTO").as_deref() != Ok("ok") {
        return;
    }
    #[cfg(feature = "testhooks")]
    unsafe { std::env::remove_var("CHATCTRL_AUTO") };
    let d = d.clone();
    glib::timeout_add_local_once(std::time::Duration::from_secs(3), move || {
        d.emit_by_name::<()>("response", &[&"ok"]);
        d.close();
    });
}

/// A dialog with one text field (TextInputDialog): [on] gets the text when confirmed.
pub fn text_input(parent: &impl IsA<gtk::Widget>, title: &str, initial: &str, label_text: Option<&str>, confirm_label: &str, multiline: bool, on: impl Fn(String) + 'static) {
    let d = adw::AlertDialog::new(Some(title), None);
    let text: Rc<dyn Fn() -> String>;
    if multiline {
        let (fr, tv) = text_area(initial, false, 3);
        tv.set_input_hints(gtk::InputHints::SPELLCHECK);
        d.set_extra_child(Some(&fr));
        let tv2 = tv.clone();
        text = Rc::new(move || text_of(&tv2));
        glib::idle_add_local_once(move || {
            tv.grab_focus();
        });
    } else {
        let e = gtk::Entry::builder().text(initial).activates_default(true).build();
        e.update_property(&[gtk::accessible::Property::Label(title)]);
        if let Some(l) = label_text {
            e.set_placeholder_text(Some(l));
        }
        crate::ui::hint::fits(&e);
        d.set_extra_child(Some(&e));
        let e2 = e.clone();
        text = Rc::new(move || e2.text().to_string());
        glib::idle_add_local_once(move || {
            e.grab_focus();
        });
    }
    d.add_responses(&[("cancel", t("Cancel")), ("ok", confirm_label)]);
    d.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
    d.set_default_response(Some("ok"));
    d.set_close_response("cancel");
    d.connect_response(None, move |_, r| {
        if r == "ok" {
            on(text());
        }
    });
    d.present(Some(parent));
}

/// A centred column of text and buttons for full-page states (Waiting…, Done).
pub fn centred() -> gtk::Box {
    let b = vbox(16);
    b.set_valign(gtk::Align::Center);
    b.set_halign(gtk::Align::Fill);
    b.set_margin_start(24);
    b.set_margin_end(24);
    b.set_margin_top(24);
    b.set_margin_bottom(24);
    b
}

/// A centred, wrapping paragraph.
pub fn para(text: &str, classes: &[&str]) -> gtk::Label {
    let l = label(text, classes);
    l.set_xalign(0.5);
    l.set_justify(gtk::Justification::Center);
    l
}

/// A pushed screen with Android's CtrlBackBar (square back button, bold title on the left).
pub fn page(title: &str, content: &impl IsA<gtk::Widget>) -> (adw::NavigationPage, adw::HeaderBar, adw::ToolbarView) {
    page_with(title, true, content)
}

/// A pushed screen whose top bar gets its own title widget (a search field, a switcher).
pub fn page_bare(title: &str, content: &impl IsA<gtk::Widget>) -> (adw::NavigationPage, adw::HeaderBar, adw::ToolbarView) {
    page_with(title, false, content)
}

fn page_with(title: &str, show_title: bool, content: &impl IsA<gtk::Widget>) -> (adw::NavigationPage, adw::HeaderBar, adw::ToolbarView) {
    let tv = adw::ToolbarView::new();
    let hb = BackBar::new(if show_title { title } else { "" }, None, None).hb;
    tv.add_top_bar(&hb);
    tv.set_content(Some(content));
    let p = adw::NavigationPage::builder().title(title).child(&tv).build();
    (p, hb, tv)
}

/// Shows [back] only where there is a page to go back to (not on a first page or in the chat pane);
/// checked when [bar] is shown.
pub fn auto_back(bar: &impl IsA<gtk::Widget>, back: &gtk::Button) {
    let b = back.clone();
    bar.connect_map(move |bar| {
        let can = bar
            .ancestor(adw::NavigationPage::static_type())
            .and_downcast::<adw::NavigationPage>()
            .and_then(|p| p.ancestor(adw::NavigationView::static_type()).and_downcast::<adw::NavigationView>().map(|n| n.previous_page(&p).is_some()))
            .unwrap_or(true);
        b.set_visible(can);
    });
}

/// Up to three lines at large text, two else, then "…". A word that alone is wider than the room gets smaller letters first,
/// and breaks only when they'd be too small.
fn fit_title(l: &gtk::Label, room: i32) {
    use gtk::pango::{AttrFloat, AttrList, EllipsizeMode, WrapMode};
    l.set_attributes(None);
    if room <= 0 {
        return;
    }
    l.set_lines(if gtk::Settings::default().is_some_and(|s| s.gtk_xft_dpi() > 98304) { 3 } else { 2 });
    l.set_ellipsize(EllipsizeMode::None);
    l.set_wrap_mode(WrapMode::Word);
    let mut scale = 1.0;
    for _ in 0..3 {
        let word = l.measure(gtk::Orientation::Horizontal, -1).0;
        if word <= room {
            break;
        }
        scale = f64::max(scale * room as f64 / word as f64 * 0.98, 0.65);
        let small = AttrList::new();
        small.insert(AttrFloat::new_scale(scale));
        l.set_attributes(Some(&small));
    }
    l.set_wrap_mode(WrapMode::WordChar);
    l.set_ellipsize(EllipsizeMode::End);
}

/// The title of a top bar keeps to the room that the bar's buttons leave ([fit_title]).
fn title_fits(title: &gtk::Label, bar: &adw::HeaderBar) {
    // (The bar's own padding, and the gaps between what stands in it.)
    fn beside(l: &gtk::Label, bar: &adw::HeaderBar) -> i32 {
        fn walk(w: &gtk::Widget, title: &gtk::Widget) -> i32 {
            if w == title || !w.is_visible() {
                return 0;
            }
            if w.is::<gtk::Button>() || w.is::<gtk::MenuButton>() {
                return w.measure(gtk::Orientation::Horizontal, -1).1 + 7;
            }
            let (mut sum, mut c) = (0, w.first_child());
            while let Some(x) = c {
                sum += walk(&x, title);
                c = x.next_sibling();
            }
            sum
        }
        walk(bar.upcast_ref(), l.upcast_ref()) + 52
    }
    let b = bar.downgrade();
    let again = move |l: &gtk::Label, width: i32| {
        if let Some(b) = b.upgrade().filter(|_| width > 0) {
            fit_title(l, width - beside(l, &b));
        }
    };
    let b2 = again.clone();
    crate::ui::fit::when_sized(title, move |l, width| again(l, width));
    title.connect_label_notify(move |l| {
        if l.is_mapped() {
            b2(l, l.root().map_or(0, |r| r.width()));
        }
    });
}

/// A sub screen's top bar (CtrlBackBar): a 44 square back button with a thin edge, then the title in
/// bold on the left with an optional mono subtitle under it, and actions on the right (pack_end).
#[derive(Clone)]
pub struct BackBar {
    pub hb: adw::HeaderBar,
    #[allow(dead_code)]
    pub back: gtk::Button,
    title: gtk::Label,
    pub subtitle: gtk::Label,
}

impl BackBar {
    /// [on_back]: None goes back a page (navigation.pop).
    pub fn new(title: &str, subtitle: Option<&str>, on_back: Option<Box<dyn Fn()>>) -> BackBar {
        let hb = adw::HeaderBar::builder().show_back_button(false).show_start_title_buttons(false).show_end_title_buttons(false).css_classes(["ctrl-backbar"]).build();
        hb.set_title_widget(Some(&gtk::Box::new(gtk::Orientation::Horizontal, 0)));
        let back = gtk::Button::builder().icon_name("go-previous-symbolic").tooltip_text(t("Back")).css_classes(["square-button"]).valign(gtk::Align::Center).build();
        match on_back {
            Some(f) => {
                back.connect_clicked(move |_| f());
            }
            None => {
                back.set_action_name(Some("navigation.pop"));
                auto_back(&hb, &back);
            }
        }
        hb.pack_start(&back);
        // A title that doesn't fit beside the buttons goes on in a second line (with large text a third) instead of being cut off.
        let lines = if gtk::Settings::default().is_some_and(|s| s.gtk_xft_dpi() > 98304) { 3 } else { 2 };
        let tl = gtk::Label::builder().xalign(0.0).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).natural_wrap_mode(gtk::NaturalWrapMode::None).lines(lines).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["back-title"]).build();
        let sl = gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["back-sub"]).build();
        let tb = vbox(0);
        tb.set_valign(gtk::Align::Center);
        tb.append(&tl);
        tb.append(&sl);
        hb.pack_start(&super::title_slot::Slot::around(&tb));
        title_fits(&tl, &hb);
        let me = BackBar { hb, back, title: tl, subtitle: sl };
        me.set_title(title);
        me.set_subtitle(subtitle.unwrap_or(""));
        me
    }

    pub fn set_title(&self, text: &str) {
        self.title.set_label(text);
        self.title.set_visible(!text.is_empty());
    }

    pub fn set_subtitle(&self, text: &str) {
        self.subtitle.set_label(text);
        self.subtitle.set_visible(!text.is_empty());
    }
}

/// A text view knows how tall its text is only once it has its width, and what it stands in doesn't ask again: after the
/// screen was turned, the last lines of a text were gone or had a gap below them. So it asks when its width changes.
pub fn follows_width(view: &gtk::TextView) {
    use gtk::prelude::*;
    let Some(a) = view.hadjustment() else { return };
    let (width, view) = (std::cell::Cell::new(0.0), view.downgrade());
    a.connect_page_size_notify(move |a| {
        let before = width.replace(a.page_size());
        if let (Some(v), true) = (view.upgrade(), before != a.page_size()) {
            // (After this layout.)
            v.add_tick_callback(|v, _| {
                v.queue_resize();
                gtk::glib::ControlFlow::Break
            });
        }
    });
}

/// A text view without a scroller of its own only knows its own lines: while you type past the edge, its page stays where it
/// is and you no longer see what you write. So after each change you make, the page follows the line with the cursor, if that
/// is out of sight or under the floating tab bar.
pub fn follows_cursor(view: &gtk::TextView) {
    use gtk::prelude::*;
    let (view, asked) = (view.downgrade(), std::rc::Rc::new(std::cell::Cell::new(false)));
    let Some(buffer) = view.upgrade().map(|v| v.buffer()) else { return };
    // (Typing, Enter, deleting and pasting; not a text the app puts in.)
    buffer.connect_end_user_action(move |_| {
        let Some(v) = view.upgrade().filter(|v| v.has_focus() && !asked.replace(true)) else { return };
        // The text, and with it the page, gets its new height in the frames after this.
        let (asked, height, frames) = (asked.clone(), std::cell::Cell::new(-1.0), std::cell::Cell::new(0));
        v.add_tick_callback(move |v, _| {
            frames.set(frames.get() + 1);
            let page = v.ancestor(gtk::ScrolledWindow::static_type()).and_downcast::<gtk::ScrolledWindow>();
            let upper = page.as_ref().map_or(0.0, |p| p.vadjustment().upper());
            if frames.get() < 3 || (height.replace(upper) != upper && frames.get() < 12) {
                return gtk::glib::ControlFlow::Continue;
            }
            asked.set(false);
            if let Some(page) = page {
                line_in_sight(v, &page);
            }
            gtk::glib::ControlFlow::Break
        });
    });
}

fn line_in_sight(v: &gtk::TextView, page: &gtk::ScrolledWindow) {
    use gtk::prelude::*;
    let line = v.cursor_locations(None).0;
    let (x, y) = v.buffer_to_window_coords(gtk::TextWindowType::Widget, line.x(), line.y());
    let at = |w: &gtk::Widget, x: i32, y: i32| v.compute_point(w, &gtk::graphene::Point::new(x as f32, y as f32));
    let Some(top) = at(page.upcast_ref(), x, y).map(|p| f64::from(p.y())) else { return };
    let (a, bottom) = (page.vadjustment(), top + f64::from(line.height()));
    let room = a.page_size();
    // The tab bar lies over the middle of the end of the page.
    let covered = || {
        let root = v.root()?.upcast::<gtk::Widget>();
        let p = at(&root, v.width() / 2, y + line.height() / 2)?;
        let on = root.pick(f64::from(p.x()), f64::from(p.y()), gtk::PickFlags::INSENSITIVE)?;
        Some(on != *v.upcast_ref::<gtk::Widget>() && !on.is_ancestor(v) && !v.is_ancestor(&on))
    };
    let by = if top < 0.0 {
        top - 8.0
    } else if bottom > room {
        bottom + 8.0 - room
    } else if top > room / 2.0 && covered().unwrap_or(false) {
        (bottom + 96.0 - room).clamp(0.0, top)
    } else {
        return;
    };
    a.set_value(a.value() + by);
}

/// A press on a row that is half in sight leaves the list where it is: else the row takes the focus, the list brings it
/// wholly into sight, and that move ends a long press, so letting go counts as a tap. (The row gets the focus when the
/// press has counted.) Once for each child; the item itself is made not selectable in the factory's setup.
pub fn press_keeps_place(child: &impl IsA<gtk::Widget>) {
    // Not before it is on the screen: while the list makes a new row nobody owns that row yet, and asking for it here
    // would take it over and destroy it again (a crash at every start).
    child.connect_map(|c| {
        if let Some(row) = c.parent() {
            row.set_focus_on_click(false);
        }
    });
}
