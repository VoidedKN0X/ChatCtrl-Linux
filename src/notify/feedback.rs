// SPDX-License-Identifier: GPL-3.0-only
//! Signals through feedbackd, the phone's service for vibration and event sounds: an alarm, an incoming call, "find
//! my phone". A signal lasts until its [Signal] is ended or dropped, or its time is up. feedbackd also ends it when
//! the app is gone from the bus.

use std::cell::Cell;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gio, glib};

const NAME: &str = "org.sigxcpu.Feedback";
const PATH: &str = "/org/sigxcpu/Feedback";

/// Once, for as long as the phone's sound or vibration for the event takes ([args]' `seconds`).
#[allow(dead_code)]
pub const ONCE: i32 = -1;

/// What TriggerFeedback takes: the app, the event, hints ("profile", "important"), and for how many seconds it's
/// repeated ([ONCE]: not). feedbackd refuses any other types, so this is the only place that puts them together.
pub fn args(app_id: &str, event: &str, hints: &[(&str, glib::Variant)], seconds: i32) -> glib::Variant {
    let dict = glib::VariantDict::new(None);
    for (k, v) in hints {
        dict.insert_value(k, v);
    }
    // (The dictionary itself: `dict.end()` is a Variant already, which would become a "v" in here.)
    (app_id, event, dict, seconds).to_variant()
}

pub struct Signal(Rc<State>);

#[derive(Default)]
struct State {
    id: Cell<u32>,
    ended: Cell<bool>,
}

impl Signal {
    /// Starts it; `seconds` is the longest it lasts. Nothing waits for feedbackd.
    pub fn start(app_id: &str, event: &str, hints: &[(&str, glib::Variant)], seconds: i32) -> Signal {
        let state = Rc::new(State::default());
        let (s, a) = (state.clone(), args(app_id, event, hints, seconds));
        gio::bus_get(gio::BusType::Session, gio::Cancellable::NONE, move |bus| {
            let Ok(bus) = bus else { return };
            if s.ended.get() {
                return;
            }
            let b = bus.clone();
            bus.call(Some(NAME), PATH, NAME, "TriggerFeedback", Some(&a), None, gio::DBusCallFlags::NONE, 5000, gio::Cancellable::NONE, move |r| match r.map(|v| v.get::<(u32,)>()) {
                // Ended before the answer was there.
                Ok(Some((id,))) if s.ended.get() => end(&b, id),
                Ok(Some((id,))) => s.id.set(id),
                Ok(None) => {}
                Err(e) => eprintln!("feedbackd: {}", e.message()),
            });
        });
        Signal(state)
    }
}

/// The same as [Signal]'s end.
impl Drop for Signal {
    fn drop(&mut self) {
        self.0.ended.set(true);
        let id = self.0.id.take();
        if id != 0 {
            gio::bus_get(gio::BusType::Session, gio::Cancellable::NONE, move |bus| {
                if let Ok(bus) = bus {
                    end(&bus, id);
                }
            });
        }
    }
}

fn end(bus: &gio::DBusConnection, id: u32) {
    bus.call(Some(NAME), PATH, NAME, "EndFeedback", Some(&(id,).to_variant()), None, gio::DBusCallFlags::NONE, 5000, gio::Cancellable::NONE, |_| {});
}

#[cfg(test)]
#[test]
fn feedbackd_takes_these_types() {
    for hints in [&[][..], &[("profile", "quiet".to_variant()), ("important", true.to_variant())][..]] {
        let v = args("com.example.App", "phone-incoming-call", hints, 60);
        assert_eq!(v.type_().as_str(), "(ssa{sv}i)");
        let d = glib::VariantDict::new(Some(&v.child_value(2)));
        assert_eq!(d.lookup::<bool>("important").unwrap(), (!hints.is_empty()).then_some(true));
        assert_eq!(v.child_value(3).get::<i32>(), Some(60));
    }
}
