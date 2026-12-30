//! Files: the phone's places and folders, its photos and videos by day, its recent documents and what is newest, as a
//! list or a grid, with thumbnails; downloads to this computer and files added to the folder being browsed. The same
//! rules as the Windows page (PhoneFilesViewModel.cs). What it knows is in `model::phone_files`; this draws it.
//!
//! - `tiles.rs`: the rows and tiles GTK reuses while scrolling, the days, and thumbnails for what is on screen.
//! - `transfers.rs`: downloads, uploads and whole folders, here and in Activity.
//! - `drag.rs`: dragging files out of the window.
//!
//! Which phone it shows is `show`'s device, else the first one ready. While that phone can't be browsed the page says
//! why; the place and folder stay, so it comes back to them.

mod drag;
mod tiles;
mod transfers;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use bridgey_core::phone::Area;
use gtk::{gdk, gio, glib};
use serde_json::{json, Value};

use super::widgets::{self, icon_button, labelled_button, text_button};
use crate::app::App;
use crate::i18n::{t, tf};
use crate::model::phone_files::{self as model, Cache, Item, Jobs, Page, Section, SECTIONS, SORTS};

pub use transfers::{cancel, retry, send_folder};

/// Decoded thumbnails kept in memory: some 500 at the size asked for.
const THUMBNAILS: usize = 96 * 1024 * 1024;
/// Below this width the sections are a menu instead of a row of buttons.
const NARROW: i32 = 620;
/// How often the page looks again while the phone is still indexing its documents.
const INDEXING_TRIES: u32 = 5;

const CSS: &str = r#"
.pf-thumb { border-radius: 8px; background: alpha(currentColor, 0.07); }
.pf-chip { border-radius: 6px; padding: 1px 6px; margin: 5px; background: rgba(5, 11, 24, 0.72); color: #ffffff; font-size: 8.5pt; font-weight: 600; }
.pf-view { background: transparent; }
gridview.pf-view > child { padding: 5px; border-radius: 12px; }
listview.pf-view > row { padding: 6px 10px; border-radius: 10px; }
.pf-job { padding: 10px 14px; }
"#;

#[derive(Clone, Copy, PartialEq, Eq)]
enum StateAction {
    Pair,
    TurnOn,
    Retry,
}

pub struct PhoneFiles {
    pub root: gtk::Box,
    view: Rc<View>,
}

/// What the phone said about the section on screen, beside its items.
#[derive(Clone, Default)]
struct Told {
    /// `full`, `partial` or `none`: its photo access.
    access: String,
    indexing: bool,
    /// Why there is nothing to show.
    error: Option<String>,
}

struct View {
    app: Rc<App>,
    root: gtk::Box,
    phones: gtk::DropDown,
    phone_ids: RefCell<Vec<(String, String)>>,
    tabs_box: gtk::Box,
    tabs: Vec<gtk::ToggleButton>,
    tabs_menu: gtk::DropDown,
    sort_button: gtk::MenuButton,
    view_button: gtk::Button,
    path_row: gtk::Box,
    up: gtk::Button,
    crumbs: gtk::Box,
    crumbs_scroll: gtk::ScrolledWindow,
    crumbs_drawn: RefCell<Vec<model::Crumb>>,
    add: gtk::Button,
    notice: adw::Banner,
    hint: gtk::Label,
    stack: gtk::Stack,
    status: adw::StatusPage,
    status_button: gtk::Button,
    status_action: Cell<StateAction>,
    list: gtk::ListView,
    list_scroll: gtk::ScrolledWindow,
    grid: gtk::GridView,
    grid_scroll: gtk::ScrolledWindow,
    day_headers: gtk::SignalListItemFactory,
    by_day: gtk::CustomSorter,
    store: gio::ListStore,
    sorted: gtk::SortListModel,
    selection: gtk::MultiSelection,
    more: gtk::Box,
    more_spinner: gtk::Spinner,
    more_button: gtk::Button,
    bar: gtk::Revealer,
    bar_label: gtk::Label,
    download: gtk::Button,
    jobs_scroll: gtk::ScrolledWindow,
    jobs_box: gtk::Box,
    job_rows: RefCell<HashMap<u64, transfers::JobRow>>,

    page: RefCell<Page>,
    told: RefCell<Told>,
    /// The phone shown, and its name.
    device: RefCell<Option<(String, String)>>,
    /// It can be browsed now.
    ready: Cell<bool>,
    /// The section was asked for since the phone became ready.
    loaded: Cell<bool>,
    /// The next answer takes the place of what is listed, instead of following it.
    replace: Cell<bool>,
    /// A further page failed: Show more asks again, scrolling does not.
    more_failed: Cell<bool>,
    index_tries: Cell<u32>,
    grids: Cell<[bool; 4]>,
    /// Controls are being set to match the state: their handlers do nothing.
    setting: Cell<bool>,
    /// Focus goes to this name (or the first item) when the next listing arrives.
    refocus: RefCell<Option<Option<String>>>,
    narrow: Cell<bool>,

    tiles: RefCell<HashMap<usize, Rc<tiles::Tile>>>,
    bound: RefCell<HashMap<String, Rc<tiles::Tile>>>,
    textures: RefCell<Cache<gdk::Texture>>,
    /// Thumbnail requests in flight: request ID to its keys (sent key to item key).
    asked: RefCell<HashMap<String, HashMap<String, String>>>,
    /// Items the phone has no thumbnail for.
    without: RefCell<HashSet<String>>,
    next_key: Cell<u64>,
    thumbs_queued: Cell<bool>,

    jobs: RefCell<Jobs>,
    /// Activity's row of each transfer.
    rows: RefCell<HashMap<u64, u64>>,
    drags: RefCell<HashMap<u64, Rc<drag::Fetch>>>,
}

fn view(app: &Rc<App>) -> Option<Rc<View>> {
    app.ui.borrow().as_ref().map(|u| u.phone_files.view.clone())
}

pub fn build(app: &Rc<App>) -> PhoneFiles {
    if let Some(display) = gdk::Display::default() {
        let css = gtk::CssProvider::new();
        css.load_from_string(CSS);
        gtk::style_context_add_provider_for_display(&display, &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    }
    drag::clean_up();
    let view = View::new(app);
    PhoneFiles { root: view.root.clone(), view }
}

/// Opens the page on this phone.
pub fn show(app: &Rc<App>, device_id: Option<&str>) {
    if let (Some(v), Some(id)) = (view(app), device_id) {
        v.choose(id);
    }
    super::window::show_page(app, "phone_files");
    app.queue_render();
}

pub fn render(app: &Rc<App>) {
    if let Some(v) = view(app) {
        v.render();
    }
}

/// An `Event::Phone` of this area: `what`, and its detail (rust/client/src/phone_files.rs documents both).
pub fn on_phone(app: &Rc<App>, device_id: &str, what: &str, _id: u64, detail: &Value) {
    let Some(v) = view(app) else { return };
    match what {
        "download" | "upload" => v.job_event(device_id, what == "download", detail),
        _ if !v.shows(device_id) => {}
        "places" | "list" | "media" => v.listing(what, detail),
        "thumbnails" => v.thumbnails(detail),
        // `status`: `render` follows and reads whether the phone can be browsed from its features.
        _ => {}
    }
}

/// Only files from other apps are taken: a drag that began in Bridgey's own window is on its way out of it.
pub fn from_outside(target: &gtk::DropTarget) {
    target.connect_accept(|_, drop| drop.drag().is_none() && drop.formats().union_deserialize_types().contains_type(gdk::FileList::static_type()));
}

fn scroller(child: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).child(child).build()
}

fn name_widget(w: &impl IsA<gtk::Accessible>, label: &str) {
    w.update_property(&[gtk::accessible::Property::Label(label)]);
}

impl View {
    fn new(app: &Rc<App>) -> Rc<View> {
        let root = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
        // Follows the page's width (see NARROW).
        let probe = gtk::DrawingArea::builder().content_height(1).hexpand(true).can_target(false).build();
        probe.set_accessible_role(gtk::AccessibleRole::Presentation);
        let notice = adw::Banner::builder().use_markup(false).button_label(t("common.dismiss")).build();

        let top = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(8).margin_top(10).margin_bottom(8).margin_start(12).margin_end(12).build();
        let phones = gtk::DropDown::from_strings(&[]);
        phones.set_halign(gtk::Align::Start);
        phones.set_tooltip_text(Some(t("phone_files.phone")));
        name_widget(&phones, t("phone_files.phone"));

        let titles: Vec<&str> = SECTIONS.iter().map(|s| s.title()).collect();
        let tabs_box = gtk::Box::builder().css_classes(["linked"]).build();
        tabs_box.set_accessible_role(gtk::AccessibleRole::Group);
        name_widget(&tabs_box, t("phone_files.sections"));
        let tabs: Vec<gtk::ToggleButton> = titles.iter().map(|title| gtk::ToggleButton::with_label(title)).collect();
        for tab in &tabs {
            if !std::ptr::eq(tab, &tabs[0]) {
                tab.set_group(Some(&tabs[0]));
            }
            tabs_box.append(tab);
        }
        let tabs_menu = gtk::DropDown::from_strings(&titles);
        tabs_menu.set_visible(false);
        name_widget(&tabs_menu, t("phone_files.sections"));

        let sort_button = gtk::MenuButton::builder().icon_name("view-sort-descending-symbolic").tooltip_text(t("phone_files.sort")).valign(gtk::Align::Center).css_classes(["flat"]).build();
        name_widget(&sort_button, t("phone_files.sort"));
        let view_button = icon_button("view-grid-symbolic", t("phone_files.view_grid"));
        let reload = icon_button("view-refresh-symbolic", t("phone_files.reload"));

        let sections = gtk::Box::builder().spacing(4).build();
        sections.append(&tabs_box);
        sections.append(&tabs_menu);
        sections.append(&gtk::Box::builder().hexpand(true).build());
        sections.append(&sort_button);
        sections.append(&view_button);
        sections.append(&reload);

        let up = icon_button("go-up-symbolic", t("phone_files.up"));
        let crumbs = gtk::Box::builder().spacing(2).build();
        crumbs.set_accessible_role(gtk::AccessibleRole::Group);
        name_widget(&crumbs, t("phone_files.path"));
        let crumbs_scroll = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::External).vscrollbar_policy(gtk::PolicyType::Never).hexpand(true).child(&crumbs).build();
        let add = labelled_button("list-add-symbolic", t("phone_files.add"));
        let path_row = gtk::Box::builder().spacing(4).visible(false).build();
        path_row.append(&up);
        path_row.append(&crumbs_scroll);
        path_row.append(&add);

        let hint = widgets::label("", &["brand-dim"]);
        hint.set_visible(false);
        top.append(&phones);
        top.append(&sections);
        top.append(&path_row);
        top.append(&hint);

        // One selection, shown by the list or the grid.
        let store = gio::ListStore::new::<glib::BoxedAnyObject>();
        let sorted = gtk::SortListModel::builder().model(&store).build();
        let selection = gtk::MultiSelection::new(Some(sorted.clone()));
        let by_day = gtk::CustomSorter::new(|a, b| {
            let day = |o: &glib::Object| tiles::item_of(o).and_then(|i| i.at()).map_or(0, tiles::day);
            day(b).cmp(&day(a)).into()
        });
        let list = gtk::ListView::builder().css_classes(["pf-view"]).enable_rubberband(true).tab_behavior(gtk::ListTabBehavior::Item).build();
        let grid = gtk::GridView::builder().css_classes(["pf-view"]).enable_rubberband(true).tab_behavior(gtk::ListTabBehavior::Item).min_columns(2).max_columns(14).build();
        name_widget(&list, t("nav.phone_files"));
        name_widget(&grid, t("nav.phone_files"));
        let list_scroll = scroller(&list);
        let grid_scroll = scroller(&grid);

        let status_button = text_button("");
        status_button.set_halign(gtk::Align::Center);
        status_button.add_css_class("pill");
        // It has no words, and no use, until the page knows what is missing.
        status_button.set_visible(false);
        let status = adw::StatusPage::builder().child(&status_button).vexpand(true).build();
        status.add_css_class("compact");
        let loading = gtk::Spinner::builder().spinning(true).width_request(32).height_request(32).halign(gtk::Align::Center).valign(gtk::Align::Center).build();
        name_widget(&loading, t("phone_files.loading"));
        let stack = gtk::Stack::builder().transition_type(gtk::StackTransitionType::Crossfade).transition_duration(150).vexpand(true).margin_start(4).margin_end(4).build();
        stack.add_named(&status, Some("status"));
        stack.add_named(&loading, Some("loading"));
        stack.add_named(&list_scroll, Some("list"));
        stack.add_named(&grid_scroll, Some("grid"));

        let more_spinner = gtk::Spinner::builder().spinning(true).build();
        name_widget(&more_spinner, t("phone_files.loading"));
        let more_button = text_button(t("phone_files.more"));
        let more = gtk::Box::builder().halign(gtk::Align::Center).margin_top(6).margin_bottom(6).visible(false).build();
        more.append(&more_spinner);
        more.append(&more_button);

        let bar_label = gtk::Label::builder().xalign(0.0).hexpand(true).ellipsize(gtk::pango::EllipsizeMode::End).build();
        let download_to = text_button(t("phone_files.download_to"));
        let download = labelled_button("folder-download-symbolic", t("phone_files.download"));
        download.add_css_class("suggested-action");
        let bar_box = gtk::Box::builder().spacing(8).margin_top(8).margin_bottom(8).margin_start(12).margin_end(12).build();
        bar_box.append(&bar_label);
        bar_box.append(&download_to);
        bar_box.append(&download);
        let bar = gtk::Revealer::builder().child(&bar_box).transition_type(gtk::RevealerTransitionType::Crossfade).build();

        let jobs_box = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(8).margin_top(4).margin_bottom(12).margin_start(12).margin_end(12).build();
        jobs_box.set_accessible_role(gtk::AccessibleRole::Group);
        name_widget(&jobs_box, t("phone_files.transfers"));
        let jobs_scroll = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).propagate_natural_height(true).max_content_height(190).visible(false).child(&jobs_box).build();

        root.append(&probe);
        root.append(&notice);
        root.append(&top);
        root.append(&stack);
        root.append(&more);
        root.append(&bar);
        root.append(&jobs_scroll);

        let v = Rc::new(View {
            app: app.clone(),
            root,
            phones,
            phone_ids: RefCell::default(),
            tabs_box,
            tabs,
            tabs_menu,
            sort_button,
            view_button,
            path_row,
            up,
            crumbs,
            crumbs_scroll,
            crumbs_drawn: RefCell::default(),
            add,
            notice,
            hint,
            stack,
            status,
            status_button,
            status_action: Cell::new(StateAction::Retry),
            list,
            list_scroll,
            grid,
            grid_scroll,
            day_headers: tiles::day_headers(),
            by_day,
            store,
            sorted,
            selection,
            more,
            more_spinner,
            more_button,
            bar,
            bar_label,
            download,
            jobs_scroll,
            jobs_box,
            job_rows: RefCell::default(),
            page: RefCell::default(),
            told: RefCell::default(),
            device: RefCell::default(),
            ready: Cell::new(false),
            loaded: Cell::new(false),
            replace: Cell::new(false),
            more_failed: Cell::new(false),
            index_tries: Cell::new(0),
            grids: Cell::new([false, true, false, false]),
            setting: Cell::new(false),
            refocus: RefCell::new(None),
            narrow: Cell::new(false),
            tiles: RefCell::default(),
            bound: RefCell::default(),
            textures: RefCell::new(Cache::new(THUMBNAILS)),
            asked: RefCell::default(),
            without: RefCell::default(),
            next_key: Cell::new(0),
            thumbs_queued: Cell::new(false),
            jobs: RefCell::default(),
            rows: RefCell::default(),
            drags: RefCell::default(),
        });
        v.list.set_factory(Some(&v.tile_factory(false)));
        v.grid.set_factory(Some(&v.tile_factory(true)));
        v.show_view();
        v.build_sort_menu();

        v.on(&v.up, View::go_up);
        v.on(&reload, View::refresh);
        v.on(&v.add, View::choose_files);
        v.on(&v.more_button, |v| {
            v.more_failed.set(false);
            v.load(true);
        });
        v.on(&v.view_button, |v| {
            let (mut grids, i) = (v.grids.get(), v.page.borrow().section.index());
            grids[i] = !grids[i];
            v.grids.set(grids);
            v.show_view();
            v.render();
        });
        v.on(&v.download, |v| v.download_chosen(None));
        v.on(&download_to, View::choose_folder);
        v.on(&v.status_button, |v| match v.status_action.get() {
            StateAction::Pair => super::pair::open(&v.app),
            StateAction::TurnOn => v.turn_on(),
            StateAction::Retry => v.reload(),
        });
        for (i, tab) in v.tabs.iter().enumerate() {
            let me = v.clone();
            tab.connect_toggled(move |b| {
                if b.is_active() && !me.setting.get() {
                    me.set_section(SECTIONS[i]);
                }
            });
        }
        let me = v.clone();
        v.tabs_menu.connect_selected_notify(move |d| {
            if let Some(s) = SECTIONS.get(d.selected() as usize).filter(|_| !me.setting.get()) {
                me.set_section(*s);
            }
        });
        let me = v.clone();
        v.phones.connect_selected_notify(move |d| {
            if me.setting.get() {
                return;
            }
            let id = me.phone_ids.borrow().get(d.selected() as usize).map(|p| p.0.clone());
            if let Some(id) = id {
                me.choose(&id);
                me.render();
            }
        });
        let me = v.clone();
        v.notice.connect_button_clicked(move |b| {
            b.set_revealed(false);
            me.list.grab_focus();
        });
        let me = v.clone();
        v.selection.connect_selection_changed(move |_, _, _| me.show_selection());
        let me = v.clone();
        v.selection.connect_items_changed(move |_, _, _, _| me.show_selection());
        let me = v.clone();
        v.list.connect_activate(move |_, position| me.open(position));
        let me = v.clone();
        v.grid.connect_activate(move |_, position| me.open(position));
        for scroll in [&v.list_scroll, &v.grid_scroll] {
            let adjustment = scroll.vadjustment();
            let me = v.clone();
            adjustment.connect_value_changed(move |_| me.scrolled());
            // The listing grew, or the window did: there may be room for more.
            let me = v.clone();
            adjustment.connect_changed(move |_| me.scrolled());
        }
        let me = v.clone();
        v.root.connect_map(move |_| {
            let me = me.clone();
            glib::idle_add_local_once(move || {
                me.render();
                me.queue_thumbnails();
            });
        });
        let me = v.clone();
        probe.connect_resize(move |_, width, _| {
            if me.narrow.replace(width < NARROW) != (width < NARROW) {
                let me = me.clone();
                glib::idle_add_local_once(move || me.show_width());
            }
        });
        v.shortcuts();
        v.take_drops();
        v
    }

    fn on(self: &Rc<Self>, button: &gtk::Button, f: impl Fn(&Rc<View>) + 'static) {
        let me = self.clone();
        button.connect_clicked(move |_| f(&me));
    }

    fn shortcuts(self: &Rc<Self>) {
        let keys = gtk::ShortcutController::new();
        let add = |trigger: &str, f: fn(&Rc<View>) -> bool| {
            let me = self.clone();
            let action = gtk::CallbackAction::new(move |_, _| if f(&me) { glib::Propagation::Stop } else { glib::Propagation::Proceed });
            keys.add_shortcut(gtk::Shortcut::new(gtk::ShortcutTrigger::parse_string(trigger), Some(action)));
        };
        let up = |v: &Rc<View>| {
            let inside = v.page.borrow().in_place();
            if inside {
                v.go_up();
            }
            inside
        };
        add("<Alt>Up", up);
        add("BackSpace", up);
        for trigger in ["F5", "<Control>r"] {
            add(trigger, |v| {
                v.refresh();
                true
            });
        }
        add("Escape", |v| !v.selection.selection().is_empty() && v.selection.unselect_all());
        self.root.add_controller(keys);
    }

    fn build_sort_menu(self: &Rc<Self>) {
        let menu = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(4).margin_top(8).margin_bottom(8).margin_start(8).margin_end(8).build();
        let mut first: Option<gtk::CheckButton> = None;
        for sort in SORTS {
            let b = gtk::CheckButton::with_label(sort.title());
            b.set_active(first.is_none());
            b.set_group(first.as_ref());
            let me = self.clone();
            b.connect_toggled(move |b| {
                if b.is_active() {
                    me.page.borrow_mut().sort = sort;
                    me.reload();
                }
            });
            menu.append(&b);
            first.get_or_insert(b);
        }
        menu.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        let ascending = gtk::CheckButton::with_label(t("phone_files.ascending"));
        ascending.set_active(true);
        let descending = gtk::CheckButton::with_label(t("phone_files.descending"));
        descending.set_group(Some(&ascending));
        let me = self.clone();
        descending.connect_toggled(move |b| {
            me.page.borrow_mut().descending = b.is_active();
            me.reload();
        });
        menu.append(&ascending);
        menu.append(&descending);
        self.sort_button.set_popover(Some(&gtk::Popover::builder().child(&menu).build()));
    }

    /// Files dropped on the page go to the folder on screen, never anywhere else.
    fn take_drops(self: &Rc<Self>) {
        let drop = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
        let me = self.clone();
        drop.connect_accept(move |_, drop| me.ready.get() && drop.drag().is_none() && drop.formats().union_deserialize_types().contains_type(gdk::FileList::static_type()));
        let me = self.clone();
        drop.connect_drop(move |_, value, _, _| {
            let Ok(list) = value.get::<gdk::FileList>() else { return false };
            me.add_files(list.files().iter().filter_map(|f| f.path()).collect());
            true
        });
        self.root.add_controller(drop);
    }

    // ---- The phone ----

    fn shows(&self, device_id: &str) -> bool {
        self.device.borrow().as_ref().is_some_and(|(id, _)| id == device_id)
    }

    fn device_id(&self) -> Option<String> {
        self.device.borrow().as_ref().map(|(id, _)| id.clone())
    }

    fn phone_name(&self) -> String {
        self.device.borrow().as_ref().map(|(_, name)| name.clone()).unwrap_or_else(|| t("phone_files.phone").into())
    }

    /// One command to the phone shown.
    fn command(&self, command: &Value) -> Value {
        match self.device_id() {
            Some(id) => self.app.phone(Area::PhoneFiles, &id, command),
            None => json!({"ok": false, "error": "not_connected"}),
        }
    }

    fn choose(self: &Rc<Self>, id: &str) {
        if self.shows(id) {
            return;
        }
        self.forget_requests();
        let name = self.app.state.borrow().name_of(id);
        *self.device.borrow_mut() = Some((id.into(), name));
        {
            let mut page = self.page.borrow_mut();
            *page = Page { section: page.section, sort: page.sort, descending: page.descending, ..Page::default() };
        }
        self.told.take();
        self.store.remove_all();
        self.notice.set_revealed(false);
        self.ready.set(false);
        self.loaded.set(false);
    }

    /// Answers on their way belong to another place now.
    fn forget_requests(&self) {
        let list = self.page.borrow_mut().request.take();
        let thumbs: Vec<String> = self.asked.borrow_mut().drain().map(|(id, _)| id).collect();
        for id in list.into_iter().chain(thumbs) {
            self.command(&json!({"op": "cancel", "requestId": id}));
        }
    }

    fn turn_on(self: &Rc<Self>) {
        if !self.app.settings.borrow().files {
            self.app.update_settings(|s| s.files = true);
        }
        if let Some(id) = self.device_id() {
            let _ = self.app.core.client.set_feature(Some(&id), "files", true);
        }
        self.app.refresh();
    }

    // ---- Moving around ----

    fn set_section(self: &Rc<Self>, section: Section) {
        if self.page.borrow().section == section {
            return;
        }
        self.store.remove_all();
        self.page.borrow_mut().set_section(section);
        self.show_view();
        self.moved(None);
    }

    fn open(self: &Rc<Self>, position: u32) {
        let Some(item) = self.item_at(position) else { return };
        if item.place.is_some() && !item.available {
            return self.say(&model::problem("place_unavailable", &self.phone_name()));
        }
        let opened = self.page.borrow_mut().open(&item);
        if opened {
            self.moved(Some(None));
        }
    }

    fn go_up(self: &Rc<Self>) {
        let left = self.page.borrow_mut().up();
        if left.is_some() {
            self.moved(Some(left));
        }
    }

    /// Another place, folder or section: what was listed goes, and the new one is asked for.
    fn moved(self: &Rc<Self>, focus: Option<Option<String>>) {
        *self.refocus.borrow_mut() = focus;
        self.index_tries.set(0);
        self.notice.set_revealed(false);
        self.reload();
    }

    /// The same folder or section again from its start, with nothing listed until it answers.
    fn reload(self: &Rc<Self>) {
        self.forget_requests();
        self.store.remove_all();
        self.told.take();
        self.without.borrow_mut().clear();
        self.replace.set(false);
        self.start_over();
    }

    /// The same again, keeping what is listed until the answer takes its place.
    fn refresh(self: &Rc<Self>) {
        self.forget_requests();
        self.without.borrow_mut().clear();
        self.replace.set(true);
        self.start_over();
    }

    fn start_over(self: &Rc<Self>) {
        self.more_failed.set(false);
        self.page.borrow_mut().cursor = None;
        if self.ready.get() {
            self.load(false);
        }
        self.render();
    }

    fn load(self: &Rc<Self>, more: bool) {
        self.loaded.set(true);
        let command = self.page.borrow().command(more);
        let answer = self.command(&command);
        match answer["requestId"].as_str() {
            Some(id) => self.page.borrow_mut().request = Some(id.into()),
            None => self.list_failed(answer["error"].as_str().unwrap_or("")),
        }
        self.render();
    }

    fn list_failed(&self, code: &str) {
        let text = model::problem(code, &self.phone_name());
        self.replace.set(false);
        if self.store.n_items() == 0 {
            self.told.borrow_mut().error = Some(text);
        } else {
            self.more_failed.set(true);
            self.say(&text);
        }
    }

    /// A line above the page until it is dismissed.
    fn say(&self, text: &str) {
        self.notice.set_title(text);
        self.notice.set_revealed(true);
        self.root.announce(text, gtk::AccessibleAnnouncementPriority::Medium);
    }

    /// `places`, `list` or `media`: the answer to the listing asked for last; any other is out of date.
    fn listing(self: &Rc<Self>, what: &str, d: &Value) {
        {
            let mut page = self.page.borrow_mut();
            if page.request.is_none() || page.request.as_deref() != d["requestId"].as_str() {
                return;
            }
            page.request = None;
        }
        if let Some(code) = d["error"].as_str() {
            self.list_failed(code);
            return self.render();
        }
        let device = self.device_id().unwrap_or_default();
        let items = match what {
            "places" => model::places(d),
            "list" => model::entries(&device, d),
            _ => model::media(&device, d),
        };
        let first = self.replace.replace(false) || self.store.n_items() == 0;
        {
            let mut page = self.page.borrow_mut();
            page.cursor = d["nextCursor"].as_str().map(str::to_string);
            if what == "list" {
                page.writable = Some(d["writable"].as_bool() == Some(true));
            }
        }
        *self.told.borrow_mut() = Told { access: d["access"].as_str().unwrap_or("full").into(), indexing: d["indexing"].as_bool() == Some(true), error: None };
        self.more_failed.set(false);
        let objects: Vec<glib::BoxedAnyObject> = items.into_iter().map(|i| glib::BoxedAnyObject::new(Rc::new(i))).collect();
        if first {
            self.store.splice(0, self.store.n_items(), &objects);
            self.root.announce(&tf("phone_files.items", &[&objects.len().to_string()]), gtk::AccessibleAnnouncementPriority::Low);
        } else {
            self.store.extend_from_slice(&objects);
        }
        self.render();
        self.focus_listing();
        self.look_again();
        self.queue_thumbnails();
    }

    /// After opening or leaving a folder, the keyboard carries on in the new listing.
    fn focus_listing(self: &Rc<Self>) {
        let Some(name) = self.refocus.borrow_mut().take() else { return };
        if self.selection.n_items() == 0 {
            self.up.grab_focus();
            return;
        }
        let position = name.and_then(|n| (0..self.selection.n_items()).find(|i| self.item_at(*i).is_some_and(|x| x.name == n))).unwrap_or(0);
        let me = self.clone();
        glib::idle_add_local_once(move || {
            if position >= me.selection.n_items() {
                return;
            }
            if me.grid_on() {
                me.grid.scroll_to(position, gtk::ListScrollFlags::FOCUS, None);
                me.grid.grab_focus();
            } else {
                me.list.scroll_to(position, gtk::ListScrollFlags::FOCUS, None);
                me.list.grab_focus();
            }
        });
    }

    /// The phone is still finding documents: ask again in a while, unless the person is already using what is there.
    fn look_again(self: &Rc<Self>) {
        let tries = self.index_tries.get();
        if !self.told.borrow().indexing || tries >= INDEXING_TRIES {
            return;
        }
        self.index_tries.set(tries + 1);
        let (me, section) = (self.clone(), self.page.borrow().section);
        glib::timeout_add_local_once(Duration::from_secs(6), move || {
            let same = {
                let page = me.page.borrow();
                page.section == section && page.request.is_none()
            };
            if same && me.ready.get() && me.root.is_mapped() && me.scroll().vadjustment().value() == 0.0 && me.selection.selection().is_empty() {
                me.refresh();
            } else if me.store.n_items() == 0 {
                // Nobody is looking: it is asked again when the page is next shown.
                me.loaded.set(false);
            }
        });
    }

    // ---- The list and the grid ----

    fn grid_on(&self) -> bool {
        self.grids.get()[self.page.borrow().section.index()]
    }

    fn scroll(&self) -> &gtk::ScrolledWindow {
        if self.grid_on() {
            &self.grid_scroll
        } else {
            &self.list_scroll
        }
    }

    /// The list or the grid takes the items; the other lets go of them, so it draws nothing.
    fn show_view(&self) {
        let (grid, photos) = (self.grid_on(), self.page.borrow().section == Section::Photos);
        self.sorted.set_section_sorter(photos.then_some(&self.by_day));
        self.list.set_header_factory(photos.then_some(&self.day_headers));
        if grid {
            self.list.set_model(None::<&gtk::MultiSelection>);
            self.grid.set_model(Some(&self.selection));
        } else {
            self.grid.set_model(None::<&gtk::MultiSelection>);
            self.list.set_model(Some(&self.selection));
        }
        let (icon, label) = if grid { ("view-list-symbolic", t("phone_files.view_list")) } else { ("view-grid-symbolic", t("phone_files.view_grid")) };
        self.view_button.set_icon_name(icon);
        self.view_button.set_tooltip_text(Some(label));
        name_widget(&self.view_button, label);
    }

    fn show_width(&self) {
        self.tabs_box.set_visible(!self.narrow.get());
        self.tabs_menu.set_visible(self.narrow.get());
    }

    fn scrolled(self: &Rc<Self>) {
        self.queue_thumbnails();
        let adjustment = self.scroll().vadjustment();
        let left = adjustment.upper() - adjustment.value() - adjustment.page_size();
        let wanted = {
            let page = self.page.borrow();
            page.cursor.is_some() && page.request.is_none()
        };
        if wanted && self.ready.get() && !self.more_failed.get() && self.root.is_mapped() && left < adjustment.page_size() * 1.5 {
            // Not from inside the list's own layout.
            let me = self.clone();
            glib::idle_add_local_once(move || {
                let still = {
                    let page = me.page.borrow();
                    page.cursor.is_some() && page.request.is_none()
                };
                if still && me.ready.get() {
                    me.load(true);
                }
            });
        }
    }

    fn item_at(&self, position: u32) -> Option<Rc<Item>> {
        self.selection.item(position).and_then(|o| tiles::item_of(&o))
    }

    /// The selected files and folders; places can't be downloaded.
    fn chosen(&self) -> Vec<Rc<Item>> {
        let selected = self.selection.selection();
        (0..selected.size() as u32).filter_map(|n| self.item_at(selected.nth(n))).filter(|i| i.reference.is_some()).collect()
    }

    fn show_selection(&self) {
        let chosen = self.chosen();
        self.bar.set_reveal_child(!chosen.is_empty());
        self.bar.set_visible(!chosen.is_empty());
        if chosen.is_empty() {
            return;
        }
        let count = chosen.len().to_string();
        // A folder's size is not known here.
        let bytes: Option<u64> = chosen.iter().map(|i| i.size.filter(|_| !i.folder)).sum();
        self.bar_label.set_label(&match bytes {
            Some(n) => tf("phone_files.selected_size", &[&count, &widgets::size(n)]),
            None => tf("phone_files.selected", &[&count]),
        });
        let folder = self.app.settings.borrow().receive_dir();
        self.download.set_tooltip_text(Some(&tf("phone_files.download_tip", &[&folder.to_string_lossy()])));
    }

    // ---- Files to and from the phone ----

    fn download_chosen(self: &Rc<Self>, folder: Option<PathBuf>) {
        let items = self.chosen();
        self.download_items(&items, folder);
        self.selection.unselect_all();
    }

    fn choose_folder(self: &Rc<Self>) {
        let items = self.chosen();
        let dialog = gtk::FileDialog::builder().title(t("phone_files.download_to")).accept_label(t("phone_files.download")).modal(true).build();
        dialog.set_initial_folder(Some(&gio::File::for_path(self.app.settings.borrow().receive_dir())));
        let me = self.clone();
        dialog.select_folder(self.app.window().as_ref(), None::<&gio::Cancellable>, move |result| {
            if let Some(folder) = result.ok().and_then(|f| f.path()) {
                me.download_items(&items, Some(folder));
                me.selection.unselect_all();
            }
        });
    }

    fn choose_files(self: &Rc<Self>) {
        if !self.page.borrow().can_upload() {
            return self.say(&model::problem("read_only", &self.phone_name()));
        }
        let dialog = gtk::FileDialog::builder().title(t("phone_files.add")).accept_label(t("phone_files.add")).modal(true).build();
        let me = self.clone();
        // The folder it was opened from: the person may browse on, but the files still go there.
        let to = self.page.borrow().clone();
        dialog.open_multiple(self.app.window().as_ref(), None::<&gio::Cancellable>, move |result| {
            let Ok(list) = result else { return };
            let files = (0..list.n_items()).filter_map(|i| list.item(i).and_downcast::<gio::File>()).filter_map(|f| f.path()).collect();
            me.upload(&to, files);
        });
    }

    fn add_files(self: &Rc<Self>, paths: Vec<PathBuf>) {
        let page = self.page.borrow().clone();
        if !page.in_place() {
            return self.say(t("phone_files.drop_here_first"));
        }
        if !page.can_upload() {
            return self.say(&model::problem("read_only", &self.phone_name()));
        }
        let (folders, files): (Vec<PathBuf>, Vec<PathBuf>) = paths.into_iter().partition(|p| p.is_dir());
        if !folders.is_empty() {
            self.say(t("phone_files.folders_not_here"));
        }
        self.upload(&page, files);
    }

    // ---- Drawing ----

    /// Reads which phone to show and whether it can be browsed, then sets everything to match.
    fn render(self: &Rc<Self>) {
        self.pick_phone();
        let device = self.device_id();
        let (ready, connected, local) = {
            let st = self.app.state.borrow();
            let d = device.as_ref().and_then(|id| st.device(id));
            (d.is_some_and(|d| d.phone_files_ready()), d.is_some_and(|d| d.connected), d.is_some_and(|d| d.local_on("files")))
        };
        if self.ready.replace(ready) && !ready {
            // It went away: its answers never come, and it is asked again when it is back.
            self.page.borrow_mut().request = None;
            self.asked.borrow_mut().clear();
            self.loaded.set(false);
            self.selection.unselect_all();
        }
        if ready && !self.loaded.get() && self.root.is_mapped() {
            self.loaded.set(true);
            return self.reload();
        }

        let page = self.page.borrow().clone();
        self.setting.set(true);
        self.tabs[page.section.index()].set_active(true);
        self.tabs_menu.set_selected(page.section.index() as u32);
        self.setting.set(false);
        self.sort_button.set_visible(page.in_place());
        self.path_row.set_visible(page.in_place());
        self.add.set_sensitive(ready && page.writable.is_some());
        self.draw_crumbs(&page);

        let told = self.told.borrow().clone();
        let phone = self.phone_name();
        let listed = self.store.n_items() > 0;
        let partly = ready && page.section == Section::Photos && told.access == "partial";
        self.hint.set_visible(partly);
        self.hint.set_label(&if partly { tf("phone_files.photos_partly", &[&phone]) } else { String::new() });

        let more = ready && listed && page.cursor.is_some() && (page.request.is_some() || self.more_failed.get());
        self.more.set_visible(more);
        self.more_spinner.set_visible(!self.more_failed.get());
        self.more_button.set_visible(self.more_failed.get());

        if device.is_none() {
            self.state("phone-symbolic", t("phone_files.none"), Some((t("pair.title"), StateAction::Pair)));
        } else if !connected {
            self.state("network-offline-symbolic", &model::problem("not_connected", &phone), None);
        } else if !local {
            self.state("folder-symbolic", t("phone_files.off_here"), Some((t("phone_files.turn_on"), StateAction::TurnOn)));
        } else if !ready {
            self.state("folder-symbolic", &model::problem("policy", &phone), None);
        } else if listed {
            self.stack.set_visible_child_name(if self.grid_on() { "grid" } else { "list" });
        } else if page.request.is_some() || (told.indexing && self.index_tries.get() < INDEXING_TRIES) {
            // Also while the phone is still finding its documents: "none" would be wrong.
            self.stack.set_visible_child_name("loading");
        } else {
            let retry = Some((t("phone_files.retry"), StateAction::Retry));
            if let Some(error) = &told.error {
                self.state("dialog-warning-symbolic", error, retry);
            } else if page.section == Section::Photos && told.access == "none" {
                self.state("image-x-generic-symbolic", &tf("phone_files.photos_off", &[&phone]), retry);
            } else {
                let (icon, title) = match page.section {
                    Section::Folders if page.in_place() => ("folder-symbolic", t("phone_files.empty.folder")),
                    Section::Folders => ("folder-symbolic", t("phone_files.empty.places")),
                    Section::Photos => ("image-x-generic-symbolic", t("phone_files.empty.photos")),
                    Section::Documents => ("text-x-generic-symbolic", t("phone_files.empty.documents")),
                    Section::Recent => ("document-open-recent-symbolic", t("phone_files.empty.recent")),
                };
                self.state(icon, title, None);
            }
        }
    }

    /// Something to say instead of a listing.
    fn state(&self, icon: &str, title: &str, action: Option<(&str, StateAction)>) {
        self.status.set_icon_name(Some(icon));
        self.status.set_title(&glib::markup_escape_text(title));
        self.status_button.set_visible(action.is_some());
        if let Some((label, action)) = action {
            self.status_button.set_label(label);
            self.status_action.set(action);
        }
        self.stack.set_visible_child_name("status");
    }

    /// The phones to choose from, and the one shown: it stays while it is paired, else the first one ready.
    fn pick_phone(self: &Rc<Self>) {
        let current = self.device_id();
        let (phones, best) = {
            let st = self.app.state.borrow();
            let list: Vec<_> = st
                .devices
                .iter()
                .filter(|d| d.phone_files_ready() || current.as_deref() == Some(d.id.as_str()) || matches!(d.platform.as_deref(), Some("android" | "ios")))
                .collect();
            let best = list.iter().find(|d| d.phone_files_ready()).or(list.first()).map(|d| d.id.clone());
            (list.iter().map(|d| (d.id.clone(), st.name_of(&d.id))).collect::<Vec<_>>(), best)
        };
        match current.as_ref().and_then(|c| phones.iter().find(|p| &p.0 == c)) {
            Some(p) => {
                if self.device.borrow().as_ref() != Some(p) {
                    *self.device.borrow_mut() = Some(p.clone());
                }
            }
            None => match best {
                Some(id) => self.choose(&id),
                None if current.is_some() => {
                    // The last phone was forgotten.
                    self.forget_requests();
                    self.device.take();
                    self.page.take();
                    self.store.remove_all();
                    self.ready.set(false);
                    self.loaded.set(false);
                }
                None => {}
            },
        }
        self.setting.set(true);
        if *self.phone_ids.borrow() != phones {
            let names: Vec<&str> = phones.iter().map(|p| p.1.as_str()).collect();
            self.phones.set_model(Some(&gtk::StringList::new(&names)));
            *self.phone_ids.borrow_mut() = phones;
        }
        let ids = self.phone_ids.borrow();
        if let Some(i) = self.device_id().and_then(|id| ids.iter().position(|p| p.0 == id)) {
            self.phones.set_selected(i as u32);
        }
        self.phones.set_visible(ids.len() > 1);
        self.setting.set(false);
    }

    fn draw_crumbs(self: &Rc<Self>, page: &Page) {
        let crumbs = page.crumbs();
        if *self.crumbs_drawn.borrow() == crumbs {
            return;
        }
        widgets::clear(&self.crumbs);
        let last = crumbs.len().saturating_sub(1);
        for (i, crumb) in crumbs.iter().enumerate() {
            let label = gtk::Label::builder().label(&crumb.title).ellipsize(gtk::pango::EllipsizeMode::Middle).max_width_chars(24).tooltip_text(&crumb.title).build();
            if i == last {
                label.add_css_class("heading");
                label.set_margin_start(8);
                self.crumbs.append(&label);
                continue;
            }
            let b = gtk::Button::builder().child(&label).css_classes(["flat"]).build();
            let (me, to) = (self.clone(), crumb.clone());
            b.connect_clicked(move |_| {
                me.page.borrow_mut().go(&to);
                me.moved(Some(None));
            });
            self.crumbs.append(&b);
            let arrow = gtk::Image::builder().icon_name("go-next-symbolic").pixel_size(12).css_classes(["brand-dim"]).build();
            arrow.set_accessible_role(gtk::AccessibleRole::Presentation);
            self.crumbs.append(&arrow);
        }
        *self.crumbs_drawn.borrow_mut() = crumbs;
        // The folder on screen is the end of the path.
        let adjustment = self.crumbs_scroll.hadjustment();
        glib::timeout_add_local_once(Duration::from_millis(50), move || adjustment.set_value(adjustment.upper()));
    }
}

/// The UI smoke test's way in (control.rs): `state`, `section <n>`, `open <name>`, `up`, `select <name>|*`,
/// `download [folder]`, `add <path>`, `view`.
pub fn test_command(app: &Rc<App>, arg: &str) -> Value {
    let Some(v) = view(app) else { return json!({"ok": false}) };
    let (command, rest) = arg.split_once(' ').unwrap_or((arg, ""));
    let position = |name: &str| (0..v.selection.n_items()).find(|i| v.item_at(*i).is_some_and(|x| x.name == name));
    match command {
        "" | "state" => {}
        "section" => v.set_section(SECTIONS[rest.parse::<usize>().unwrap_or(0).min(3)]),
        "open" => match position(rest) {
            Some(i) => v.open(i),
            None => return json!({"ok": false, "error": "not listed"}),
        },
        "up" => v.go_up(),
        "select" if rest == "*" => {
            v.selection.select_all();
        }
        "select" => match position(rest) {
            Some(i) => {
                v.selection.select_item(i, false);
            }
            None => return json!({"ok": false, "error": "not listed"}),
        },
        "download" => v.download_chosen((!rest.is_empty()).then(|| PathBuf::from(rest))),
        "add" => v.add_files(vec![PathBuf::from(rest)]),
        "view" => v.view_button.emit_clicked(),
        _ => return json!({"ok": false, "error": "unknown"}),
    }
    let page = v.page.borrow();
    let names: Vec<String> = (0..v.selection.n_items().min(200)).filter_map(|i| v.item_at(i)).map(|i| i.name.clone()).collect();
    let jobs: Vec<Value> = v.jobs.borrow().newest().map(|j| json!({"title": j.title, "state": format!("{:?}", j.state), "detail": j.detail, "saved": j.saved})).collect();
    json!({
        "ok": true, "ready": v.ready.get(), "section": page.section.index(), "path": page.path, "inPlace": page.in_place(), "loading": page.request.is_some(),
        "more": page.cursor.is_some(), "shows": v.stack.visible_child_name().map(|n| n.to_string()), "status": v.status.title().to_string(), "items": names,
        "selected": v.selection.selection().size(), "thumbnails": v.bound.borrow().values().filter(|x| x.has_picture()).count(), "jobs": jobs,
    })
}
