//! The menu of a conversation or a message: right click, a long press, or the Menu key (Shift+F10) on its row.

use adw::prelude::*;
use gtk::{gdk, gio, glib};

pub struct Item {
    label: String,
    run: Box<dyn Fn()>,
}

pub fn item(label: &str, run: impl Fn() + 'static) -> Item {
    Item { label: label.to_string(), run: Box::new(run) }
}

/// Gives `row` a menu, built when it is asked for. The popover hangs on `host` (the page), so a row that goes away
/// while its menu is open takes nothing with it.
pub fn attach(host: &gtk::Box, row: &gtk::ListBoxRow, build: impl Fn() -> Vec<Item> + 'static) {
    let build = std::rc::Rc::new(build);
    row.update_property(&[gtk::accessible::Property::HasPopup(true), gtk::accessible::Property::KeyShortcuts("Shift+F10")]);
    let click = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).propagation_phase(gtk::PropagationPhase::Capture).build();
    let (h, r, b) = (host.clone(), row.downgrade(), build.clone());
    click.connect_pressed(move |gesture, _, x, y| {
        let Some(row) = r.upgrade() else { return };
        gesture.set_state(gtk::EventSequenceState::Claimed);
        popup(&h, &row, Some((x, y)), b());
    });
    row.add_controller(click);
    let press = gtk::GestureLongPress::builder().touch_only(true).build();
    let (h, r, b) = (host.clone(), row.downgrade(), build.clone());
    press.connect_pressed(move |gesture, x, y| {
        let Some(row) = r.upgrade() else { return };
        gesture.set_state(gtk::EventSequenceState::Claimed);
        popup(&h, &row, Some((x, y)), b());
    });
    row.add_controller(press);
    let keys = gtk::EventControllerKey::new();
    let (h, r) = (host.clone(), row.downgrade());
    keys.connect_key_pressed(move |_, key, _, state| {
        let asked = key == gdk::Key::Menu || (key == gdk::Key::F10 && state.contains(gdk::ModifierType::SHIFT_MASK));
        let Some(row) = r.upgrade().filter(|_| asked) else { return glib::Propagation::Proceed };
        popup(&h, &row, None, build());
        glib::Propagation::Stop
    });
    row.add_controller(keys);
}

fn popup(host: &gtk::Box, row: &gtk::ListBoxRow, at: Option<(f64, f64)>, items: Vec<Item>) {
    if items.is_empty() {
        return;
    }
    let group = gio::SimpleActionGroup::new();
    let model = gio::Menu::new();
    for (i, item) in items.into_iter().enumerate() {
        let action = gio::SimpleAction::new(&format!("i{i}"), None);
        model.append(Some(&item.label), Some(&format!("context.i{i}")));
        action.connect_activate(move |_, _| (item.run)());
        group.add_action(&action);
    }
    host.insert_action_group("context", Some(&group));
    let (x, y) = at.unwrap_or((f64::from(row.width()) / 2.0, f64::from(row.height()) / 2.0));
    let point = row.compute_point(host, &gtk::graphene::Point::new(x as f32, y as f32)).unwrap_or_else(gtk::graphene::Point::zero);
    let pop = gtk::PopoverMenu::from_model(Some(&model));
    pop.set_parent(host);
    pop.set_has_arrow(false);
    pop.set_halign(gtk::Align::Start);
    pop.set_pointing_to(Some(&gdk::Rectangle::new(point.x() as i32, point.y() as i32, 1, 1)));
    let back = row.downgrade();
    let by_key = at.is_none();
    pop.connect_closed(move |pop| {
        let (pop, back) = (pop.clone(), back.clone());
        // Once the chosen item has run.
        glib::idle_add_local_once(move || {
            pop.unparent();
            if let Some(row) = back.upgrade().filter(|_| by_key) {
                row.grab_focus();
            }
        });
    });
    pop.popup();
}
