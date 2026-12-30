//! Settings in the six groups the Mac and Android use (Devices, Sharing, Phone, Control, Privacy, App), with search.
//! Every setting has one home; per-device switches live with each paired device.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};

use super::widgets::text_button;
use crate::app::{App, UpdateStatus};
use crate::edition;
use crate::i18n::{t, tf};
use crate::platform::clipboard::Mode;
use crate::settings::{AppSettings, Theme};

struct Prefs {
    dialog: adw::PreferencesDialog,
    devices_group: adw::PreferencesGroup,
    device_rows: RefCell<Vec<gtk::Widget>>,
    devices_drawn: RefCell<String>,
    connect_status: adw::ActionRow,
    update_status: adw::ActionRow,
    update_button: gtk::Button,
    tray_row: adw::ActionRow,
    clipboard_row: adw::ActionRow,
    account_row: adw::ActionRow,
}

thread_local! {
    static OPEN: RefCell<Option<Rc<Prefs>>> = const { RefCell::new(None) };
}

pub fn esc(s: &str) -> String {
    glib::markup_escape_text(s).to_string()
}

/// A setting is its name and a switch. `subtitle` only where a person would choose wrongly without it: something leaves this
/// computer, a copy is kept or deleted, or others can read it. The rest is in the user guide.
fn switch(app: &Rc<App>, title: &str, subtitle: &str, get: fn(&AppSettings) -> bool, set: fn(&mut AppSettings, bool)) -> adw::SwitchRow {
    let row = adw::SwitchRow::builder().title(esc(title)).active(get(&app.settings.borrow())).build();
    if !subtitle.is_empty() {
        row.set_subtitle(&esc(subtitle));
    }
    let me = app.clone();
    row.connect_active_notify(move |r| {
        let on = r.is_active();
        if get(&me.settings.borrow()) != on {
            me.update_settings(|s| set(s, on));
        }
    });
    row
}

/// A setting the other apps have too: its switch, with its part in settings sync.
fn shared(app: &Rc<App>, key: &'static str, title: &str, subtitle: &str, get: fn(&AppSettings) -> bool, set: fn(&mut AppSettings, bool)) -> adw::SwitchRow {
    super::sync::row(app, key, switch(app, title, subtitle, get, set), get)
}

/// Rows that belong together. A title only where the rows do not say it themselves.
fn group(title: &str) -> adw::PreferencesGroup {
    adw::PreferencesGroup::builder().title(esc(title)).build()
}

/// Contacts or Call history: its switch, and under it the phones it is allowed for.
fn phonebook(app: &Rc<App>, title: &str, get: fn(&AppSettings) -> bool, set: fn(&mut AppSettings, bool), allowed: fn(&mut AppSettings) -> &mut Vec<String>) -> adw::ExpanderRow {
    let on = get(&app.settings.borrow());
    let row = adw::ExpanderRow::builder().title(title).subtitle(t("calls.settings.copy")).show_enable_switch(true).enable_expansion(on).expanded(on).build();
    let me = app.clone();
    row.connect_enable_expansion_notify(move |r| me.update_settings(|s| set(s, r.enables_expansion())));
    let phones: Vec<(String, String)> = {
        let st = app.state.borrow();
        st.devices.iter().filter(|d| d.may_be_phone()).map(|d| (d.id.clone(), st.name_of(&d.id))).collect()
    };
    for (id, name) in phones {
        let chosen = allowed(&mut app.settings.borrow().clone()).contains(&id);
        let phone = adw::SwitchRow::builder().title(esc(&name)).active(chosen).build();
        let me = app.clone();
        phone.connect_active_notify(move |r| {
            me.update_settings(|s| {
                let list = allowed(s);
                list.retain(|a| a != &id);
                if r.is_active() {
                    list.push(id.clone());
                }
            })
        });
        row.add_row(&phone);
    }
    row
}

fn page(title: &str, icon: &str, name: &str) -> adw::PreferencesPage {
    adw::PreferencesPage::builder().title(title).icon_name(icon).name(name).build()
}

fn connect_text(state: &str) -> &'static str {
    match state {
        "online" => t("connect.online"),
        "connecting" => t("connect.connecting"),
        "unreachable" => t("connect.unreachable"),
        "disabled" => t("connect.disabled"),
        "unavailable" => t("connect.unavailable"),
        _ => t("connect.off"),
    }
}

pub fn open(app: &Rc<App>, device: Option<String>) {
    if let Some(p) = OPEN.with(|o| o.borrow().clone()) {
        p.dialog.present(app.window().as_ref());
        if device.is_some() {
            p.dialog.set_visible_page_name("devices");
        }
        return;
    }
    super::sync::forget_rows();
    let dialog = adw::PreferencesDialog::builder().title(t("settings.title")).search_enabled(true).build();

    // ---- Devices ----
    let devices = page(t("settings.devices"), "network-workgroup-symbolic", "devices");
    let this = group(t("settings.this_computer"));
    let name = adw::EntryRow::builder().title(t("settings.name")).text(crate::core::device_name(&app.settings.borrow())).show_apply_button(true).build();
    let me = app.clone();
    name.connect_apply(move |e| {
        let v = e.text().trim().to_string();
        me.update_settings(|s| s.device_name = v);
    });
    this.add(&name);
    devices.add(&this);
    let devices_group = group(t("settings.paired"));
    devices.add(&devices_group);
    // Both names in the title, so searching Settings for either finds it.
    let account_group = group("");
    let account_row = adw::ActionRow::builder().title(t("account.row")).activatable(true).build();
    account_row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
    let me = app.clone();
    account_row.connect_activated(move |_| open_account(&me));
    account_group.add(&account_row);
    if crate::account::ENABLED {
        devices.add(&account_group);
    }
    let pair_group = group("");
    let pair_row = adw::ActionRow::builder().title(t("pair.title")).activatable(true).build();
    pair_row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
    let me = app.clone();
    pair_row.connect_activated(move |_| super::pair::open(&me));
    pair_group.add(&pair_row);
    devices.add(&pair_group);
    let away = group("");
    away.add(&shared(app, "connect.away", t("settings.away"), "", |s| s.connect_away, |s, v| s.connect_away = v));
    let connect_status = adw::ActionRow::builder().title(t("settings.status")).build();
    connect_status.add_css_class("property");
    away.add(&connect_status);
    devices.add(&away);
    let more = group("");
    more.add(&shared(app, "feature.battery", t("settings.battery"), "", |s| s.battery, |s, v| s.battery = v));
    more.add(&shared(app, "feature.find_device", t("settings.find"), "", |s| s.find_device, |s, v| s.find_device = v));
    more.add(&shared(app, "feature.ping", t("settings.ping"), "", |s| s.ping, |s, v| s.ping = v));
    devices.add(&more);
    dialog.add(&devices);

    // ---- Sharing ----
    let sharing = page(t("settings.sharing"), "send-to-symbolic", "sharing");
    let clip = group("");
    clip.add(&shared(app, "feature.clipboard", t("settings.clipboard"), "", |s| s.clipboard, |s, v| s.clipboard = v));
    clip.add(&shared(app, "clipboard.automatic", t("settings.auto_clipboard"), t("settings.auto_clipboard_detail"), |s| s.automatic_clipboard, |s, v| s.automatic_clipboard = v));
    clip.add(&switch(app, t("settings.background_clipboard"), "", |s| s.background_clipboard, |s, v| s.background_clipboard = v));
    let clipboard_row = adw::ActionRow::builder().title(t("settings.clipboard_here")).subtitle(t("clipboard.mode.foreground")).build();
    clipboard_row.add_css_class("property");
    clip.add(&clipboard_row);
    sharing.add(&clip);
    let files = group("");
    files.add(&shared(app, "feature.files", t("settings.files"), "", |s| s.files, |s, v| s.files = v));
    let folder = adw::ActionRow::builder().title(t("settings.receive_folder")).subtitle(esc(&app.settings.borrow().receive_dir().to_string_lossy())).build();
    let change = text_button(t("settings.change"));
    change.update_property(&[gtk::accessible::Property::Label(t("settings.change_folder"))]);
    let (me, row) = (app.clone(), folder.clone());
    change.connect_clicked(move |_| {
        let dialog = gtk::FileDialog::builder().title(t("settings.receive_folder")).modal(true).build();
        dialog.set_initial_folder(Some(&gio::File::for_path(me.settings.borrow().receive_dir())));
        let (me2, row2) = (me.clone(), row.clone());
        dialog.select_folder(me.window().as_ref(), None::<&gio::Cancellable>, move |res| {
            if let Some(path) = res.ok().and_then(|f| f.path()) {
                let p = path.to_string_lossy().to_string();
                row2.set_subtitle(&esc(&p));
                me2.update_settings(|s| s.receive_folder = p);
            }
        });
    });
    folder.add_suffix(&change);
    files.add(&folder);
    files.add(&switch(app, t("settings.file_notifications"), "", |s| s.file_notifications, |s, v| s.file_notifications = v));
    files.add(&switch(app, t("settings.file_manager"), "", |s| s.file_manager_actions, |s, v| s.file_manager_actions = v));
    sharing.add(&files);
    let links = group("");
    links.add(&shared(app, "feature.links", t("settings.links"), "", |s| s.links, |s, v| s.links = v));
    links.add(&switch(app, t("settings.open_links"), "", |s| s.open_links_right_away, |s, v| s.open_links_right_away = v));
    sharing.add(&links);
    dialog.add(&sharing);

    // ---- Phone ----
    let phone = page(t("settings.phone"), "preferences-system-notifications-symbolic", "phone");
    let notes = group("");
    notes.add(&shared(app, "feature.notifications", t("settings.notifications"), "", |s| s.notifications, |s, v| s.notifications = v));
    notes.add(&switch(app, t("settings.banners"), "", |s| s.notification_banners, |s, v| s.notification_banners = v));
    let muted = adw::ExpanderRow::builder().title(t("settings.muted")).build();
    for package in app.settings.borrow().muted_apps.clone() {
        let row = adw::ActionRow::builder().title(esc(&package)).build();
        let unmute = super::widgets::icon_button("list-remove-symbolic", &tf("settings.unmute", &[&package]));
        let (me, p, r) = (app.clone(), package.clone(), row.clone());
        unmute.connect_clicked(move |_| {
            me.update_settings(|s| s.muted_apps.retain(|m| m != &p));
            r.set_visible(false);
        });
        row.add_suffix(&unmute);
        muted.add_row(&row);
    }
    notes.add(&muted);
    notes.add(&switch(app, t("settings.history"), t("settings.history_detail"), |s| s.notification_history, |s, v| s.notification_history = v));
    phone.add(&notes);
    let codes = group("");
    codes.add(&shared(app, "codes.enabled", t("settings.codes"), "", |s| s.codes_from_messages, |s, v| s.codes_from_messages = v));
    codes.add(&shared(app, "codes.email", t("settings.codes_email"), "", |s| s.codes_from_email, |s, v| s.codes_from_email = v));
    codes.add(&switch(app, t("settings.copy_codes"), t("settings.copy_codes_detail"), |s| s.copy_codes, |s, v| s.copy_codes = v));
    phone.add(&codes);
    let messages = group("");
    messages.add(&shared(app, "feature.sms", t("messages.title"), "", |s| s.text_messages, |s, v| s.text_messages = v));
    messages.add(&switch(app, t("messages.keep"), t("messages.keep_detail"), |s| s.keep_conversations, |s, v| s.keep_conversations = v));
    let forget = adw::ActionRow::builder().title(t("messages.forget")).build();
    let forget_button = text_button(t("messages.forget.button"));
    forget_button.update_property(&[gtk::accessible::Property::Label(t("messages.forget"))]);
    let me = app.clone();
    forget_button.connect_clicked(move |_| super::messages::confirm_forget(&me));
    forget.add_suffix(&forget_button);
    messages.add(&forget);
    phone.add(&messages);
    let calls = group("");
    calls.add(&switch(app, t("calls.settings.window"), "", |s| s.calls_window, |s, v| s.calls_window = v));
    calls.add(&switch(app, t("calls.settings.show_whatsapp"), "", |s| s.calls_show_whatsapp, |s, v| s.calls_show_whatsapp = v));
    calls.add(&phonebook(app, t("calls.settings.contacts"), |s| s.contacts_sync, |s, v| s.contacts_sync = v, |s| &mut s.contacts_sync_allowed));
    calls.add(&phonebook(app, t("calls.settings.history"), |s| s.call_history_sync, |s, v| s.call_history_sync = v, |s| &mut s.call_history_sync_allowed));
    phone.add(&calls);
    let screen = group("");
    screen.add(&switch(app, t("screen.settings_switch"), "", |s| s.show_phone_screens, |s, v| s.show_phone_screens = v));
    phone.add(&screen);
    dialog.add(&phone);

    // ---- Control ----
    let control = page(t("settings.control"), "input-mouse-symbolic", "control");
    let media = group("");
    media.add(&shared(app, "feature.media", t("settings.media"), "", |s| s.media, |s, v| s.media = v));
    control.add(&media);
    dialog.add(&control);

    // ---- Privacy ----
    let privacy = page(t("settings.privacy"), "security-high-symbolic", "privacy");
    let activity = group("");
    activity.add(&shared(app, "activity.previews", t("settings.previews"), "", |s| s.show_previews, |s, v| s.show_previews = v));
    activity.add(&switch(app, t("settings.presence"), "", |s| s.share_activity, |s, v| s.share_activity = v));
    let clear = adw::ActionRow::builder().title(t("settings.clear_activity")).build();
    let clear_button = text_button(t("settings.clear"));
    let me = app.clone();
    clear_button.connect_clicked(move |_| {
        me.state.borrow_mut().activity.clear();
        me.state.borrow_mut().notifications.clear();
        crate::history::clear();
        me.toast(t("settings.cleared"));
        me.queue_render();
    });
    clear.add_suffix(&clear_button);
    activity.add(&clear);
    privacy.add(&activity);
    let data = group("");
    let data_row = adw::ActionRow::builder().title(t("settings.data")).subtitle(esc(&crate::paths::data_dir().to_string_lossy())).build();
    data.add(&data_row);
    privacy.add(&data);
    dialog.add(&privacy);

    // ---- App ----
    let app_page = page(t("settings.app"), "emblem-system-symbolic", "app");
    let updates = group(t("settings.updates"));
    let channels = gtk::StringList::new(&[t("channel.stable"), t("channel.beta"), t("channel.nightly")]);
    let current = match app.settings.borrow().channel(edition::VERSION_NAME) {
        "stable" => 0,
        "nightly" => 2,
        _ => 1,
    };
    let channel = adw::ComboRow::builder().title(t("settings.channel")).model(&channels).selected(current).build();
    let me = app.clone();
    channel.connect_selected_notify(move |c| {
        let v = ["stable", "beta", "nightly"][c.selected().min(2) as usize].to_string();
        me.update_settings(|s| s.update_channel = v);
        me.check_updates(true);
    });
    updates.add(&channel);
    updates.add(&switch(app, t("settings.auto_update"), "", |s| s.auto_update_check, |s, v| s.auto_update_check = v));
    let update_status = adw::ActionRow::builder().title(t("settings.version")).build();
    let update_button = text_button(t("update.check"));
    let me = app.clone();
    update_button.connect_clicked(move |_| {
        if matches!(*me.update.borrow(), UpdateStatus::Available(_)) {
            confirm_install(&me);
        } else {
            me.check_updates(true);
        }
    });
    update_status.add_suffix(&update_button);
    updates.add(&update_status);
    app_page.add(&updates);
    let general = group(t("settings.general"));
    general.add(&switch(app, t("settings.autostart"), "", |s| s.start_at_sign_in, |s, v| s.start_at_sign_in = v));
    general.add(&switch(app, t("settings.keep_running"), "", |s| s.keep_running, |s, v| s.keep_running = v));
    // A .deb or .rpm brings its own menu entry, which this switch cannot take away.
    if !crate::update::from_package() {
        general.add(&switch(app, t("settings.app_menu"), "", |s| s.app_menu_entry, |s, v| s.app_menu_entry = v));
    }
    general.add(&switch(app, t("settings.sync"), "", |s| s.sync_settings, |s, v| s.sync_settings = v));
    let themes = gtk::StringList::new(&[t("theme.system"), t("theme.light"), t("theme.dark")]);
    let theme = adw::ComboRow::builder()
        .title(t("settings.appearance"))
        .model(&themes)
        .selected(match app.settings.borrow().theme {
            Theme::System => 0,
            Theme::Light => 1,
            Theme::Dark => 2,
        })
        .build();
    let me = app.clone();
    theme.connect_selected_notify(move |c| {
        let v = [Theme::System, Theme::Light, Theme::Dark][c.selected().min(2) as usize];
        me.update_settings(|s| s.theme = v);
    });
    general.add(&theme);
    general.add(&shared(app, "display.reduce_motion", t("settings.reduce_motion"), "", |s| s.reduce_motion, |s, v| s.reduce_motion = v));
    let tray_row = adw::ActionRow::builder().title(t("settings.tray")).subtitle(t("settings.tray_missing")).build();
    tray_row.add_css_class("property");
    general.add(&tray_row);
    app_page.add(&general);
    dialog.add(&app_page);

    let p = Rc::new(Prefs {
        dialog: dialog.clone(),
        devices_group,
        device_rows: RefCell::new(vec![]),
        devices_drawn: RefCell::new(String::new()),
        connect_status,
        update_status,
        update_button,
        tray_row,
        clipboard_row,
        account_row,
    });
    OPEN.with(|o| *o.borrow_mut() = Some(p));
    super::widgets::keep_after_close(&dialog);
    dialog.connect_closed(|_| {
        super::account::closed();
        drop(OPEN.with(|o| o.borrow_mut().take()));
    });
    render(app);
    super::sync::render(app);
    if device.is_some() {
        dialog.set_visible_page_name("devices");
    }
    dialog.present(app.window().as_ref());
    // Its parts are in place only now.
    super::search::attach(&dialog);
}

/// The Account page, on top of Settings.
pub fn open_account(app: &Rc<App>) {
    if !crate::account::ENABLED {
        return;
    }
    open(app, None);
    if super::account::is_open() {
        return;
    }
    if let Some(p) = OPEN.with(|o| o.borrow().clone()) {
        p.dialog.set_visible_page_name("devices");
        p.dialog.push_subpage(&super::account::page(app));
    }
}

/// The person confirms before an update is installed.
pub fn confirm_install(app: &Rc<App>) {
    let UpdateStatus::Available(offer) = app.update.borrow().clone() else { return };
    let installable = crate::update::installable(&crate::update::source());
    let body = if installable { tf("update.confirm_body", &[&crate::ui::widgets::size(offer.size)]) } else { t("update.manual_body").to_string() };
    let dialog = adw::AlertDialog::new(Some(&tf("update.confirm_title", &[&offer.version])), Some(&body));
    super::widgets::keep_after_close(&dialog);
    dialog.add_response("cancel", t("common.not_now"));
    dialog.add_response("install", if installable { t("update.install") } else { t("update.open_releases") });
    dialog.set_response_appearance("install", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("install"));
    let me = app.clone();
    dialog.connect_response(None, move |_, r| {
        if r == "install" {
            me.install_update();
        }
    });
    dialog.present(app.window().as_ref());
}

const PER_DEVICE: [(&str, &str); 9] = [
    ("clipboard", "settings.clipboard"),
    ("files", "settings.files"),
    ("battery", "settings.battery"),
    ("find_device", "settings.find"),
    ("ping", "settings.ping"),
    ("notifications", "settings.notifications"),
    ("links", "settings.links"),
    ("media", "settings.media"),
    ("settings_sync_draft1", "settings.sync_device"),
];

pub fn render(app: &Rc<App>) {
    let Some(p) = OPEN.with(|o| o.borrow().clone()) else { return };
    let st = app.state.borrow();
    let account = app.account.borrow();
    p.account_row.set_subtitle(&esc(&if account.manages() { account.manage_title() } else { t("account.off").to_string() }));
    drop(account);
    p.connect_status.set_subtitle(connect_text(&st.connect_state));
    // Only while something is missing.
    p.clipboard_row.set_visible(app.clip_mode.get() == Mode::Foreground);
    p.tray_row.set_visible(!app.tray_shown.get());
    let (status, button, sensitive) = match &*app.update.borrow() {
        UpdateStatus::Idle => (tf("update.current", &[edition::VERSION_NAME]), t("update.check"), true),
        UpdateStatus::Checking => (t("update.checking").to_string(), t("update.check"), false),
        UpdateStatus::UpToDate => (tf("update.up_to_date", &[edition::VERSION_NAME]), t("update.check"), true),
        UpdateStatus::Available(o) => (tf("update.ready", &[&o.version]), t("update.install"), true),
        UpdateStatus::Downloading(g, total) => (tf("update.downloading", &[&crate::ui::widgets::size(*g), &crate::ui::widgets::size(*total)]), t("update.install"), false),
        UpdateStatus::Failed(e) => (tf("update.failed", &[e]), t("update.check"), true),
    };
    p.update_status.set_subtitle(&esc(&status));
    p.update_button.set_label(button);
    p.update_button.set_sensitive(sensitive);

    let signature = format!("{:?}", st.devices.iter().map(|d| (&d.id, &d.name, d.connected, &d.local, &d.guest)).collect::<Vec<_>>());
    if *p.devices_drawn.borrow() == signature {
        return;
    }
    *p.devices_drawn.borrow_mut() = signature;
    for w in p.device_rows.borrow_mut().drain(..) {
        p.devices_group.remove(&w);
    }
    if st.devices.is_empty() {
        let row = adw::ActionRow::builder().title(t("settings.no_devices")).build();
        p.devices_group.add(&row);
        p.device_rows.borrow_mut().push(row.upcast());
    }
    for d in &st.devices {
        // A guest has no switches: its time left, and End now.
        if let Some(g) = &d.guest {
            let row = adw::ActionRow::builder().title(esc(&d.name)).subtitle(g.text()).build();
            let end = text_button(t("guest.end"));
            end.set_valign(gtk::Align::Center);
            let (me, id) = (app.clone(), d.id.clone());
            end.connect_clicked(move |_| {
                let _ = me.core.client.end_guest(&id);
            });
            row.add_suffix(&end);
            p.devices_group.add(&row);
            p.device_rows.borrow_mut().push(row.upcast());
            continue;
        }
        let row = adw::ExpanderRow::builder().title(esc(&d.name)).subtitle(if d.connected { t("device.connected") } else { t("device.not_connected") }).build();
        for (key, title) in PER_DEVICE {
            let s = adw::SwitchRow::builder().title(t(title)).active(d.local_on(key)).build();
            let (me, id) = (app.clone(), d.id.clone());
            s.connect_active_notify(move |r| {
                let _ = me.core.client.set_feature(Some(&id), key, r.is_active());
                me.refresh();
            });
            row.add_row(&s);
        }
        if d.may_be_phone() {
            let s = adw::SwitchRow::builder().title(t("messages.title")).active(d.local_on(super::messages::FEATURE)).build();
            let (me, id) = (app.clone(), d.id.clone());
            s.connect_active_notify(move |r| {
                let _ = me.core.client.set_feature(Some(&id), super::messages::FEATURE, r.is_active());
                me.refresh();
            });
            row.add_row(&s);
            let s = adw::SwitchRow::builder().title(t("calls.settings.window")).active(d.local_on(crate::model::calls::DIALER)).build();
            let (me, id) = (app.clone(), d.id.clone());
            s.connect_active_notify(move |r| super::calls::allow(&me, &id, r.is_active()));
            row.add_row(&s);
        }
        let forget = adw::ActionRow::builder().title(t("device.forget")).build();
        let b = text_button(t("device.forget"));
        b.add_css_class("destructive-action");
        b.update_property(&[gtk::accessible::Property::Label(&tf("forget.title", &[&d.name]))]);
        let (me, id) = (app.clone(), d.id.clone());
        b.connect_clicked(move |_| {
            me.forget(&id);
            me.refresh();
        });
        forget.add_suffix(&b);
        row.add_row(&forget);
        p.devices_group.add(&row);
        p.device_rows.borrow_mut().push(row.upcast());
    }
}

pub fn close() {
    if let Some(p) = OPEN.with(|o| o.borrow().clone()) {
        p.dialog.close();
    }
}

/// Every row of Settings as search sees it, a title and the line under it, by page: for the smoke test.
pub fn rows() -> Vec<(String, String, String)> {
    fn walk(w: &gtk::Widget, page: &str, out: &mut Vec<(String, String, String)>) {
        let mut page = page.to_string();
        if let Some(p) = w.downcast_ref::<adw::PreferencesPage>() {
            page = p.name().map(|n| n.to_string()).unwrap_or_default();
        }
        // Account rows and a device's own switches are inside others; Adwaita's own rows inside an expander have no title.
        if let Some(row) = w.downcast_ref::<adw::PreferencesRow>().filter(|r| r.is_visible() && !page.is_empty() && !r.title().is_empty()) {
            let line = row.downcast_ref::<adw::ActionRow>().and_then(|r| r.subtitle()).or_else(|| row.downcast_ref::<adw::ExpanderRow>().map(|r| r.subtitle()));
            out.push((page.clone(), row.title().to_string(), line.map(|l| l.to_string()).unwrap_or_default()));
        }
        let mut c = w.first_child();
        while let Some(x) = c {
            walk(&x, &page, out);
            c = x.next_sibling();
        }
    }
    let mut out = Vec::new();
    if let Some(p) = OPEN.with(|o| o.borrow().clone()) {
        walk(p.dialog.upcast_ref(), "", &mut out);
    }
    out
}

/// The search, for the smoke test: types `text` ("-" closes it) and answers with what it finds now.
pub fn search(text: &str) -> Vec<String> {
    let Some(p) = OPEN.with(|o| o.borrow().clone()) else { return vec![] };
    if !text.is_empty() {
        super::search::test_type(&p.dialog, if text == "-" { "" } else { text });
    }
    super::search::test_results(&p.dialog)
}

pub fn show(name: &str) {
    if let Some(p) = OPEN.with(|o| o.borrow().clone()) {
        p.dialog.set_visible_page_name(name);
    }
}
