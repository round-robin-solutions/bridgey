//! The window and its pages, on GTK4 and libadwaita. Pages are drawn from the state again after each change
//! (`App::queue_render`); lists are short, so this stays cheap and simple.

pub mod account;
pub mod calls;
pub mod home;
pub mod messages;
pub mod notices;
pub mod pair;
pub mod phone_files;
pub mod phone_screen;
pub mod prefs;
pub mod search;
pub mod style;
pub mod sync;
pub mod widgets;
pub mod window;
