//! Settings that stay the same on a person's devices (rust/client/src/settings_sync.rs): a small mark on a setting's row while
//! another device has a different value, and behind it, or a right click or long press on the row, what each device has,
//! Apply to all and Only on this computer. Nothing shows while every device agrees.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use bridgey_core::phone::Area;
use gtk::gdk;
use serde_json::{json, Value};

use super::widgets::{icon_button, label};
use crate::app::App;
use crate::i18n::{t, tf};
use crate::settings::AppSettings;

struct Row {
    key: &'static str,
    row: adw::SwitchRow,
    mark: gtk::Button,
    get: fn(&AppSettings) -> bool,
}

thread_local! {
    static ROWS: RefCell<Vec<Row>> = const { RefCell::new(Vec::new()) };
    /// The device whose question is on screen.
    static ASKING: RefCell<Option<String>> = const { RefCell::new(None) };
}

fn command(app: &App, command: Value) -> Value {
    app.phone(Area::Settings, "", &command)
}

/// Settings was opened again: the rows of the last time are gone.
pub fn forget_rows() {
    ROWS.with(|r| r.borrow_mut().clear());
}

/// Gives a switch its mark and its choices.
pub fn row(app: &Rc<App>, key: &'static str, row: adw::SwitchRow, get: fn(&AppSettings) -> bool) -> adw::SwitchRow {
    let mark = icon_button("emblem-synchronizing-symbolic", t("sync.mark"));
    mark.set_visible(false);
    row.add_prefix(&mark);
    // The row keeps a gap for whatever is in front of its title, shown or not: it goes with the mark.
    if let Some(front) = mark.parent() {
        mark.bind_property("visible", &front, "visible").sync_create().build();
    }
    let (me, r) = (app.clone(), row.clone());
    mark.connect_clicked(move |_| choices(&me, key, &r));
    let right = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
    let (me, r) = (app.clone(), row.clone());
    right.connect_pressed(move |_, _, _, _| choices(&me, key, &r));
    row.add_controller(right);
    let long = gtk::GestureLongPress::builder().touch_only(true).build();
    let (me, r) = (app.clone(), row.clone());
    long.connect_pressed(move |_, _, _| choices(&me, key, &r));
    row.add_controller(long);
    ROWS.with(|rows| rows.borrow_mut().push(Row { key, row: row.clone(), mark, get }));
    row
}

/// The rows as they are now: their values, which another device may have changed, and their marks.
pub fn render(app: &Rc<App>) {
    if ROWS.with(|r| r.borrow().is_empty()) {
        return;
    }
    let state = command(app, json!({"op": "state"}));
    let settings = app.settings.borrow().clone();
    // Setting a row calls back into the settings: outside the borrow of ROWS.
    let rows: Vec<_> = ROWS.with(|r| r.borrow().iter().map(|r| (r.key, r.row.clone(), r.mark.clone(), r.get)).collect());
    for (key, row, mark, get) in rows {
        row.set_active(get(&settings));
        mark.set_visible(settings.sync_settings && state["rows"][key]["there"].as_array().is_some_and(|t| !t.is_empty()));
    }
}

fn value(v: &Value) -> &'static str {
    if v == true { t("sync.on") } else { t("sync.off") }
}

fn choices(app: &Rc<App>, key: &'static str, row: &adw::SwitchRow) {
    if !app.settings.borrow().sync_settings {
        return;
    }
    let state = command(app, json!({"op": "state"}))["rows"][key].clone();
    let there = state["there"].as_array().cloned().unwrap_or_default();
    let popover = gtk::Popover::builder().build();
    popover.set_parent(row);
    popover.connect_closed(|p| {
        let p = p.clone();
        gtk::glib::idle_add_local_once(move || p.unparent());
    });
    let list = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(8).margin_top(6).margin_bottom(6).margin_start(6).margin_end(6).build();
    if !there.is_empty() {
        list.append(&label(&tf("sync.device", &[t("settings.this_computer"), value(&state["here"])]), &[]));
        for d in &there {
            list.append(&label(&tf("sync.device", &[d["name"].as_str().unwrap_or(""), value(&d["value"])]), &[]));
        }
        let all = super::widgets::text_button(t("sync.apply_all"));
        let (me, p) = (app.clone(), popover.clone());
        all.connect_clicked(move |_| {
            p.popdown();
            command(&me, json!({"op": "apply_to_all", "key": key}));
        });
        list.append(&all);
    }
    let only = gtk::CheckButton::builder().label(t("sync.only_here")).active(state["pinned"] == true).build();
    let me = app.clone();
    only.connect_toggled(move |c| {
        command(&me, json!({"op": "pin", "key": key, "on": c.is_active()}));
    });
    list.append(&only);
    popover.set_child(Some(&list));
    popover.popup();
}

/// "Use the same settings as <device>?": once for each device. Closed without an answer, it is asked again next time.
pub fn ask(app: &Rc<App>) {
    let state = command(app, json!({"op": "state"}));
    let first = state["questions"].as_array().and_then(|q| q.first().cloned());
    let Some(question) = first else { return };
    let device = question["deviceId"].as_str().unwrap_or("").to_string();
    if ASKING.with(|a| a.borrow().is_some()) {
        return;
    }
    ASKING.with(|a| *a.borrow_mut() = Some(device.clone()));
    let name = question["name"].as_str().unwrap_or("");
    let title = if name.is_empty() { t("sync.title_list").to_string() } else { tf("sync.title", &[name]) };
    let dialog = adw::AlertDialog::new(Some(&title), None);
    super::widgets::keep_after_close(&dialog);
    dialog.add_response("keep", t("sync.keep"));
    dialog.add_response("use", t("sync.use"));
    let me = app.clone();
    dialog.connect_response(None, move |_, answer| {
        ASKING.with(|a| a.borrow_mut().take());
        if answer != "use" && answer != "keep" {
            return;
        }
        command(&me, json!({"op": "answer", "device": device, "use": answer == "use"}));
        ask(&me);
    });
    dialog.present(app.window().as_ref());
}
