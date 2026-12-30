//! Messages: the phone's conversations on the left, unread ones first, and the open one on the right; one at a time
//! in a narrow window. The session client keeps them in step with the phone and caches them (rust/client/src/sms.rs);
//! this asks it with JSON commands, draws what it answers, and draws again on its events. What the page works out from
//! that is in model/messages.rs.

mod compose;
mod list;
mod menu;
mod picture;
mod thread;
mod when;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use bridgey_core::phone::Area;
use gtk::{gdk, gio, glib};
use serde_json::{json, Value};

use super::widgets::{self, icon_button, label, text_button};
use crate::app::App;
use crate::i18n::{t, tf};
use crate::model::messages::{notice_text, read_messages, send_problem, view, Conversation, Delivery, Drafts, Facts, Message, Pager, View, KEPT};
use picture::Image;

/// The switch for text messages, at both ends.
pub const FEATURE: &str = "sms_draft1";
/// How near the top, in pixels, earlier messages are asked for.
const NEAR: f64 = 240.0;

pub struct Messages {
    pub root: gtk::Box,
    /// The list and the conversation; the window folds it to one of them when it is narrow.
    pub split: adw::NavigationSplitView,
    page: Rc<Page>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Open {
    #[default]
    Nothing,
    Thread(i64),
    New,
}

#[derive(Default)]
enum Found {
    #[default]
    Nothing,
    Searching,
    People(Vec<compose::Person>),
    Failed,
}

#[derive(Default)]
struct State {
    device: Option<String>,
    /// The person picked the phone; until then the page follows the one that is connected.
    chosen: bool,
    phone: String,
    /// Connected, with Text messages on at both ends.
    ready: bool,
    may_send: bool,
    contacts: bool,
    open: Open,
    conversation: Option<Conversation>,
    conversations: Vec<Conversation>,
    more_conversations: bool,
    loading_conversations: bool,
    drafts: Drafts,
    picked: Option<compose::Person>,
    found: Found,
    /// New message: what was sent, until the phone's conversation for it shows up.
    sent: Vec<Value>,
    sent_to: Option<String>,
    images: HashMap<String, Image>,
    /// Pictures the phone still owes an answer for, whichever conversation is open.
    asked: HashSet<String>,
    older_conversations: Pager,
    older_messages: Pager,
    /// The open conversation's oldest message here, whether the phone has older ones, and whether a page is coming.
    oldest: String,
    older: bool,
    loading: bool,
    count: usize,
    /// Earlier messages were asked for and have not come.
    waiting_older: bool,
    /// The newest received message seen in the open conversation.
    newest: Option<String>,
    /// The person chose Mark as read, so what the phone did about it is said.
    asked_read: bool,
    /// A conversation to open once the list has it (from a notification).
    want: Option<i64>,
    sim_pending: bool,
}

impl State {
    fn draft_key(&self) -> i64 {
        match self.open {
            Open::Thread(id) => id,
            _ => 0,
        }
    }
}

/// What the button of an empty page does about it, where this computer can do something.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Fix {
    Nothing,
    Pair,
    TurnOn,
    Reconnect,
}

struct Page {
    root: gtk::Box,
    dirty: Cell<bool>,
    drawn: RefCell<String>,
    keep_applied: Cell<bool>,
    unread: Cell<u32>,
    phone_bar: gtk::Box,
    phones: gtk::DropDown,
    phone_ids: RefCell<Vec<(String, String)>>,
    filling_phones: Cell<bool>,
    notice: adw::Banner,
    banner: adw::Banner,
    stack: gtk::Stack,
    status: adw::StatusPage,
    status_button: gtk::Button,
    status_action: Cell<Fix>,
    waiting: gtk::Label,
    split: adw::NavigationSplitView,
    unread_only: gtk::ToggleButton,
    new_button: gtk::Button,
    list: gtk::ListBox,
    list_note: gtk::Label,
    list_more: gtk::Button,
    list_spinner: gtk::Spinner,
    conversations: RefCell<HashMap<i64, list::Row>>,
    order: Rc<RefCell<HashMap<String, usize>>>,
    content: adw::NavigationPage,
    panes: gtk::Stack,
    back: gtk::Button,
    title: gtk::Label,
    subtitle: gtk::Label,
    more: gtk::MenuButton,
    block_action: gio::SimpleAction,
    copy_action: gio::SimpleAction,
    middle: gtk::Stack,
    scroll: gtk::ScrolledWindow,
    thread: gtk::ListBox,
    thread_note: gtk::Label,
    older: gtk::Button,
    older_spinner: gtk::Spinner,
    older_note: gtk::Label,
    messages: RefCell<Vec<thread::Row>>,
    dates: Rc<RefCell<HashMap<String, i64>>>,
    compose: compose::Compose,
    /// The conversation stays at its newest message.
    stick: Cell<bool>,
    /// Kept distance from the bottom while earlier messages come in above.
    hold: Cell<Option<f64>>,
    moving: Cell<bool>,
    state: RefCell<State>,
}

fn page(app: &Rc<App>) -> Option<Rc<Page>> {
    app.ui.borrow().as_ref().map(|u| u.messages.page.clone())
}

fn spinner() -> gtk::Spinner {
    let s = gtk::Spinner::builder().spinning(true).halign(gtk::Align::Center).margin_top(8).margin_bottom(8).visible(false).build();
    s.update_property(&[gtk::accessible::Property::Label(t("messages.loading"))]);
    s
}

// MARK: Building

pub fn build(app: &Rc<App>) -> Messages {
    let vertical = || gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
    let root = vertical();

    let phones = gtk::DropDown::builder().hexpand(true).build();
    phones.update_property(&[gtk::accessible::Property::Label(t("messages.phone"))]);
    phones.set_tooltip_text(Some(t("messages.phone")));
    let phone_bar = gtk::Box::builder().margin_start(12).margin_end(12).margin_top(8).halign(gtk::Align::Start).visible(false).build();
    phone_bar.append(&phones);
    let notice = adw::Banner::builder().use_markup(false).button_label(t("common.dismiss")).build();
    let banner = adw::Banner::builder().use_markup(false).build();

    // What the phone or this computer needs first.
    let status_button = text_button("");
    status_button.add_css_class("suggested-action");
    status_button.add_css_class("pill");
    // It has no words, and no use, until the page knows what is missing.
    status_button.set_visible(false);
    status_button.set_halign(gtk::Align::Center);
    let status = adw::StatusPage::builder().icon_name("mail-unread-symbolic").child(&status_button).build();
    let waiting = label("", &["brand-dim"]);
    let wait = vertical();
    wait.set_spacing(12);
    wait.set_valign(gtk::Align::Center);
    wait.set_halign(gtk::Align::Center);
    wait.append(&gtk::Spinner::builder().spinning(true).width_request(32).height_request(32).build());
    wait.append(&waiting);

    // The list.
    let all = gtk::ToggleButton::builder().label(t("messages.all")).active(true).build();
    let unread_only = gtk::ToggleButton::builder().label(t("messages.unread")).group(&all).build();
    let filter = gtk::Box::builder().hexpand(true).build();
    filter.add_css_class("linked");
    filter.set_accessible_role(gtk::AccessibleRole::Group);
    filter.update_property(&[gtk::accessible::Property::Label(t("messages.show"))]);
    filter.append(&all);
    filter.append(&unread_only);
    let new_button = icon_button("document-edit-symbolic", t("messages.new"));
    let head = gtk::Box::builder().spacing(8).margin_start(12).margin_end(12).margin_top(8).margin_bottom(8).build();
    head.append(&filter);
    head.append(&new_button);
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).build();
    list.add_css_class("conversations");
    list.update_property(&[gtk::accessible::Property::Label(t("messages.conversations"))]);
    let list_note = label("", &["brand-dim"]);
    list_note.set_margin_start(18);
    list_note.set_margin_end(18);
    list_note.set_margin_top(8);
    list_note.set_margin_bottom(8);
    let list_more = text_button(t("messages.older_conversations"));
    list_more.add_css_class("flat");
    list_more.set_margin_bottom(12);
    list_more.set_halign(gtk::Align::Center);
    let list_spinner = spinner();
    let inside = vertical();
    inside.append(&list);
    inside.append(&list_note);
    inside.append(&list_more);
    inside.append(&list_spinner);
    let list_scroll = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).child(&inside).build();
    let side = vertical();
    side.append(&head);
    side.append(&list_scroll);

    // The open conversation.
    let back = icon_button("go-previous-symbolic", t("messages.back"));
    let title = gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).build();
    title.add_css_class("brand-heading");
    title.set_accessible_role(gtk::AccessibleRole::Heading);
    let subtitle = gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).selectable(true).build();
    subtitle.add_css_class("brand-dim");
    subtitle.add_css_class("caption");
    let titles = vertical();
    titles.set_hexpand(true);
    titles.set_valign(gtk::Align::Center);
    titles.append(&title);
    titles.append(&subtitle);
    let actions = gio::SimpleActionGroup::new();
    let unread_action = gio::SimpleAction::new("unread", None);
    let copy_action = gio::SimpleAction::new("copy", None);
    let block_action = gio::SimpleAction::new("block", None);
    let entries = gio::Menu::new();
    for (action, text) in [(&unread_action, "messages.mark_unread"), (&copy_action, "messages.copy_number"), (&block_action, "messages.block")] {
        actions.add_action(action);
        entries.append(Some(t(text)), Some(&format!("thread.{}", action.name())));
    }
    root.insert_action_group("thread", Some(&actions));
    let more = gtk::MenuButton::builder().icon_name("view-more-symbolic").menu_model(&entries).tooltip_text(t("messages.more")).valign(gtk::Align::Center).build();
    more.update_property(&[gtk::accessible::Property::Label(t("messages.more"))]);
    more.add_css_class("flat");
    let top = gtk::Box::builder().spacing(8).margin_start(12).margin_end(12).margin_top(8).margin_bottom(8).build();
    top.append(&back);
    top.append(&titles);
    top.append(&more);

    let older = text_button(t("messages.older"));
    older.add_css_class("flat");
    older.set_halign(gtk::Align::Center);
    let older_spinner = spinner();
    let older_note = label("", &["brand-dim", "caption"]);
    older_note.set_halign(gtk::Align::Center);
    let thread = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).build();
    thread.add_css_class("thread");
    let thread_note = label("", &["brand-dim"]);
    thread_note.set_halign(gtk::Align::Center);
    thread_note.set_margin_bottom(24);
    let column = vertical();
    column.set_valign(gtk::Align::End);
    column.set_margin_start(12);
    column.set_margin_end(12);
    column.append(&older);
    column.append(&older_spinner);
    column.append(&older_note);
    column.append(&thread_note);
    column.append(&thread);
    let clamp = adw::Clamp::builder().maximum_size(900).child(&column).build();
    let scroll = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).child(&clamp).build();

    let compose = compose::build();
    let middle = gtk::Stack::builder().vexpand(true).build();
    middle.add_named(&scroll, Some("messages"));
    middle.add_named(&compose.contacts, Some("contacts"));
    let conversation = vertical();
    conversation.append(&top);
    conversation.append(&compose.to_row);
    conversation.append(&middle);
    conversation.append(&compose.bar);
    let nothing = adw::StatusPage::builder().icon_name("mail-unread-symbolic").build();
    nothing.add_css_class("compact");
    let panes = gtk::Stack::builder().transition_type(gtk::StackTransitionType::Crossfade).build();
    panes.add_named(&nothing, Some("nothing"));
    panes.add_named(&conversation, Some("conversation"));

    let content = adw::NavigationPage::new(&panes, t("nav.messages"));
    let split = adw::NavigationSplitView::builder().min_sidebar_width(260.0).max_sidebar_width(360.0).sidebar_width_fraction(0.36).build();
    split.set_sidebar(Some(&adw::NavigationPage::new(&side, t("nav.messages"))));
    split.set_content(Some(&content));

    let stack = gtk::Stack::builder().vexpand(true).transition_type(gtk::StackTransitionType::Crossfade).build();
    stack.add_named(&status, Some("status"));
    stack.add_named(&wait, Some("waiting"));
    stack.add_named(&split, Some("conversations"));
    root.append(&phone_bar);
    root.append(&notice);
    root.append(&banner);
    root.append(&stack);

    let p = Rc::new(Page {
        root: root.clone(),
        dirty: Cell::new(true),
        drawn: RefCell::default(),
        keep_applied: Cell::new(true),
        unread: Cell::new(0),
        phone_bar,
        phones,
        phone_ids: RefCell::default(),
        filling_phones: Cell::new(false),
        notice,
        banner,
        stack,
        status,
        status_button,
        status_action: Cell::new(Fix::Nothing),
        waiting,
        split: split.clone(),
        unread_only,
        new_button,
        list,
        list_note,
        list_more,
        list_spinner,
        conversations: RefCell::default(),
        order: Rc::default(),
        content,
        panes,
        back,
        title,
        subtitle,
        more,
        block_action,
        copy_action,
        middle,
        scroll,
        thread,
        thread_note,
        older,
        older_spinner,
        older_note,
        messages: RefCell::default(),
        dates: Rc::default(),
        compose,
        stick: Cell::new(true),
        hold: Cell::new(None),
        moving: Cell::new(false),
        state: RefCell::default(),
    });
    connect(app, &p, &list_scroll, &conversation, &unread_action);
    compose::connect(app, &p);
    Messages { root, split, page: p }
}

fn connect(app: &Rc<App>, p: &Rc<Page>, list_scroll: &gtk::ScrolledWindow, conversation: &gtk::Box, unread_action: &gio::SimpleAction) {
    // A handler with the app and the page.
    macro_rules! with {
        (|$a:ident, $p:ident| $body:expr) => {{
            let ($a, $p) = (app.clone(), p.clone());
            move |_| $body
        }};
    }

    // The page comes into view: the newest conversations again, and the open one is read now.
    p.root.connect_map(with!(|a, p| {
        command(&a, &p, json!({"op": "refresh"}));
        p.touch(&a);
    }));

    let (a, q) = (app.clone(), p.clone());
    p.phones.connect_selected_notify(move |d| {
        if q.filling_phones.get() {
            return;
        }
        let id = q.phone_ids.borrow().get(d.selected() as usize).map(|p| p.0.clone());
        if let Some(id) = id {
            choose_phone(&a, &q, &id);
        }
    });
    p.notice.connect_button_clicked(|b| b.set_revealed(false));
    p.banner.connect_button_clicked(with!(|a, p| {
        command(&a, &p, json!({"op": "refresh"}));
        if let Open::Thread(id) = p.open_now() {
            command(&a, &p, json!({"op": "open", "threadId": id}));
        }
        p.touch(&a);
    }));
    p.status_button.connect_clicked(with!(|a, p| match p.status_action.get() {
        Fix::Pair => super::pair::open(&a),
        Fix::TurnOn => turn_on(&a, &p),
        Fix::Reconnect => a.core.client.network_changed(),
        Fix::Nothing => {}
    }));

    // The list.
    p.unread_only.connect_toggled(with!(|a, p| p.touch(&a)));
    p.new_button.connect_clicked(with!(|a, p| new_message(&a, &p)));
    let new = gio::SimpleAction::new("new-message", None);
    let (a, q) = (app.clone(), p.clone());
    new.connect_activate(move |_, _| {
        super::window::show_page(&a, "messages");
        new_message(&a, &q);
    });
    app.gtk.add_action(&new);
    app.gtk.set_accels_for_action("app.new-message", &["<Control><Shift>n"]);
    let order = p.order.clone();
    p.list.set_sort_func(move |a, b| {
        let order = order.borrow();
        let at = |r: &gtk::ListBoxRow| order.get(r.widget_name().as_str()).copied().unwrap_or(usize::MAX);
        at(a).cmp(&at(b)).into()
    });
    let (a, q) = (app.clone(), p.clone());
    p.list.connect_row_activated(move |_, row| {
        if let Ok(id) = row.widget_name().parse::<i64>() {
            open(&a, &q, id);
        }
    });
    let (a, q) = (app.clone(), p.clone());
    list_scroll.connect_edge_reached(move |_, edge| {
        if edge == gtk::PositionType::Bottom {
            older_conversations(&a, &q, false);
        }
    });
    p.list_more.connect_clicked(with!(|a, p| older_conversations(&a, &p, true)));

    // The conversation.
    p.back.connect_clicked(with!(|a, p| close(&a, &p)));
    let (a, q) = (app.clone(), p.clone());
    p.split.connect_show_content_notify(move |s| {
        // Back by a swipe, Escape or Alt+Left in a narrow window.
        if s.is_collapsed() && !s.shows_content() && q.open_now() != Open::Nothing {
            close(&a, &q);
        }
    });
    let q = p.clone();
    p.split.connect_collapsed_notify(move |s| q.back.set_visible(s.is_collapsed()));
    p.back.set_visible(false);
    let keys = gtk::EventControllerKey::new();
    let (a, q) = (app.clone(), p.clone());
    keys.connect_key_pressed(move |_, key, _, _| {
        if key != gdk::Key::Escape || q.split.is_collapsed() {
            return glib::Propagation::Proceed;
        }
        match q.open_now() {
            Open::New => close(&a, &q),
            Open::Thread(id) => {
                if let Some(row) = q.conversations.borrow().get(&id) {
                    row.focus();
                }
            }
            Open::Nothing => return glib::Propagation::Proceed,
        }
        glib::Propagation::Stop
    });
    conversation.add_controller(keys);
    let (a, q) = (app.clone(), p.clone());
    unread_action.connect_activate(move |_, _| {
        if let Open::Thread(id) = q.open_now() {
            mark_unread(&a, &q, id);
        }
    });
    let (a, q) = (app.clone(), p.clone());
    p.copy_action.connect_activate(move |_, _| {
        if let Some(number) = q.number() {
            copy(&a, &number);
        }
    });
    let (a, q) = (app.clone(), p.clone());
    p.block_action.connect_activate(move |_, _| {
        if let Some(number) = q.number() {
            block(&a, &q, &number);
        }
    });

    let dates = p.dates.clone();
    p.thread.set_header_func(move |row, before| thread::day_header(row, before, &dates.borrow()));
    p.older.connect_clicked(with!(|a, p| older_messages(&a, &p, true)));
    let adjustment = p.scroll.vadjustment();
    let q = p.clone();
    adjustment.connect_changed(move |a| {
        let to = match q.hold.get() {
            Some(distance) => a.upper() - distance,
            None if q.stick.get() => a.upper() - a.page_size(),
            None => return,
        };
        q.moving.set(true);
        a.set_value(to);
        q.moving.set(false);
    });
    let (a, q) = (app.clone(), p.clone());
    adjustment.connect_value_changed(move |v| {
        if q.moving.get() {
            return;
        }
        q.stick.set(v.value() + v.page_size() >= v.upper() - 32.0);
        if v.value() < NEAR && v.upper() > v.page_size() {
            older_messages(&a, &q, false);
        }
    });
}

impl Page {
    /// Something changed: the page is drawn again with the next render.
    fn touch(&self, app: &Rc<App>) {
        self.dirty.set(true);
        app.queue_render();
    }

    fn open_now(&self) -> Open {
        self.state.borrow().open
    }

    fn number(&self) -> Option<String> {
        self.state.borrow().conversation.as_ref().and_then(|c| c.address().map(str::to_string))
    }

    fn say(&self, text: &str) {
        self.notice.set_title(text);
        self.notice.set_revealed(true);
    }

    /// In front of the person now.
    fn is_seen(&self, app: &Rc<App>) -> bool {
        self.root.is_mapped() && app.window().is_some_and(|w| w.is_active())
    }

    /// Earlier messages are about to come in above: the ones on screen stay put while the list grows.
    fn hold_place(self: &Rc<Self>) {
        let a = self.scroll.vadjustment();
        self.hold.set(Some(a.upper() - a.value()));
        self.stick.set(false);
        let me = self.clone();
        glib::timeout_add_local_once(Duration::from_millis(250), move || me.hold.set(None));
    }
}

/// A command for the phone the page shows.
fn command(app: &Rc<App>, p: &Page, c: Value) -> Value {
    let device = p.state.borrow().device.clone();
    match device {
        Some(id) => app.phone(Area::Sms, &id, &c),
        None => Value::Null,
    }
}

// MARK: Opening

/// Opens the page, on this phone when one is named.
pub fn show(app: &Rc<App>, device_id: Option<&str>) {
    if let (Some(p), Some(id)) = (page(app), device_id) {
        choose_phone(app, &p, id);
    }
    super::window::show_page(app, "messages");
}

/// Opens a conversation from a text's notification.
pub fn open_conversation(app: &Rc<App>, device_id: &str, thread: i64) {
    show(app, Some(device_id));
    if let Some(p) = page(app) {
        p.state.borrow_mut().want = Some(thread);
        p.touch(app);
    }
}

/// Unread texts on every phone, for the page's badge.
pub fn unread(app: &Rc<App>) -> u32 {
    page(app).map(|p| p.unread.get()).unwrap_or(0)
}

fn choose_phone(app: &Rc<App>, p: &Rc<Page>, id: &str) {
    p.state.borrow_mut().chosen = true;
    switch_phone(app, p, Some(id.to_string()));
    command(app, p, json!({"op": "refresh"}));
    p.touch(app);
}

fn switch_phone(app: &Rc<App>, p: &Rc<Page>, id: Option<String>) {
    if p.state.borrow().device == id {
        return;
    }
    leave(app, p);
    {
        let mut st = p.state.borrow_mut();
        st.device = id;
        st.want = None;
        st.asked.clear();
        st.older_conversations = Pager::default();
    }
    p.compose.set_sims(vec![], None);
    p.notice.set_revealed(false);
    p.split.set_show_content(false);
}

/// Lets go of the open conversation; its draft stays.
fn leave(app: &Rc<App>, p: &Rc<Page>) {
    if matches!(p.open_now(), Open::Thread(_)) {
        command(app, p, json!({"op": "close"}));
    }
    let mut st = p.state.borrow_mut();
    st.open = Open::Nothing;
    st.conversation = None;
    st.images.clear();
    st.older_messages = Pager::default();
    st.waiting_older = false;
    st.oldest.clear();
    st.newest = None;
    st.picked = None;
    st.found = Found::Nothing;
    st.sent.clear();
    st.sent_to = None;
}

fn close(app: &Rc<App>, p: &Rc<Page>) {
    let was = p.open_now();
    leave(app, p);
    p.split.set_show_content(false);
    draw(app, p);
    if let Open::Thread(id) = was {
        if let Some(row) = p.conversations.borrow().get(&id) {
            row.focus();
        }
    }
}

fn open(app: &Rc<App>, p: &Rc<Page>, thread: i64) {
    if p.open_now() == Open::Thread(thread) {
        p.split.set_show_content(true);
        p.compose.text.grab_focus();
        return;
    }
    leave(app, p);
    let (draft, unread) = {
        let mut st = p.state.borrow_mut();
        st.open = Open::Thread(thread);
        st.want = None;
        st.sim_pending = true;
        let device = st.device.clone().unwrap_or_default();
        let unread = st.conversations.iter().find(|c| c.thread == thread).is_some_and(|c| c.unread > 0);
        (st.drafts.get(&device, thread).to_string(), unread)
    };
    p.stick.set(true);
    p.compose.set_body(&draft);
    command(app, p, json!({"op": "open", "threadId": thread}));
    if unread {
        mark_read(app, p, thread, false);
    }
    p.split.set_show_content(true);
    draw(app, p);
    p.compose.text.grab_focus();
}

fn new_message(app: &Rc<App>, p: &Rc<Page>) {
    if !p.state.borrow().ready || p.stack.visible_child_name().as_deref() != Some("conversations") {
        return;
    }
    if p.open_now() != Open::New || !p.state.borrow().sent.is_empty() {
        leave(app, p);
        let draft = {
            let mut st = p.state.borrow_mut();
            st.open = Open::New;
            st.want = None;
            st.sim_pending = true;
            let device = st.device.clone().unwrap_or_default();
            st.drafts.get(&device, 0).to_string()
        };
        p.compose.clear_to();
        compose::draw_contacts(p);
        p.compose.set_body(&draft);
        p.stick.set(true);
        p.split.set_show_content(true);
        draw(app, p);
    }
    p.compose.to.grab_focus();
}

// MARK: What a person does

fn copy(app: &Rc<App>, text: &str) {
    if let Some(d) = gdk::Display::default() {
        d.clipboard().set_text(text);
        app.toast(t("messages.copied"));
    }
}

/// Read here, and on the phone while the text's notification is there. `asked`: the person chose it, so what the phone
/// did is worth saying; opening a conversation says nothing.
fn mark_read(app: &Rc<App>, p: &Rc<Page>, thread: i64, asked: bool) {
    p.state.borrow_mut().asked_read = asked;
    command(app, p, json!({"op": "mark_read", "threadIds": [thread], "report": asked}));
    p.touch(app);
}

fn mark_unread(app: &Rc<App>, p: &Rc<Page>, thread: i64) {
    command(app, p, json!({"op": "mark_unread", "threadIds": [thread]}));
    p.touch(app);
}

/// Opens Android's Blocked numbers on the phone, with this number.
fn block(app: &Rc<App>, p: &Rc<Page>, number: &str) {
    let answer = command(app, p, json!({"op": "block", "address": number}));
    if answer["ok"].as_bool() != Some(true) {
        p.say(&tf("messages.away", &[&p.state.borrow().phone]));
    }
}

fn send(app: &Rc<App>, p: &Rc<Page>) {
    let body = p.compose.body();
    if !p.can_send(&body) {
        // Enter on something that can't go: say so only when the phone is the reason.
        let (ready, phone) = (p.state.borrow().ready, p.state.borrow().phone.clone());
        if !ready && !body.trim().is_empty() {
            p.say(&tf("messages.away", &[&phone]));
        }
        return;
    }
    let mut c = json!({"op": "send", "body": body});
    let mut to = None;
    match p.open_now() {
        Open::Thread(id) => c["threadId"] = json!(id),
        Open::New => {
            to = p.compose.recipient(p.state.borrow().picked.as_ref());
            c["address"] = json!(to);
        }
        Open::Nothing => return,
    }
    if let Some(sim) = p.compose.sim() {
        c["subId"] = json!(sim);
    }
    let answer = command(app, p, c);
    let phone = p.state.borrow().phone.clone();
    if answer["ok"].as_bool() != Some(true) {
        // The text stays in the field.
        p.say(&if answer["error"].as_str() == Some("invalid") { send_problem(Some("invalid"), &phone) } else { tf("messages.away", &[&phone]) });
        return;
    }
    {
        let mut st = p.state.borrow_mut();
        let device = st.device.clone().unwrap_or_default();
        let key = st.draft_key();
        st.drafts.set(&device, key, "");
        if let Some(to) = to {
            st.sent.push(json!({"requestId": answer["requestId"], "body": body, "state": "sending", "date": crate::state::now_ms(), "address": to}));
            st.sent_to = Some(to);
        }
    }
    p.compose.set_body("");
    p.stick.set(true);
    p.touch(app);
}

/// A text the phone never answered may have been sent, so that one is asked about first.
fn retry(app: &Rc<App>, p: &Rc<Page>, m: &Message) {
    let Some(id) = m.request.clone() else { return };
    if m.delivery != Delivery::Unconfirmed {
        return send_again(app, p, &id);
    }
    let dialog = adw::AlertDialog::new(Some(t("messages.again.title")), Some(&tf("messages.again.body", &[&p.state.borrow().phone])));
    widgets::keep_after_close(&dialog);
    dialog.add_response("cancel", t("common.cancel"));
    dialog.add_response("send", t("messages.again.send"));
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");
    let (me, page) = (app.clone(), p.clone());
    dialog.connect_response(None, move |_, r| {
        if r == "send" {
            send_again(&me, &page, &id);
        }
    });
    dialog.present(app.window().as_ref());
}

fn send_again(app: &Rc<App>, p: &Rc<Page>, id: &str) {
    let answer = command(app, p, json!({"op": "retry", "requestId": id}));
    if answer["ok"].as_bool() == Some(true) {
        // It goes again under a new request ID.
        for s in p.state.borrow_mut().sent.iter_mut().filter(|s| s["requestId"].as_str() == Some(id)) {
            s["requestId"] = answer["requestId"].clone();
            s["state"] = json!("sending");
            s["unconfirmed"] = json!(false);
        }
        p.stick.set(true);
    } else if answer["error"].as_str() == Some("not_connected") {
        p.say(&tf("messages.away", &[&p.state.borrow().phone]));
    }
    p.touch(app);
}

fn discard(app: &Rc<App>, p: &Rc<Page>, m: &Message) {
    let Some(id) = &m.request else { return };
    command(app, p, json!({"op": "discard", "requestId": id}));
    p.state.borrow_mut().sent.retain(|s| s["requestId"].as_str() != Some(id));
    p.touch(app);
}

fn older_conversations(app: &Rc<App>, p: &Rc<Page>, by_button: bool) {
    let go = {
        let mut st = p.state.borrow_mut();
        // Newest last in the list is not the oldest: unread ones come first.
        let oldest = st.conversations.iter().min_by_key(|c| c.date).map(|c| c.thread.to_string()).unwrap_or_default();
        let (more, loading) = (st.more_conversations && st.ready && st.conversations.len() < KEPT, st.loading_conversations);
        let asked = st.older_conversations.ask(&oldest, more, loading);
        asked || (by_button && more && !loading)
    };
    if go {
        command(app, p, json!({"op": "older_threads"}));
        p.touch(app);
    }
}

fn older_messages(app: &Rc<App>, p: &Rc<Page>, by_button: bool) {
    let Open::Thread(id) = p.open_now() else { return };
    let go = {
        let mut st = p.state.borrow_mut();
        let (oldest, more, loading) = (st.oldest.clone(), st.older && st.ready && st.count < KEPT, st.loading);
        let go = st.older_messages.ask(&oldest, more, loading) || (by_button && more && !loading);
        st.waiting_older |= go;
        go
    };
    if go {
        command(app, p, json!({"op": "older_messages", "threadId": id}));
        p.touch(app);
    }
}

/// Text messages on for this computer, and for this phone when its own switch says off.
fn turn_on(app: &Rc<App>, p: &Rc<Page>) {
    app.update_settings(|s| s.text_messages = true);
    app.refresh();
    let device = p.state.borrow().device.clone();
    if let Some(id) = device {
        if !app.state.borrow().device(&id).is_some_and(|d| d.local_on(FEATURE)) {
            let _ = app.core.client.set_feature(Some(&id), FEATURE, true);
            app.refresh();
        }
    }
    p.touch(app);
}

/// Settings > Phone > Forget messages: what this computer keeps goes, and the phone keeps everything.
pub fn confirm_forget(app: &Rc<App>) {
    let dialog = adw::AlertDialog::new(Some(t("messages.forget.title")), Some(t("messages.forget.body")));
    widgets::keep_after_close(&dialog);
    dialog.add_response("cancel", t("common.cancel"));
    dialog.add_response("forget", t("messages.forget.button"));
    dialog.set_response_appearance("forget", adw::ResponseAppearance::Destructive);
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");
    let me = app.clone();
    dialog.connect_response(None, move |_, r| {
        if r == "forget" {
            forget(&me);
        }
    });
    dialog.present(app.window().as_ref());
}

fn forget(app: &Rc<App>) {
    let ids: Vec<String> = app.state.borrow().devices.iter().filter(|d| d.may_be_phone()).map(|d| d.id.clone()).collect();
    for id in &ids {
        app.phone(Area::Sms, id, &json!({"op": "forget"}));
    }
    if let Some(p) = page(app) {
        leave(app, &p);
        for id in &ids {
            p.state.borrow_mut().drafts.forget(id);
        }
        p.compose.set_body("");
        p.split.set_show_content(false);
        p.touch(app);
    }
    // Sending the switches again makes a connected phone say what it allows, which went with the rest.
    let on = app.settings.borrow().text_messages;
    let _ = app.core.client.set_feature(None, FEATURE, on);
    app.toast(t("messages.forget.done"));
}

// MARK: Events

/// An `Event::Phone` of this area: `what`, the request or stream `id`, and its detail (rust/client documents both).
pub fn on_phone(app: &Rc<App>, device_id: &str, what: &str, _id: u64, detail: &Value) {
    let Some(p) = page(app) else { return };
    let shown = p.state.borrow().device.as_deref() == Some(device_id);
    match what {
        "status" | "changed" => {
            if detail["forgotten"].as_bool() == Some(true) {
                p.state.borrow_mut().drafts.forget(device_id);
            }
            p.dirty.set(true);
        }
        "send" => sent(app, &p, device_id, detail),
        "reply_failed" => reply_failed(app, &p, device_id, detail),
        "image" if shown => {
            let Some(part) = detail["partId"].as_str() else { return };
            let image = detail["data"].as_str().and_then(bridgey_core::crypto::unb64).map(Image::decode).unwrap_or(Image::Failed);
            let mut st = p.state.borrow_mut();
            st.asked.remove(part);
            st.images.insert(part.to_string(), image);
            p.dirty.set(true);
        }
        "contacts" if shown => {
            {
                let mut st = p.state.borrow_mut();
                if !matches!(st.found, Found::Searching) {
                    return;
                }
                st.found = if detail["error"].is_null() { Found::People(compose::people(detail)) } else { Found::Failed };
            }
            compose::draw_contacts(&p);
        }
        "notice" if shown => {
            if detail["kind"].as_str() == Some("mark_read") && !std::mem::take(&mut p.state.borrow_mut().asked_read) {
                return;
            }
            let text = notice_text(detail, &p.state.borrow().phone);
            if let Some(text) = text {
                p.say(&text);
            }
        }
        _ => {}
    }
}

/// A text's state changed. A failure shows on the text itself; when it is not on screen, it is said some other way.
fn sent(app: &Rc<App>, p: &Rc<Page>, device: &str, detail: &Value) {
    p.dirty.set(true);
    let id = detail["requestId"].as_str();
    let mut on_screen = false;
    {
        let mut st = p.state.borrow_mut();
        if st.device.as_deref() == Some(device) {
            if let Some(s) = st.sent.iter_mut().find(|s| s["requestId"].as_str() == id) {
                *s = detail.clone();
                on_screen = true;
            }
            if let (Open::Thread(open), Some(c)) = (st.open, &st.conversation) {
                on_screen |= detail["threadId"].as_i64() == Some(open) || detail["address"].as_str().is_some_and(|a| c.is_with(a));
            }
        }
    }
    if !matches!(detail["state"].as_str(), Some("failed" | "refused")) || !detail["notificationId"].is_null() {
        return;
    }
    let phone = app.state.borrow().name_of(device);
    let why = if detail["unconfirmed"].as_bool() == Some(true) { tf("messages.unconfirmed", &[&phone]) } else { send_problem(detail["reason"].as_str(), &phone) };
    if on_screen && p.is_seen(app) {
        p.thread.announce(&why, gtk::AccessibleAnnouncementPriority::High);
        return;
    }
    let who = detail["threadId"]
        .as_i64()
        .and_then(|id| p.state.borrow().conversations.iter().find(|c| c.thread == id).map(|c| c.title.clone()))
        .or_else(|| detail["address"].as_str().map(str::to_string))
        .unwrap_or(phone);
    tell(app, &tf("messages.not_sent_to", &[&who]), &why);
}

/// In Bridgey when it is in front, else as a desktop notification.
fn tell(app: &Rc<App>, title: &str, body: &str) {
    if app.window().is_some_and(|w| w.is_active()) {
        app.toast(&format!("{title}. {body}"));
    } else {
        app.notifier.plain(title, body);
    }
}

/// A reply typed into a text's notification did not go: it is kept as that conversation's draft.
fn reply_failed(app: &Rc<App>, p: &Rc<Page>, device: &str, detail: &Value) {
    let notice = detail["notificationId"].as_str().and_then(|n| app.find_notice(&(device.to_string(), n.to_string())));
    let phone = app.state.borrow().name_of(device);
    let mut kept = false;
    if let (Some(thread), Some(body)) = (notice.as_ref().and_then(|n| n.n.sms_thread_id), detail["body"].as_str()) {
        let shown = {
            let mut st = p.state.borrow_mut();
            if st.drafts.get(device, thread).is_empty() {
                st.drafts.set(device, thread, body);
                kept = true;
            }
            kept && st.device.as_deref() == Some(device) && st.open == Open::Thread(thread)
        };
        if shown {
            p.compose.set_body(body);
        }
        p.dirty.set(true);
    }
    let mut why = if detail["unconfirmed"].as_bool() == Some(true) { tf("messages.unconfirmed", &[&phone]) } else { send_problem(detail["reason"].as_str(), &phone) };
    if kept {
        why = format!("{why} {}", t("messages.reply_kept"));
    }
    let who = notice.map(|n| n.n.title).filter(|w| !w.is_empty()).unwrap_or(phone);
    tell(app, &tf("messages.reply_failed", &[&who]), &why);
}

// MARK: Drawing

/// A phone the page can show.
#[derive(Clone, Debug, PartialEq)]
struct Phone {
    id: String,
    name: String,
    here: bool,
    connected: bool,
    there: Option<bool>,
}

/// Phones that have texts to give: Android ones, and any that offers the feature. An iPhone never does.
fn phones(app: &Rc<App>) -> Vec<Phone> {
    let st = app.state.borrow();
    st.devices
        .iter()
        .filter(|d| d.may_be_phone())
        .filter(|d| d.platform.as_deref() == Some("android") || d.remote.contains_key(FEATURE) || (d.platform.is_none() && kept(app, &d.id)))
        .filter(|d| d.platform.as_deref() != Some("ios") || d.messages_ready())
        .map(|d| Phone { id: d.id.clone(), name: st.name_of(&d.id), here: d.local_on(FEATURE), connected: d.connected, there: d.remote.get(FEATURE).copied().or((!d.remote.is_empty()).then_some(false)) })
        .collect()
}

fn kept(app: &Rc<App>, id: &str) -> bool {
    app.phone(Area::Sms, id, &json!({"op": "status"}))["cached"].as_bool() == Some(true)
}

/// Drawn again only when something it shows changed: most renders are for other pages.
pub fn render(app: &Rc<App>) {
    let Some(p) = page(app) else { return };
    let keep = app.settings.borrow().keep_conversations;
    if keep != p.keep_applied.get() {
        // The setting is the library's, not a phone's; any trusted device carries the command.
        let any = app.state.borrow().devices.first().map(|d| d.id.clone());
        if any.is_some_and(|id| app.phone(Area::Sms, &id, &json!({"op": "keep", "on": keep}))["ok"].as_bool() == Some(true)) {
            p.keep_applied.set(keep);
        }
    }
    // Coming to the front counts too: what arrived meanwhile is read now.
    let signature = format!("{:?}{}", app.state.borrow().devices.iter().map(|d| (&d.id, &d.name, d.connected, d.local_on(FEATURE), d.remote.get(FEATURE))).collect::<Vec<_>>(), p.is_seen(app));
    if !p.dirty.replace(false) && *p.drawn.borrow() == signature {
        return;
    }
    *p.drawn.borrow_mut() = signature;
    draw(app, &p);
}

fn draw_status(p: &Page, title: &str, fix: Fix) {
    p.status.set_title(title);
    p.status_button.set_label(match fix {
        Fix::Pair => t("pair.title"),
        Fix::TurnOn => t("messages.turn_on"),
        Fix::Reconnect => t("messages.try_again"),
        Fix::Nothing => "",
    });
    p.status_button.set_visible(fix != Fix::Nothing);
    p.status_action.set(fix);
    p.stack.set_visible_child_name("status");
}

fn draw_phones(p: &Page, list: &[Phone], device: Option<&str>) {
    p.phone_bar.set_visible(list.len() > 1);
    let ids: Vec<(String, String)> = list.iter().map(|f| (f.id.clone(), f.name.clone())).collect();
    p.filling_phones.set(true);
    if *p.phone_ids.borrow() != ids {
        let names: Vec<&str> = ids.iter().map(|i| i.1.as_str()).collect();
        p.phones.set_model(Some(&gtk::StringList::new(&names)));
        *p.phone_ids.borrow_mut() = ids;
    }
    if let Some(at) = list.iter().position(|f| Some(f.id.as_str()) == device) {
        if p.phones.selected() != at as u32 {
            p.phones.set_selected(at as u32);
        }
    }
    p.filling_phones.set(false);
}

fn draw(app: &Rc<App>, p: &Rc<Page>) {
    let list = phones(app);
    let ready = |f: &Phone| f.here && f.connected && f.there == Some(true);
    let device = {
        let st = p.state.borrow();
        let now = list.iter().find(|f| Some(&f.id) == st.device.as_ref());
        // Until someone picks a phone or opens a conversation, the page follows the phone that has texts.
        let stay = now.filter(|f| st.chosen || st.open != Open::Nothing || ready(f));
        stay.or_else(|| list.iter().find(|f| ready(f))).or(now).or_else(|| list.iter().find(|f| f.connected)).or(list.first()).map(|f| f.id.clone())
    };
    switch_phone(app, p, device.clone());
    draw_phones(p, &list, device.as_deref());
    p.unread.set(list.iter().filter(|f| f.here).map(|f| app.phone(Area::Sms, &f.id, &json!({"op": "status"}))["unread"].as_u64().unwrap_or(0) as u32).sum());
    let Some(phone) = list.into_iter().find(|f| Some(&f.id) == device.as_ref()) else {
        p.banner.set_revealed(false);
        return draw_status(p, t("messages.no_phone"), Fix::Pair);
    };

    let status = command(app, p, json!({"op": "status"}));
    let held = match p.open_now() {
        Open::Thread(id) => Some(id),
        _ => None,
    };
    let answer = command(app, p, json!({"op": "threads", "filter": "all", "holding": held}));
    let conversations: Vec<Conversation> = answer["threads"].as_array().into_iter().flatten().filter_map(Conversation::read).collect();
    let says = &status["phone"];
    let sims: Vec<(i64, String)> = says["sims"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| {
            let name = crate::model::messages::clean(s["label"].as_str().unwrap_or(""));
            Some((s["subId"].as_i64()?, if name.trim().is_empty() { tf("messages.sim_number", &[&(s["slot"].as_i64().unwrap_or(0) + 1).to_string()]) } else { name }))
        })
        .collect();
    let facts = Facts { here: phone.here, connected: phone.connected, there: phone.there, may_read: says["read"].as_bool(), kept: !conversations.is_empty() };
    let is_ready = status["available"].as_bool() == Some(true);
    {
        let mut st = p.state.borrow_mut();
        st.phone = phone.name.clone();
        st.ready = is_ready;
        st.may_send = says["send"].as_bool() == Some(true);
        st.contacts = says["contacts"].as_bool() == Some(true);
        st.conversations = conversations;
        st.more_conversations = answer["more"].as_bool() == Some(true);
        st.loading_conversations = answer["loading"].as_bool() == Some(true);
        if !is_ready {
            // The session client drops what it asked for when the phone goes; it is asked again when it is back.
            st.asked.clear();
            st.images.retain(|_, i| !matches!(i, Image::Asked));
        }
    }
    let name = phone.name.as_str();
    let what = view(facts);
    if what != View::Conversations {
        p.banner.set_revealed(false);
        if p.open_now() != Open::Nothing {
            leave(app, p);
            p.split.set_show_content(false);
        }
        list::sync(app, p, &[], None);
        thread::sync(app, p, &[], None, name);
    }
    match what {
        View::OffHere => return draw_status(p, t("messages.off_here"), Fix::TurnOn),
        View::OffThere => return draw_status(p, &tf("messages.off_there", &[name]), Fix::Nothing),
        View::NotConnected => return draw_status(p, &tf("messages.away", &[name]), Fix::Reconnect),
        View::NeedsPermission => return draw_status(p, &tf("messages.permission", &[name]), Fix::Nothing),
        View::Waiting => {
            p.waiting.set_label(&tf("messages.waiting", &[name]));
            return p.stack.set_visible_child_name("waiting");
        }
        View::Conversations => p.stack.set_visible_child_name("conversations"),
    }

    // Away, or the last page did not load.
    let problem = !status["problem"].is_null();
    p.banner.set_title(&if phone.connected { tf("messages.load_failed", &[name]) } else { tf("messages.away", &[name]) });
    p.banner.set_button_label((phone.connected && problem).then(|| t("messages.try_again")));
    p.banner.set_revealed(!phone.connected || problem);

    // A conversation someone asked for from a notification, or the one a new message went to, opens once it is there.
    let next = {
        let st = p.state.borrow();
        let wanted = st.want.filter(|id| st.conversations.iter().any(|c| c.thread == *id));
        let started = st.sent_to.as_ref().filter(|_| st.open == Open::New).and_then(|to| st.conversations.iter().find(|c| c.is_with(to)).map(|c| c.thread));
        wanted.or(started)
    };
    if let Some(id) = next {
        p.state.borrow_mut().want = None;
        if p.open_now() != Open::Thread(id) {
            return open(app, p, id);
        }
    }
    draw_list(app, p);
    // Away, the phone says nothing about its SIMs; the choice made stays.
    if !says.is_null() {
        let prefer = {
            let mut st = p.state.borrow_mut();
            let sim = st.draft_sim();
            std::mem::take(&mut st.sim_pending).then_some(sim)
        };
        p.compose.set_sims(sims, prefer);
    }
    draw_conversation(app, p);
}

impl State {
    /// The SIM the open conversation uses.
    fn draft_sim(&self) -> Option<i64> {
        self.conversations.iter().find(|c| Open::Thread(c.thread) == self.open).and_then(|c| c.sim)
    }
}

fn draw_list(app: &Rc<App>, p: &Rc<Page>) {
    let (rows, open, more, loading, ready, full, phone) = {
        let st = p.state.borrow();
        let open = match st.open {
            Open::Thread(id) => Some(id),
            _ => None,
        };
        let unread_only = p.unread_only.is_active();
        // The open one stays in Unread while it is read.
        let rows: Vec<Conversation> = st.conversations.iter().filter(|c| !unread_only || c.unread > 0 || Some(c.thread) == open).cloned().collect();
        (rows, open, st.more_conversations, st.loading_conversations, st.ready, st.conversations.len() >= KEPT, st.phone.clone())
    };
    list::sync(app, p, &rows, open);
    p.new_button.set_sensitive(ready);
    p.list_spinner.set_visible(loading && (rows.is_empty() || more));
    p.list_more.set_visible(more && ready && !loading && !full);
    let note = if rows.is_empty() && !loading {
        t(if p.unread_only.is_active() { "messages.none_unread" } else { "messages.none" }).to_string()
    } else if more && full {
        tf("messages.older_on_phone", &[&phone])
    } else {
        String::new()
    };
    p.list_note.set_label(&note);
    p.list_note.set_visible(!note.is_empty());
}

fn draw_conversation(app: &Rc<App>, p: &Rc<Page>) {
    let open = p.open_now();
    let phone = p.state.borrow().phone.clone();
    p.panes.set_visible_child_name(if open == Open::Nothing { "nothing" } else { "conversation" });
    p.compose.to_row.set_visible(open == Open::New);
    match open {
        Open::Nothing => thread::sync(app, p, &[], None, &phone),
        Open::New => {
            let list: Vec<Message> = p.state.borrow().sent.iter().filter_map(Message::sending).collect();
            p.title.set_label(t("messages.new"));
            p.subtitle.set_visible(false);
            p.content.set_title(t("messages.new"));
            p.more.set_visible(false);
            p.compose.to.set_sensitive(list.is_empty());
            p.middle.set_visible_child_name(if list.is_empty() { "contacts" } else { "messages" });
            p.older.set_visible(false);
            p.older_spinner.set_visible(false);
            p.older_note.set_visible(false);
            p.thread_note.set_visible(false);
            thread::sync(app, p, &list, None, &phone);
            let may_send = p.state.borrow().may_send;
            p.compose.block((!may_send && has_status(app, p)).then(|| tf("messages.problem.permission", &[&phone])).as_deref());
        }
        Open::Thread(id) => draw_thread(app, p, id, &phone),
    }
    compose::refresh_send(p);
}

fn draw_thread(app: &Rc<App>, p: &Rc<Page>, id: i64, phone: &str) {
    let answer = command(app, p, json!({"op": "messages", "threadId": id}));
    let Some(conversation) = Conversation::read(&answer["thread"]) else {
        // Deleted on the phone.
        return close(app, p);
    };
    let list = read_messages(&answer);
    let newest = list.iter().rev().find(|m| m.incoming).cloned();
    let (loading, older) = (answer["loading"].as_bool() == Some(true), answer["older"].as_bool() == Some(true));
    let kept = list.iter().filter(|m| m.request.is_none()).count();
    let (ready, may_send, waiting_older, arrived, ask) = {
        let mut st = p.state.borrow_mut();
        st.conversation = Some(conversation.clone());
        st.oldest = list.first().filter(|m| m.request.is_none()).map(|m| m.key.clone()).unwrap_or_default();
        st.older = older;
        st.loading = loading;
        st.count = kept;
        st.waiting_older &= loading;
        let arrived = newest.filter(|m| st.newest.as_ref().is_some_and(|n| *n != m.key));
        // Seen only in front of the person: a text that came meanwhile stays unread until then.
        if p.is_seen(app) || st.newest.is_none() {
            st.newest = list.iter().rev().find(|m| m.incoming).map(|m| m.key.clone()).or_else(|| (!list.is_empty() || !loading).then(String::new));
        }
        // Pictures come when the phone is there; each is asked for once.
        let ask: Vec<String> = if st.ready { list.iter().flat_map(|m| &m.pictures).filter(|part| !st.images.contains_key(*part)).cloned().collect() } else { vec![] };
        (st.ready, st.may_send, st.waiting_older, arrived.filter(|_| p.is_seen(app)), ask)
    };
    for part in ask {
        let queued = command(app, p, json!({"op": "image", "partId": part}))["queued"].as_bool() == Some(true);
        let mut st = p.state.borrow_mut();
        // Not queued and not on its way: it failed before, and the session client does not ask twice.
        let coming = queued || st.asked.contains(&part);
        if coming {
            st.asked.insert(part.clone());
        }
        st.images.insert(part, if coming { Image::Asked } else { Image::Failed });
    }

    p.title.set_label(&conversation.title);
    p.content.set_title(if conversation.title.is_empty() { t("nav.messages") } else { &conversation.title });
    p.subtitle.set_label(conversation.subtitle());
    p.subtitle.set_visible(!conversation.subtitle().is_empty());
    p.more.set_visible(true);
    p.copy_action.set_enabled(conversation.address().is_some());
    p.block_action.set_enabled(ready && conversation.address().is_some());
    p.middle.set_visible_child_name("messages");
    p.thread.update_property(&[gtk::accessible::Property::Label(&tf("messages.with", &[&conversation.title]))]);
    thread::sync(app, p, &list, Some(&conversation), phone);

    let full = kept >= KEPT;
    p.older.set_visible(older && ready && !full && !waiting_older);
    p.older_spinner.set_visible(waiting_older);
    p.older_note.set_visible(older && full);
    p.older_note.set_label(&tf("messages.older_on_phone", &[phone]));
    let note = match (list.is_empty(), loading, ready) {
        (false, ..) => String::new(),
        (true, true, _) => t("messages.loading").into(),
        // The banner already says the phone is away.
        (true, false, false) => String::new(),
        (true, false, true) => t("messages.empty").into(),
    };
    p.thread_note.set_label(&note);
    p.thread_note.set_visible(!note.is_empty());

    let why = if conversation.group {
        Some(tf("messages.problem.group", &[phone]))
    } else if ready && !may_send && has_status(app, p) {
        Some(tf("messages.problem.permission", &[phone]))
    } else {
        None
    };
    p.compose.block(why.as_deref());

    if let Some(m) = arrived {
        p.thread.announce(&tf("messages.arrived", &[&m.body]), gtk::AccessibleAnnouncementPriority::Medium);
        if conversation.unread > 0 {
            mark_read(app, p, id, false);
        }
    }
}

/// The phone has said what it allows; until then Send waits without calling it a missing permission.
fn has_status(app: &Rc<App>, p: &Page) -> bool {
    !command(app, p, json!({"op": "status"}))["phone"].is_null()
}

// MARK: The smoke test's hooks (control.rs)

/// messages: the page's state | open <thread> | new <number> | write <text> | send | close
pub fn test(app: &Rc<App>, arg: &str) -> Value {
    let Some(p) = page(app) else { return json!({"ok": false}) };
    let (what, rest) = arg.split_once(' ').unwrap_or((arg, ""));
    match what {
        "open" => open(app, &p, rest.parse().unwrap_or(0)),
        "new" => {
            new_message(app, &p);
            p.compose.to.set_text(rest);
        }
        "write" => p.compose.text.buffer().set_text(rest),
        "send" => send(app, &p),
        "close" => close(app, &p),
        _ => {}
    }
    draw(app, &p);
    let st = p.state.borrow();
    let rows = p.messages.borrow().len();
    json!({
        "ok": true,
        "view": p.stack.visible_child_name().map(|n| n.to_string()),
        "status": p.status.title().to_string(),
        "conversations": st.conversations.iter().map(|c| json!({"thread": c.thread, "title": c.title, "unread": c.unread, "group": c.group})).collect::<Vec<_>>(),
        "open": format!("{:?}", st.open),
        "title": p.title.label().to_string(),
        "messages": rows,
        "pictures": st.images.values().filter(|i| matches!(i, Image::Ready { .. })).count(),
        "draft": p.compose.body(),
        "canSend": p.can_send(&p.compose.body()),
        "sent": st.sent.iter().map(|s| s["state"].clone()).collect::<Vec<_>>(),
        "notice": p.notice.is_revealed().then(|| p.notice.title().to_string()),
    })
}
