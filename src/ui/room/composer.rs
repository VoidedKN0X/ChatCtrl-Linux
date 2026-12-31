// SPDX-License-Identifier: GPL-3.0-only
//! The composer (Composer in RoomScreen.kt): text with @mentions, reply and edit modes, the
//! attach menu (photos and videos, files, stickers, GIF, poll, location), voice messages, the
//! draft kept for every chat, and typing notices.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use matrix_sdk::ruma::events::room::message::RoomMessageEventContentWithoutRelation;
use matrix_sdk::ruma::events::Mentions;
use matrix_sdk::ruma::{OwnedEventId, OwnedUserId};
use matrix_sdk::{ComposerDraft, ComposerDraftType};
use matrix_sdk_ui::timeline::{EventTimelineItem, TimelineEventItemId};

use super::message::plain_text;
use super::{edits, Ctx};
use crate::i18n::{f, t};
use crate::rt;
use crate::ui::{avatar, util, widgets::*};

#[derive(Clone)]
enum Mode {
    New,
    Reply(OwnedEventId),
    /// The message, and whether it's a caption (None: not known yet, an edit that comes back when the chat is opened).
    Edit(TimelineEventItemId, Option<bool>),
}

pub struct Composer {
    pub root: gtk::Box,
    ctx: std::rc::Weak<Ctx>,
    text: gtk::TextView,
    mode: RefCell<Mode>,
    mode_bar: gtk::Box,
    mode_title: gtk::Label,
    mode_text: gtk::Label,
    send: gtk::Button,
    input_row: gtk::Box,
    recording: gtk::Box,
    rec_time: gtk::Label,
    rec_level: gtk::LevelBar,
    recorder: RefCell<Option<super::voice::Recorder>>,
    /// The microphone is on its way.
    starting: Cell<bool>,
    mentions: RefCell<Vec<(String, OwnedUserId)>>,
    suggest: gtk::Popover,
    suggest_list: gtk::ListBox,
    typing_sent: Cell<i64>,
    /// It's being looked up whether the edit is one of a caption; Some(true): it was already sent off by you.
    asking: Cell<Option<bool>>,
    /// The draft is in the box, or there is none.
    ready: Cell<bool>,
}

impl Composer {
    pub fn new(ctx: &Rc<Ctx>) -> Rc<Self> {
        let root = vbox(4);
        root.add_css_class("composer-island");

        // Reply / edit bar.
        let mode_bar = hbox(8);
        mode_bar.add_css_class("mode-bar");
        mode_bar.set_visible(false);
        let mode_col = vbox(0);
        mode_col.set_hexpand(true);
        let mode_title = gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["caption", "accent", "heading"]).build();
        let mode_text = gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["caption", "dim-label"]).build();
        mode_col.append(&mode_title);
        mode_col.append(&mode_text);
        let mode_close = gtk::Button::builder().icon_name("window-close-symbolic").css_classes(["flat", "circular"]).tooltip_text(t("Cancel")).valign(gtk::Align::Center).build();
        mode_bar.append(&gtk::Image::from_icon_name("mail-reply-sender-symbolic"));
        mode_bar.append(&mode_col);
        mode_bar.append(&mode_close);
        root.append(&mode_bar);

        // Text, attach and send.
        let text = gtk::TextView::builder().wrap_mode(gtk::WrapMode::WordChar).accepts_tab(false).top_margin(14).bottom_margin(14).left_margin(4).right_margin(4).build();
        text.set_input_hints(gtk::InputHints::SPELLCHECK | gtk::InputHints::EMOJI | gtk::InputHints::UPPERCASE_SENTENCES);
        text.set_input_purpose(gtk::InputPurpose::FreeForm);
        let text_scroll = gtk::ScrolledWindow::builder().child(&text).propagate_natural_height(true).max_content_height(160).hexpand(true).hscrollbar_policy(gtk::PolicyType::Never).build();
        crate::ui::widgets::follows_width(&text);
        let placeholder = gtk::Label::builder().label(t("Message")).css_classes(["dim-label"]).xalign(0.0).can_target(false).margin_start(6).build();
        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&text_scroll));
        overlay.add_overlay(&placeholder);
        overlay.set_hexpand(true);
        overlay.add_css_class("composer-field");
        let attach = gtk::MenuButton::builder().icon_name("list-add-symbolic").css_classes(["flat", "circular", "attach-button"]).tooltip_text(t("Attach")).valign(gtk::Align::End).build();
        let send = gtk::Button::builder().icon_name("audio-input-microphone-symbolic").css_classes(["suggested-action", "circular", "send-button"]).valign(gtk::Align::End).tooltip_text(t("Record voice message")).build();
        let input_row = hbox(6);
        input_row.append(&attach);
        input_row.append(&overlay);
        input_row.append(&send);
        root.append(&input_row);

        // Recording island.
        let recording = hbox(8);
        recording.set_visible(false);
        let discard = gtk::Button::builder().icon_name("user-trash-symbolic").css_classes(["flat", "circular", "error"]).tooltip_text(t("Discard recording")).build();
        let rec_dot = gtk::Image::builder().icon_name("media-record-symbolic").css_classes(["error"]).build();
        let rec_time = gtk::Label::builder().label("0:00").css_classes(["numeric"]).build();
        let rec_level = gtk::LevelBar::builder().min_value(0.0).max_value(1.0).hexpand(true).valign(gtk::Align::Center).build();
        let rec_send = gtk::Button::builder().icon_name("paper-plane-symbolic").css_classes(["suggested-action", "circular"]).tooltip_text(t("Send voice message")).build();
        recording.append(&discard);
        recording.append(&rec_dot);
        recording.append(&rec_time);
        recording.append(&rec_level);
        recording.append(&rec_send);
        root.append(&recording);

        let suggest_list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).build();
        let suggest = gtk::Popover::builder().child(&suggest_list).autohide(false).has_arrow(false).position(gtk::PositionType::Top).build();
        suggest.set_parent(&overlay);

        let c = Rc::new(Self {
            root,
            ctx: Rc::downgrade(ctx),
            text: text.clone(),
            mode: RefCell::new(Mode::New),
            mode_bar,
            mode_title,
            mode_text,
            send: send.clone(),
            input_row,
            recording,
            rec_time,
            rec_level,
            recorder: RefCell::new(None),
            starting: Cell::new(false),
            mentions: RefCell::new(Vec::new()),
            suggest,
            suggest_list,
            typing_sent: Cell::new(0),
            asking: Cell::new(None),
            ready: Cell::new(false),
        });

        // Attach menu.
        attach.set_popover(Some(&c.attach_menu()));
        {
            let c2 = c.clone();
            mode_close.connect_clicked(move |_| c2.clear_mode(true));
        }
        {
            // Weak: the composer holds the text view and its buffer (a strong one kept every
            // closed chat's composer alive).
            let (c2, placeholder) = (Rc::downgrade(&c), placeholder.downgrade());
            text.buffer().connect_changed(move |b| {
                let empty = b.char_count() == 0;
                if let Some(p) = placeholder.upgrade() {
                    p.set_visible(empty);
                }
                let Some(c2) = c2.upgrade() else { return };
                c2.update_send_icon();
                c2.typing(!empty);
                c2.check_mention();
                // Something may have been refused while you wrote.
                if empty {
                    c2.take_back();
                }
            });
        }
        {
            let c2 = c.clone();
            send.connect_clicked(move |_| {
                if c2.current_text().trim().is_empty() && matches!(*c2.mode.borrow(), Mode::New | Mode::Reply(_)) {
                    c2.start_recording();
                } else {
                    c2.send();
                }
            });
        }
        {
            let c2 = c.clone();
            discard.connect_clicked(move |_| c2.stop_recording(false));
            let c3 = c.clone();
            rec_send.connect_clicked(move |_| c3.stop_recording(true));
        }
        // Enter sends (when chosen) or adds a line; Ctrl+Enter always sends.
        let keys = gtk::EventControllerKey::new();
        {
            let c2 = c.clone();
            keys.connect_key_pressed(move |_, key, _, mods| {
                if key == gdk::Key::Return || key == gdk::Key::KP_Enter {
                    let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
                    let shift = mods.contains(gdk::ModifierType::SHIFT_MASK);
                    if ctrl || (crate::data::prefs::load().send_on_enter && !shift) {
                        c2.send();
                        return glib::Propagation::Stop;
                    }
                }
                if key == gdk::Key::Escape && c2.suggest.is_visible() {
                    c2.suggest.popdown();
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
        }
        text.add_controller(keys);
        {
            // Also when something was refused while another page was on top.
            let c2 = Rc::downgrade(&c);
            c.root.connect_map(move |_| {
                if let Some(c) = c2.upgrade() {
                    c.take_back();
                }
            });
        }
        c.load_draft();
        c
    }

    fn ctx(&self) -> Option<Rc<Ctx>> {
        self.ctx.upgrade()
    }

    fn current_text(&self) -> String {
        let b = self.text.buffer();
        b.text(&b.start_iter(), &b.end_iter(), false).to_string()
    }

    fn update_send_icon(&self) {
        let empty = self.current_text().trim().is_empty() && matches!(*self.mode.borrow(), Mode::New | Mode::Reply(_));
        self.send.set_icon_name(if empty { "audio-input-microphone-symbolic" } else { "paper-plane-symbolic" });
        self.send.set_tooltip_text(Some(if empty { t("Record voice message") } else { t("Send") }));
    }

    pub fn set_text(&self, text: &str) {
        self.text.buffer().set_text(text);
    }

    pub fn focus(&self) {
        self.text.grab_focus();
    }

    /// Typing notices, at most every 4 seconds, when "Show when I'm typing" is on.
    fn typing(&self, typing: bool) {
        if !crate::data::prefs::load().send_typing {
            return;
        }
        let Some(ctx) = self.ctx() else { return };
        let now = glib::monotonic_time() / 1_000_000;
        if typing && now - self.typing_sent.get() < 4 {
            return;
        }
        self.typing_sent.set(if typing { now } else { 0 });
        let room = ctx.room.clone();
        rt::rt().spawn(async move {
            let _ = room.typing_notice(typing).await;
        });
    }

    fn show_mode(&self, title: &str, text: &str, icon: &str) {
        self.mode_title.set_label(title);
        self.mode_text.set_label(&text.replace('\n', " "));
        if let Some(img) = self.mode_bar.first_child().and_downcast::<gtk::Image>() {
            img.set_icon_name(Some(icon));
        }
        self.mode_bar.set_visible(true);
    }

    pub fn reply_to(&self, ev: &EventTimelineItem, who: &str) {
        let Some(id) = ev.event_id().map(|e| e.to_owned()) else { return };
        self.mode.replace(Mode::Reply(id));
        self.show_mode(&f("Replying to {name}", &[("name", &who)]), &plain_text(ev), "mail-reply-sender-symbolic");
        self.update_send_icon();
        self.focus();
    }

    pub fn edit(&self, ev: &EventTimelineItem) {
        if !ev.content().is_message() {
            return;
        }
        let (text, caption) = ev.content().as_message().and_then(|m| edits::caption(m.msgtype())).map_or_else(|| (plain_text(ev), false), |c| (c, true));
        self.mode.replace(Mode::Edit(ev.identifier(), Some(caption)));
        self.show_mode(if caption { t("Edit caption") } else { t("Editing") }, &plain_text(ev), "document-edit-symbolic");
        self.text.buffer().set_text(&text);
        self.update_send_icon();
        self.focus();
    }

    fn clear_mode(&self, clear_text: bool) {
        let was_edit = matches!(*self.mode.borrow(), Mode::Edit(..));
        self.mode.replace(Mode::New);
        self.mode_bar.set_visible(false);
        if clear_text || was_edit {
            self.text.buffer().set_text("");
        }
        self.update_send_icon();
    }

    /// The reply target, for attachments and stickers sent while replying.
    pub fn take_reply(&self) -> Option<OwnedEventId> {
        let r = match &*self.mode.borrow() {
            Mode::Reply(id) => Some(id.clone()),
            _ => None,
        };
        if r.is_some() {
            self.clear_mode(false);
        }
        r
    }

    pub fn replying(&self) -> bool {
        matches!(*self.mode.borrow(), Mode::Reply(_))
    }

    /// Message text with @mentions turned into links (markdown), and who is mentioned.
    fn with_mentions(&self, body: &str) -> (String, Vec<OwnedUserId>) {
        let mut out = body.to_string();
        let mut ids = Vec::new();
        for (name, id) in self.mentions.borrow().iter() {
            if out.contains(name.as_str()) {
                let link = format!("[{}](https://matrix.to/#/{})", name.replace('[', "\\[").replace(']', "\\]"), id);
                out = out.replacen(name.as_str(), &link, 1);
                ids.push(id.clone());
            }
        }
        (out, ids)
    }

    pub fn send(&self) {
        let Some(ctx) = self.ctx() else { return };
        let body = self.current_text();
        if body.trim().is_empty() {
            return;
        }
        let Some(tl) = ctx.timeline() else { return };
        // Easter egg, as in Element: /shrug and /tableflip put their face in front of the message.
        let (body, egg_face) = {
            let (text, flip) = crate::ui::egg::expand(body.trim());
            let face = text != body.trim();
            if flip {
                crate::ui::egg::confetti(&ctx.win);
            }
            (text, face)
        };
        if body.is_empty() {
            return;
        }
        let mode = self.mode.borrow().clone();
        if matches!(mode, Mode::Edit(_, None)) {
            // The words stay in the box until it's known what they are.
            return self.look_up(true);
        }
        let (md, ids) = self.with_mentions(body.trim());
        self.clear_mode(true);
        if matches!(mode, Mode::Edit(..)) {
            ctx.sending_on();
        } else {
            ctx.sending_new();
        }
        self.text.buffer().set_text("");
        self.mentions.borrow_mut().clear();
        self.typing(false);
        let room = ctx.room.clone();
        let thread = ctx.thread.clone();
        rt::rt().spawn(async move {
            let _ = room.clear_composer_draft(thread.as_deref()).await;
        });
        let (w, back, words) = (ctx.win.clone(), mode.clone(), body.trim().to_string());
        let me = ctx.composer.borrow().as_ref().map(Rc::downgrade).unwrap_or_default();
        rt::spawn_local(async move {
            let res = rt::run(async move {
                let mut content = if egg_face { RoomMessageEventContentWithoutRelation::text_plain(&md) } else { RoomMessageEventContentWithoutRelation::text_markdown(&md) };
                if !ids.is_empty() {
                    content = content.add_mentions(Mentions::with_user_ids(ids));
                }
                match mode {
                    Mode::Reply(id) => tl.send_reply(content, id).await.map(|_| ()),
                    Mode::Edit(id, caption) => return edits::send(&tl, &id, caption == Some(true), &md, content).await,
                    Mode::New => tl.send(content.with_relation(None).into()).await.map(|_| ()),
                }
                .map_err(anyhow::Error::from)
            })
            .await;
            match (res, back) {
                (Err(_), Mode::Edit(id, caption)) => {
                    w.toast(t("Not sent"));
                    if let Some(me) = me.upgrade().filter(|me| me.free()) {
                        me.edit_again(id, caption, &words);
                    }
                }
                (Err(e), _) => w.toast(&util::humanize(&e)),
                _ => {}
            }
        });
    }

    /// Nothing is being written, nor answered or edited.
    fn free(&self) -> bool {
        matches!(*self.mode.borrow(), Mode::New) && self.current_text().is_empty()
    }

    fn edit_again(&self, id: TimelineEventItemId, caption: Option<bool>, words: &str) {
        self.mode.replace(Mode::Edit(id, caption));
        self.show_mode(if caption == Some(true) { t("Edit caption") } else { t("Editing") }, "", "document-edit-symbolic");
        self.text.buffer().set_text(words);
        self.update_send_icon();
    }

    /// Looks up whether the edit in the box is one of a caption, and sends it then if you asked for that.
    fn look_up(&self, send: bool) {
        if let Some(asked) = self.asking.get() {
            self.asking.set(Some(asked || send));
            return;
        }
        let (Some(ctx), Mode::Edit(TimelineEventItemId::EventId(id), None)) = (self.ctx(), self.mode.borrow().clone()) else { return };
        let Some(me) = ctx.composer.borrow().as_ref().map(Rc::downgrade) else { return };
        self.asking.set(Some(send));
        let (room, w, of) = (ctx.room.clone(), ctx.win.clone(), id.clone());
        drop(ctx);
        rt::spawn_local(async move {
            let caption = rt::run(edits::is_caption(room, of)).await;
            let Some(me) = me.upgrade() else { return };
            let send = me.asking.take() == Some(true);
            // (Another edit was begun, or this one was given up.)
            if !matches!(&*me.mode.borrow(), Mode::Edit(TimelineEventItemId::EventId(now), None) if *now == id) {
                return;
            }
            let Some(caption) = caption else {
                if send {
                    w.toast(t("Not sent"));
                }
                return;
            };
            me.mode.replace(Mode::Edit(TimelineEventItemId::EventId(id), Some(caption)));
            if caption {
                me.mode_title.set_label(t("Edit caption"));
            }
            if send {
                me.send();
            }
        });
    }

    /// What the server refused is taken out of the chat's queue, and an edit comes back to the box once that is free. Only on
    /// the page in sight: the queue is the chat's, and its page and that of a thread both hear of it.
    pub fn take_back(self: &Rc<Self>) {
        let Some(ctx) = self.ctx().filter(|_| self.ready.get() && self.root.is_mapped()) else { return };
        let (room, w, me, free) = (ctx.room.clone(), ctx.win.clone(), Rc::downgrade(self), self.free());
        drop(ctx);
        rt::spawn_local(async move {
            let (some, edit) = rt::run(edits::take_refused(room, free)).await;
            if some {
                w.toast(t("Not sent"));
            }
            if let (Some(e), Some(me)) = (edit, me.upgrade().filter(|me| me.free())) {
                me.edit_again(TimelineEventItemId::EventId(e.id), Some(e.caption), &e.words);
            }
        });
    }

    // ---- drafts

    pub fn save_draft(&self) {
        let Some(ctx) = self.ctx() else { return };
        let text = self.current_text();
        let room = ctx.room.clone();
        let thread = ctx.thread.clone();
        let draft_type = match &*self.mode.borrow() {
            Mode::New => ComposerDraftType::NewMessage,
            Mode::Reply(id) => ComposerDraftType::Reply { event_id: id.clone() },
            Mode::Edit(id, _) => match id {
                TimelineEventItemId::EventId(e) => ComposerDraftType::Edit { event_id: e.clone() },
                _ => ComposerDraftType::NewMessage,
            },
        };
        self.typing(false);
        rt::rt().spawn(async move {
            if text.trim().is_empty() {
                let _ = room.clear_composer_draft(thread.as_deref()).await;
            } else {
                let draft = ComposerDraft { plain_text: text, html_text: None, draft_type, attachments: vec![] };
                let _ = room.save_composer_draft(draft, thread.as_deref()).await;
            }
        });
    }

    fn load_draft(self: &Rc<Self>) {
        let Some(ctx) = self.ctx() else { return };
        let room = ctx.room.clone();
        let thread = ctx.thread.clone();
        let me = self.clone();
        rt::spawn_local(async move {
            let draft = rt::run(async move { room.load_composer_draft(thread.as_deref()).await.ok().flatten() }).await;
            me.ready.set(true);
            let Some(d) = draft.filter(|_| me.current_text().is_empty()) else { return me.take_back() };
            me.text.buffer().set_text(&d.plain_text);
            match d.draft_type {
                ComposerDraftType::Reply { event_id } => {
                    me.mode.replace(Mode::Reply(event_id));
                    me.show_mode(t("Reply"), "", "mail-reply-sender-symbolic");
                }
                ComposerDraftType::Edit { event_id } => {
                    me.mode.replace(Mode::Edit(TimelineEventItemId::EventId(event_id), None));
                    me.show_mode(t("Editing"), "", "document-edit-symbolic");
                    me.look_up(false);
                }
                ComposerDraftType::NewMessage => {}
            }
            me.update_send_icon();
            me.take_back();
        });
    }

    // ---- @mentions

    fn check_mention(self: &Rc<Self>) {
        let Some(ctx) = self.ctx() else { return };
        let buf = self.text.buffer();
        let cursor = buf.iter_at_offset(buf.cursor_position());
        let line_start = {
            let mut i = cursor;
            i.set_line_offset(0);
            i
        };
        let before = buf.text(&line_start, &cursor, false).to_string();
        let Some(at) = before.rfind('@') else {
            self.suggest.popdown();
            return;
        };
        let q = &before[at + 1..];
        if q.contains(' ') || q.is_empty() || (at > 0 && !before[..at].ends_with(' ')) {
            self.suggest.popdown();
            return;
        }
        let ql = q.to_lowercase();
        let mut found: Vec<(OwnedUserId, super::Member)> = ctx
            .members
            .borrow()
            .iter()
            .filter(|(id, m)| m.name.to_lowercase().contains(&ql) || id.as_str().to_lowercase().contains(&ql))
            .filter(|(id, _)| Some(*id) != ctx.me().as_ref())
            .map(|(id, m)| (id.clone(), m.clone()))
            .take(5)
            .collect();
        found.sort_by(|a, b| a.1.name.cmp(&b.1.name));
        clear_list(&self.suggest_list);
        if found.is_empty() {
            self.suggest.popdown();
            return;
        }
        let chars_q = q.chars().count() as i32 + 1;
        for (id, m) in found {
            let row = adw::ActionRow::builder().title(glib::markup_escape_text(&m.name)).subtitle(id.as_str()).activatable(true).build();
            let av = adw::Avatar::new(28, Some(&m.name), true);
            avatar::set(&av, &ctx.session.client, m.avatar.clone());
            row.add_prefix(&av);
            let me = self.clone();
            row.connect_activated(move |_| {
                let buf = me.text.buffer();
                let mut end = buf.iter_at_offset(buf.cursor_position());
                let mut start = end;
                start.backward_chars(chars_q);
                buf.delete(&mut start, &mut end);
                buf.insert(&mut start, &format!("{} ", m.name));
                me.mentions.borrow_mut().push((m.name.clone(), id.clone()));
                me.suggest.popdown();
                me.text.grab_focus();
            });
            self.suggest_list.append(&row);
        }
        self.suggest.popup();
    }

    // ---- attach menu

    fn attach_menu(self: &Rc<Self>) -> gtk::Popover {
        let col = vbox(2);
        let pop = gtk::Popover::new();
        let item = |label: &str, icon: &str, on: Box<dyn Fn()>| {
            let row = hbox(12);
            row.append(&gtk::Image::from_icon_name(icon));
            row.append(&gtk::Label::new(Some(label)));
            let b = gtk::Button::builder().child(&row).css_classes(["flat"]).build();
            let pop = pop.clone();
            b.connect_clicked(move |_| {
                pop.popdown();
                on();
            });
            col.append(&b);
        };
        let me = self.clone();
        item(t("Photo or video"), "image-x-generic-symbolic", Box::new(move || me.pick_files(true, false)));
        let me = self.clone();
        item(t("File"), "mail-attachment-symbolic", Box::new(move || me.pick_files(false, false)));
        let me = self.clone();
        item(t("Stickers"), "face-smile-symbolic", Box::new(move || {
            if let Some(ctx) = me.ctx() {
                super::stickers::open(&ctx);
            }
        }));
        let me = self.clone();
        item(t("GIF"), "image-x-generic-symbolic", Box::new(move || me.pick_files(false, true)));
        if self.ctx().is_some_and(|c| c.thread.is_none()) {
            let me = self.clone();
            item(t("Poll"), "view-list-bullet-symbolic", Box::new(move || {
                if let Some(ctx) = me.ctx() {
                    super::poll::create(&ctx);
                }
            }));
            let me = self.clone();
            item(t("Location"), "mark-location-symbolic", Box::new(move || {
                if let Some(ctx) = me.ctx() {
                    crate::ui::location::pick(&ctx);
                }
            }));
        }
        crate::ui::menus::fill(&pop, &col);
        pop
    }

    fn pick_files(self: &Rc<Self>, media_only: bool, gif: bool) {
        let Some(ctx) = self.ctx() else { return };
        let dialog = gtk::FileDialog::builder().modal(true).build();
        let filters = gio::ListStore::new::<gtk::FileFilter>();
        let filter = gtk::FileFilter::new();
        if gif {
            filter.set_name(Some(t("GIF")));
            filter.add_mime_type("image/gif");
            filters.append(&filter);
        } else if media_only {
            filter.set_name(Some(t("Photo or video")));
            filter.add_mime_type("image/*");
            filter.add_mime_type("video/*");
            filters.append(&filter);
        }
        if filters.n_items() > 0 {
            dialog.set_filters(Some(&filters));
        }
        if media_only {
            if let Some(pics) = glib::user_special_dir(glib::UserDirectory::Pictures) {
                dialog.set_initial_folder(Some(&gio::File::for_path(pics)));
            }
        }
        crate::data::away::expect_return();
        let me = self.clone();
        dialog.open_multiple(Some(ctx.win.widget()), gio::Cancellable::NONE, move |r| {
            let Ok(files) = r else { return };
            let paths: Vec<std::path::PathBuf> = files.iter::<gio::File>().flatten().filter_map(|f| f.path()).collect();
            if let Some(ctx) = me.ctx() {
                super::attach::stage(&ctx, paths);
            }
        });
    }

    // ---- voice messages

    fn start_recording(self: &Rc<Self>) {
        if self.starting.replace(true) {
            return;
        }
        let me = self.clone();
        rt::spawn_local(async move {
            let rec = super::voice::Recorder::start().await;
            me.starting.set(false);
            match rec {
                // (The room or the window was closed meanwhile.)
                Ok(rec) if me.gone() => rec.cancel().await,
                Ok(rec) => me.is_recording(rec),
                Err(e) => {
                    if let Some(ctx) = me.ctx() {
                        ctx.toast(&format!("{}: {e}", t("Couldn't start the microphone")));
                    }
                }
            }
        });
    }

    /// The room was closed, or the window (which is only hidden while the app keeps running for notifications).
    fn gone(&self) -> bool {
        self.recording.root().is_none_or(|w| !w.is_visible())
    }

    fn is_recording(self: &Rc<Self>, rec: super::voice::Recorder) {
        self.recorder.replace(Some(rec));
        self.input_row.set_visible(false);
        self.recording.set_visible(true);
        let me = self.clone();
        glib::timeout_add_local(std::time::Duration::from_millis(100), move || {
            // The room or the window was closed, or the app locked: nobody can stop it any more.
            let locked = crate::data::lock::is_locked();
            if locked || me.gone() {
                if locked && me.recorder.borrow().is_some() {
                    super::voice::dropped(true);
                }
                me.stop_recording(false);
                return glib::ControlFlow::Break;
            }
            let r = me.recorder.borrow();
            let Some(rec) = r.as_ref() else { return glib::ControlFlow::Break };
            me.rec_time.set_label(&crate::ui::media::duration(rec.elapsed_ms()));
            me.rec_level.set_value(rec.level() as f64);
            glib::ControlFlow::Continue
        });
    }

    fn stop_recording(&self, send: bool) {
        self.input_row.set_visible(true);
        self.recording.set_visible(false);
        let Some(rec) = self.recorder.borrow_mut().take() else { return };
        let Some(ctx) = self.ctx().filter(|_| send) else {
            rt::spawn_local(rec.cancel());
            return;
        };
        // (The sound service was there, but no sound ever came: no microphone, or another app keeps it.)
        if rec.elapsed_ms() >= 800 && rec.is_empty() {
            rt::spawn_local(rec.cancel());
            ctx.toast(&format!("{}: {}", t("Couldn't start the microphone"), t("Another app may be using it.")));
            return;
        }
        if rec.elapsed_ms() < 800 {
            rt::spawn_local(rec.cancel());
            ctx.toast(t("Too short — hold on a little longer"));
            return;
        }
        let reply = self.take_reply();
        rt::spawn_local(async move {
            if let Some(clip) = rec.stop().await {
                super::attach::send_voice(&ctx, clip, reply);
            }
        });
    }
}

fn clear_list(l: &gtk::ListBox) {
    while let Some(c) = l.first_child() {
        l.remove(&c);
    }
}
