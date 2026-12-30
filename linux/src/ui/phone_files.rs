//! Files. Built in `build`, drawn again from its own state in `render` (called after every change), told about the phone's
//! answers in `on_phone`. Which phone it shows is `show`'s device, else the first one ready.

use std::rc::Rc;

use adw::prelude::*;
use serde_json::Value;

use crate::app::App;

pub struct PhoneFiles {
    pub root: gtk::Box,
}

pub fn build(_app: &Rc<App>) -> PhoneFiles {
    PhoneFiles { root: gtk::Box::new(gtk::Orientation::Vertical, 0) }
}

/// Opens the page on this phone.
pub fn show(app: &Rc<App>, _device_id: Option<&str>) {
    super::window::show_page(app, "phone_files");
}

pub fn render(_app: &Rc<App>) {}

/// An `Event::Phone` of this area: `what`, the request or stream `id`, and its detail (rust/client documents both).
pub fn on_phone(_app: &Rc<App>, _device_id: &str, _what: &str, _id: u64, _detail: &Value) {}
