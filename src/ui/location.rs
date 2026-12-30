// SPDX-License-Identifier: GPL-3.0-only
//! Locations (LocationScreens.kt) on an OpenStreetMap map (libshumate, feature `maps`): see a
//! location someone sent, follow a live location while it's shared, and send a spot you pick
//! on the map (a dropped pin). ChatCtrl never reads where your phone is. The map only loads
//! when you open one, and only OpenStreetMap's standard tiles are used.

use std::rc::Rc;

use adw::prelude::*;

use crate::i18n::{f, t};
use crate::ui::room::Ctx;
use crate::ui::widgets::*;

/// "geo:52.37,4.89;u=35" → (52.37, 4.89).
pub fn parse_geo(uri: &str) -> Option<(f64, f64)> {
    let rest = uri.strip_prefix("geo:")?;
    let coords = rest.split([';', '?']).next()?;
    let mut it = coords.split(',');
    let lat: f64 = it.next()?.trim().parse().ok()?;
    let lon: f64 = it.next()?.trim().parse().ok()?;
    ((-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon)).then_some((lat, lon))
}

fn accuracy(uri: &str) -> Option<f64> {
    uri.split(';').find_map(|p| p.strip_prefix("u=")).and_then(|u| u.parse().ok())
}

/// "52.37000, 4.89000"
pub fn display(lat: f64, lon: f64) -> String {
    format!("{lat:.5}, {lon:.5}")
}

fn open_elsewhere(ctx: &Rc<Ctx>, lat: f64, lon: f64) {
    crate::data::away::expect_return();
    let geo = format!("geo:{lat},{lon}");
    let w = ctx.win.clone();
    gtk::UriLauncher::new(&geo).launch(Some(ctx.win.widget()), gtk::gio::Cancellable::NONE, move |r| {
        if r.is_err() {
            // No maps app: OpenStreetMap in the browser.
            gtk::UriLauncher::new(&format!("https://www.openstreetmap.org/?mlat={lat}&mlon={lon}#map=16/{lat}/{lon}")).launch(Some(w.widget()), gtk::gio::Cancellable::NONE, |_| {});
        }
    });
}

/// A location from a message. With [live], the pin follows that live share's new positions.
pub fn view(ctx: &Rc<Ctx>, geo: &str, title: &str, live: Option<matrix_sdk::ruma::OwnedEventId>) {
    let Some((lat, lon)) = parse_geo(geo) else {
        ctx.toast(t("This location can't be opened"));
        return;
    };
    let content = vbox(8);
    #[cfg(feature = "maps")]
    let marker_cell = {
        let (map, marker) = map_with_pin(lat, lon, 15.0);
        map.set_vexpand(true);
        let over = gtk::Overlay::builder().child(&map).build();
        let back = gtk::Button::builder().icon_name("mark-location-symbolic").css_classes(["square-button"]).halign(gtk::Align::End).valign(gtk::Align::End).margin_end(16).margin_bottom(16).tooltip_text(t("Back to the pin")).build();
        {
            use shumate::prelude::*;
            let (map, marker) = (map.clone(), marker.clone());
            back.connect_clicked(move |_| {
                if let Some(m) = map.map() {
                    m.go_to_full(marker.latitude(), marker.longitude(), 17.0);
                }
            });
        }
        over.add_overlay(&back);
        content.append(&over);
        Some((map, marker))
    };
    #[cfg(not(feature = "maps"))]
    let _ = &live;
    let info = vbox(4);
    info.set_margin_start(12);
    info.set_margin_end(12);
    info.set_margin_bottom(12);
    let coords = label(&display(lat, lon), &["monospace"]);
    info.append(&coords);
    if let Some(a) = accuracy(geo) {
        info.append(&label(&f("Accurate to about {m} m", &[("m", &(a as i64))]), &["caption", "dim-label"]));
    }
    let buttons = hbox(8);
    {
        let (c, g) = (ctx.clone(), display(lat, lon));
        buttons.append(&button(t("Copy"), Some("edit-copy-symbolic"), move |_| {
            copy(&g);
            c.toast(t("Copied"));
        }));
    }
    {
        let c = ctx.clone();
        buttons.append(&button(t("Open in maps app"), Some("find-location-symbolic"), move |_| open_elsewhere(&c, lat, lon)));
    }
    info.append(&buttons);
    #[cfg(feature = "maps")]
    info.append(&label(t("© OpenStreetMap contributors"), &["caption", "dim-label"]));
    content.append(&info);
    let (page, _, _) = page(title, &content);
    #[cfg(feature = "maps")]
    if let (Some(ev), Some((map, marker))) = (live, marker_cell) {
        // Follow the live share: look at its timeline item every few seconds.
        let (c, coords, weak) = (ctx.clone(), coords.clone(), page.downgrade());
        gtk::glib::timeout_add_local(std::time::Duration::from_secs(3), move || {
            if weak.upgrade().is_none() {
                return gtk::glib::ControlFlow::Break;
            }
            for i in 0..c.store.n_items() {
                let Some(item) = c.event_at(i) else { continue };
                let Some(e) = item.as_event() else { continue };
                if e.event_id() != Some(&*ev) {
                    continue;
                }
                if let Some(l) = e.content().as_live_location_state().and_then(|l| l.latest_location()) {
                    if let Some((la, lo)) = parse_geo(l.geo_uri()) {
                        use shumate::prelude::*;
                        marker.set_location(la, lo);
                        if let Some(m) = map.map() {
                            m.go_to(la, lo);
                        }
                        coords.set_label(&display(la, lo));
                    }
                }
            }
            gtk::glib::ControlFlow::Continue
        });
    }
    ctx.win.push(&page);
}

#[cfg(feature = "maps")]
fn map_with_pin(lat: f64, lon: f64, zoom: f64) -> (shumate::SimpleMap, shumate::Marker) {
    use shumate::prelude::*;
    let map = shumate::SimpleMap::new();
    let registry = shumate::MapSourceRegistry::with_defaults();
    if let Some(src) = registry.by_id(shumate::MAP_SOURCE_OSM_MAPNIK) {
        map.set_map_source(Some(&src));
    }
    // The credit is written under the map; on it, the scale covered it.
    if let Some(l) = map.license() {
        l.set_visible(false);
    }
    // Light tiles turned dark in a dark theme (as on Android), so the map doesn't glare at night.
    if let Some(tiles) = map.map().and_then(|m| m.first_child()) {
        let sm = adw::StyleManager::default();
        let apply = |w: &gtk::Widget, dark: bool| if dark { w.add_css_class("dark-tiles") } else { w.remove_css_class("dark-tiles") };
        apply(&tiles, sm.is_dark());
        let weak = tiles.downgrade();
        let id = sm.connect_dark_notify(move |sm| {
            if let Some(w) = weak.upgrade() {
                apply(&w, sm.is_dark());
            }
        });
        let id = std::cell::Cell::new(Some(id));
        tiles.connect_destroy(move |_| {
            if let Some(id) = id.take() {
                adw::StyleManager::default().disconnect(id);
            }
        });
    }
    let marker = shumate::Marker::new();
    let pin = gtk::Image::builder().icon_name("mark-location-symbolic").pixel_size(40).css_classes(["map-pin"]).build();
    marker.set_child(Some(&pin));
    marker.set_location(lat, lon);
    if let Some(vp) = map.viewport() {
        let layer = shumate::MarkerLayer::new(&vp);
        layer.add_marker(&marker);
        map.add_overlay_layer(&layer);
        vp.set_zoom_level(zoom);
    }
    if let Some(m) = map.map() {
        m.center_on(lat, lon);
        crate::ui::mapdrag::keep(&m);
    }
    (map, marker)
}

/// "Send location": move the map or tap a spot to put the pin, then send it.
pub fn pick(ctx: &Rc<Ctx>) {
    #[cfg(feature = "maps")]
    {
        use shumate::prelude::*;
        let content = vbox(8);
        let (map, marker) = map_with_pin(52.37, 4.89, 3.0);
        map.set_vexpand(true);
        content.append(&map);
        let picked = Rc::new(std::cell::Cell::new((52.37f64, 4.89f64)));
        let coords = label(&display(52.37, 4.89), &["monospace"]);
        coords.set_margin_start(12);
        {
            let (map2, marker2, picked2, coords2) = (map.clone(), marker.clone(), picked.clone(), coords.clone());
            let click = gtk::GestureClick::new();
            let from = Rc::new(std::cell::Cell::new((0.0, 0.0)));
            let f = from.clone();
            click.connect_pressed(move |_, _, x, y| f.set((x, y)));
            click.connect_released(move |_, n, x, y| {
                // (Letting go after moving the map is no tap: the pin stays.)
                if n != 1 || (x - from.get().0).abs() > 8.0 || (y - from.get().1).abs() > 8.0 {
                    return;
                }
                if let Some(vp) = map2.viewport() {
                    let (la, lo) = vp.widget_coords_to_location(&map2, x, y);
                    marker2.set_location(la, lo);
                    picked2.set((la, lo));
                    coords2.set_label(&display(la, lo));
                }
            });
            map.add_controller(click);
        }
        content.append(&coords);
        let note = label(t("Move the map or tap a spot to put the pin somewhere else. Map © OpenStreetMap contributors."), &["caption", "dim-label"]);
        note.set_margin_start(12);
        note.set_margin_end(12);
        content.append(&note);
        let send = pill(t("Send the pinned location"), true, |_| {});
        send.set_halign(gtk::Align::Center);
        send.set_margin_bottom(12);
        content.append(&send);
        let (page, _, _) = page(t("Send location"), &content);
        let (c, p2) = (ctx.clone(), page.clone());
        send.connect_clicked(move |_| {
            let (la, lo) = picked.get();
            confirm_send(&c, la, lo, Some(p2.clone()));
        });
        ctx.win.push(&page);
    }
    #[cfg(not(feature = "maps"))]
    {
        let c = ctx.clone();
        text_input(ctx.win.widget(), t("Send location"), "", Some("52.3700, 4.8900"), t("Continue"), false, move |v| {
            if let Some((la, lo)) = parse_geo(&format!("geo:{}", v.replace(' ', ""))) {
                confirm_send(&c, la, lo, None);
            } else {
                c.toast(t("This location can't be opened"));
            }
        });
    }
}

fn confirm_send(ctx: &Rc<Ctx>, lat: f64, lon: f64, page: Option<adw::NavigationPage>) {
    let d = adw::AlertDialog::new(Some(t("Send this location?")), Some(&display(lat, lon)));
    let desc = gtk::Entry::builder().placeholder_text(t("Description (optional)")).build();
    crate::ui::hint::fits(&desc);
    d.set_extra_child(Some(&desc));
    d.add_responses(&[("cancel", t("Cancel")), ("send", t("Send"))]);
    d.set_response_appearance("send", adw::ResponseAppearance::Suggested);
    let c = ctx.clone();
    d.connect_response(None, move |_, r| {
        if r != "send" {
            return;
        }
        if let Some(p) = &page {
            c.win.close_page(p);
        }
        let Some(tl) = c.timeline() else { return };
        let text = desc.text().trim().to_string();
        let geo = format!("geo:{lat:.6},{lon:.6}");
        let body = if text.is_empty() { format!("{} {geo}", t("Location")) } else { format!("{text} {geo}") };
        let reply = c.composer.borrow().as_ref().and_then(|x| x.take_reply());
        c.sending_new();
        let c2 = c.clone();
        crate::rt::spawn_local(async move {
            let res = crate::rt::run(async move {
                use matrix_sdk::ruma::events::location::AssetType;
                tl.send_location(body, geo, Some(text).filter(|t| !t.is_empty()), None, Some(AssetType::Pin), reply).await
            })
            .await;
            if let Err(e) = res {
                c2.toast(&crate::ui::util::humanize(&e.into()));
            }
        });
    });
    d.present(Some(ctx.win.widget()));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn geo() {
        assert_eq!(parse_geo("geo:52.37,4.89;u=35"), Some((52.37, 4.89)));
        assert_eq!(parse_geo("geo:91,4"), None);
        assert_eq!(accuracy("geo:1,2;u=35"), Some(35.0));
    }
}
