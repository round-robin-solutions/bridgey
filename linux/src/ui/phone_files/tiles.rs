//! The rows of the list and the tiles of the grid. GTK makes about as many as fit on screen and reuses them, so a
//! library of any size costs the same. Thumbnails are asked for only for the ones on screen (and half a screen around
//! it), a few at a time, and the decoded ones are kept up to a limit.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::{gdk, glib};
use serde_json::{json, Value};

use super::{drag, View};
use crate::i18n::{t, tf};
use crate::model::phone_files::{duration, Item, Section};
use crate::ui::widgets;

/// Longest edge asked for, in pixels: sharp in the grid, small enough for the phone to make quickly.
const EDGE: i64 = 256;
/// A thumbnail larger than this in either direction is not one.
const LARGEST: u32 = 1024;
const BATCH: usize = 32;
const IN_FLIGHT: usize = 2;

pub(super) struct Tile {
    item: RefCell<Option<Rc<Item>>>,
    list_item: glib::WeakRef<gtk::ListItem>,
    root: gtk::Box,
    icon: gtk::Image,
    picture: gtk::Picture,
    name: gtk::Label,
    /// Size and date, in the list only.
    detail: gtk::Label,
    /// The day, on the first photo of each in the grid (the list has headers).
    day: gtk::Label,
    length: gtk::Label,
}

impl Tile {
    fn show(&self, texture: Option<&gdk::Texture>) {
        self.picture.set_paintable(texture);
        self.picture.set_visible(texture.is_some());
        self.icon.set_visible(texture.is_none());
    }

    pub(super) fn has_picture(&self) -> bool {
        self.picture.paintable().is_some()
    }
}

pub(super) fn item_of(o: &glib::Object) -> Option<Rc<Item>> {
    Some(o.downcast_ref::<glib::BoxedAnyObject>()?.borrow::<Rc<Item>>().clone())
}

fn local(ms: i64) -> Option<glib::DateTime> {
    glib::DateTime::from_unix_local(ms / 1000).ok()
}

/// The day something was taken, as 20261230, in this computer's time zone; 0 when it can't be told.
pub(super) fn day(ms: i64) -> i32 {
    local(ms).map_or(0, |d| number(&d))
}

fn number(d: &glib::DateTime) -> i32 {
    let (y, m, day) = d.ymd();
    y * 10_000 + m * 100 + day
}

/// "Today", "Yesterday" or the date in `format`.
fn day_name(ms: i64, format: &str) -> String {
    let (Some(at), Ok(now)) = (local(ms), glib::DateTime::now_local()) else { return String::new() };
    if number(&at) == number(&now) {
        t("phone_files.day.today").into()
    } else if now.add_days(-1).is_ok_and(|y| number(&y) == number(&at)) {
        t("phone_files.day.yesterday").into()
    } else {
        at.format(format).map(|s| s.to_string()).unwrap_or_default()
    }
}

/// "Today, 15:20", "Yesterday, 09:10", "3 Nov 2026".
fn when(ms: i64) -> String {
    let name = day_name(ms, "");
    match local(ms).and_then(|d| d.format(if name.is_empty() { "%-e %b %Y" } else { "%H:%M" }).ok()) {
        Some(rest) if name.is_empty() => rest.to_string(),
        Some(time) => format!("{name}, {time}"),
        None => String::new(),
    }
}

fn detail(item: &Item) -> String {
    if item.place.is_some() {
        return match item.size {
            _ if !item.available => t("phone_files.unavailable").into(),
            Some(free) => tf("phone_files.free", &[&widgets::size(free)]),
            None => String::new(),
        };
    }
    if item.folder {
        return String::new();
    }
    let parts = [item.size.map(widgets::size), item.at().map(when), item.duration_ms.map(duration), Some(item.location.clone())];
    parts.into_iter().flatten().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" · ")
}

/// The heading of each day in the list of photos and videos.
pub(super) fn day_headers() -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, o| {
        let Some(header) = o.downcast_ref::<gtk::ListHeader>() else { return };
        let label = gtk::Label::builder().xalign(0.0).margin_top(14).margin_bottom(6).margin_start(10).css_classes(["heading"]).build();
        header.set_child(Some(&label));
    });
    factory.connect_bind(|_, o| {
        let Some(header) = o.downcast_ref::<gtk::ListHeader>() else { return };
        let title = header.item().and_then(|i| item_of(&i)).and_then(|i| i.at()).map(|ms| day_name(ms, "%-e %B %Y"));
        if let Some(label) = header.child().and_downcast::<gtk::Label>() {
            label.set_label(title.as_deref().unwrap_or(t("phone_files.day.undated")));
        }
    });
    factory
}

/// A WebP picture's width, height and pixels, 4 bytes each with transparency and 3 without; None when it isn't one or
/// is too large to be a thumbnail.
fn webp(bytes: &[u8]) -> Option<(u32, u32, bool, Vec<u8>)> {
    let mut picture = image_webp::WebPDecoder::new(std::io::Cursor::new(bytes)).ok()?;
    let (width, height) = picture.dimensions();
    if width == 0 || height == 0 || width > LARGEST || height > LARGEST {
        return None;
    }
    let mut pixels = vec![0u8; picture.output_buffer_size()?];
    picture.read_image(&mut pixels).ok()?;
    Some((width, height, picture.has_alpha(), pixels))
}

/// The phone sends WebP from Android 11, which GTK reads only with a loader many desktops don't have, so it is decoded
/// here; JPEG, from older phones, is GTK's own.
fn decode(bytes: Vec<u8>) -> Option<gdk::Texture> {
    if !(bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP")) {
        return gdk::Texture::from_bytes(&glib::Bytes::from_owned(bytes)).ok();
    }
    let (width, height, alpha, pixels) = webp(&bytes)?;
    let (format, depth) = if alpha { (gdk::MemoryFormat::R8g8b8a8, 4) } else { (gdk::MemoryFormat::R8g8b8, 3) };
    Some(gdk::MemoryTexture::new(width as i32, height as i32, format, &glib::Bytes::from_owned(pixels), width as usize * depth).upcast())
}

impl View {
    pub(super) fn tile_factory(self: &Rc<Self>, grid: bool) -> gtk::SignalListItemFactory {
        let factory = gtk::SignalListItemFactory::new();
        let me = self.clone();
        factory.connect_setup(move |_, o| {
            if let Some(li) = o.downcast_ref::<gtk::ListItem>() {
                me.new_tile(li, grid);
            }
        });
        let me = self.clone();
        factory.connect_bind(move |_, o| {
            if let Some((li, tile)) = o.downcast_ref::<gtk::ListItem>().and_then(|li| Some((li, me.tile(li)?))) {
                me.bind(li, &tile, grid);
            }
        });
        let me = self.clone();
        factory.connect_unbind(move |_, o| {
            let Some(tile) = o.downcast_ref::<gtk::ListItem>().and_then(|li| me.tile(li)) else { return };
            tile.show(None);
            if let Some(item) = tile.item.take() {
                let mut bound = me.bound.borrow_mut();
                if bound.get(&item.key).is_some_and(|b| Rc::ptr_eq(b, &tile)) {
                    bound.remove(&item.key);
                }
            }
        });
        let me = self.clone();
        factory.connect_teardown(move |_, o| {
            if let Some(child) = o.downcast_ref::<gtk::ListItem>().and_then(|li| li.child()) {
                me.tiles.borrow_mut().remove(&(child.as_ptr() as usize));
            }
        });
        factory
    }

    fn tile(&self, li: &gtk::ListItem) -> Option<Rc<Tile>> {
        self.tiles.borrow().get(&(li.child()?.as_ptr() as usize)).cloned()
    }

    fn new_tile(self: &Rc<Self>, li: &gtk::ListItem, grid: bool) {
        let edge = if grid { 124 } else { 40 };
        let icon = gtk::Image::builder().pixel_size(if grid { 40 } else { 20 }).css_classes(["brand-dim"]).build();
        icon.set_accessible_role(gtk::AccessibleRole::Presentation);
        let picture = gtk::Picture::builder().content_fit(gtk::ContentFit::Cover).can_shrink(true).visible(false).build();
        picture.set_accessible_role(gtk::AccessibleRole::Presentation);
        let chip = |halign, valign| gtk::Label::builder().css_classes(["pf-chip"]).halign(halign).valign(valign).visible(false).build();
        let day = chip(gtk::Align::Start, gtk::Align::Start);
        let length = chip(gtk::Align::End, gtk::Align::End);
        let frame = gtk::Overlay::builder().child(&icon).width_request(edge).height_request(edge).valign(gtk::Align::Center).overflow(gtk::Overflow::Hidden).css_classes(["pf-thumb"]).build();
        frame.add_overlay(&picture);
        frame.add_overlay(&day);
        frame.add_overlay(&length);

        let name = gtk::Label::builder().ellipsize(gtk::pango::EllipsizeMode::Middle).build();
        let detail = gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["brand-dim", "caption"]).build();
        let root = gtk::Box::builder().spacing(if grid { 6 } else { 12 }).build();
        root.append(&frame);
        if grid {
            root.set_orientation(gtk::Orientation::Vertical);
            // Never wider than the tile, however long the name.
            name.set_max_width_chars(1);
            name.set_hexpand(true);
            name.add_css_class("caption");
            root.append(&name);
        } else {
            name.set_xalign(0.0);
            let text = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(2).hexpand(true).valign(gtk::Align::Center).build();
            text.append(&name);
            text.append(&detail);
            root.append(&text);
        }
        li.set_child(Some(&root));
        let tile = Rc::new(Tile { item: RefCell::new(None), list_item: li.downgrade(), root: root.clone(), icon, picture, name, detail, day, length });
        self.tiles.borrow_mut().insert(root.as_ptr() as usize, tile.clone());

        let source = gtk::DragSource::builder().actions(gdk::DragAction::COPY).build();
        let (me, of) = (self.clone(), tile.clone());
        source.connect_prepare(move |source, _, _| {
            let items = me.dragged(&of)?;
            source.set_icon(Some(&gtk::WidgetPaintable::new(Some(&of.root))), 0, 0);
            drag::provider(&me, items)
        });
        // Dropped nowhere, or on something that doesn't take files: nothing is fetched for it any more.
        source.connect_drag_cancel(|_, drag, _| {
            drag::cancel(&drag.content());
            false
        });
        root.add_controller(source);
    }

    /// What a drag of this tile takes: the selection when it is part of it, else only itself.
    fn dragged(&self, tile: &Tile) -> Option<Vec<Rc<Item>>> {
        let item = tile.item.borrow().clone().filter(|i| i.reference.is_some())?;
        let position = tile.list_item.upgrade()?.position();
        if self.selection.is_selected(position) {
            return Some(self.chosen());
        }
        self.selection.select_item(position, true);
        Some(vec![item])
    }

    fn bind(self: &Rc<Self>, li: &gtk::ListItem, tile: &Rc<Tile>, grid: bool) {
        let Some(item) = li.item().and_then(|o| item_of(&o)) else { return };
        let detail = detail(&item);
        tile.icon.set_icon_name(Some(item.icon()));
        tile.name.set_label(&item.name);
        tile.detail.set_label(&detail);
        tile.detail.set_visible(!detail.is_empty());
        tile.root.set_opacity(if item.available { 1.0 } else { 0.55 });
        let length = item.duration_ms.map(duration).filter(|_| grid);
        tile.length.set_visible(length.is_some());
        tile.length.set_label(length.as_deref().unwrap_or(""));

        let position = li.position();
        let photos = self.page.borrow().section == Section::Photos;
        let day_of = |i: &Rc<Item>| i.at().map(day);
        let starts_day = grid && photos && day_of(&item).is_some() && (position == 0 || self.item_at(position - 1).is_none_or(|before| day_of(&before) != day_of(&item)));
        tile.day.set_visible(starts_day);
        if let Some(ms) = item.at().filter(|_| starts_day) {
            tile.day.set_label(&day_name(ms, "%-e %b %Y"));
        }

        let spoken = if detail.is_empty() { item.name.clone() } else { format!("{}, {detail}", item.name) };
        // The picture says that it is a folder; a screen reader needs the word.
        li.set_accessible_label(&if item.folder && item.place.is_none() { format!("{spoken}, {}", t("phone_files.folder")) } else { spoken.clone() });
        tile.root.set_tooltip_text(grid.then_some(spoken.as_str()));

        let texture = self.textures.borrow_mut().get(&item.key);
        tile.show(texture.as_ref());
        self.bound.borrow_mut().insert(item.key.clone(), tile.clone());
        *tile.item.borrow_mut() = Some(item);
        self.queue_thumbnails();
    }

    // ---- Thumbnails ----

    /// Asks for what is on screen, once scrolling pauses for a moment.
    pub(super) fn queue_thumbnails(self: &Rc<Self>) {
        if self.thumbs_queued.replace(true) {
            return;
        }
        let me = self.clone();
        glib::timeout_add_local_once(Duration::from_millis(80), move || {
            me.thumbs_queued.set(false);
            me.ask_thumbnails();
        });
    }

    fn ask_thumbnails(self: &Rc<Self>) {
        while self.ready.get() && self.root.is_mapped() && self.asked.borrow().len() < IN_FLIGHT {
            let wanted = self.wanted();
            if wanted.is_empty() {
                return;
            }
            let (mut items, mut keys) = (Vec::new(), HashMap::new());
            for item in wanted {
                let key = format!("t{}", self.next_key.replace(self.next_key.get() + 1));
                items.push(json!({"key": key, "ref": item.reference}));
                keys.insert(key, item.key.clone());
            }
            let answer = self.command(&json!({"op": "thumbnails", "items": items, "size": EDGE}));
            let Some(id) = answer["requestId"].as_str() else { return };
            self.asked.borrow_mut().insert(id.into(), keys);
        }
    }

    /// Items on screen, or within half a screen of it, whose thumbnail is neither here nor on its way: nearest first.
    fn wanted(&self) -> Vec<Rc<Item>> {
        let (textures, without, asked) = (self.textures.borrow(), self.without.borrow(), self.asked.borrow());
        let scroll = self.scroll();
        let height = scroll.height() as f32;
        let mut found: Vec<(i32, u32, Rc<Item>)> = Vec::new();
        for tile in self.bound.borrow().values() {
            let Some(item) = tile.item.borrow().clone() else { continue };
            if !item.thumb || tile.has_picture() || textures.has(&item.key) || without.contains(&item.key) || asked.values().any(|a| a.values().any(|k| k == &item.key)) {
                continue;
            }
            let Some(at) = tile.root.compute_bounds(scroll) else { continue };
            let (top, bottom) = (at.y(), at.y() + at.height());
            if bottom < -height / 2.0 || top > height * 1.5 {
                continue;
            }
            let outside = (-bottom).max(top - height).max(0.0) as i32;
            found.push((outside, tile.list_item.upgrade().map_or(0, |li| li.position()), item));
        }
        found.sort_by_key(|(outside, position, _)| (*outside, *position));
        found.into_iter().take(BATCH).map(|(_, _, item)| item).collect()
    }

    /// A `thumbnails` event: some of a request's thumbnails, and the ones the phone has none for.
    pub(super) fn thumbnails(self: &Rc<Self>, d: &Value) {
        let Some(id) = d["requestId"].as_str() else { return };
        let Some(keys) = self.asked.borrow().get(id).cloned() else { return };
        for thumb in d["thumbs"].as_array().into_iter().flatten() {
            let Some(key) = thumb["key"].as_str().and_then(|k| keys.get(k)) else { continue };
            let Some(texture) = thumb["data"].as_str().and_then(bridgey_core::crypto::unb64).and_then(decode) else {
                self.without.borrow_mut().insert(key.clone());
                continue;
            };
            let bytes = texture.width() as usize * texture.height() as usize * 4;
            self.textures.borrow_mut().put(key, texture.clone(), bytes);
            let tile = self.bound.borrow().get(key).cloned();
            if let Some(tile) = tile {
                tile.show(Some(&texture));
            }
        }
        // A request that failed counts as none too, until the listing is loaded again: asking on would never end.
        let missing = d["missing"].as_array().into_iter().flatten().filter_map(Value::as_str).filter_map(|k| keys.get(k).cloned());
        self.without.borrow_mut().extend(missing);
        if d["done"].as_bool() == Some(true) {
            self.asked.borrow_mut().remove(id);
            self.queue_thumbnails();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_phones_webp_is_read_with_and_without_transparency() {
        let read = |b64: &str| webp(&bridgey_core::crypto::unb64(b64).unwrap());
        let (w, h, alpha, pixels) = read("UklGRjYAAABXRUJQVlA4ICoAAACQAQCdASoEAAIAAsBMJaACdLoAA5gA/u2QP4hd7G2//PTP62/j/xkAAAA=").unwrap();
        assert_eq!((w, h, alpha, pixels.len()), (4, 2, false, 24));
        assert!(pixels[0] > 150 && pixels[1] < 80, "red: {:?}", &pixels[..3]);
        let (w, h, alpha, pixels) = read("UklGRloAAABXRUJQVlA4WAoAAAAQAAAAAwAAAQAAQUxQSAkAAAAAWlpaWlpaWloAVlA4ICoAAACQAQCdASoEAAIAAsBMJaACdLoAA5gA/u2QP4hd7G2//PTP62/j/xkAAAA=").unwrap();
        assert_eq!((w, h, alpha, pixels.len(), pixels[3]), (4, 2, true, 32, 90));
        assert!(webp(b"RIFF\0\0\0\0WEBPnonsense").is_none());
    }

    #[test]
    fn dates_read_plainly() {
        let now = glib::DateTime::now_local().unwrap();
        let ms = |d: &glib::DateTime| d.to_unix() * 1000;
        assert_eq!(when(ms(&now)), format!("Today, {}", now.format("%H:%M").unwrap()));
        assert_eq!(day_name(ms(&now.add_days(-1).unwrap()), "%Y"), "Yesterday");
        let old = glib::DateTime::from_local(2025, 3, 4, 12, 0, 0.0).unwrap();
        assert_eq!(day(ms(&old)), 20250304);
        assert_eq!(day_name(ms(&old), "%Y"), "2025");
    }
}
