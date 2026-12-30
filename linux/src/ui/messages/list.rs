//! The conversation list, unread ones first as the session client orders them. Rows stay the same widgets while the
//! list changes, so the keyboard's place in it is kept.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::pango;

use super::{menu, when, Page};
use crate::app::App;
use crate::i18n::{t, tf};
use crate::model::messages::Conversation;

pub struct Row {
    row: gtk::ListBoxRow,
    avatar: adw::Avatar,
    title: gtk::Label,
    snippet: gtk::Label,
    time: gtk::Label,
    badge: gtk::Label,
    shown: Rc<RefCell<Conversation>>,
}

fn one_line(classes: &[&str]) -> gtk::Label {
    let l = gtk::Label::builder().xalign(0.0).ellipsize(pango::EllipsizeMode::End).single_line_mode(true).build();
    for c in classes {
        l.add_css_class(c);
    }
    l
}

fn create(app: &Rc<App>, p: &Rc<Page>, c: &Conversation) -> Row {
    let avatar = adw::Avatar::new(36, None, false);
    avatar.set_valign(gtk::Align::Center);
    avatar.upcast_ref::<gtk::Widget>().set_accessible_role(gtk::AccessibleRole::Presentation);
    let title = one_line(&["heading"]);
    title.set_hexpand(true);
    let snippet = one_line(&["brand-dim"]);
    snippet.set_hexpand(true);
    let time = one_line(&["brand-dim", "caption"]);
    let badge = gtk::Label::new(None);
    badge.add_css_class("unread-badge");
    badge.set_valign(gtk::Align::Center);
    let top = gtk::Box::builder().spacing(8).build();
    top.append(&title);
    top.append(&time);
    let bottom = gtk::Box::builder().spacing(8).build();
    bottom.append(&snippet);
    bottom.append(&badge);
    let text = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(2).hexpand(true).valign(gtk::Align::Center).build();
    text.append(&top);
    text.append(&bottom);
    let content = gtk::Box::builder().spacing(12).build();
    content.append(&avatar);
    content.append(&text);
    let row = gtk::ListBoxRow::builder().child(&content).selectable(false).build();
    row.add_css_class("conversation");
    row.set_widget_name(&c.thread.to_string());

    let shown = Rc::new(RefCell::new(c.clone()));
    let (me, page, now) = (app.clone(), p.clone(), shown.clone());
    menu::attach(&p.root, &row, move || {
        let c = now.borrow().clone();
        let mut items = Vec::new();
        let (a, q, id) = (me.clone(), page.clone(), c.thread);
        if c.unread > 0 {
            items.push(menu::item(t("messages.mark_read"), move || super::mark_read(&a, &q, id, true)));
        } else {
            items.push(menu::item(t("messages.mark_unread"), move || super::mark_unread(&a, &q, id)));
        }
        if let Some(address) = c.address().map(str::to_string) {
            let (a, number) = (me.clone(), address.clone());
            items.push(menu::item(t("messages.copy_number"), move || super::copy(&a, &number)));
            if page.state.borrow().ready {
                let (a, q) = (me.clone(), page.clone());
                items.push(menu::item(t("messages.block"), move || super::block(&a, &q, &address)));
            }
        }
        items
    });
    Row { row, avatar, title, snippet, time, badge, shown }
}

impl Row {
    fn update(&self, c: &Conversation, draft: &str, open: bool) {
        // Initials for a name; the person icon for a number.
        self.avatar.set_text(Some(&c.title));
        self.avatar.set_show_initials(c.title.chars().next().is_some_and(char::is_alphabetic));
        self.title.set_label(&c.title);
        let draft = draft.split_whitespace().collect::<Vec<_>>().join(" ");
        let snippet = if draft.is_empty() || open { c.snippet.clone() } else { tf("messages.draft", &[&draft]) };
        self.snippet.set_label(&snippet);
        let time = when::short(c.date);
        self.time.set_label(&time);
        self.badge.set_visible(c.unread > 0);
        self.badge.set_label(&if c.unread > 99 { "99+".to_string() } else { c.unread.to_string() });
        let mut label = format!("{}. ", c.title);
        if c.unread > 0 {
            label.push_str(&format!("{}. ", tf("messages.unread_count", &[&c.unread.to_string()])));
        }
        label.push_str(&format!("{snippet}. {time}"));
        self.row.update_property(&[gtk::accessible::Property::Label(&label)]);
        self.row.update_state(&[gtk::accessible::State::Selected(Some(open))]);
        if open {
            self.row.add_css_class("open");
        } else {
            self.row.remove_css_class("open");
        }
        *self.shown.borrow_mut() = c.clone();
    }

    pub fn focus(&self) {
        self.row.grab_focus();
    }
}

/// Brings the list in step with `wanted`, in its order.
pub fn sync(app: &Rc<App>, p: &Rc<Page>, wanted: &[Conversation], open: Option<i64>) {
    *p.order.borrow_mut() = wanted.iter().enumerate().map(|(i, c)| (c.thread.to_string(), i)).collect();
    let mut rows = p.conversations.borrow_mut();
    rows.retain(|id, r| {
        let keep = wanted.iter().any(|c| c.thread == *id);
        if !keep {
            p.list.remove(&r.row);
        }
        keep
    });
    let device = p.state.borrow().device.clone().unwrap_or_default();
    for c in wanted {
        let row = rows.entry(c.thread).or_insert_with(|| {
            let r = create(app, p, c);
            p.list.append(&r.row);
            r
        });
        let draft = p.state.borrow().drafts.get(&device, c.thread).to_string();
        row.update(c, &draft, open == Some(c.thread));
    }
    drop(rows);
    p.list.invalidate_sort();
}
