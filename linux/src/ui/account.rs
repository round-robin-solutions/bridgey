//! Settings > Devices > Account: turning it on, one card for every step, and the list of devices once it is on. Drawn
//! from `model/account.rs`; every button goes to `account.rs`.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;

use super::widgets::{arrive, clear, icon_button, label, text_button};
use crate::account as flow;
use crate::app::App;
use crate::i18n::{t, tf};
use crate::model::account::{Account, Card, Notice, Row, Via};

struct Page {
    content: gtk::Box,
    drawn: RefCell<Option<View>>,
}

thread_local! {
    static OPEN: RefCell<Option<Rc<Page>>> = const { RefCell::new(None) };
}

/// Everything the page is drawn from; it is drawn again only when this changes, so a field keeps the keyboard.
#[derive(Clone, Debug, PartialEq)]
enum View {
    TurnOn { notices: Vec<Notice>, title: &'static str, signed_in: Option<String>, google: bool, email: bool, create: bool, tailscale: bool, back: bool, error: String, ready: bool },
    Card { notices: Vec<Notice>, card: Box<Card>, nearby: Vec<(Option<String>, String, String, u16)>, error: String, working: bool },
    Manage { title: String, notices: Vec<Notice>, rows: Vec<Row>, on: bool, by_account: bool, signed_in: bool, services: bool, ready: bool },
}

pub fn is_open() -> bool {
    OPEN.with(|o| o.borrow().is_some())
}

/// The page for the Settings dialog to show. Its state is the app's, so leaving it loses nothing.
pub fn page(app: &Rc<App>) -> adw::NavigationPage {
    let content = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(18).margin_top(12).margin_bottom(24).margin_start(12).margin_end(12).build();
    let clamp = adw::Clamp::builder().maximum_size(560).child(&content).build();
    let scroll = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(&clamp).build();
    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    view.set_content(Some(&scroll));
    let page = adw::NavigationPage::builder().title(t("account.title")).child(&view).build();
    page.connect_hidden(|_| OPEN.with(|o| drop(o.borrow_mut().take())));
    OPEN.with(|o| *o.borrow_mut() = Some(Rc::new(Page { content, drawn: RefCell::new(None) })));
    render(app);
    flow::opened(app);
    page
}

/// The dialog around the page closed.
pub fn closed() {
    OPEN.with(|o| drop(o.borrow_mut().take()));
}

fn view(app: &App) -> View {
    let (a, state, settings) = (app.account.borrow(), app.state.borrow(), app.settings.borrow());
    // What needs the person, also above a question from another device. Their own step has the page to itself.
    let notices = if a.step.is_none() && !a.save_first() { a.notices(&settings) } else { vec![] };
    if let Some(card) = a.card() {
        let mut nearby = vec![];
        if card.nearby {
            if a.joining.as_ref().is_some_and(|j| j.via == Via::Tailscale) {
                nearby.extend(a.places.iter().map(|p| (None, p.name.clone(), p.host.clone(), p.port)));
            }
            // One device can be on both; the network's own name for it is the same.
            let more: Vec<_> = state.nearby.iter().filter(|n| !nearby.iter().any(|(_, name, ..)| *name == n.name)).map(|n| (n.device_id.clone(), n.name.clone(), n.host.clone(), n.port)).collect();
            nearby.extend(more);
        }
        return View::Card { notices, card: Box::new(card), nearby, error: a.error.clone(), working: a.working };
    }
    if a.manages() {
        return View::Manage {
            title: a.manage_title(),
            notices,
            rows: a.rows(&state.devices),
            on: a.status.on(),
            by_account: a.status.by_account(),
            signed_in: a.signed_in,
            services: a.services,
            ready: !a.working,
        };
    }
    let known = a.signed_in && !a.signing_in;
    View::TurnOn {
        notices,
        title: a.turn_on_title(),
        signed_in: known.then(|| a.signed_email.clone()),
        google: a.services && a.options.google && !known,
        email: a.services && !known,
        create: a.may_create(),
        tailscale: !a.signing_in,
        back: a.signing_in || a.restoring,
        error: a.error.clone(),
        ready: !a.working,
    }
}

pub fn render(app: &Rc<App>) {
    let Some(p) = OPEN.with(|o| o.borrow().clone()) else { return };
    let now = view(app);
    let before = p.drawn.borrow().clone();
    if before.as_ref() == Some(&now) {
        return;
    }
    // Another step comes in with a fade; the same one with its error or spinner just changes.
    let same = match (&before, &now) {
        (Some(View::Card { card: a, .. }), View::Card { card: b, .. }) => a.title == b.title,
        (Some(a), b) => std::mem::discriminant(a) == std::mem::discriminant(b),
        _ => false,
    };
    *p.drawn.borrow_mut() = Some(now.clone());
    clear(&p.content);
    let (View::TurnOn { notices, .. } | View::Card { notices, .. } | View::Manage { notices, .. }) = &now;
    for n in notices {
        p.content.append(&notice(app, n));
    }
    let focus = match &now {
        View::TurnOn { .. } => turn_on(app, &p.content, &now),
        View::Card { card, nearby, error, working, .. } => draw_card(app, &p.content, card, nearby, error, *working),
        View::Manage { .. } => {
            manage(app, &p.content, &now);
            None
        }
    };
    if !same {
        arrive(&p.content);
    }
    if let Some(w) = focus {
        gtk::glib::idle_add_local_once(move || {
            w.grab_focus();
        });
    }
}

fn heading(text: &str) -> gtk::Label {
    let l = label(text, &["title-2"]);
    l.set_xalign(0.5);
    l.set_justify(gtk::Justification::Center);
    l.set_accessible_role(gtk::AccessibleRole::Heading);
    l
}

/// What went wrong, said by a screen reader too.
fn error_line(text: &str) -> gtk::Label {
    let l = label(text, &["error"]);
    l.set_accessible_role(gtk::AccessibleRole::Alert);
    l
}

fn wide(text: &str, main: bool, ready: bool) -> gtk::Button {
    let b = gtk::Button::builder().label(text).sensitive(ready).build();
    b.add_css_class("pill");
    if main {
        b.add_css_class("suggested-action");
    }
    b
}

/// Continue with Google or Tailscale: its mark and its name.
fn way(icon: &str, text: &str, ready: bool) -> gtk::Button {
    let image = gtk::Image::builder().icon_name(icon).pixel_size(18).accessible_role(gtk::AccessibleRole::Presentation).build();
    let row = gtk::Box::builder().spacing(10).halign(gtk::Align::Center).build();
    row.append(&image);
    row.append(&gtk::Label::new(Some(text)));
    let b = gtk::Button::builder().child(&row).sensitive(ready).build();
    b.add_css_class("pill");
    b.update_property(&[gtk::accessible::Property::Label(text)]);
    b
}

fn flat(text: &str) -> gtk::Button {
    let b = text_button(text);
    b.add_css_class("flat");
    b.set_halign(gtk::Align::Center);
    b
}

fn on(app: &Rc<App>, button: &gtk::Button, action: fn(&Rc<App>)) {
    let me = app.clone();
    button.connect_clicked(move |_| action(&me));
}

fn typed(app: &Rc<App>, entry: &impl IsA<gtk::Editable>, set: fn(&mut Account, String)) {
    let me = app.clone();
    entry.as_ref().connect_changed(move |e| set(&mut me.account.borrow_mut(), e.text().to_string()));
}

fn turn_on(app: &Rc<App>, content: &gtk::Box, v: &View) -> Option<gtk::Widget> {
    let View::TurnOn { title, signed_in, google, email, create, tailscale, back, error, ready, .. } = v else { return None };
    content.append(&heading(title));
    let ways = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).build();
    if let Some(who) = signed_in {
        let b = wide(&tf("account.continue_as", &[who]), true, *ready);
        on(app, &b, flow::continue_signed_in);
        ways.append(&b);
    }
    if *google {
        let b = way("bridgey-google", t("account.google"), *ready);
        on(app, &b, flow::google);
        ways.append(&b);
    }
    if *tailscale {
        let b = way("bridgey-tailscale-symbolic", t("account.tailscale"), *ready);
        on(app, &b, flow::continue_with_tailscale);
        ways.append(&b);
    }
    content.append(&ways);
    let mut focus: Option<gtk::Widget> = None;
    if *email {
        let group = adw::PreferencesGroup::new();
        let (address, password) = {
            let a = app.account.borrow();
            (
                adw::EntryRow::builder().title(t("account.email")).text(&a.email).input_purpose(gtk::InputPurpose::Email).build(),
                adw::PasswordEntryRow::builder().title(t("account.password")).text(&a.password).build(),
            )
        };
        typed(app, &address, |a, v| a.email = v);
        typed(app, &password, |a, v| a.password = v);
        group.add(&address);
        group.add(&password);
        content.append(&group);
        let action: fn(&Rc<App>) = if *create { flow::create } else { flow::sign_in };
        let go = wide(t(if *create { "account.create" } else { "account.sign_in" }), true, *ready);
        on(app, &go, action);
        let me = app.clone();
        password.connect_entry_activated(move |_| action(&me));
        content.append(&go);
        if !error.is_empty() {
            focus = Some(if address.text().is_empty() { address.upcast() } else { password.upcast() });
        }
    }
    if !error.is_empty() {
        content.append(&error_line(error));
    }
    let more = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
    let link = |text: &'static str, action: fn(&Rc<App>)| {
        let b = flat(text);
        on(app, &b, action);
        more.append(&b);
    };
    if *create {
        link(t("account.have"), flow::sign_in_page);
    } else if *email {
        link(t("account.forgot"), flow::forgot);
    }
    if signed_in.is_some() {
        link(t("account.use_another"), flow::use_another);
    }
    link(t("account.stored"), flow::what_we_store);
    if *back {
        link(t("account.back"), flow::back);
    }
    content.append(&more);
    focus
}

fn draw_card(app: &Rc<App>, content: &gtk::Box, c: &Card, nearby: &[(Option<String>, String, String, u16)], error: &str, working: bool) -> Option<gtk::Widget> {
    let title = heading(&c.title);
    content.append(&title);
    if !c.text.is_empty() {
        let l = label(&c.text, &["brand-dim"]);
        l.set_xalign(0.5);
        l.set_justify(gtk::Justification::Center);
        content.append(&l);
    }
    if !c.code.is_empty() {
        let code = gtk::Label::builder().label(&c.code).selectable(true).build();
        code.add_css_class("code");
        let digits: Vec<String> = c.code.chars().filter(|d| !d.is_whitespace()).map(String::from).collect();
        code.update_property(&[gtk::accessible::Property::Label(&tf("pair.code_label", &[&digits.join(" ")]))]);
        content.append(&code);
    }
    if !c.lines.is_empty() {
        let group = adw::PreferencesGroup::new();
        for line in &c.lines {
            group.add(&adw::ActionRow::builder().title(super::prefs::esc(line)).build());
        }
        content.append(&group);
    }
    if !c.key.is_empty() {
        let grid = gtk::Grid::builder().column_spacing(18).row_spacing(8).halign(gtk::Align::Center).build();
        grid.add_css_class("card");
        grid.add_css_class("recovery-key");
        for (i, group) in c.key.iter().enumerate() {
            grid.attach(&label(group, &["recovery-group"]), i as i32 % 4, i as i32 / 4, 1, 1);
        }
        grid.set_accessible_role(gtk::AccessibleRole::Group);
        grid.update_property(&[gtk::accessible::Property::Label(t("account.recovery_key"))]);
        content.append(&grid);
        let buttons = gtk::Box::builder().spacing(8).halign(gtk::Align::Center).build();
        let copy = text_button(t("account.copy_key"));
        on(app, &copy, flow::copy_key);
        let save = text_button(t("account.save_pdf"));
        on(app, &save, flow::save_key);
        buttons.append(&copy);
        buttons.append(&save);
        content.append(&buttons);
    }
    if !c.command.is_empty() {
        let row = gtk::Box::builder().spacing(6).halign(gtk::Align::Center).build();
        let command = label(c.command, &["monospace"]);
        command.set_selectable(true);
        row.append(&command);
        let copy = icon_button("edit-copy-symbolic", t("account.copy_command"));
        let text = c.command;
        copy.connect_clicked(move |b| b.clipboard().set_text(text));
        row.append(&copy);
        content.append(&row);
    }
    if !c.choices.is_empty() {
        let group = adw::PreferencesGroup::new();
        for choice in &c.choices {
            let check = gtk::CheckButton::builder().active(app.account.borrow().chosen.contains(&choice.id)).sensitive(!choice.off).valign(gtk::Align::Center).build();
            let (me, id) = (app.clone(), choice.id.clone());
            check.connect_toggled(move |c| {
                let mut a = me.account.borrow_mut();
                if c.is_active() {
                    a.chosen.insert(id.clone());
                } else {
                    a.chosen.remove(&id);
                }
            });
            let row = adw::ActionRow::builder().title(super::prefs::esc(&choice.name)).subtitle(super::prefs::esc(&choice.detail)).activatable_widget(&check).build();
            row.add_prefix(&check);
            group.add(&row);
        }
        content.append(&group);
    }
    if c.scope {
        // One of the two, all devices unless the person says otherwise.
        let group = adw::PreferencesGroup::new();
        let mut first: Option<gtk::CheckButton> = None;
        for (only_here, title) in [(false, t("account.all_devices")), (true, t("account.only_here"))] {
            let check = gtk::CheckButton::builder().active(app.account.borrow().only_here == only_here).valign(gtk::Align::Center).build();
            check.set_group(first.as_ref());
            let me = app.clone();
            check.connect_toggled(move |c| {
                if c.is_active() {
                    me.account.borrow_mut().only_here = only_here;
                }
            });
            let row = adw::ActionRow::builder().title(title).activatable_widget(&check).build();
            row.add_prefix(&check);
            group.add(&row);
            first.get_or_insert(check);
        }
        content.append(&group);
    }
    if c.busy || working {
        let spinner = gtk::Spinner::builder().spinning(true).width_request(32).height_request(32).build();
        spinner.update_property(&[gtk::accessible::Property::Label(t("pair.waiting_label"))]);
        content.append(&spinner);
    }
    if !nearby.is_empty() {
        // They answer at once, without waiting for them to look.
        let group = adw::PreferencesGroup::builder().title(t("pair.nearby")).build();
        for (id, name, host, port) in nearby {
            let row = adw::ActionRow::builder().title(super::prefs::esc(name)).activatable(true).build();
            row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
            let (me, id, host, port) = (app.clone(), id.clone(), host.clone(), *port);
            row.connect_activated(move |_| flow::pair_with(&me, id.as_deref(), &host, port));
            group.add(&row);
        }
        content.append(&group);
    }
    let mut focus: Option<gtk::Widget> = None;
    if !c.field.is_empty() {
        let group = adw::PreferencesGroup::new();
        let text = app.account.borrow().value.clone();
        let entry: adw::EntryRow = if c.secret { adw::PasswordEntryRow::builder().title(c.field).text(&text).build().upcast() } else { adw::EntryRow::builder().title(c.field).text(&text).build() };
        typed(app, &entry, |a, v| a.value = v);
        let me = app.clone();
        entry.connect_entry_activated(move |_| flow::primary(&me));
        group.add(&entry);
        content.append(&group);
        focus = Some(entry.upcast::<gtk::Widget>());
    }
    if !error.is_empty() {
        content.append(&error_line(error));
    }
    let buttons = gtk::Box::builder().spacing(12).halign(gtk::Align::Center).homogeneous(true).build();
    if !c.secondary.is_empty() {
        let b = gtk::Button::builder().label(c.secondary).build();
        b.add_css_class("pill");
        on(app, &b, flow::secondary);
        buttons.append(&b);
    }
    if !c.primary.is_empty() {
        let b = gtk::Button::builder().label(&c.primary).sensitive(!working).build();
        b.add_css_class("pill");
        b.add_css_class(if c.danger { "destructive-action" } else { "suggested-action" });
        on(app, &b, flow::primary);
        buttons.append(&b);
        focus = focus.or(Some(b.upcast()));
    }
    if c.careful {
        // Nothing is answered by the next key: the keyboard goes to the title, which a screen reader reads.
        title.set_focusable(true);
        focus = Some(title.upcast());
    }
    content.append(&buttons);
    if !c.link.is_empty() {
        let b = flat(c.link);
        on(app, &b, flow::link);
        content.append(&b);
    }
    focus
}

fn notice(app: &Rc<App>, n: &Notice) -> gtk::Box {
    let row = gtk::Box::builder().spacing(10).build();
    row.add_css_class("card");
    row.add_css_class("banner-card");
    row.add_css_class("warn");
    let text = label(&n.text, &[]);
    text.set_hexpand(true);
    row.append(&text);
    if let Some((words, fix)) = &n.fix {
        let b = text_button(words);
        let (me, fix) = (app.clone(), fix.clone());
        b.connect_clicked(move |_| flow::fix(&me, fix.clone()));
        row.append(&b);
    }
    if let Some(which) = n.close {
        let b = icon_button("window-close-symbolic", t("common.dismiss"));
        let me = app.clone();
        b.connect_clicked(move |_| flow::close_notice(&me, which));
        row.append(&b);
    }
    row
}

fn icon(platform: &str) -> &'static str {
    match platform {
        "android" | "ios" => "phone-symbolic",
        _ => "computer-symbolic",
    }
}

fn manage(app: &Rc<App>, content: &gtk::Box, v: &View) {
    let View::Manage { title, rows, on: listed, by_account, signed_in, services, ready, .. } = v else { return };
    let group = adw::PreferencesGroup::builder().title(super::prefs::esc(title)).build();
    for r in rows {
        let row = adw::ActionRow::builder().title(super::prefs::esc(&r.name)).subtitle(super::prefs::esc(&r.detail)).build();
        row.add_prefix(&gtk::Image::from_icon_name(icon(&r.platform)));
        if let Some(words) = &r.add {
            let b = text_button(words);
            b.set_sensitive(*ready);
            b.update_property(&[gtk::accessible::Property::Label(&format!("{words}: {}", r.name))]);
            let (me, id) = (app.clone(), r.id.clone());
            b.connect_clicked(move |_| flow::add(&me, &id));
            row.add_suffix(&b);
        }
        if r.remove {
            let b = text_button(t("account.remove"));
            b.set_sensitive(*ready);
            b.update_property(&[gtk::accessible::Property::Label(&tf("account.remove_name", &[&r.name]))]);
            let (me, id, name) = (app.clone(), r.id.clone(), r.name.clone());
            b.connect_clicked(move |_| flow::remove(&me, &id, &name));
            row.add_suffix(&b);
        }
        group.add(&row);
    }
    content.append(&group);

    let more = adw::PreferencesGroup::new();
    let action = |title: &str, danger: bool, f: fn(&Rc<App>)| {
        let row = adw::ActionRow::builder().title(title).activatable(*ready).build();
        if danger {
            row.add_css_class("error");
        }
        let me = app.clone();
        row.connect_activated(move |_| f(&me));
        more.add(&row);
    };
    if *listed && *services && !signed_in {
        action(t(if *by_account { "account.sign_in" } else { "account.add_account" }), false, flow::sign_in_page);
    }
    if *listed && *by_account {
        action(t("account.new_key"), false, flow::new_key);
    }
    if *listed {
        action(t("account.save_copy"), false, flow::save_copy);
    }
    action(t("account.stored"), false, flow::what_we_store);
    if *signed_in {
        action(t("account.sign_out"), false, flow::end_sign_in);
    }
    action(t("account.leave"), false, flow::leave);
    if *signed_in {
        action(t("account.delete"), true, flow::delete);
    }
    content.append(&more);
}
