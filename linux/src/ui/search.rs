//! Words that find a setting in Settings' search and are never shown, as on the Mac (SettingsSearchRegistry.swift): "ring" finds
//! Find device. Adwaita's search reads a row's title and the line under it, and has no place for more. So while the search is
//! open, and the pages are behind it, the words stand in that line; the results show only titles.

use std::cell::RefCell;

use adw::prelude::*;
use gtk::glib;

use crate::i18n::t;

/// By the key of the setting's title. English and Russian together: people search in either.
const WORDS: &[(&str, &str)] = &[
    ("pair.title", "add device connect link invite qr добавить устройство приглашение"),
    ("settings.away", "relay remote internet other network vpn tailscale ретранслятор другая сеть интернет"),
    ("settings.battery", "charge power low battery заряд питание"),
    ("settings.find", "ring lost locate sound найти позвонить потерял звук"),
    ("settings.ping", "alert test сигнал проверка"),
    ("settings.clipboard", "copy paste копировать вставить"),
    ("settings.auto_clipboard", "copy paste password копировать вставить пароль"),
    ("settings.background_clipboard", "copy paste wayland gnome копировать вставить"),
    ("settings.files", "send transfer folder share передача отправить"),
    ("settings.receive_folder", "download save location загрузки"),
    ("settings.file_notifications", "alert received уведомление"),
    ("settings.file_manager", "right-click nautilus nemo dolphin context menu правая кнопка контекстное меню"),
    ("settings.links", "url web browser браузер сайт"),
    ("settings.open_links", "url web browser браузер сайт"),
    ("settings.notifications", "alerts mirror оповещения"),
    ("settings.banners", "alerts pop-up popup оповещения всплывающие"),
    ("settings.history", "notification history past alerts история"),
    ("settings.codes", "otp one-time sms verification одноразовый смс"),
    ("settings.codes_email", "otp gmail outlook proton spark mail почта"),
    ("settings.copy_codes", "otp clipboard буфер обмена"),
    ("messages.title", "sms mms texts reply смс сообщения ответить"),
    ("messages.keep", "sms history save смс история"),
    ("messages.forget", "sms delete clear смс очистить"),
    ("calls.settings.window", "phone dial keypad sim набор номера клавиатура"),
    ("calls.settings.show_whatsapp", "video видео"),
    ("screen.settings_switch", "mirror cast control mouse трансляция управление мышь"),
    ("settings.media", "music player play pause volume spotify mpris музыка громкость пауза"),
    ("settings.previews", "privacy text приватность текст"),
    ("settings.presence", "active idle input alerts активность"),
    ("settings.clear_activity", "history delete erase история удалить"),
    ("settings.data", "keys storage where ключи хранение"),
    ("settings.channel", "beta nightly stable release бета"),
    ("settings.auto_update", "update upgrade обновление"),
    ("settings.version", "update upgrade about обновление"),
    ("settings.autostart", "startup autostart boot login автозапуск"),
    ("settings.keep_running", "background quit close tray фон закрыть трей"),
    ("settings.app_menu", "launcher icon shortcut значок ярлык"),
    ("settings.sync", "same settings синхронизация одинаковые"),
    ("settings.appearance", "theme dark light тема тёмная светлая"),
    ("settings.reduce_motion", "animation accessibility анимация"),
];

type Line = (adw::ActionRow, Option<glib::GString>);

/// Every widget under `w`, Settings' own parts included.
fn walk(w: &gtk::Widget, f: &mut impl FnMut(&gtk::Widget)) {
    f(w);
    let mut child = w.first_child();
    while let Some(c) = child {
        walk(&c, f);
        child = c.next_sibling();
    }
}

fn find<T: glib::prelude::IsA<gtk::Widget>>(root: &gtk::Widget, wanted: impl Fn(&T) -> bool) -> Option<T> {
    let mut found = None;
    walk(root, &mut |w| {
        if found.is_none() {
            found = w.downcast_ref::<T>().filter(|x| wanted(x)).cloned();
        }
    });
    found
}

/// On one of Settings' own pages, which have names. Adwaita shows what it found on a page of its own, without one.
fn on_page(row: &adw::ActionRow) -> bool {
    let page = row.ancestor(adw::PreferencesPage::static_type()).and_downcast::<adw::PreferencesPage>();
    page.is_some_and(|p| p.name().is_some_and(|n| !n.is_empty()))
}

fn toggle(dialog: &adw::PreferencesDialog) -> Option<gtk::ToggleButton> {
    find(dialog.upcast_ref(), |b: &gtk::ToggleButton| b.icon_name().is_some_and(|i| i == "edit-find-symbolic"))
}

/// Puts the words in place whenever the search opens, and takes them away before the pages are back.
pub fn attach(dialog: &adw::PreferencesDialog) {
    let Some(button) = toggle(dialog) else { return };
    // The rows with their own lines, while the words stand there.
    let lines: RefCell<Vec<Line>> = RefCell::default();
    let weak = dialog.downgrade();
    button.connect_active_notify(move |b| {
        for (row, line) in lines.borrow_mut().drain(..) {
            row.set_subtitle(line.as_deref().unwrap_or_default());
        }
        let Some(dialog) = weak.upgrade().filter(|_| b.is_active()) else { return };
        let mut rows = Vec::new();
        walk(dialog.upcast_ref(), &mut |w| {
            let Some(row) = w.downcast_ref::<adw::ActionRow>().filter(|r| on_page(r)) else { return };
            let title = row.title();
            if let Some((_, words)) = WORDS.iter().find(|(key, _)| super::prefs::esc(t(key)) == title.as_str()) {
                rows.push((row.clone(), row.subtitle(), *words));
            }
        });
        for (row, line, words) in rows {
            row.set_subtitle(&format!("{} {words}", line.as_deref().unwrap_or_default()));
            lines.borrow_mut().push((row, line));
        }
    });
}

/// For the smoke test: types into the search, or closes it when `text` is empty.
pub fn test_type(dialog: &adw::PreferencesDialog, text: &str) -> bool {
    // A drop-down on a page has a search field of its own.
    let field = |e: &gtk::SearchEntry| e.ancestor(adw::PreferencesPage::static_type()).is_none();
    let (Some(button), Some(entry)) = (toggle(dialog), find(dialog.upcast_ref(), field)) else { return false };
    button.set_active(!text.is_empty());
    entry.set_text(text);
    true
}

/// For the smoke test: the titles the search shows now.
pub fn test_results(dialog: &adw::PreferencesDialog) -> Vec<String> {
    let mut out = Vec::new();
    walk(dialog.upcast_ref(), &mut |w| {
        if let Some(row) = w.downcast_ref::<adw::ActionRow>().filter(|r| r.is_mapped() && !on_page(r)) {
            out.push(row.title().to_string());
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_word_belongs_to_a_setting_once() {
        for (n, (key, words)) in WORDS.iter().enumerate() {
            assert!(!t(key).is_empty() && t(key) != *key, "{key} is no setting");
            assert!(WORDS[n + 1..].iter().all(|(other, _)| other != key), "{key} twice");
            assert!(words.split_whitespace().count() <= 12 && !words.contains(['&', '<']), "{key}");
        }
        let finds = |word: &str| WORDS.iter().filter(|(_, w)| w.split(' ').any(|x| x == word)).map(|(k, _)| *k).collect::<Vec<_>>();
        assert_eq!(finds("ring"), ["settings.find"]);
        assert_eq!(finds("автозапуск"), ["settings.autostart"]);
    }
}
