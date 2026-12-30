// SPDX-License-Identifier: GPL-3.0-only
//! Polls (PollView and PollDialog in the Android app): vote with a tap, see the results while
//! voting (or when it ends, for an undisclosed poll), and create one.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use matrix_sdk::ruma::events::poll::start::PollKind;
use matrix_sdk::ruma::events::poll::unstable_response::UnstablePollResponseEventContent;
use matrix_sdk::ruma::events::poll::unstable_start::{NewUnstablePollStartEventContent, UnstablePollAnswer, UnstablePollAnswers, UnstablePollStartContentBlock};
use matrix_sdk::ruma::events::AnyMessageLikeEventContent;
use matrix_sdk_ui::timeline::{EventTimelineItem, PollState};

use super::Ctx;
use crate::i18n::{f, plural, t};
use crate::rt;
use crate::ui::{util, widgets::*};

pub fn view(ctx: &Rc<Ctx>, ev: &EventTimelineItem, p: &PollState) -> gtk::Widget {
    let r = p.results();
    let b = vbox(6);
    b.add_css_class("poll");
    b.append(&gtk::Label::builder().label(format!("📊 {}", r.question)).wrap(true).xalign(0.0).css_classes(["heading"]).build());
    let me = ctx.me();
    let ended = r.end_time.is_some();
    let disclosed = matches!(r.kind, PollKind::Disclosed);
    let total: usize = r.votes.values().map(|v| v.len()).sum();
    let voted = me.as_ref().is_some_and(|me| r.votes.values().any(|v| v.contains(me)));
    let show = ended || (disclosed && voted);
    let max_votes = r.votes.values().map(|v| v.len()).max().unwrap_or(0);
    for a in &r.answers {
        let count = r.votes.get(&a.id).map(|v| v.len()).unwrap_or(0);
        let mine = me.as_ref().is_some_and(|me| r.votes.get(&a.id).is_some_and(|v| v.contains(me)));
        let row = vbox(2);
        let top = hbox(6);
        let check = gtk::Image::from_icon_name(if mine { "object-select-symbolic" } else { "radio-symbolic" });
        if !mine {
            check.set_opacity(0.4);
        }
        top.append(&check);
        let l = gtk::Label::builder().label(&a.text).wrap(true).xalign(0.0).hexpand(true).build();
        if ended && count == max_votes && count > 0 {
            l.add_css_class("heading");
        }
        top.append(&l);
        if show {
            top.append(&gtk::Label::builder().label(count.to_string()).css_classes(["caption", "numeric"]).build());
        }
        row.append(&top);
        if show {
            let bar = gtk::ProgressBar::builder().fraction(if total > 0 { count as f64 / total as f64 } else { 0.0 }).build();
            bar.add_css_class("poll-bar");
            row.append(&bar);
        }
        let btn = gtk::Button::builder().child(&row).css_classes(["flat", "poll-answer"]).sensitive(!ended).build();
        if let Some(start) = ev.event_id().map(|e| e.to_owned()) {
            let (c, id) = (ctx.clone(), a.id.clone());
            btn.connect_clicked(move |_| {
                let Some(tl) = c.timeline() else { return };
                c.sending_on();
                let content = UnstablePollResponseEventContent::new(vec![id.clone()], start.clone());
                let c2 = c.clone();
                rt::spawn_local(async move {
                    if let Err(e) = rt::run(async move { tl.send(AnyMessageLikeEventContent::UnstablePollResponse(content)).await }).await {
                        c2.toast(&util::humanize(&e.into()));
                    }
                });
            });
        }
        b.append(&btn);
    }
    let footer = if ended {
        plural(total as i64, "Final results · {n} vote", "Final results · {n} votes", &[])
    } else if !disclosed {
        t("Results will show when the poll ends").to_string()
    } else if voted {
        plural(total as i64, "{n} vote", "{n} votes", &[])
    } else {
        t("Tap an answer to vote").to_string()
    };
    b.append(&gtk::Label::builder().label(footer).xalign(0.0).css_classes(["caption", "dim-label"]).build());
    b.upcast()
}

/// "Create poll": a question, 2 to 20 options, and whether results show while voting.
pub fn create(ctx: &Rc<Ctx>) {
    let col = vbox(10);
    col.set_margin_start(12);
    col.set_margin_end(12);
    col.set_margin_bottom(18);
    let question = gtk::Entry::builder().placeholder_text(t("Question")).build();
    crate::ui::hint::fits(&question);
    col.append(&question);
    let options_box = vbox(6);
    col.append(&options_box);
    let entries: Rc<RefCell<Vec<gtk::Entry>>> = Default::default();
    let add_option = {
        let (options_box, entries) = (options_box.clone(), entries.clone());
        Rc::new(move || {
            let n = entries.borrow().len() + 1;
            let e = gtk::Entry::builder().placeholder_text(f("Option {n}", &[("n", &n)])).build();
            crate::ui::hint::fits(&e);
            options_box.append(&e);
            entries.borrow_mut().push(e);
        })
    };
    add_option();
    add_option();
    let add_b = {
        let (add_option, entries) = (add_option.clone(), entries.clone());
        flat(t("Add option"), move |b| {
            add_option();
            if entries.borrow().len() >= 20 {
                b.set_visible(false);
            }
        })
    };
    add_b.set_halign(gtk::Align::Start);
    col.append(&add_b);
    let disclosed = adw::SwitchRow::builder().title(t("Show results while voting")).active(true).build();
    let lb = gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).build();
    lb.append(&disclosed);
    col.append(&lb);
    let create = gtk::Button::builder().label(t("Create")).css_classes(["suggested-action", "pill"]).halign(gtk::Align::Center).sensitive(false).build();
    col.append(&create);
    let valid = {
        let (question, entries, create) = (question.clone(), entries.clone(), create.clone());
        Rc::new(move || {
            let n = entries.borrow().iter().filter(|e| !e.text().trim().is_empty()).count();
            create.set_sensitive(!question.text().trim().is_empty() && n >= 2);
        })
    };
    {
        let v = valid.clone();
        question.connect_changed(move |_| v());
    }
    // Watch every option field, also ones added later.
    {
        let v = valid.clone();
        options_box.connect_notify_local(None, move |_, _| v());
        let (entries, v) = (entries.clone(), valid.clone());
        gtk::glib::timeout_add_local(std::time::Duration::from_millis(300), move || {
            v();
            if entries.borrow().first().is_some_and(|e| e.root().is_none()) {
                return gtk::glib::ControlFlow::Break;
            }
            gtk::glib::ControlFlow::Continue
        });
    }
    let d = sheet(ctx.win.widget(), t("Create poll"), &col);
    let ctx2 = ctx.clone();
    create.connect_clicked(move |_| {
        let q = question.text().trim().to_string();
        let answers: Vec<UnstablePollAnswer> = entries
            .borrow()
            .iter()
            .map(|e| e.text().trim().to_string())
            .filter(|s| !s.is_empty())
            .enumerate()
            .map(|(i, s)| UnstablePollAnswer::new(format!("option-{i}"), s))
            .collect();
        let Ok(answers) = UnstablePollAnswers::try_from(answers) else { return };
        let mut block = UnstablePollStartContentBlock::new(q.clone(), answers);
        block.kind = if disclosed.is_active() { PollKind::Disclosed } else { PollKind::Undisclosed };
        let content = NewUnstablePollStartEventContent::plain_text(q, block);
        d.close();
        let Some(tl) = ctx2.timeline() else { return };
        ctx2.sending_new();
        let c = ctx2.clone();
        rt::spawn_local(async move {
            if let Err(e) = rt::run(async move { tl.send(AnyMessageLikeEventContent::UnstablePollStart(content.into())).await }).await {
                c.toast(&util::humanize(&e.into()));
            }
        });
    });
}
