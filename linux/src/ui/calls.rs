//! Calls, as the Windows app's page (CallsPage.xaml): a field and keypad, the SIM to call from, recent calls or what was
//! typed, and what happened to each call. The phone places every call, so its audio stays there. bridgey_core keeps the
//! phone's state and builds the list (rust/client/src/calls.rs); the words and rules without GTK are in
//! `model/calls.rs`.
//!
//! Built in `build`, drawn again from its own state in `render` (called after every change), told about the phone's
//! answers in `on_phone`. It also has the call card (`Calls::bar`, over every page): the phone's incoming or ongoing
//! call with its own buttons.
//!
//! Keyboard: Enter calls the typed number or the chosen row, Down goes to the list, Esc clears, Menu or Shift+F10 opens
//! a row's menu and Ctrl+C copies its number.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use bridgey_core::phone::Area;
use gtk::{gdk, gio, glib};
use serde_json::{json, Value};

use super::widgets::{self, icon_button, label, labelled_button, text_button};
use crate::app::App;
use crate::i18n::{t, tf};
use crate::model::calls::{self as model, Empty, Kind, Notice, PhoneState, Role, Row, View};

/// Narrower than this, the list goes under the keypad.
const NARROW: i32 = 640;
/// The phone's call log has a call about this long after it ended.
const RECENTS_AFTER_CALL: Duration = Duration::from_secs(3);

/// What the page keeps between drawings. Numbers and names stay in memory.
#[derive(Default)]
struct Page {
    /// The phone the person chose; None shows the first that can call.
    chosen: Option<String>,
    /// The phone shown.
    phone: Option<String>,
    /// The SIM picked for each phone until Bridgey quits (its subscription ID).
    picked: HashMap<String, i64>,
    /// The number waiting for a SIM.
    asking: Option<String>,
    notice: Option<Notice>,
    /// What the phone was last asked to search, and whether its contacts were on then.
    searched: Option<(String, String, bool)>,
    /// Ask for the recent calls again at the next drawing.
    refresh: bool,
    rows: Vec<Row>,
    hidden: model::Hidden,
    /// A call card is on screen.
    in_call: bool,
    /// What each part was drawn from, so it is drawn again only when that changes.
    drawn: Drawn,
}

#[derive(Default)]
struct Drawn {
    bar: String,
    messages: String,
    phones: Vec<(String, String)>,
    sims: Vec<String>,
    list: String,
}

pub struct Calls {
    pub root: gtk::Box,
    /// The call card, shown over every page while the phone has a call.
    pub bar: gtk::Revealer,
    picker: gtk::DropDown,
    messages: gtk::Box,
    status: adw::StatusPage,
    status_button: gtk::Button,
    body: gtk::ScrolledWindow,
    columns: gtk::Box,
    left: gtk::Box,
    entry: gtk::Entry,
    sim_box: gtk::Box,
    sim: gtk::DropDown,
    call: gtk::Button,
    heading: gtk::Label,
    spinner: gtk::Spinner,
    list_scroll: gtk::ScrolledWindow,
    list: gtk::ListBox,
    empty: gtk::Label,
    retry: gtk::Button,
    page: RefCell<Page>,
    /// The drop-downs are being filled in, not chosen by the person.
    filling: Cell<bool>,
}

/// Runs `f` on the page once the window is built.
fn with<R>(app: &App, f: impl FnOnce(&Calls) -> R) -> Option<R> {
    app.ui.borrow().as_ref().map(|u| f(&u.calls))
}

// ---- Building ----

fn key(app: &Rc<App>, digit: &'static str, letters: &str, name: &str) -> gtk::Button {
    let face = gtk::Box::builder().orientation(gtk::Orientation::Vertical).valign(gtk::Align::Center).halign(gtk::Align::Center).build();
    let number = gtk::Label::new(Some(digit));
    number.add_css_class("dial-digit");
    face.append(&number);
    if !letters.is_empty() {
        let l = gtk::Label::new(Some(letters));
        l.add_css_class("dial-letters");
        face.append(&l);
    }
    // A click leaves the typing in the field; Tab still reaches every key.
    let b = gtk::Button::builder().child(&face).focus_on_click(false).build();
    b.add_css_class("dial-key");
    b.update_property(&[gtk::accessible::Property::Label(name)]);
    let me = app.clone();
    b.connect_clicked(move |_| {
        with(&me, |c| {
            let mut at = -1;
            c.entry.insert_text(digit, &mut at);
            c.entry.set_position(-1);
        });
    });
    b
}

fn keypad(app: &Rc<App>) -> gtk::Grid {
    let grid = gtk::Grid::builder().row_spacing(8).column_spacing(14).halign(gtk::Align::Center).build();
    grid.set_accessible_role(gtk::AccessibleRole::Group);
    grid.update_property(&[gtk::accessible::Property::Label(t("calls.keypad"))]);
    let keys = [("1", ""), ("2", "ABC"), ("3", "DEF"), ("4", "GHI"), ("5", "JKL"), ("6", "MNO"), ("7", "PQRS"), ("8", "TUV"), ("9", "WXYZ"), ("+", ""), ("0", "")];
    for (i, (digit, letters)) in keys.into_iter().enumerate() {
        let name = if digit == "+" { t("calls.key.plus") } else { digit };
        grid.attach(&key(app, digit, letters, name), i as i32 % 3, i as i32 / 3, 1, 1);
    }
    let delete = gtk::Button::builder().icon_name("edit-clear-symbolic").tooltip_text(t("calls.key.delete")).focus_on_click(false).build();
    delete.add_css_class("dial-key");
    delete.update_property(&[gtk::accessible::Property::Label(t("calls.key.delete"))]);
    let me = app.clone();
    delete.connect_clicked(move |_| {
        with(&me, |c| {
            let end = c.entry.text().chars().count() as i32;
            if end > 0 {
                c.entry.delete_text(end - 1, end);
                c.entry.set_position(-1);
            }
        });
    });
    grid.attach(&delete, 2, 3, 1, 1);
    grid
}

pub fn build(app: &Rc<App>) -> Calls {
    let picker = gtk::DropDown::from_strings(&[]);
    picker.set_halign(gtk::Align::End);
    picker.set_visible(false);
    picker.set_tooltip_text(Some(t("calls.phone")));
    picker.update_property(&[gtk::accessible::Property::Label(t("calls.phone"))]);
    let messages = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(8).build();

    let status_button = gtk::Button::builder().halign(gtk::Align::Center).build();
    status_button.add_css_class("suggested-action");
    status_button.add_css_class("pill");
    // It has no words, and no use, until the page knows what is missing.
    status_button.set_visible(false);
    let status = adw::StatusPage::builder().icon_name("call-start-symbolic").child(&status_button).vexpand(true).build();
    status.add_css_class("compact");

    // The field, the keypad, the SIM and Call.
    let entry = gtk::Entry::builder().placeholder_text(t("calls.field")).max_length(128).build();
    entry.update_property(&[gtk::accessible::Property::Label(t("calls.field"))]);
    let sim = gtk::DropDown::from_strings(&[]);
    sim.set_hexpand(true);
    sim.update_property(&[gtk::accessible::Property::Label(t("calls.sim.from"))]);
    let sim_box = gtk::Box::builder().spacing(10).build();
    let sim_label = label(t("calls.sim.from"), &["brand-dim"]);
    sim_label.set_wrap(false);
    sim_box.append(&sim_label);
    sim_box.append(&sim);
    let call = labelled_button("call-start-symbolic", t("calls.call"));
    call.add_css_class("suggested-action");
    call.add_css_class("pill");
    let left = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(14).valign(gtk::Align::Start).width_request(260).build();
    left.append(&entry);
    left.append(&keypad(app));
    left.append(&sim_box);
    left.append(&call);

    // Recent calls, or what was typed.
    let heading = label(t("calls.recents"), &["brand-heading"]);
    heading.set_accessible_role(gtk::AccessibleRole::Heading);
    let spinner = gtk::Spinner::new();
    spinner.update_property(&[gtk::accessible::Property::Label(t("calls.loading"))]);
    let head = gtk::Box::builder().spacing(8).build();
    head.append(&heading);
    head.append(&spinner);
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::Single).activate_on_single_click(false).valign(gtk::Align::Start).build();
    list.add_css_class("boxed-list");
    list.update_property(&[gtk::accessible::Property::Label(t("nav.calls"))]);
    let empty = label("", &["brand-dim"]);
    let retry = text_button(t("calls.try_again"));
    retry.set_halign(gtk::Align::Start);
    let under = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).margin_bottom(4).margin_start(2).margin_end(2).margin_top(2).build();
    under.append(&empty);
    under.append(&retry);
    under.append(&list);
    let list_scroll = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).child(&under).build();
    let right = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).hexpand(true).build();
    right.append(&head);
    right.append(&list_scroll);

    let columns = gtk::Box::builder().spacing(28).build();
    columns.append(&left);
    columns.append(&right);
    let body = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).child(&columns).build();

    let column = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).margin_top(18).margin_bottom(12).margin_start(12).margin_end(12).build();
    column.append(&picker);
    column.append(&messages);
    column.append(&status);
    column.append(&body);
    let clamp = adw::Clamp::builder().maximum_size(860).tightening_threshold(700).vexpand(true).child(&column).build();
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.append(&clamp);

    let bar = gtk::Revealer::builder().transition_type(gtk::RevealerTransitionType::Crossfade).reveal_child(false).visible(false).build();

    let calls = Calls {
        root, bar, picker, messages, status, status_button, body, columns, left, entry, sim_box, sim, call, heading, spinner, list_scroll, list, empty, retry,
        page: RefCell::default(),
        filling: Cell::new(false),
    };
    connect(app, &calls);
    calls
}

fn connect(app: &Rc<App>, c: &Calls) {
    let me = app.clone();
    c.picker.connect_selected_notify(move |p| {
        with(&me, |c| {
            if c.filling.get() {
                return;
            }
            let mut page = c.page.borrow_mut();
            let id = page.drawn.phones.get(p.selected() as usize).map(|p| p.0.clone());
            page.chosen = id;
            page.refresh = true;
        });
        me.queue_render();
    });
    let me = app.clone();
    c.sim.connect_selected_notify(move |s| {
        if with(&me, |c| c.filling.get()).unwrap_or(true) {
            return;
        }
        remember_sim(&me, (s.selected() as usize).checked_sub(1));
    });
    let me = app.clone();
    c.status_button.connect_clicked(move |_| turn_on(&me));

    let me = app.clone();
    c.entry.connect_changed(move |e| {
        let any = !e.text().is_empty();
        e.set_secondary_icon_name(any.then_some("window-close-symbolic"));
        if any {
            e.set_secondary_icon_tooltip_text(Some(t("calls.clear")));
        }
        with(&me, |c| {
            let mut page = c.page.borrow_mut();
            page.asking = None;
            if page.notice.as_ref().is_some_and(|n| !n.good) {
                page.notice = None;
            }
        });
        me.queue_render();
    });
    c.entry.connect_icon_release(|e, _| e.set_text(""));
    let me = app.clone();
    c.entry.connect_activate(move |_| call_primary(&me));
    let me = app.clone();
    c.call.connect_clicked(move |_| call_primary(&me));
    let keys = gtk::EventControllerKey::new();
    let me = app.clone();
    keys.connect_key_pressed(move |_, key, _, state| {
        if state.intersects(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK) || !matches!(key, gdk::Key::Down | gdk::Key::KP_Down) {
            return glib::Propagation::Proceed;
        }
        focus_list(&me)
    });
    c.entry.add_controller(keys);

    // Esc anywhere on the page: the SIM question first, then the field.
    let keys = gtk::EventControllerKey::new();
    let me = app.clone();
    keys.connect_key_pressed(move |_, key, _, _| if key == gdk::Key::Escape { escape(&me) } else { glib::Propagation::Proceed });
    c.root.add_controller(keys);

    let me = app.clone();
    c.retry.connect_clicked(move |_| {
        with(&me, |c| {
            let mut page = c.page.borrow_mut();
            page.searched = None;
            page.refresh = true;
        });
        me.queue_render();
    });

    let me = app.clone();
    c.list.connect_row_activated(move |_, r| {
        if let Some(number) = row_at(&me, r.index()).and_then(|r| r.number) {
            call_number(&me, &number, None);
        }
    });
    let me = app.clone();
    c.list.connect_row_selected(move |_, _| me.queue_render());
    let me = app.clone();
    c.list.connect_keynav_failed(move |_, direction| {
        if direction != gtk::DirectionType::Up {
            return glib::Propagation::Proceed;
        }
        focus_field(&me);
        glib::Propagation::Stop
    });
    let keys = gtk::EventControllerKey::new();
    let me = app.clone();
    keys.connect_key_pressed(move |_, key, _, state| {
        let list = with(&me, |c| c.list.clone());
        let Some(row) = list.and_then(|l| l.focus_child()).and_downcast::<gtk::ListBoxRow>() else { return glib::Propagation::Proceed };
        if key == gdk::Key::Menu || (key == gdk::Key::F10 && state.contains(gdk::ModifierType::SHIFT_MASK)) {
            open_menu(&me, &row, None);
        } else if matches!(key, gdk::Key::c | gdk::Key::C) && state.contains(gdk::ModifierType::CONTROL_MASK) {
            if let Some(number) = row_at(&me, row.index()).and_then(|r| r.number) {
                copy(&me, &number);
            }
        } else {
            return glib::Propagation::Proceed;
        }
        glib::Propagation::Stop
    });
    c.list.add_controller(keys);
    let click = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
    let me = app.clone();
    click.connect_pressed(move |_, _, x, y| {
        let Some(list) = with(&me, |c| c.list.clone()) else { return };
        if let Some(row) = list.row_at_y(y as i32) {
            list.select_row(Some(&row));
            open_menu(&me, &row, Some((x, y)));
        }
    });
    c.list.add_controller(click);
    c.root.insert_action_group("calls", Some(&menu_actions(app)));

    // The page came on screen: the phone's recent calls again, and the field ready to type in.
    let watched = Cell::new(false);
    let me = app.clone();
    c.root.connect_map(move |root| {
        if !watched.replace(true) {
            watch_width(&me, root);
        }
        with(&me, |c| c.page.borrow_mut().refresh = true);
        fit(&me);
        me.queue_render();
        let me = me.clone();
        glib::idle_add_local_once(move || focus_field(&me));
    });
    // "5 min ago" moves on while the page is open.
    let me = app.clone();
    glib::timeout_add_seconds_local(60, move || {
        if with(&me, |c| c.root.is_mapped()).unwrap_or(false) {
            me.queue_render();
        }
        glib::ControlFlow::Continue
    });
}

/// Follows the window's width (not an AdwBreakpoint: see ui/window.rs).
fn watch_width(app: &Rc<App>, root: &gtk::Box) {
    let Some(window) = root.root().and_downcast::<gtk::Window>() else { return };
    let me = app.clone();
    window.connect_default_width_notify(move |_| {
        let me = me.clone();
        glib::idle_add_local_once(move || fit(&me));
    });
    let me = app.clone();
    window.connect_maximized_notify(move |_| {
        let me = me.clone();
        glib::timeout_add_local_once(Duration::from_millis(100), move || fit(&me));
    });
}

/// Two columns with their own scrolling list, or one long page in a narrow window.
fn fit(app: &App) {
    let Some(w) = app.window() else { return };
    let width = if w.is_maximized() || w.is_fullscreen() { w.width() } else { w.default_width() };
    let narrow = width < NARROW;
    with(app, |c| {
        c.columns.set_orientation(if narrow { gtk::Orientation::Vertical } else { gtk::Orientation::Horizontal });
        c.left.set_hexpand(narrow);
        c.left.set_hexpand_set(true);
        c.list_scroll.set_vscrollbar_policy(if narrow { gtk::PolicyType::Never } else { gtk::PolicyType::Automatic });
    });
}

// ---- Opening ----

/// Opens the page on this phone.
pub fn show(app: &Rc<App>, device_id: Option<&str>) {
    if let Some(id) = device_id {
        with(app, |c| c.page.borrow_mut().chosen = Some(id.to_string()));
    }
    super::window::show_page(app, "calls");
    app.queue_render();
}

/// A `tel:` address from another app: Calls opens with the number filled in. It never dials by itself.
pub fn open_tel(app: &Rc<App>, address: &str) {
    if model::pick(&app.state.borrow().devices, None).is_none() {
        app.toast(t("calls.pair_first"));
        return;
    }
    show(app, None);
    let number = model::number_from_tel(address);
    with(app, |c| {
        c.entry.set_text(number.as_deref().unwrap_or(""));
        c.entry.set_position(-1);
    });
    if number.is_none() {
        say(app, Notice::bad(t("calls.notice.invalid")));
    }
}

fn turn_on(app: &Rc<App>) {
    if !app.settings.borrow().calls_window {
        app.update_settings(|s| s.calls_window = true);
        app.refresh();
    }
    // This phone may have its own switch, off.
    let phone = with(app, |c| c.page.borrow().phone.clone()).flatten();
    let off = phone.filter(|id| app.state.borrow().device(id).is_some_and(|d| !d.local_on(model::DIALER) || !d.local_on(model::CALLS)));
    if let Some(id) = off {
        allow(app, &id, true);
    }
}

/// This computer's Calls switch for one phone.
pub fn allow(app: &Rc<App>, device_id: &str, on: bool) {
    for key in [model::DIALER, model::CALLS] {
        let _ = app.core.client.set_feature(Some(device_id), key, on);
    }
    app.refresh();
}

// ---- Calling ----

fn row_at(app: &App, index: i32) -> Option<Row> {
    with(app, |c| c.page.borrow().rows.get(usize::try_from(index).ok()?).cloned()).flatten()
}

/// The number Enter and the Call button dial: the one typed, else the chosen row's, else the first result's. With
/// nothing typed and no row chosen there is none, so an empty field never redials.
fn primary(c: &Calls) -> Option<String> {
    let query = model::typed(&c.entry.text());
    if model::is_number(&query) {
        return Some(query);
    }
    let page = c.page.borrow();
    let chosen = c.list.selected_row().and_then(|r| page.rows.get(usize::try_from(r.index()).ok()?));
    chosen.or_else(|| page.rows.first().filter(|_| !query.is_empty())).and_then(|r| r.number.clone())
}

pub fn call_primary(app: &Rc<App>) {
    if let Some(number) = with(app, primary).flatten() {
        call_number(app, &number, None);
    }
}

fn phone_state(app: &App, id: &str) -> PhoneState {
    PhoneState::read(&app.phone(Area::Calls, id, &json!({"op": "state"})))
}

/// The phone shown, when a call may go to it now.
fn ready_phone(app: &App) -> Option<(String, View)> {
    let id = with(app, |c| c.page.borrow().phone.clone()).flatten()?;
    let view = model::view(app.state.borrow().device(&id), false);
    (view.can_call() && !phone_state(app, &id).calling).then_some((id, view))
}

/// Something of this phone is kept here to show while it is away.
fn kept(app: &App, d: &crate::state::Device) -> bool {
    let away = !d.connected && d.may_be_phone() && d.local_on(model::DIALER);
    away && {
        let s = phone_state(app, &d.id);
        s.kept_contacts || s.kept_history
    }
}

/// Contacts or calls kept here changed, or photos arrived: drawn again, the rows too.
pub fn on_phonebook(app: &Rc<App>, device_id: &str, _what: &str) {
    with(app, |c| {
        let mut page = c.page.borrow_mut();
        if page.phone.as_deref() == Some(device_id) {
            page.drawn.list.clear();
        }
    });
}

/// The contact's photo, where contacts are kept on this computer.
fn photo(app: &App, contact: i64) -> Option<gdk::Texture> {
    let id = with(app, |c| c.page.borrow().phone.clone()).flatten()?;
    let answer = app.phone(Area::Phonebook, &id, &json!({"op": "photo", "id": contact}));
    let bytes = glib::base64_decode(answer["data"].as_str()?);
    gdk::Texture::from_bytes(&glib::Bytes::from_owned(bytes)).ok()
}

fn call_number(app: &Rc<App>, number: &str, sim: Option<i64>) {
    let Some((id, _)) = ready_phone(app) else { return };
    let picked = sim.or_else(|| with(app, |c| c.page.borrow().picked.get(&id).copied()).flatten());
    let mut command = json!({"op": "call", "address": number, "prefer": app.settings.borrow().calls_sim});
    if let Some(sub) = picked {
        command["subId"] = json!(sub);
    }
    let answer = app.phone(Area::Calls, &id, &command);
    let asking = answer["error"] == "choose_sim";
    with(app, |c| c.page.borrow_mut().asking = asking.then(|| number.to_string()));
    if answer["ok"] != true && !asking {
        let name = app.state.borrow().name_of(&id);
        say(app, model::problem(answer["error"].as_str().unwrap_or(""), &name));
    }
    app.queue_render();
}

fn call_whatsapp(app: &Rc<App>, data_id: i64, video: bool) {
    let Some((id, _)) = ready_phone(app) else { return };
    let answer = app.phone(Area::Calls, &id, &json!({"op": "whatsapp", "dataId": data_id, "video": video}));
    if answer["ok"] != true {
        let name = app.state.borrow().name_of(&id);
        say(app, model::problem(answer["error"].as_str().unwrap_or(""), &name));
    }
    app.queue_render();
}

/// The SIM drop-down: a SIM is remembered (the first two slots by the setting), Ask each time forgets it.
fn remember_sim(app: &Rc<App>, index: Option<usize>) {
    let Some(id) = with(app, |c| c.page.borrow().phone.clone()).flatten() else { return };
    let sim = index.and_then(|i| phone_state(app, &id).sims.get(i).cloned());
    with(app, |c| {
        let mut page = c.page.borrow_mut();
        match &sim {
            Some(s) => page.picked.insert(id.clone(), s.sub_id),
            None => page.picked.remove(&id),
        };
    });
    let setting = match &sim {
        Some(s) => model::sim_setting(s.slot),
        None => Some("ask"),
    };
    if let Some(v) = setting {
        app.update_settings(|s| s.calls_sim = v.to_string());
    }
    app.queue_render();
}

/// "Call from which SIM?": the answer, kept for this phone until Bridgey quits.
fn answer_sim(app: &Rc<App>, sub_id: i64) {
    let number = with(app, |c| {
        let mut page = c.page.borrow_mut();
        if let Some(id) = page.phone.clone() {
            page.picked.insert(id, sub_id);
        }
        page.asking.take()
    });
    if let Some(number) = number.flatten() {
        call_number(app, &number, Some(sub_id));
    }
    focus_field(app);
}

fn escape(app: &Rc<App>) -> glib::Propagation {
    let done = with(app, |c| {
        if c.page.borrow_mut().asking.take().is_some() {
            return true;
        }
        let any = !c.entry.text().is_empty();
        if any {
            c.entry.set_text("");
        }
        any
    });
    if done != Some(true) {
        return glib::Propagation::Proceed;
    }
    focus_field(app);
    app.queue_render();
    glib::Propagation::Stop
}

fn focus_field(app: &App) {
    with(app, |c| {
        if c.entry.is_mapped() {
            c.entry.grab_focus_without_selecting();
        }
    });
}

fn focus_list(app: &App) -> glib::Propagation {
    let Some(row) = with(app, |c| c.list.row_at_index(0).map(|r| (c.list.clone(), r))).flatten() else { return glib::Propagation::Proceed };
    row.0.select_row(Some(&row.1));
    row.1.grab_focus();
    glib::Propagation::Stop
}

/// Shows what happened, and tells a screen reader.
fn say(app: &Rc<App>, notice: Notice) {
    with(app, |c| {
        c.root.announce(&notice.text, gtk::AccessibleAnnouncementPriority::Medium);
        c.page.borrow_mut().notice = Some(notice);
    });
    app.queue_render();
}

fn copy(app: &App, number: &str) {
    with(app, |c| c.root.clipboard().set_text(number));
    app.toast(t("calls.copied"));
}

/// The number's chat in WhatsApp on this computer, where an app opens those addresses.
fn whatsapp_here(app: &Rc<App>, number: &str) {
    let Some(address) = model::whatsapp_here(number) else { return };
    if !crate::platform::launch::open_uri(&address) {
        say(app, Notice::bad(t("calls.notice.no_whatsapp_here")));
    }
}

// ---- A row's menu ----

fn menu_actions(app: &Rc<App>) -> gio::SimpleActionGroup {
    let group = gio::SimpleActionGroup::new();
    let text = |name: &str, f: fn(&Rc<App>, &str)| {
        let a = gio::SimpleAction::new(name, Some(glib::VariantTy::STRING));
        let me = app.clone();
        a.connect_activate(move |_, v| {
            if let Some(v) = v.and_then(|v| v.str()) {
                f(&me, v);
            }
        });
        group.add_action(&a);
    };
    text("call", |app, number| call_number(app, number, None));
    text("copy", |app, number| copy(app, number));
    text("whatsapp-here", whatsapp_here);
    for (name, video) in [("whatsapp-voice", false), ("whatsapp-video", true)] {
        let a = gio::SimpleAction::new(name, Some(glib::VariantTy::INT64));
        let me = app.clone();
        a.connect_activate(move |_, v| {
            if let Some(id) = v.and_then(|v| v.get::<i64>()) {
                call_whatsapp(&me, id, video);
            }
        });
        group.add_action(&a);
    }
    group
}

fn menu_model(row: &Row, whatsapp: bool, can_call: bool) -> gio::Menu {
    let item = |menu: &gio::Menu, text: &str, action: &str, value: glib::Variant| {
        let i = gio::MenuItem::new(Some(text), None);
        i.set_action_and_target_value(Some(action), Some(&value));
        menu.append_item(&i);
    };
    let calls = gio::Menu::new();
    if row.numbers.is_empty() {
        if let Some(n) = row.number.as_ref().filter(|_| can_call) {
            item(&calls, t("calls.call"), "calls.call", n.to_variant());
        }
    }
    for (kind, number) in row.numbers.iter().filter(|_| can_call) {
        let text = if kind.is_empty() { number.clone() } else { format!("{kind} · {number}") };
        item(&calls, &tf("calls.call_name", &[&text]), "calls.call", number.to_variant());
    }
    if whatsapp {
        if let Some(id) = row.voice {
            item(&calls, t("calls.whatsapp_voice"), "calls.whatsapp-voice", id.to_variant());
        }
        if let Some(id) = row.video {
            item(&calls, t("calls.whatsapp_video"), "calls.whatsapp-video", id.to_variant());
        }
    }
    let menu = gio::Menu::new();
    menu.append_section(None, &calls);
    if let Some(n) = &row.number {
        let more = gio::Menu::new();
        item(&more, t("calls.menu.copy"), "calls.copy", n.to_variant());
        item(&more, t("calls.menu.whatsapp_here"), "calls.whatsapp-here", n.to_variant());
        menu.append_section(None, &more);
    }
    menu
}

/// The row's menu, at the pointer (in the list's coordinates) or under the row.
fn open_menu(app: &Rc<App>, row: &gtk::ListBoxRow, at: Option<(f64, f64)>) {
    let Some(data) = row_at(app, row.index()) else { return };
    let whatsapp = shows_whatsapp(app);
    let Some((root, list)) = with(app, |c| (c.root.clone(), c.list.clone())) else { return };
    let can_call = ready_phone(app).is_some();
    let model = menu_model(&data, whatsapp, can_call);
    if data.number.is_none() && !(whatsapp && (data.voice.is_some() || data.video.is_some())) {
        return;
    }
    let from: (gtk::Widget, f64, f64) = match at {
        Some((x, y)) => (list.upcast(), x, y),
        None => (row.clone().upcast(), f64::from(row.width()) / 2.0, f64::from(row.height())),
    };
    let point = from.0.compute_point(&root, &gtk::graphene::Point::new(from.1 as f32, from.2 as f32));
    let menu = gtk::PopoverMenu::from_model(Some(&model));
    menu.set_parent(&root);
    if let Some(p) = point {
        menu.set_pointing_to(Some(&gdk::Rectangle::new(p.x() as i32, p.y() as i32, 1, 1)));
    }
    let back = row.clone();
    menu.connect_closed(move |m| {
        let (m, back) = (m.clone(), back.clone());
        // After the chosen item's action has run.
        glib::idle_add_local_once(move || {
            m.unparent();
            if back.is_mapped() {
                back.grab_focus();
            }
        });
    });
    menu.popup();
}

/// WhatsApp voice and video buttons: the phone has WhatsApp and Settings > Phone shows them.
fn shows_whatsapp(app: &App) -> bool {
    let id = with(app, |c| c.page.borrow().phone.clone()).flatten();
    app.settings.borrow().calls_show_whatsapp && id.is_some_and(|id| phone_state(app, &id).whatsapp)
}

// ---- Drawing ----

pub fn render(app: &Rc<App>) {
    render_bar(app);
    if with(app, |c| c.root.is_mapped()) != Some(true) {
        return;
    }
    with(app, |c| draw(app, c));
}

fn draw(app: &Rc<App>, c: &Calls) {
    let st = app.state.borrow();
    let shown = {
        let mut page = c.page.borrow_mut();
        let shown = model::pick(&st.devices, page.chosen.as_deref());
        if page.phone != shown {
            page.phone = shown.clone();
            page.notice = None;
            page.asking = None;
            page.searched = None;
        }
        shown
    };
    let device = shown.as_deref().and_then(|id| st.device(id));
    let view = model::view(device, device.is_some_and(|d| kept(app, d)));
    let name = shown.as_deref().map(|id| st.name_of(id)).unwrap_or_default();

    let phones: Vec<(String, String)> = model::choices(&st.devices, shown.as_deref(), &|d| kept(app, d)).iter().map(|d| (d.id.clone(), st.name_of(&d.id))).collect();
    c.filling.set(true);
    if c.page.borrow().drawn.phones != phones {
        c.picker.set_model(Some(&gtk::StringList::new(&phones.iter().map(|p| p.1.as_str()).collect::<Vec<_>>())));
        c.page.borrow_mut().drawn.phones = phones.clone();
    }
    if let Some(i) = phones.iter().position(|p| Some(&p.0) == shown.as_ref()) {
        c.picker.set_selected(i as u32);
    }
    c.filling.set(false);
    c.picker.set_visible(phones.len() > 1);

    c.status.set_visible(!view.has_list());
    c.body.set_visible(view.has_list());
    draw_status(c, view, &name);
    let state = match shown.as_deref().filter(|_| view.has_list()) {
        Some(id) => {
            let s = ask(app, c, id, view);
            draw_page(app, c, id, view, &s, &name);
            s
        }
        None => PhoneState::default(),
    };
    draw_messages(app, c, &state, (view == View::Kept).then(|| tf("calls.away", &[&name])));
}

/// Why the phone can't call now, and what to do about it.
fn draw_status(c: &Calls, view: View, name: &str) {
    let title = match view {
        View::Ready | View::NumbersOnly | View::Kept => return,
        View::NoPhone => t("calls.pair_first").to_string(),
        View::OffHere => tf("calls.state.off_here", &[name]),
        View::NotConnected => tf("calls.notice.not_connected", &[name]),
        View::Connecting => tf("calls.state.connecting", &[name]),
        View::OffOnPhone => tf("calls.notice.disabled", &[name]),
    };
    c.status.set_title(&glib::markup_escape_text(&title));
    c.status_button.set_label(t("calls.state.turn_on"));
    c.status_button.set_visible(view == View::OffHere);
}

/// Asks the phone for what the page needs now (a new search, the recent calls again), then reads what the core keeps.
fn ask(app: &App, c: &Calls, id: &str, view: View) -> PhoneState {
    let state = phone_state(app, id);
    if view != View::Ready || !state.known {
        // What the phone found before it went away is asked for again.
        c.page.borrow_mut().searched = None;
        return state;
    }
    let query = model::typed(&c.entry.text());
    let search = (id.to_string(), query.clone(), state.contacts == "on");
    let (search_again, recents_again) = {
        let mut page = c.page.borrow_mut();
        let again = page.searched.as_ref() != Some(&search);
        page.searched = Some(search);
        (again, std::mem::take(&mut page.refresh))
    };
    if search_again {
        app.phone(Area::Calls, id, &json!({"op": "search", "query": query}));
    }
    if recents_again {
        app.phone(Area::Calls, id, &json!({"op": "recents", "limit": model::RECENTS}));
    }
    if search_again || recents_again { phone_state(app, id) } else { state }
}

fn draw_page(app: &Rc<App>, c: &Calls, id: &str, view: View, s: &PhoneState, name: &str) {
    let query = model::typed(&c.entry.text());
    if model::is_number(&query) {
        c.entry.add_css_class("title-3");
    } else {
        c.entry.remove_css_class("title-3");
    }

    // The SIM, on a phone with two.
    let sims = if view == View::Ready && s.sims.len() > 1 { s.sims.as_slice() } else { &[] };
    c.sim_box.set_visible(!sims.is_empty());
    if !sims.is_empty() {
        let names: Vec<String> = std::iter::once(t("calls.sim.ask").to_string()).chain(sims.iter().map(|s| s.label.clone())).collect();
        let picked = c.page.borrow().picked.get(id).copied();
        let selected = model::chosen_sim(sims, &app.settings.borrow().calls_sim, picked).map_or(0, |i| i as u32 + 1);
        c.filling.set(true);
        if c.page.borrow().drawn.sims != names {
            c.sim.set_model(Some(&gtk::StringList::new(&names.iter().map(String::as_str).collect::<Vec<_>>())));
            c.page.borrow_mut().drawn.sims = names;
        }
        c.sim.set_selected(selected);
        c.filling.set(false);
    }

    let now = glib::DateTime::now_local();
    let answer = app.phone(Area::Calls, id, &json!({"op": "rows", "query": query, "limit": model::RECENTS}));
    let rows = now.map(|n| model::rows(&answer, &n)).unwrap_or_default();
    let whatsapp = view == View::Ready && s.whatsapp && app.settings.borrow().calls_show_whatsapp;
    draw_rows(app, c, rows, whatsapp, view.can_call());

    let bare = c.page.borrow().rows.is_empty();
    let why = model::empty(view, s, &query, name);
    c.heading.set_label(if query.is_empty() { t("calls.recents") } else { t("calls.results") });
    let busy = s.searching || (bare && why == Empty::Loading);
    c.spinner.set_spinning(busy);
    c.spinner.set_visible(busy);
    let (text, retry) = match why {
        Empty::Loading => (String::new(), false),
        Empty::Text(text) => (text, false),
        Empty::Retry(text) => (text, true),
    };
    c.empty.set_label(&text);
    c.empty.set_visible(bare && !text.is_empty());
    c.retry.set_visible(bare && retry);

    c.call.set_sensitive(view.can_call() && !s.calling && primary(c).is_some());
}

fn draw_rows(app: &Rc<App>, c: &Calls, rows: Vec<Row>, whatsapp: bool, can_call: bool) {
    let signature = format!("{rows:?}{whatsapp}{can_call}");
    if c.page.borrow().drawn.list == signature {
        return;
    }
    // The chosen row, and the keyboard's place in the list, stay where they were.
    let selected = c.list.selected_row().and_then(|r| row_at(app, r.index())).map(|r| r.id);
    let focused = c.list.focus_child().is_some();
    {
        let mut page = c.page.borrow_mut();
        page.drawn.list = signature;
        page.rows = rows.clone();
    }
    widgets::clear_list(&c.list);
    for r in &rows {
        let photo = r.contact.and_then(|id| photo(app, id));
        c.list.append(&row_widget(app, r, whatsapp, can_call, photo));
    }
    c.list.set_visible(!rows.is_empty());
    let again = selected.and_then(|id| rows.iter().position(|r| r.id == id)).and_then(|i| c.list.row_at_index(i as i32));
    if let Some(row) = &again {
        c.list.select_row(Some(row));
    }
    if focused {
        match again.or_else(|| c.list.row_at_index(0)) {
            Some(row) => {
                row.grab_focus();
            }
            None => {
                c.entry.grab_focus_without_selecting();
            }
        }
    }
}

fn row_widget(app: &Rc<App>, r: &Row, whatsapp: bool, can_call: bool, photo: Option<gdk::Texture>) -> gtk::ListBoxRow {
    let line = gtk::Box::builder().spacing(10).build();
    line.add_css_class("activity-row");
    let letters = r.kind != Kind::Number && r.title.chars().next().is_some_and(char::is_alphabetic) && (r.kind == Kind::Contact || r.number.is_some());
    let avatar = adw::Avatar::new(36, Some(&r.title), letters);
    avatar.set_icon_name(Some(if r.kind == Kind::Number { "call-start-symbolic" } else { "avatar-default-symbolic" }));
    avatar.set_custom_image(photo.as_ref());
    avatar.set_valign(gtk::Align::Center);
    line.append(&avatar);

    let words = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(2).hexpand(true).valign(gtk::Align::Center).build();
    let one_line = |text: &str, classes: &[&str]| {
        let l = label(text, classes);
        l.set_wrap(false);
        l.set_ellipsize(gtk::pango::EllipsizeMode::End);
        l
    };
    words.append(&one_line(&r.title, &["heading"]));
    let under = gtk::Box::builder().spacing(6).build();
    if let Some(icon) = r.icon {
        let i = gtk::Image::builder().icon_name(icon).pixel_size(12).accessible_role(gtk::AccessibleRole::Presentation).build();
        i.add_css_class(if r.missed { "error" } else { "brand-dim" });
        under.append(&i);
    }
    if !r.detail.is_empty() {
        under.append(&one_line(&r.detail, &["brand-dim"]));
        words.append(&under);
    }
    line.append(&words);

    let button = |icon: &str, tip: &str, name: &str| {
        let b = icon_button(icon, tip);
        b.update_property(&[gtk::accessible::Property::Label(name)]);
        line.append(&b);
        b
    };
    if whatsapp {
        for (id, video) in [(r.voice, false), (r.video, true)] {
            let Some(id) = id else { continue };
            let (icon, tip) = if video { ("camera-video-symbolic", t("calls.whatsapp_video")) } else { ("chat-message-new-symbolic", t("calls.whatsapp_voice")) };
            let me = app.clone();
            button(icon, tip, &format!("{tip}: {}", r.title)).connect_clicked(move |_| call_whatsapp(&me, id, video));
        }
    }
    if !r.numbers.is_empty() {
        let me = app.clone();
        let tip = tf("calls.more_numbers", &[&r.title]);
        button("view-more-symbolic", &tip, &tip).connect_clicked(move |b| {
            if let Some(row) = b.ancestor(gtk::ListBoxRow::static_type()).and_downcast::<gtk::ListBoxRow>() {
                open_menu(&me, &row, None);
            }
        });
    }
    if let Some(number) = r.number.clone().filter(|_| can_call) {
        let me = app.clone();
        let name = if r.kind == Kind::Number { r.title.clone() } else { tf("calls.call_name", &[&r.title]) };
        let b = button("call-start-symbolic", t("calls.call"), &name);
        b.add_css_class("success");
        b.connect_clicked(move |_| call_number(&me, &number, None));
    }
    let row = gtk::ListBoxRow::builder().child(&line).build();
    row.update_property(&[gtk::accessible::Property::Label(&if r.detail.is_empty() { r.title.clone() } else { format!("{}. {}", r.title, r.detail) })]);
    row
}

/// "Call from which SIM?" and what happened to the last call.
/// `away`: the phone is not here, so what shows is what this computer keeps.
fn draw_messages(app: &Rc<App>, c: &Calls, s: &PhoneState, away: Option<String>) {
    let page = c.page.borrow();
    let asking = page.asking.is_some();
    let signature = format!("{:?}{:?}{away:?}", page.notice, asking.then_some(&s.sims));
    if page.drawn.messages == signature {
        return;
    }
    let notice = page.notice.clone();
    drop(page);
    c.page.borrow_mut().drawn.messages = signature;
    widgets::clear(&c.messages);
    let card = |text: &str, warn: bool| {
        let b = gtk::Box::builder().spacing(8).build();
        b.add_css_class("card");
        b.add_css_class("banner-card");
        if warn {
            b.add_css_class("warn");
        }
        let l = label(text, &[]);
        l.set_hexpand(true);
        b.append(&l);
        c.messages.append(&b);
        b
    };
    let mut focus = None;
    if let Some(text) = &away {
        card(text, false);
    }
    if asking {
        let b = card(t("calls.sim.question"), false);
        let choices = gtk::FlowBox::builder().selection_mode(gtk::SelectionMode::None).column_spacing(6).row_spacing(6).max_children_per_line(4).halign(gtk::Align::End).build();
        choices.update_property(&[gtk::accessible::Property::Label(t("calls.sim.question"))]);
        for sim in &s.sims {
            let pick = text_button(&sim.label);
            pick.set_use_underline(false);
            let (me, sub) = (app.clone(), sim.sub_id);
            pick.connect_clicked(move |_| answer_sim(&me, sub));
            choices.append(&pick);
            focus.get_or_insert(pick);
        }
        choices.set_hexpand(true);
        b.append(&choices);
        let cancel = icon_button("window-close-symbolic", t("common.cancel"));
        let me = app.clone();
        cancel.connect_clicked(move |_| {
            escape(&me);
        });
        b.append(&cancel);
    }
    if let Some(n) = notice.filter(|_| !asking) {
        let b = card(&n.text, !n.good);
        let close = icon_button("window-close-symbolic", t("common.dismiss"));
        let me = app.clone();
        close.connect_clicked(move |_| {
            with(&me, |c| c.page.borrow_mut().notice = None);
            focus_field(&me);
            me.queue_render();
        });
        b.append(&close);
    }
    c.messages.set_visible(c.messages.first_child().is_some());
    if let Some(first) = focus {
        glib::idle_add_local_once(move || {
            first.grab_focus();
        });
    }
}

// ---- The call card ----

/// The phone's call, over every page: who, on which phone, and the phone's own buttons.
fn render_bar(app: &Rc<App>) {
    let ended = with(app, |c| {
        let st = app.state.borrow();
        let mut page = c.page.borrow_mut();
        page.hidden.retain(|(key, _)| st.notifications.iter().any(|n| &n.key() == key));
        let call = model::card(&st.notifications, &page.hidden);
        let actions = call.map(|n| model::call_actions(n, 2)).unwrap_or_default();
        let signature = call.map(|n| format!("{:?}{:?}{}{:?}", n.key(), n.n.title, model::call_status(n), actions.iter().map(|i| &n.n.actions[*i].title).collect::<Vec<_>>())).unwrap_or_default();
        if page.drawn.bar == signature {
            return false;
        }
        page.drawn.bar = signature;
        let ended = std::mem::replace(&mut page.in_call, call.is_some()) && call.is_none();
        drop(page);
        c.bar.set_visible(call.is_some());
        c.bar.set_reveal_child(call.is_some());
        c.bar.set_child(call.map(|n| call_card(app, n, &actions)).as_ref());
        ended
    });
    // The call that ended shows in the phone's call log a moment later.
    if ended == Some(true) {
        let me = app.clone();
        glib::timeout_add_local_once(RECENTS_AFTER_CALL, move || {
            with(&me, |c| c.page.borrow_mut().refresh = true);
            me.queue_render();
        });
    }
}

fn call_card(app: &Rc<App>, n: &crate::state::PhoneNotice, actions: &[usize]) -> gtk::Box {
    let (caller, status) = (model::caller(n), model::call_status(n));
    let card = gtk::Box::builder().spacing(12).margin_start(12).margin_end(12).margin_top(4).margin_bottom(6).build();
    card.add_css_class("card");
    card.add_css_class("banner-card");
    card.set_accessible_role(gtk::AccessibleRole::Group);
    card.update_property(&[gtk::accessible::Property::Label(&format!("{status}: {caller}"))]);
    let words = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(2).hexpand(true).valign(gtk::Align::Center).build();
    let who = label(&caller, &["heading"]);
    who.set_wrap(false);
    who.set_ellipsize(gtk::pango::EllipsizeMode::End);
    words.append(&who);
    words.append(&label(&status, &["caption"]));
    card.append(&words);
    for i in actions {
        let title = &n.n.actions[*i].title;
        let b = gtk::Button::builder().label(title).valign(gtk::Align::Center).build();
        match model::role(title) {
            Role::Answer => b.add_css_class("suggested-action"),
            Role::End => b.add_css_class("destructive-action"),
            Role::Other => {}
        }
        let (me, key, action) = (app.clone(), n.key(), format!("a{i}"));
        b.connect_clicked(move |_| me.notice_action(&key, &action, None));
        card.append(&b);
    }
    let hide = icon_button("window-close-symbolic", t("calls.card.hide"));
    let (me, key) = (app.clone(), (n.key(), caller));
    hide.connect_clicked(move |_| {
        with(&me, |c| c.page.borrow_mut().hidden.insert(key.clone()));
        me.queue_render();
    });
    card.append(&hide);
    card
}

// ---- The phone's answers ----

/// An `Event::Phone` of this area: `what`, the request or stream `id`, and its detail (rust/client documents both).
/// `changed` needs nothing here: the page is drawn again after every event.
pub fn on_phone(app: &Rc<App>, device_id: &str, what: &str, _id: u64, detail: &Value) {
    if what != "call" || with(app, |c| c.page.borrow().phone.as_deref() == Some(device_id)) != Some(true) {
        return;
    }
    let field = |k: &str| detail[k].as_str().unwrap_or("");
    let name = app.state.borrow().name_of(device_id);
    if let Some(notice) = model::notice(field("result"), field("via"), field("reason"), &name) {
        say(app, notice);
    }
}

// ---- Tests ----

/// The control socket's view of the page (`control.rs`, a separate profile only).
pub fn test_state(app: &App) -> Value {
    with(app, |c| {
        let page = c.page.borrow();
        json!({
            "ok": true, "phone": page.phone, "view": format!("{:?}", page.phone.as_deref().and_then(|id| app.state.borrow().device(id).cloned()).map_or(View::NoPhone, |d| model::view(Some(&d), kept(app, &d)))),
            "query": c.entry.text().to_string(), "canCall": c.call.is_sensitive(), "askingSim": page.asking.is_some(),
            "sim": c.sim.selected(), "notice": page.notice.as_ref().map(|n| n.text.clone()), "good": page.notice.as_ref().map(|n| n.good),
            "rows": page.rows.iter().map(|r| json!({"title": r.title, "detail": r.detail, "number": r.number, "voice": r.voice, "video": r.video})).collect::<Vec<_>>(),
            "empty": c.empty.is_visible().then(|| c.empty.text().to_string()), "callCard": page.in_call,
        })
    })
    .unwrap_or_else(|| json!({"ok": false}))
}

/// `type <text>`, `call`, `sim <index>` (the answer to the question), `whatsapp <row> <voice|video>`.
pub fn test_do(app: &Rc<App>, what: &str) -> Value {
    let (command, rest) = what.split_once(' ').unwrap_or((what, ""));
    match command {
        "type" => {
            with(app, |c| c.entry.set_text(rest));
        }
        "call" => call_primary(app),
        "sim" => {
            let id = with(app, |c| c.page.borrow().phone.clone()).flatten();
            let sim = id.and_then(|id| phone_state(app, &id).sims.get(rest.parse::<usize>().ok()?).cloned());
            let Some(sim) = sim else { return json!({"ok": false, "error": "no sim"}) };
            answer_sim(app, sim.sub_id);
        }
        "whatsapp" => {
            let (i, kind) = rest.split_once(' ').unwrap_or((rest, "voice"));
            let video = kind == "video";
            let id = row_at(app, i.parse().unwrap_or(0)).and_then(|r| if video { r.video } else { r.voice });
            let Some(id) = id else { return json!({"ok": false, "error": "no WhatsApp"}) };
            call_whatsapp(app, id, video);
        }
        _ => return json!({"ok": false, "error": "unknown"}),
    }
    json!({"ok": true})
}
