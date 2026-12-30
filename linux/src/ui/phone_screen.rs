//! The phone's screen, in a window of its own per phone, with control of the phone from it.

use std::rc::Rc;

use serde_json::Value;

use crate::app::App;

/// Asks the phone to show its screen and opens its window.
pub fn open(_app: &Rc<App>, _device_id: &str) {}

/// Follows the state after a change (the phone went away, the theme changed).
pub fn render(_app: &Rc<App>) {}

/// Ends every stream; called when Bridgey quits.
pub fn close_all(_app: &Rc<App>) {}

/// An `Event::Phone` of `Area::Screen`: `what`, the stream `id`, and its detail (rust/client/src/screen.rs).
pub fn on_phone(_app: &Rc<App>, _device_id: &str, _what: &str, _id: u64, _detail: &Value) {}
