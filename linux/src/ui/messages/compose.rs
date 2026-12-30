//! Writing a text: To with the phone's contacts, the SIM it goes from, the text itself and Send. Enter sends,
//! Shift+Enter starts a new line. What is typed is kept as that conversation's draft.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use bridgey_core::phone::Area;
use gtk::{gdk, glib, pango};
use serde_json::{json, Value};

use super::{Found, Open, Page};
use crate::app::App;
use crate::i18n::{t, tf};
use crate::model::messages::{clean, is_name, over, recipient};
use crate::ui::widgets::{icon_button, label};

/// A pause in typing before the phone is asked for contacts.
const SEARCH_DELAY: Duration = Duration::from_millis(250);

pub struct Compose {
    pub to_row: gtk::Box,
    pub to: gtk::Entry,
    to_note: gtk::Label,
    pub contacts: gtk::Box,
    contact_list: gtk::ListBox,
    contact_note: gtk::Label,
    pub bar: gtk::Box,
    sims: gtk::DropDown,
    sim_ids: RefCell<Vec<(i64, String)>>,
    pub text: gtk::TextView,
    hint: gtk::Label,
    send: gtk::Button,
    limit: gtk::Label,
    blocked: gtk::Label,
    writing: gtk::Box,
    /// Set while the page fills a field itself, so that is not taken for typing.
    quiet: Cell<bool>,
    search: RefCell<Option<glib::SourceId>>,
}

pub fn build() -> Compose {
    let to = gtk::Entry::builder().placeholder_text(t("messages.to_hint")).hexpand(true).build();
    to.update_property(&[gtk::accessible::Property::Label(t("messages.to"))]);
    let to_note = label("", &["brand-dim", "caption"]);
    let to_row = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(4).margin_start(12).margin_end(12).margin_bottom(8).build();
    to_row.append(&to);
    to_row.append(&to_note);

    let contact_list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).build();
    contact_list.add_css_class("navigation-sidebar");
    contact_list.update_property(&[gtk::accessible::Property::Label(t("messages.contacts"))]);
    let contact_note = label("", &["brand-dim"]);
    contact_note.set_margin_start(12);
    contact_note.set_margin_end(12);
    contact_note.set_margin_top(6);
    let inside = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
    inside.append(&contact_note);
    inside.append(&contact_list);
    let scroll = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).child(&inside).build();
    let contacts = gtk::Box::builder().orientation(gtk::Orientation::Vertical).vexpand(true).build();
    contacts.append(&scroll);

    let sims = gtk::DropDown::builder().valign(gtk::Align::End).tooltip_text(t("messages.sim")).visible(false).build();
    sims.update_property(&[gtk::accessible::Property::Label(t("messages.sim"))]);
    let text = gtk::TextView::builder().wrap_mode(gtk::WrapMode::WordChar).accepts_tab(false).top_margin(8).bottom_margin(8).left_margin(10).right_margin(10).build();
    text.add_css_class("message-text");
    text.update_property(&[gtk::accessible::Property::Label(t("messages.text")), gtk::accessible::Property::MultiLine(true)]);
    let hint = gtk::Label::builder().label(t("messages.text")).xalign(0.0).halign(gtk::Align::Start).valign(gtk::Align::Start).margin_top(8).margin_start(10).can_target(false).ellipsize(pango::EllipsizeMode::End).build();
    hint.add_css_class("brand-dim");
    hint.set_accessible_role(gtk::AccessibleRole::Presentation);
    let field = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).propagate_natural_height(true).max_content_height(132).child(&text).hexpand(true).build();
    let over_field = gtk::Overlay::builder().child(&field).hexpand(true).build();
    over_field.add_overlay(&hint);
    over_field.add_css_class("message-field");
    over_field.set_overflow(gtk::Overflow::Hidden);
    let send = icon_button("mail-send-symbolic", t("messages.send"));
    send.remove_css_class("flat");
    send.add_css_class("suggested-action");
    send.add_css_class("circular");
    send.set_valign(gtk::Align::End);
    let writing = gtk::Box::builder().spacing(8).build();
    writing.append(&sims);
    writing.append(&over_field);
    writing.append(&send);
    let limit = label("", &["error", "caption"]);
    limit.set_visible(false);
    let blocked = label("", &["brand-dim"]);
    blocked.set_visible(false);
    let bar = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(4).margin_start(12).margin_end(12).margin_top(8).margin_bottom(12).build();
    bar.append(&limit);
    bar.append(&blocked);
    bar.append(&writing);

    Compose {
        to_row,
        to,
        to_note,
        contacts,
        contact_list,
        contact_note,
        bar,
        sims,
        sim_ids: RefCell::default(),
        text,
        hint,
        send,
        limit,
        blocked,
        writing,
        quiet: Cell::new(false),
        search: RefCell::default(),
    }
}

/// The handlers, once the page exists.
pub fn connect(app: &Rc<App>, p: &Rc<Page>) {
    let c = &p.compose;
    let (me, page) = (app.clone(), p.clone());
    c.send.connect_clicked(move |_| super::send(&me, &page));

    let page = p.clone();
    c.text.buffer().connect_changed(move |_| {
        let c = &page.compose;
        let text = c.body();
        c.hint.set_visible(text.is_empty());
        if !c.quiet.get() {
            let mut st = page.state.borrow_mut();
            let device = st.device.clone().unwrap_or_default();
            let thread = st.draft_key();
            st.drafts.set(&device, thread, &text);
        }
        refresh_send(&page);
    });

    let keys = gtk::EventControllerKey::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
    let (me, page) = (app.clone(), p.clone());
    keys.connect_key_pressed(move |keys, key, _, state| {
        let enter = matches!(key, gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::ISO_Enter);
        if !enter || state.intersects(gdk::ModifierType::SHIFT_MASK | gdk::ModifierType::ALT_MASK) {
            return glib::Propagation::Proceed;
        }
        // Enter first belongs to an input method with a word open (Chinese, Japanese, Korean).
        if keys.current_event().is_some_and(|e| page.compose.text.im_context_filter_keypress(&e)) {
            return glib::Propagation::Stop;
        }
        super::send(&me, &page);
        glib::Propagation::Stop
    });
    c.text.add_controller(keys);

    let (me, page) = (app.clone(), p.clone());
    c.to.connect_changed(move |_| {
        if !page.compose.quiet.get() {
            typed(&me, &page);
        }
    });
    let page = p.clone();
    c.to.connect_activate(move |_| {
        // Enter takes the first contact found, else goes on to the text.
        let first = match &page.state.borrow().found {
            Found::People(list) => list.first().cloned(),
            _ => None,
        };
        match first {
            Some(person) => pick(&page, person),
            None => {
                page.compose.text.grab_focus();
            }
        }
    });
    let page = p.clone();
    c.contact_list.connect_row_activated(move |_, row| {
        let person = match &page.state.borrow().found {
            Found::People(list) => list.get(row.index().max(0) as usize).cloned(),
            _ => None,
        };
        if let Some(person) = person {
            pick(&page, person);
        }
    });
}

/// Someone the phone found: name, number, and the number's label ("Mobile").
pub type Person = (String, String, String);

pub fn people(detail: &Value) -> Vec<Person> {
    let one = |v: &Value| clean(v.as_str().unwrap_or("")).trim().to_string();
    detail["contacts"].as_array().into_iter().flatten().map(|c| (one(&c["name"]), one(&c["address"]), one(&c["label"]))).filter(|(_, a, _)| !a.is_empty()).collect()
}

fn typed(app: &Rc<App>, p: &Rc<Page>) {
    let c = &p.compose;
    if let Some(id) = c.search.borrow_mut().take() {
        id.remove();
    }
    let text = c.to.text().to_string();
    // Contacts kept on this computer answer without the phone.
    let kept = p.state.borrow().device.clone().is_some_and(|d| app.contacts_kept(&d));
    let look = {
        let mut st = p.state.borrow_mut();
        st.picked = None;
        let look = is_name(&text) && (kept || (st.contacts && st.ready));
        st.found = if look { Found::Searching } else { Found::Nothing };
        look
    };
    if look {
        let (me, page) = (app.clone(), p.clone());
        let id = glib::timeout_add_local_once(SEARCH_DELAY, move || {
            page.compose.search.borrow_mut().take();
            let device = page.state.borrow().device.clone();
            if let Some(device) = device {
                let answer = me.phone(Area::Sms, &device, &json!({"op": "contacts", "query": text.trim()}));
                // Nobody kept here matches, and the phone is not there to ask.
                if answer["ok"] != true {
                    page.state.borrow_mut().found = Found::People(vec![]);
                    draw_contacts(&page);
                }
            }
        });
        *c.search.borrow_mut() = Some(id);
    }
    draw_contacts(p);
    refresh_send(p);
}

fn pick(p: &Rc<Page>, person: Person) {
    let c = &p.compose;
    let shown = if person.0.is_empty() { person.1.clone() } else { person.0.clone() };
    {
        let mut st = p.state.borrow_mut();
        st.picked = Some(person);
        st.found = Found::Nothing;
    }
    c.quiet(|| c.to.set_text(&shown));
    draw_contacts(p);
    refresh_send(p);
    c.text.grab_focus();
}

/// The contacts found, that they are being looked up, or why there are none.
pub fn draw_contacts(p: &Page) {
    let c = &p.compose;
    c.contact_list.remove_all();
    let st = p.state.borrow();
    let typed = c.to.text().to_string();
    let note = match &st.found {
        Found::Searching => t("messages.searching").to_string(),
        Found::People(list) if list.is_empty() => tf("messages.no_contacts", &[typed.trim()]),
        Found::Failed => tf("messages.contacts_failed", &[&st.phone]),
        Found::Nothing if is_name(&typed) && st.picked.is_none() && !st.contacts => tf("messages.contacts_off", &[&st.phone]),
        _ => String::new(),
    };
    c.contact_note.set_label(&note);
    c.contact_note.set_visible(!note.is_empty());
    if let Found::People(list) = &st.found {
        for (name, address, kind) in list {
            let detail = if kind.is_empty() { address.clone() } else { format!("{kind} · {address}") };
            let column = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(2).margin_top(6).margin_bottom(6).build();
            column.append(&label(if name.is_empty() { address } else { name }, &[]));
            column.append(&label(&detail, &["brand-dim", "caption"]));
            let row = gtk::ListBoxRow::builder().child(&column).build();
            row.update_property(&[gtk::accessible::Property::Label(&format!("{name}, {detail}"))]);
            c.contact_list.append(&row);
        }
    }
    let number = st.picked.as_ref().map(|(_, a, _)| a.clone()).unwrap_or_default();
    c.to_note.set_label(&number);
    c.to_note.set_visible(!number.is_empty());
}

/// Send works when there is something to send, somewhere to send it, and the phone can.
pub fn refresh_send(p: &Page) {
    let c = &p.compose;
    let body = c.body();
    let over = over(&body);
    c.limit.set_visible(over > 0);
    c.limit.set_label(&tf("messages.too_long", &[&over.to_string()]));
    c.send.set_sensitive(p.can_send(&body));
}

impl Compose {
    fn quiet(&self, f: impl FnOnce()) {
        self.quiet.set(true);
        f();
        self.quiet.set(false);
    }

    pub fn body(&self) -> String {
        let b = self.text.buffer();
        b.text(&b.start_iter(), &b.end_iter(), false).to_string()
    }

    /// Fills the text without taking it for typing (a draft, or empty once sent).
    pub fn set_body(&self, text: &str) {
        self.quiet(|| self.text.buffer().set_text(text));
    }

    pub fn clear_to(&self) {
        if let Some(id) = self.search.borrow_mut().take() {
            id.remove();
        }
        self.quiet(|| self.to.set_text(""));
    }

    pub fn recipient(&self, picked: Option<&Person>) -> Option<String> {
        recipient(&self.to.text(), picked.map(|p| p.1.as_str()))
    }

    /// The SIM to send from, when there is a choice.
    pub fn sim(&self) -> Option<i64> {
        let ids = self.sim_ids.borrow();
        (ids.len() > 1).then(|| ids.get(self.sims.selected() as usize).map(|s| s.0)).flatten()
    }

    /// The phone's SIMs. `prefer` (another conversation opened) picks the one that conversation uses.
    pub fn set_sims(&self, sims: Vec<(i64, String)>, prefer: Option<Option<i64>>) {
        let was = self.sim();
        let changed = *self.sim_ids.borrow() != sims;
        if changed {
            let names: Vec<&str> = sims.iter().map(|s| s.1.as_str()).collect();
            self.sims.set_model(Some(&gtk::StringList::new(&names)));
            *self.sim_ids.borrow_mut() = sims;
        }
        if changed || prefer.is_some() {
            let wanted = prefer.flatten().or(if prefer.is_none() { was } else { None });
            let at = self.sim_ids.borrow().iter().position(|s| Some(s.0) == wanted).unwrap_or(0);
            self.sims.set_selected(at as u32);
        }
        self.sims.set_visible(self.sim_ids.borrow().len() > 1);
    }

    /// Why this conversation cannot be answered here, in place of the field.
    pub fn block(&self, why: Option<&str>) {
        self.blocked.set_label(why.unwrap_or(""));
        self.blocked.set_visible(why.is_some());
        self.writing.set_visible(why.is_none());
    }
}

impl Page {
    pub fn can_send(&self, body: &str) -> bool {
        let st = self.state.borrow();
        let somewhere = match st.open {
            Open::Nothing => false,
            Open::Thread(_) => st.conversation.as_ref().is_some_and(|c| !c.group),
            Open::New => self.compose.recipient(st.picked.as_ref()).is_some(),
        };
        st.ready && st.may_send && somewhere && !body.trim().is_empty() && over(body) == 0
    }
}
