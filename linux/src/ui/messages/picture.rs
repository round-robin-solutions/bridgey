//! Pictures in messages: asked for when shown, kept in memory while their conversation is open (as the session client
//! promises), and opened in Bridgey itself, so nothing is written to disk until the person saves one.

use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, gio, glib};

use crate::app::App;
use crate::i18n::{t, tf};
use crate::ui::widgets::{self, icon_button, label};

/// The longest side of a picture in a message.
const SIDE: f64 = 280.0;

#[derive(Clone)]
pub enum Image {
    Asked,
    Ready { texture: gdk::Texture, bytes: Rc<Vec<u8>> },
    Failed,
}

impl Image {
    pub fn decode(bytes: Vec<u8>) -> Image {
        match gdk::Texture::from_bytes(&glib::Bytes::from(&bytes)) {
            Ok(texture) => Image::Ready { texture, bytes: Rc::new(bytes) },
            Err(_) => Image::Failed,
        }
    }

    /// Which of its faces `paint` shows, to draw it again only when that changes.
    pub fn face(image: Option<&Image>) -> u8 {
        match image {
            None => 1,
            Some(Image::Asked) => 2,
            Some(Image::Ready { .. }) => 3,
            Some(Image::Failed) => 4,
        }
    }
}

/// Draws a picture's button: the picture, that it loads, or why it does not. None: the phone is away.
pub fn paint(button: &gtk::Button, image: Option<&Image>) {
    button.set_tooltip_text(None);
    let note = |text: &str| {
        button.set_child(Some(&label(text, &["brand-dim"])));
        button.set_sensitive(false);
        button.update_property(&[gtk::accessible::Property::Label(text)]);
    };
    match image {
        Some(Image::Ready { texture, .. }) => {
            let (w, h) = (f64::from(texture.width().max(1)), f64::from(texture.height().max(1)));
            let scale = (SIDE / w).min(SIDE / h).min(1.0);
            let picture = gtk::Picture::builder().paintable(texture).content_fit(gtk::ContentFit::Contain).can_shrink(true).build();
            picture.set_size_request((w * scale).max(24.0) as i32, (h * scale).max(24.0) as i32);
            button.set_child(Some(&picture));
            button.set_sensitive(true);
            button.set_tooltip_text(Some(t("messages.picture.open")));
            button.update_property(&[gtk::accessible::Property::Label(t("messages.picture.open"))]);
        }
        Some(Image::Asked) => {
            let spinner = gtk::Spinner::builder().spinning(true).width_request(24).height_request(24).margin_top(24).margin_bottom(24).margin_start(48).margin_end(48).build();
            button.set_child(Some(&spinner));
            button.set_sensitive(false);
            button.set_tooltip_text(Some(t("messages.picture.loading")));
            button.update_property(&[gtk::accessible::Property::Label(t("messages.picture.loading"))]);
        }
        Some(Image::Failed) => note(t("messages.picture.failed")),
        None => note(t("messages.picture")),
    }
}

fn extension(bytes: &[u8]) -> &'static str {
    match bytes {
        [0x89, b'P', b'N', b'G', ..] => "png",
        [b'G', b'I', b'F', ..] => "gif",
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => "webp",
        _ => "jpg",
    }
}

pub fn copy(app: &Rc<App>, texture: &gdk::Texture) {
    if let Some(d) = gdk::Display::default() {
        d.clipboard().set_texture(texture);
        app.toast(t("messages.copied"));
    }
}

pub fn save(app: &Rc<App>, bytes: &Rc<Vec<u8>>, date: i64) {
    let stamp = glib::DateTime::from_unix_local(date / 1000).ok().and_then(|d| d.format("%Y-%m-%d %H.%M").ok()).map(|s| s.to_string()).unwrap_or_default();
    let name = format!("{} {stamp}.{}", t("messages.picture"), extension(bytes));
    let dialog = gtk::FileDialog::builder().title(t("messages.picture.save")).initial_name(name).modal(true).build();
    if let Some(pictures) = glib::user_special_dir(glib::UserDirectory::Pictures) {
        dialog.set_initial_folder(Some(&gio::File::for_path(pictures)));
    }
    let (me, bytes) = (app.clone(), bytes.clone());
    dialog.save(app.window().as_ref(), None::<&gio::Cancellable>, move |res| {
        // An error here is the person closing the dialog.
        let Some(path) = res.ok().and_then(|f| f.path()) else { return };
        if let Err(e) = std::fs::write(&path, bytes.as_slice()) {
            me.toast(&tf("messages.picture.not_saved", &[&e.to_string()]));
        }
    });
}

/// The picture in full, with Copy and Save.
pub fn open(app: &Rc<App>, texture: &gdk::Texture, bytes: &Rc<Vec<u8>>, date: i64) {
    let picture = gtk::Picture::builder().paintable(texture).content_fit(gtk::ContentFit::ScaleDown).can_shrink(true).hexpand(true).vexpand(true).build();
    picture.update_property(&[gtk::accessible::Property::Label(t("messages.picture"))]);
    let header = adw::HeaderBar::new();
    let copy_button = icon_button("edit-copy-symbolic", t("messages.picture.copy"));
    let save_button = icon_button("document-save-symbolic", t("messages.picture.save"));
    header.pack_start(&save_button);
    header.pack_start(&copy_button);
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&picture));
    let dialog = adw::Dialog::builder().title(t("messages.picture")).child(&view).content_width(texture.width().clamp(360, 1000)).content_height(texture.height().clamp(240, 760) + 48).build();
    widgets::keep_after_close(&dialog);
    let (me, tex) = (app.clone(), texture.clone());
    copy_button.connect_clicked(move |_| copy(&me, &tex));
    let (me, b) = (app.clone(), bytes.clone());
    save_button.connect_clicked(move |_| save(&me, &b, date));
    dialog.present(app.window().as_ref());
}
