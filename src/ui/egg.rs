// SPDX-License-Identifier: GPL-3.0-only
//! The easter egg (EasterEgg.kt, 2.12): /shrug and /tableflip, as in Element, put their face in front
//! of the message; /tableflip also throws confetti over the whole window for 2.8 s, with a haptic.

use adw::prelude::*;

use crate::ui::window::Window;

const SHRUG: &str = "¯\\_(ツ)_/¯";
const TABLEFLIP: &str = "(╯°□°)╯︵ ┻━┻";

/// What to send for [raw] (already trimmed): the text, and whether it was /tableflip. A face is sent
/// as plain text, so the shrug's backslash and underscores aren't read as Markdown.
pub fn expand(raw: &str) -> (String, bool) {
    let cmd = |name: &str| raw == name || raw.starts_with(&format!("{name} "));
    if cmd("/shrug") {
        (format!("{SHRUG} {}", raw["/shrug".len()..].trim()).trim().to_string(), false)
    } else if cmd("/tableflip") {
        (format!("{TABLEFLIP} {}", raw["/tableflip".len()..].trim()).trim().to_string(), true)
    } else {
        (raw.to_string(), false)
    }
}

struct Bit {
    vx: f64,
    vy: f64,
    color: crate::theme::Rgb,
    spin: f64,
    turn: f64,
    size: f64,
}

/// Confetti (EggKind.Confetti): 90 bits thrown up from 38% of the height, falling under gravity, in the
/// accent, a lighter tint, gold, white and coral.
pub fn confetti(win: &Window) {
    crate::ui::util::haptic(crate::haptic::FIRM);
    let pal = crate::theme::palette();
    let colors = [pal.accent, pal.accent.lerp(crate::theme::Rgb(1.0, 1.0, 1.0), 0.45), crate::theme::Rgb(1.0, 0.835, 0.31), crate::theme::Rgb(1.0, 1.0, 1.0), crate::theme::Rgb(1.0, 0.54, 0.5)];
    let mut seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1) | 1;
    let mut rnd = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 11) as f64 / (1u64 << 53) as f64
    };
    // Compose draws in pixels; GTK in logical pixels, so the speeds are scaled to the phone's 2.5x density.
    let k = 1.0 / 2.5;
    let bits: Vec<Bit> = (0..90)
        .map(|_| {
            let a = -std::f64::consts::FRAC_PI_2 + (rnd() - 0.5) * 2.2;
            let v = (900.0 + rnd() * 900.0) * k;
            Bit { vx: a.cos() * v, vy: a.sin() * v, color: colors[(rnd() * colors.len() as f64) as usize % colors.len()], spin: rnd() * 360.0, turn: (rnd() - 0.5) * 720.0, size: (6.0 + rnd() * 8.0) * k * 1.6 }
        })
        .collect();
    let area = gtk::DrawingArea::builder().can_target(false).hexpand(true).vexpand(true).build();
    let begin = std::time::Instant::now();
    area.set_draw_func(move |_, cr, w, h| {
        let t = begin.elapsed().as_secs_f64();
        let (ox, oy) = (w as f64 / 2.0, h as f64 * 0.38);
        for b in &bits {
            let x = ox + b.vx * t;
            let y = oy + b.vy * t + 1500.0 * k * t * t;
            cr.save().ok();
            cr.translate(x, y);
            cr.rotate((b.spin + b.turn * t).to_radians());
            cr.set_source_rgb(b.color.0 as f64, b.color.1 as f64, b.color.2 as f64);
            cr.rectangle(-b.size / 2.0, -b.size / 4.0, b.size, b.size / 2.0);
            let _ = cr.fill();
            cr.restore().ok();
        }
    });
    let fx = win.fx();
    fx.add_overlay(&area);
    area.add_tick_callback(move |a, _| {
        if begin.elapsed().as_secs_f64() >= 2.8 {
            fx.remove_overlay(a);
            return gtk::glib::ControlFlow::Break;
        }
        a.queue_draw();
        gtk::glib::ControlFlow::Continue
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn faces() {
        assert_eq!(expand("/shrug"), ("¯\\_(ツ)_/¯".to_string(), false));
        assert_eq!(expand("/shrug ok then"), ("¯\\_(ツ)_/¯ ok then".to_string(), false));
        assert_eq!(expand("/tableflip"), ("(╯°□°)╯︵ ┻━┻".to_string(), true));
        assert_eq!(expand("/shrugs"), ("/shrugs".to_string(), false));
    }
}
