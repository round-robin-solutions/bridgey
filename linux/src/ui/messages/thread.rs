//! The open conversation: its messages, oldest first, under a heading for each day, with pictures, links and what
//! became of each text sent from here.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;

use super::picture::{self, Image};
use super::{menu, when, Page};
use crate::app::App;
use crate::i18n::{t, tf};
use crate::model::messages::{links, markup, Conversation, Message};
use crate::ui::widgets::{arrive, label, text_button};

pub struct Row {
    row: gtk::ListBoxRow,
    meta: gtk::Label,
    actions: gtk::Box,
    /// Each picture's button and the face it shows.
    pictures: Vec<(String, gtk::Button, Cell<u8>)>,
    shown: Rc<RefCell<Message>>,
}

fn spoken(m: &Message, meta: &str, from: &str) -> String {
    let mut parts = vec![if m.incoming { t("messages.received") } else { t("messages.sent_by_you") }.to_string()];
    if !from.is_empty() {
        parts.push(from.to_string());
    }
    parts.push(meta.to_string());
    if !m.pictures.is_empty() {
        parts.push(t("messages.picture").to_string());
    }
    if !m.body.is_empty() {
        parts.push(m.body.clone());
    }
    parts.join(". ")
}

fn image_of(p: &Page, part: &str) -> Option<Image> {
    p.state.borrow().images.get(part).cloned()
}

fn create(app: &Rc<App>, p: &Rc<Page>, m: &Message, from: &str) -> Row {
    let side = if m.incoming { gtk::Align::Start } else { gtk::Align::End };
    let bubble = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).halign(side).build();
    bubble.add_css_class("bubble");
    bubble.add_css_class(if m.incoming { "in" } else { "out" });
    if !from.is_empty() {
        bubble.append(&label(from, &["caption-heading"]));
    }
    let shown = Rc::new(RefCell::new(m.clone()));
    let mut pictures = Vec::new();
    for part in &m.pictures {
        let b = gtk::Button::builder().halign(gtk::Align::Start).build();
        b.add_css_class("flat");
        b.add_css_class("message-picture");
        let (me, page, id, now) = (app.clone(), p.clone(), part.clone(), shown.clone());
        b.connect_clicked(move |_| {
            let date = now.borrow().date;
            if let Some(Image::Ready { texture, bytes }) = image_of(&page, &id) {
                picture::open(&me, &texture, &bytes, date);
            }
        });
        bubble.append(&b);
        pictures.push((part.clone(), b, Cell::new(0)));
    }
    let mut body = None;
    if !m.body.is_empty() {
        let l = label("", &[]);
        l.set_markup(&markup(&m.body));
        l.set_selectable(true);
        l.set_max_width_chars(48);
        l.set_natural_wrap_mode(gtk::NaturalWrapMode::None);
        let me = app.clone();
        l.connect_activate_link(move |_, url| {
            me.open_link(url);
            glib::Propagation::Stop
        });
        bubble.append(&l);
        body = Some(l);
    }
    if m.cut {
        bubble.append(&label(t("messages.cut"), &["brand-dim", "caption"]));
    }
    let meta = label("", &["brand-dim", "caption"]);
    meta.set_halign(side);
    meta.set_xalign(if m.incoming { 0.0 } else { 1.0 });
    meta.set_max_width_chars(48);

    let actions = gtk::Box::builder().spacing(6).halign(side).build();
    let retry = text_button(t("messages.retry"));
    let (me, page, now) = (app.clone(), p.clone(), shown.clone());
    retry.connect_clicked(move |_| super::retry(&me, &page, &now.borrow().clone()));
    let discard = text_button(t("messages.discard"));
    discard.add_css_class("flat");
    let (me, page, now) = (app.clone(), p.clone(), shown.clone());
    discard.connect_clicked(move |_| super::discard(&me, &page, &now.borrow().clone()));
    actions.append(&retry);
    actions.append(&discard);

    let column = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(2).margin_top(3).margin_bottom(3).build();
    if m.incoming {
        column.set_margin_end(48);
    } else {
        column.set_margin_start(48);
    }
    column.append(&bubble);
    column.append(&meta);
    column.append(&actions);
    let row = gtk::ListBoxRow::builder().child(&column).activatable(false).selectable(false).build();
    row.add_css_class("message");
    row.set_widget_name(&m.key);

    let (me, page, now) = (app.clone(), p.clone(), shown.clone());
    menu::attach(&p.root, &row, move || {
        let m = now.borrow().clone();
        let mut items = Vec::new();
        if let Some(l) = &body {
            // The part of the text that is selected, when some is.
            if let Some((from, to)) = l.selection_bounds().filter(|(a, b)| a < b) {
                let chosen: String = l.text().chars().skip(from as usize).take((to - from) as usize).collect();
                let a = me.clone();
                items.push(menu::item(t("messages.copy_selection"), move || super::copy(&a, &chosen)));
            }
            let (a, text) = (me.clone(), m.body.clone());
            items.push(menu::item(t("messages.copy_text"), move || super::copy(&a, &text)));
            for (_, url) in links(&m.body).into_iter().take(3) {
                let (a, u) = (me.clone(), url.clone());
                items.push(menu::item(&tf("messages.link_open", &[&short(&url)]), move || a.open_link(&u)));
                let a = me.clone();
                items.push(menu::item(&tf("messages.link_copy", &[&short(&url)]), move || super::copy(&a, &url)));
            }
        }
        for part in &m.pictures {
            let Some(Image::Ready { texture, bytes }) = image_of(&page, part) else { continue };
            let date = m.date;
            let (a, tex, b) = (me.clone(), texture.clone(), bytes.clone());
            items.push(menu::item(t("messages.picture.open"), move || picture::open(&a, &tex, &b, date)));
            let (a, tex) = (me.clone(), texture);
            items.push(menu::item(t("messages.picture.copy"), move || picture::copy(&a, &tex)));
            let a = me.clone();
            items.push(menu::item(t("messages.picture.save"), move || picture::save(&a, &bytes, date)));
        }
        if m.can_retry() {
            let (a, q, n) = (me.clone(), page.clone(), m.clone());
            items.push(menu::item(t("messages.retry"), move || super::retry(&a, &q, &n)));
            let (a, q) = (me.clone(), page.clone());
            items.push(menu::item(t("messages.discard"), move || super::discard(&a, &q, &m)));
        }
        items
    });
    Row { row, meta, actions, pictures, shown }
}

/// A link short enough for a menu, from its host on.
fn short(url: &str) -> String {
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    if rest.chars().count() > 32 {
        format!("{}…", rest.chars().take(31).collect::<String>())
    } else {
        rest.to_string()
    }
}

impl Row {
    fn update(&self, m: &Message, phone: &str, from: &str) {
        let state = m.state_text(phone);
        let time = when::time(m.date);
        let meta = if state.is_empty() { time } else { format!("{time} · {state}") };
        self.meta.set_label(&meta);
        if m.can_retry() {
            self.meta.add_css_class("error");
        } else {
            self.meta.remove_css_class("error");
        }
        self.actions.set_visible(m.can_retry());
        self.row.update_property(&[gtk::accessible::Property::Label(&spoken(m, &meta, from))]);
        *self.shown.borrow_mut() = m.clone();
    }

    fn paint(&self, p: &Page) {
        for (part, button, face) in &self.pictures {
            let image = image_of(p, part);
            let now = Image::face(image.as_ref());
            if face.replace(now) != now {
                picture::paint(button, image.as_ref());
            }
        }
    }
}

/// Brings the messages in step with `wanted`, touching only what changed.
pub fn sync(app: &Rc<App>, p: &Rc<Page>, wanted: &[Message], conversation: Option<&Conversation>, phone: &str) {
    *p.dates.borrow_mut() = wanted.iter().map(|m| (m.key.clone(), m.date)).collect();
    let mut rows = p.messages.borrow_mut();
    let before = rows.first().map(|r| r.shown.borrow().key.clone());
    rows.retain(|r| {
        let keep = {
            let s = r.shown.borrow();
            wanted.iter().any(|m| m.key == s.key && m.body == s.body && m.pictures == s.pictures && m.cut == s.cut)
        };
        if !keep {
            p.thread.remove(&r.row);
        }
        keep
    });
    let same_conversation = !rows.is_empty();
    // Earlier messages came in above: what is on screen stays where it is.
    if let Some(first) = before {
        if wanted.iter().position(|m| m.key == first).is_some_and(|i| i > 0) {
            p.hold_place();
        }
    }
    for (i, m) in wanted.iter().enumerate() {
        let from = conversation.filter(|c| c.group && m.incoming).map(|c| c.name_of(&m.address)).unwrap_or_default();
        let at = rows.iter().position(|r| r.shown.borrow().key == m.key);
        match at {
            Some(j) if j == i => {}
            Some(j) => {
                let r = rows.remove(j);
                p.thread.remove(&r.row);
                p.thread.insert(&r.row, i as i32);
                rows.insert(i, r);
            }
            None => {
                let r = create(app, p, m, &from);
                p.thread.insert(&r.row, i as i32);
                // A message that comes while the conversation is open fades in.
                if same_conversation && i == rows.len() {
                    arrive(&r.row);
                }
                rows.insert(i, r);
            }
        }
        rows[i].update(m, phone, &from);
        rows[i].paint(p);
    }
    drop(rows);
    p.thread.invalidate_headers();
}

/// The heading above the first message of each day.
pub fn day_header(row: &gtk::ListBoxRow, before: Option<&gtk::ListBoxRow>, dates: &std::collections::HashMap<String, i64>) {
    let date = |r: &gtk::ListBoxRow| dates.get(r.widget_name().as_str()).copied().unwrap_or(0);
    let mine = date(row);
    if before.is_some_and(|b| when::same_day(date(b), mine)) {
        row.set_header(None::<&gtk::Widget>);
        return;
    }
    let text = when::day(mine);
    if row.header().and_downcast::<gtk::Label>().is_some_and(|l| l.label() == text) {
        return;
    }
    let l = gtk::Label::builder().label(&text).margin_top(12).margin_bottom(6).build();
    l.add_css_class("brand-dim");
    l.add_css_class("caption");
    row.set_header(Some(&l));
}
