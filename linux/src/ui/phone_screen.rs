//! The phone's screen, in a window of its own per phone, with control of the phone from it. The rules are the Windows
//! app's (ScreenViewModel.cs, PhoneScreenView.xaml.cs); the session client asks the phone, checks its stream and numbers
//! the input (rust/client/src/screen.rs), platform/video.rs decodes. The phone's grants decide: this computer only asks.
//!
//! While controlling, presses, drags and scrolling go to the phone as fractions of its screen, a right click is Back,
//! and keys and typing go through the desktop's input method, so every script works. Control and Alt shortcuts stay on
//! this computer. F9 starts and stops control, so the keyboard is never caught in the picture; F11 is full screen.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use adw::prelude::*;
use bridgey_core::phone::Area;
use gtk::glib::translate::ToGlibPtr;
use gtk::{gdk, glib};
use serde_json::{json, Value};

use super::widgets::{arrive, icon_button, text_button};
use crate::app::App;
use crate::i18n::{t, tf};
use crate::platform::video::{self, Msg, Player};

thread_local! {
    static OPEN: RefCell<HashMap<String, Rc<Screen>>> = RefCell::new(HashMap::new());
}

/// The mouse among the pointers of `Contacts`; a finger is its touch sequence.
const MOUSE: u64 = 0;
/// One notch of a wheel moves the content this many pixels of the window.
const NOTCH: f64 = 80.0;
/// The phone takes about 16 key transitions a second and a press is two: a held key repeats no faster, so nothing is
/// still going when it is let go.
const REPEAT: Duration = Duration::from_millis(130);
const MIN_WIDTH: i32 = 360;

// MARK: - What the window shows

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Asking,
    Waiting,
    Showing,
    Ended,
}

/// What the phone takes now.
#[derive(Clone, Copy, Debug, Default)]
struct Takes {
    touch: bool,
    pointer: bool,
    keys: bool,
    text: bool,
    navigation: bool,
}

#[derive(Clone, Debug, Default)]
struct Model {
    phase: Phase,
    /// What the window says instead of the picture.
    status: String,
    /// The stream the picture comes from, 0 when there is none.
    stream: u64,
    width: i32,
    height: i32,
    /// The stream's first picture has been drawn.
    drawn: bool,
    screenshots: bool,
    no_decoder: bool,
    capable: bool,
    allowed: bool,
    /// off, starting, waiting or active.
    control: String,
    note: Option<String>,
    takes: Takes,
    /// Goes up with each ask, so an older one that is still looking for a decoder does nothing.
    ask: u64,
}

impl Model {
    fn showing(&self) -> bool {
        self.phase == Phase::Showing
    }
    fn asking(&self) -> bool {
        matches!(self.phase, Phase::Asking | Phase::Waiting)
    }
    fn can_control(&self) -> bool {
        self.showing() && self.capable && self.allowed && !matches!(self.control.as_str(), "starting" | "waiting" | "active")
    }
    fn controlling(&self) -> bool {
        self.showing() && self.control == "active"
    }
    fn asking_control(&self) -> bool {
        self.showing() && matches!(self.control.as_str(), "starting" | "waiting")
    }

    fn control_changed(&mut self, c: &Value) {
        let on = |v: &Value, k: &str| v[k].as_bool().unwrap_or(false);
        self.capable = on(c, "capable");
        self.allowed = on(c, "allowed");
        self.control = c["phase"].as_str().unwrap_or("off").to_string();
        self.note = c["note"].as_str().map(str::to_string);
        let i = &c["input"];
        self.takes = Takes { touch: on(i, "touch"), pointer: on(i, "pointer"), keys: on(i, "keys"), text: on(i, "text"), navigation: on(i, "navigation") };
    }

    /// Asking for control, controlling, or why it ended; empty when there is nothing to say.
    fn control_text(&self, name: &str) -> String {
        if !self.showing() {
            return String::new();
        }
        let key = match (self.control.as_str(), self.note.as_deref()) {
            ("starting", _) => "screen.asking_control",
            ("waiting", _) => "screen.allow_control",
            ("active", _) => "screen.controlling",
            (_, None) => return String::new(),
            (_, Some("declined")) => "screen.note_declined",
            (_, Some("disabled")) => "screen.note_disabled",
            (_, Some("permission")) => "screen.note_permission",
            (_, Some("locked")) => "screen.note_locked",
            (_, Some("focus")) => "screen.note_focus",
            (_, Some("timeout")) => "screen.note_timeout",
            (_, Some("rate")) => "screen.note_rate",
            (_, Some("local_stop")) => "screen.note_local_stop",
            _ => "screen.note_ended",
        };
        tf(key, &[name])
    }
}

/// What a `status` answer reads as. What unattended viewing would need (accessibility, Android 11) is in the user
/// guide: here, somebody has to say yes on the phone either way.
fn answer_key(status: &str, needs: Option<&str>) -> &'static str {
    match (status, needs) {
        ("waiting", Some("unlock")) => "screen.needs_unlock",
        ("waiting", _) => "screen.waiting",
        ("declined", _) => "screen.declined",
        ("busy", _) => "screen.busy",
        ("disabled", _) => "screen.disabled",
        ("expired", _) => "screen.expired",
        _ => "screen.failed",
    }
}

/// Why a stream ended.
fn ended_key(reason: &str, by_phone: bool) -> &'static str {
    match reason {
        "user" | "ended" => "screen.stopped_there",
        "screen_off" => "screen.locked",
        "disabled" if by_phone => "screen.disabled",
        "disabled" => "screen.disabled_here",
        "timeout" => "screen.lost",
        "disconnected" => "screen.disconnected",
        _ => "screen.stopped",
    }
}

// MARK: - The picture in the window (docs/protocol.md, "Geometry")

/// How much the video is scaled to fit the view, its shape kept.
fn scale(view: (f64, f64), video: (i32, i32)) -> Option<f64> {
    (view.0 > 0.0 && view.1 > 0.0 && video.0 > 0 && video.1 > 0).then(|| (view.0 / video.0 as f64).min(view.1 / video.1 as f64))
}

/// A point of the view as fractions of the phone's screen, centred in the view; None on the bars beside it. `clamp`
/// keeps a point past the edge on it (a drag or a release that left the picture).
fn fraction(view: (f64, f64), video: (i32, i32), at: (f64, f64), clamp: bool) -> Option<(f64, f64)> {
    let k = scale(view, video)?;
    let (w, h) = (video.0 as f64 * k, video.1 as f64 * k);
    let (mut x, mut y) = ((at.0 - (view.0 - w) / 2.0) / w, (at.1 - (view.1 - h) / 2.0) / h);
    if !x.is_finite() || !y.is_finite() {
        return None;
    }
    if clamp {
        (x, y) = (x.clamp(0.0, 1.0), y.clamp(0.0, 1.0));
    }
    ((0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y)).then_some((x, y))
}

/// The picture's size in a new window: its longer side `long`, less where the screen has no room for it.
fn fit(video: (i32, i32), long: f64, room: (f64, f64)) -> (i32, i32) {
    let (w, h) = (video.0.max(1) as f64, video.1.max(1) as f64);
    let k = (long / w.max(h)).min(room.0 / w).min(room.1 / h);
    ((w * k).round() as i32, (h * k).round() as i32)
}

// MARK: - Input

/// The fingers down on the phone: up to 10, each pointer here with its contact number there and where it was last.
#[derive(Default)]
struct Contacts(Vec<(u64, u8, f64, f64)>);

impl Contacts {
    fn down(&mut self, pointer: u64, x: f64, y: f64) -> Option<u8> {
        if self.0.iter().any(|c| c.0 == pointer) {
            return None;
        }
        let contact = (0..10).find(|n| self.0.iter().all(|c| c.1 != *n))?;
        self.0.push((pointer, contact, x, y));
        Some(contact)
    }
    fn moved(&mut self, pointer: u64, x: f64, y: f64) -> Option<u8> {
        let c = self.0.iter_mut().find(|c| c.0 == pointer)?;
        (c.2, c.3) = (x, y);
        Some(c.1)
    }
    fn up(&mut self, pointer: u64) -> Option<u8> {
        let i = self.0.iter().position(|c| c.0 == pointer)?;
        Some(self.0.remove(i).1)
    }
    fn holds(&self, pointer: u64) -> bool {
        self.0.iter().any(|c| c.0 == pointer)
    }
}

/// The keys the phone knows by name; everything else that types goes as text.
fn key_name(key: gdk::Key) -> Option<&'static str> {
    use gdk::Key as K;
    Some(match key {
        K::Return | K::KP_Enter | K::ISO_Enter => "enter",
        K::Tab | K::KP_Tab | K::ISO_Left_Tab => "tab",
        K::BackSpace => "backspace",
        K::Escape => "escape",
        K::Left | K::KP_Left => "left",
        K::Right | K::KP_Right => "right",
        K::Up | K::KP_Up => "up",
        K::Down | K::KP_Down => "down",
        K::Home | K::KP_Home => "home",
        K::End | K::KP_End => "end",
        K::Page_Up | K::KP_Page_Up => "page_up",
        K::Page_Down | K::KP_Page_Down => "page_down",
        K::Delete | K::KP_Delete => "delete",
        _ => return None,
    })
}

/// Typed text in pieces the phone takes: 256 characters at most (1,024 bytes hold any of them), no control characters.
fn pieces(text: &str) -> Vec<String> {
    let clean: Vec<char> = text.chars().filter(|c| !c.is_control()).collect();
    clean.chunks(256).map(|c| c.iter().collect()).collect()
}

// MARK: - The window

struct Screen {
    app: Rc<App>,
    device: String,
    name: RefCell<String>,
    model: RefCell<Model>,
    player: RefCell<Option<Player>>,
    contacts: RefCell<Contacts>,
    /// Where the pointer is over the picture.
    pointer: Cell<(f64, f64)>,
    /// Scrolling too small to send yet, in the phone's pixels.
    scrolled: Cell<(f64, f64)>,
    held_key: Cell<Option<(u32, Instant)>>,
    typing: Cell<bool>,
    /// The video size the window was last shaped for.
    shaped: Cell<(i32, i32)>,
    /// What a screen reader was last told.
    said: RefCell<String>,
    window: adw::Window,
    title: adw::WindowTitle,
    view: adw::ToolbarView,
    header: adw::HeaderBar,
    bar: gtk::CenterBox,
    slower: gtk::Label,
    full: gtk::Button,
    strip: gtk::Box,
    strip_text: gtk::Label,
    stop_control: gtk::Button,
    picture: gtk::Picture,
    panel: gtk::Box,
    spinner: gtk::Spinner,
    status: gtk::Label,
    again: gtk::Button,
    control: gtk::Button,
    navigation: gtk::Box,
    stop: gtk::Button,
    keys: gtk::EventControllerKey,
    im: gtk::IMMulticontext,
}

fn find(device_id: &str) -> Option<Rc<Screen>> {
    OPEN.with(|o| o.borrow().get(device_id).cloned())
}

fn all() -> Vec<Rc<Screen>> {
    OPEN.with(|o| o.borrow().values().cloned().collect())
}

/// Asks the phone to show its screen and opens its window, which says what the phone does.
pub fn open(app: &Rc<App>, device_id: &str) {
    let screen = find(device_id).unwrap_or_else(|| Screen::new(app, device_id));
    screen.window.present();
    screen.ask();
}

/// Follows the state after a change (the phone went away, the theme changed).
pub fn render(app: &Rc<App>) {
    for screen in all() {
        let device = app.state.borrow().device(&screen.device).cloned();
        let Some(device) = device else {
            // Forgotten here or on the phone.
            screen.window.close();
            continue;
        };
        *screen.name.borrow_mut() = device.name.clone();
        // The session client drops a request without a word when the phone goes away or stops offering its screen.
        if screen.model.borrow().asking() && !device.screen_ready() {
            screen.ended(if device.connected { screen.off_key() } else { "screen.not_connected" });
        }
        screen.draw();
    }
}

/// Ends every stream; called when Bridgey quits.
pub fn close_all(_app: &Rc<App>) {
    let screens: Vec<Rc<Screen>> = OPEN.with(|o| o.borrow_mut().drain().map(|(_, s)| s).collect());
    // Every phone hears it first, which also ends each thread's wait for a frame.
    for s in &screens {
        s.leave();
    }
    for s in &screens {
        let player = s.player.borrow_mut().take();
        if let Some(p) = player {
            p.finish();
        }
        s.window.destroy();
    }
}

/// An `Event::Phone` of `Area::Screen`: `what`, the stream `id`, and its detail (rust/client/src/screen.rs).
pub fn on_phone(app: &Rc<App>, device_id: &str, what: &str, id: u64, detail: &Value) {
    let screen = match find(device_id) {
        Some(s) => s,
        // The phone started sharing on its own: a window for it.
        None if what == "started" => Screen::new(app, device_id),
        None => return,
    };
    if what == "started" {
        screen.started(detail);
        screen.window.present();
        return;
    }
    if what == "status" {
        screen.answered(detail["status"].as_str().unwrap_or(""), detail["needs"].as_str());
        return;
    }
    // The rest is about one stream; a word about an older one changes nothing.
    if id == 0 || screen.model.borrow().stream != id {
        return;
    }
    match what {
        "geometry" => {
            // The phone turned: it has lifted its fingers, and positions are of the new shape from now on.
            screen.contacts.borrow_mut().0.clear();
            let size = size_of(detail);
            {
                let mut m = screen.model.borrow_mut();
                (m.width, m.height) = size;
            }
            screen.shape(size);
        }
        "control" => screen.control_changed(detail),
        "stopped" => {
            let reason = detail["reason"].as_str().unwrap_or("failed");
            screen.ended(ended_key(reason, detail["by"].as_str() == Some("phone")));
        }
        _ => {}
    }
}

/// Shows or hides a part of the window; it fades in, as cards do on Home.
fn appear(w: &gtk::Box, on: bool) {
    let arrives = on && !w.is_visible();
    w.set_visible(on);
    // Once it is there: an animation on a hidden widget is skipped.
    if arrives {
        arrive(w);
    }
}

fn size_of(v: &Value) -> (i32, i32) {
    let side = |k: &str| v[k].as_i64().unwrap_or(0).clamp(0, 16_384) as i32;
    (side("width"), side("height"))
}

impl Screen {
    fn new(app: &Rc<App>, device_id: &str) -> Rc<Screen> {
        let header = adw::HeaderBar::new();
        let title = adw::WindowTitle::new("", "");
        header.set_title_widget(Some(&title));
        let slower = gtk::Label::builder().label(t("screen.slower")).valign(gtk::Align::Center).visible(false).build();
        slower.add_css_class("chip");
        slower.add_css_class("purple");
        header.pack_start(&slower);
        let full = icon_button("view-fullscreen-symbolic", t("screen.full"));
        header.pack_end(&full);

        // The sign that control is on, and what the phone says about it. It stays in full screen.
        let strip = gtk::Box::builder().spacing(10).visible(false).build();
        strip.add_css_class("screen-strip");
        let strip_text = gtk::Label::builder().xalign(0.0).hexpand(true).wrap(true).build();
        let stop_control = text_button(t("screen.stop_control"));
        stop_control.update_property(&[gtk::accessible::Property::KeyShortcuts("F9")]);
        strip.append(&strip_text);
        strip.append(&stop_control);

        let picture = gtk::Picture::builder().content_fit(gtk::ContentFit::Contain).can_shrink(true).hexpand(true).vexpand(true).focusable(true).build();
        picture.add_css_class("screen-picture");

        let panel = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(14).halign(gtk::Align::Center).valign(gtk::Align::Center).margin_start(24).margin_end(24).build();
        panel.add_css_class("screen-panel");
        let spinner = gtk::Spinner::builder().width_request(28).height_request(28).halign(gtk::Align::Center).build();
        let status = gtk::Label::builder().wrap(true).justify(gtk::Justification::Center).max_width_chars(36).build();
        let again = text_button(t("screen.again"));
        again.add_css_class("suggested-action");
        again.add_css_class("pill");
        again.set_halign(gtk::Align::Center);
        panel.append(&spinner);
        panel.append(&status);
        panel.append(&again);

        let overlay = gtk::Overlay::builder().child(&picture).hexpand(true).vexpand(true).build();
        overlay.add_css_class("screen-stage");
        overlay.add_overlay(&panel);
        let content = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
        content.append(&strip);
        content.append(&overlay);

        let control = text_button(t("screen.control"));
        control.add_css_class("suggested-action");
        control.update_property(&[gtk::accessible::Property::KeyShortcuts("F9")]);
        let back = icon_button("go-previous-symbolic", t("screen.back"));
        let home = icon_button("go-home-symbolic", t("screen.home"));
        let recents = icon_button("view-app-grid-symbolic", t("screen.recents"));
        let navigation = gtk::Box::builder().spacing(6).build();
        for b in [&back, &home, &recents] {
            // Typing goes on where it was after a click.
            b.set_focus_on_click(false);
            navigation.append(b);
        }
        let stop = text_button(t("screen.stop"));
        let bar = gtk::CenterBox::builder().start_widget(&control).center_widget(&navigation).end_widget(&stop).build();
        bar.add_css_class("screen-bar");

        let view = adw::ToolbarView::new();
        view.add_top_bar(&header);
        view.set_content(Some(&content));
        view.add_bottom_bar(&bar);
        let window = adw::Window::builder().application(&app.gtk).content(&view).width_request(MIN_WIDTH).height_request(320).build();
        window.set_icon_name(Some(crate::edition::APP_ID));

        let keys = gtk::EventControllerKey::new();
        let im = gtk::IMMulticontext::new();
        im.set_client_widget(Some(&picture));
        // Text being composed shows in the input method's own window: the picture has no place for it.
        im.set_use_preedit(false);

        let screen = Rc::new(Screen {
            app: app.clone(),
            device: device_id.to_string(),
            name: RefCell::new(app.state.borrow().name_of(device_id)),
            model: RefCell::new(Model { phase: Phase::Ended, ..Default::default() }),
            player: RefCell::new(None),
            contacts: RefCell::default(),
            pointer: Cell::new((0.0, 0.0)),
            scrolled: Cell::new((0.0, 0.0)),
            held_key: Cell::new(None),
            typing: Cell::new(false),
            shaped: Cell::new((0, 0)),
            said: RefCell::default(),
            window,
            title,
            view,
            header,
            bar,
            slower,
            full,
            strip,
            strip_text,
            stop_control,
            picture,
            panel,
            spinner,
            status,
            again,
            control,
            navigation,
            stop,
            keys,
            im,
        });
        screen.connect_buttons(&back, &home, &recents);
        screen.connect_window();
        screen.connect_pointer();
        screen.connect_keys();
        // A phone's shape until the phone says its own.
        screen.shape((1080, 2340));
        screen.draw();
        OPEN.with(|o| o.borrow_mut().insert(device_id.to_string(), screen.clone()));
        screen
    }

    /// The window's own handlers hold it weakly, so closing it frees everything.
    fn weak(self: &Rc<Self>) -> Weak<Screen> {
        Rc::downgrade(self)
    }

    fn command(&self, command: Value) -> Value {
        self.app.phone(Area::Screen, &self.device, &command)
    }

    fn taken(&self, command: Value) -> bool {
        self.command(command)["taken"].as_bool().unwrap_or(false)
    }

    // MARK: Asking and the stream

    fn ask(self: &Rc<Self>) {
        let ask = {
            let mut m = self.model.borrow_mut();
            if m.phase != Phase::Ended {
                return;
            }
            m.ask += 1;
            m.phase = Phase::Asking;
            m.no_decoder = false;
            m.status = tf("screen.asking", &[&self.name.borrow()]);
            m.ask
        };
        self.draw();
        let weak = self.weak();
        glib::spawn_future_local(async move {
            // Before the phone asks anybody anything: it is no use without a decoder here.
            let ready = video::can_decode().await;
            loop {
                {
                    let Some(me) = weak.upgrade() else { return };
                    let current = me.model.borrow().ask == ask && me.model.borrow().phase == Phase::Asking;
                    if !current {
                        return;
                    }
                    if !ready {
                        me.no_decoder();
                        return;
                    }
                    if me.request() {
                        return;
                    }
                }
                glib::timeout_future(Duration::from_millis(500)).await;
            }
        });
    }

    /// False when the phone was asked less than 3 seconds ago, so this has to be tried again.
    fn request(self: &Rc<Self>) -> bool {
        let answer = self.command(json!({"op": "request"}));
        match answer["error"].as_str() {
            None if answer["showing"] == json!(true) => {
                let stream = self.command(json!({"op": "status"}))["stream"].clone();
                if stream.is_object() {
                    self.started(&stream);
                }
            }
            None => {}
            Some("too_soon") => return false,
            Some("feature_off") => self.ended(self.off_key()),
            Some(_) => self.ended("screen.not_connected"),
        }
        true
    }

    /// Which end's switch is off.
    fn off_key(&self) -> &'static str {
        if self.app.settings.borrow().show_phone_screens {
            "screen.turn_on"
        } else {
            "screen.disabled_here"
        }
    }

    fn answered(self: &Rc<Self>, status: &str, needs: Option<&str>) {
        {
            let mut m = self.model.borrow_mut();
            if m.showing() {
                return;
            }
            m.phase = if status == "waiting" { Phase::Waiting } else { Phase::Ended };
            m.status = tf(answer_key(status, needs), &[&self.name.borrow()]);
        }
        self.draw();
    }

    fn started(self: &Rc<Self>, d: &Value) {
        let stream = d["stream"].as_u64().unwrap_or(0);
        if stream == 0 {
            return;
        }
        let size = size_of(d);
        {
            let mut m = self.model.borrow_mut();
            *m = Model { phase: Phase::Showing, stream, width: size.0, height: size.1, screenshots: d["screenshots"].as_bool().unwrap_or(false), ask: m.ask, ..Default::default() };
        }
        self.contacts.borrow_mut().0.clear();
        self.scrolled.set((0.0, 0.0));
        self.control_changed(&d["control"]);
        self.shape(size);
        self.play(stream);
    }

    fn play(self: &Rc<Self>, stream: u64) {
        let (tx, rx) = async_channel::unbounded();
        let player = Player::start(self.app.core.client.clone(), self.device.clone(), stream, tx);
        self.player.replace(Some(player));
        let weak = self.weak();
        glib::spawn_future_local(async move {
            while let Ok(msg) = rx.recv().await {
                let Some(me) = weak.upgrade() else { return };
                if me.model.borrow().stream != stream {
                    return;
                }
                match msg {
                    Msg::Picture => me.show_picture(),
                    Msg::NoDecoder => me.no_decoder(),
                    Msg::Failed => {
                        me.ended("screen.picture_failed");
                        me.command(json!({"op": "stop"}));
                    }
                }
            }
        });
    }

    fn show_picture(self: &Rc<Self>) {
        let Some(texture) = self.player.borrow().as_ref().and_then(Player::take) else { return };
        let size = (texture.width(), texture.height());
        self.picture.set_paintable(Some(&texture));
        let first = !std::mem::replace(&mut self.model.borrow_mut().drawn, true);
        if first {
            self.draw();
        }
        self.shape(size);
    }

    fn no_decoder(self: &Rc<Self>) {
        let status = match video::install_command() {
            Some(command) => tf("screen.no_decoder_command", &[command]),
            None => t("screen.no_decoder").to_string(),
        };
        self.ended_with(status, true);
        self.command(json!({"op": "stop"}));
    }

    /// No picture any more, and why. `key` may name the phone.
    fn ended(self: &Rc<Self>, key: &str) {
        let status = tf(key, &[&self.name.borrow()]);
        self.ended_with(status, false);
    }

    fn ended_with(self: &Rc<Self>, status: String, no_decoder: bool) {
        self.set_typing(false);
        {
            let mut m = self.model.borrow_mut();
            *m = Model { phase: Phase::Ended, status, no_decoder, ask: m.ask, ..Default::default() };
        }
        self.contacts.borrow_mut().0.clear();
        self.held_key.set(None);
        self.player.replace(None);
        self.picture.set_paintable(gdk::Paintable::NONE);
        self.draw();
    }

    /// The window goes or Bridgey quits: fingers lift, the phone hears Stop.
    fn leave(&self) {
        self.lift_all();
        self.set_typing(false);
        let running = self.model.borrow().phase != Phase::Ended;
        if running {
            self.command(json!({"op": "stop"}));
        }
        {
            let mut m = self.model.borrow_mut();
            m.phase = Phase::Ended;
            m.stream = 0;
        }
        self.im.set_client_widget(gtk::Widget::NONE);
    }

    // MARK: Control

    fn control_changed(self: &Rc<Self>, c: &Value) {
        let was = self.model.borrow().controlling();
        self.model.borrow_mut().control_changed(c);
        let m = self.model.borrow().clone();
        if !m.controlling() {
            // The session client has let go of everything already.
            self.contacts.borrow_mut().0.clear();
            self.held_key.set(None);
        }
        self.draw();
        if m.controlling() && !was {
            self.scrolled.set((0.0, 0.0));
            self.picture.grab_focus();
        }
        self.set_typing(m.controlling() && m.takes.text);
    }

    fn toggle_control(self: &Rc<Self>) {
        let m = self.model.borrow().clone();
        if m.controlling() || m.asking_control() {
            self.lift_all();
            self.command(json!({"op": "control_end"}));
        } else if m.can_control() {
            self.command(json!({"op": "control_begin"}));
        }
    }

    fn navigate(&self, action: &str) {
        let m = self.model.borrow().clone();
        if m.controlling() && m.takes.navigation {
            self.command(json!({"op": "navigate", "action": action}));
        }
    }

    fn view_size(&self) -> (f64, f64) {
        (self.picture.width() as f64, self.picture.height() as f64)
    }

    /// A press, drag or release at a point of the picture. Presses beside it send nothing; drags and releases past its
    /// edge stay on it.
    fn touch(&self, pointer: u64, phase: &str, at: (f64, f64)) -> bool {
        let m = self.model.borrow().clone();
        if !m.controlling() || !m.takes.touch {
            return false;
        }
        let Some((x, y)) = fraction(self.view_size(), (m.width, m.height), at, phase != "down") else { return false };
        let contact = {
            let mut c = self.contacts.borrow_mut();
            match phase {
                "down" => c.down(pointer, x, y),
                "up" => c.up(pointer),
                _ => c.moved(pointer, x, y),
            }
        };
        let Some(contact) = contact else { return false };
        let taken = self.taken(json!({"op": "touch", "contact": contact, "phase": phase, "x": x, "y": y}));
        if !taken && phase == "down" {
            self.contacts.borrow_mut().up(pointer);
        }
        taken
    }

    /// Everything held is let go (the window lost the pointer or focus).
    fn lift_all(&self) {
        self.lift(|_| true);
        self.held_key.set(None);
    }

    /// These fingers lift where they are.
    fn lift(&self, which: impl Fn(u64) -> bool) {
        let (up, down): (Vec<_>, Vec<_>) = std::mem::take(&mut self.contacts.borrow_mut().0).into_iter().partition(|c| which(c.0));
        self.contacts.borrow_mut().0 = down;
        for (_, contact, x, y) in up {
            self.command(json!({"op": "touch", "contact": contact, "phase": "up", "x": x, "y": y}));
        }
    }

    /// The wheel or a touchpad. The desktop says how far the view moves; the phone wants how far the content does.
    fn scroll(&self, dx: f64, dy: f64) -> bool {
        let m = self.model.borrow().clone();
        if !m.controlling() || !m.takes.pointer {
            return false;
        }
        let (view, video) = (self.view_size(), (m.width, m.height));
        let (Some(k), Some((x, y))) = (scale(view, video), fraction(view, video, self.pointer.get(), false)) else { return false };
        // What is less than a pixel waits for the next bit of a slow scroll.
        let (px, py) = self.scrolled.get();
        let (sx, sy) = (px - dx / k, py - dy / k);
        let (rx, ry) = (sx.round(), sy.round());
        self.scrolled.set((sx - rx, sy - ry));
        if rx != 0.0 || ry != 0.0 {
            self.command(json!({"op": "scroll", "dx": rx, "dy": ry, "x": x, "y": y}));
        }
        true
    }

    fn type_text(&self, text: &str) {
        let m = self.model.borrow().clone();
        if m.controlling() && m.takes.text {
            for piece in pieces(text) {
                self.command(json!({"op": "text", "text": piece}));
            }
        }
    }

    /// The desktop's input method while typing goes to the phone: dead keys, Compose, Chinese and the rest.
    fn set_typing(&self, on: bool) {
        if self.typing.replace(on) == on {
            return;
        }
        if on {
            self.im.set_cursor_location(&gdk::Rectangle::new(self.picture.width() / 2, (self.picture.height() - 40).max(0), 1, 20));
            self.keys.set_im_context(Some(&self.im));
            if self.picture.has_focus() {
                self.im.focus_in();
            }
        } else {
            self.im.reset();
            self.im.focus_out();
            self.keys.set_im_context(gtk::IMContext::NONE);
        }
    }

    // MARK: Handlers

    fn connect_buttons(self: &Rc<Self>, back: &gtk::Button, home: &gtk::Button, recents: &gtk::Button) {
        let on = |b: &gtk::Button, f: fn(&Rc<Screen>)| {
            let weak = self.weak();
            b.connect_clicked(move |_| {
                if let Some(me) = weak.upgrade() {
                    f(&me);
                }
            });
        };
        on(&self.again, |s| s.ask());
        on(&self.control, |s| s.toggle_control());
        on(&self.stop_control, |s| s.toggle_control());
        // Stop here ends the stream and the window with it.
        on(&self.stop, |s| s.window.close());
        on(&self.full, |s| s.toggle_full());
        on(back, |s| s.navigate("back"));
        on(home, |s| s.navigate("home"));
        on(recents, |s| s.navigate("recents"));
    }

    fn connect_window(self: &Rc<Self>) {
        let weak = self.weak();
        self.window.connect_close_request(move |_| {
            if let Some(me) = weak.upgrade() {
                OPEN.with(|o| o.borrow_mut().remove(&me.device));
                me.leave();
                me.player.replace(None);
            }
            glib::Propagation::Proceed
        });
        let weak = self.weak();
        self.window.connect_is_active_notify(move |w| {
            if let Some(me) = weak.upgrade().filter(|_| !w.is_active()) {
                me.lift_all();
            }
        });
        let weak = self.weak();
        self.window.connect_fullscreened_notify(move |_| {
            if let Some(me) = weak.upgrade() {
                me.full_changed();
            }
        });
        // In full screen the bars come back when the pointer reaches the top or bottom edge.
        let motion = gtk::EventControllerMotion::new();
        let weak = self.weak();
        motion.connect_motion(move |_, _, y| {
            let Some(me) = weak.upgrade() else { return };
            if !me.window.is_fullscreen() || !me.model.borrow().showing() {
                return;
            }
            let height = me.view.height() as f64;
            if y < 6.0 || y > height - 6.0 {
                me.reveal(true);
            } else if y > me.header.height() as f64 + 24.0 && y < height - me.bar.height() as f64 - 24.0 {
                me.reveal(false);
            }
        });
        self.view.add_controller(motion);
        // Keys the picture did not send to the phone.
        let keys = gtk::EventControllerKey::new();
        let weak = self.weak();
        keys.connect_key_pressed(move |_, key, _, _| {
            let Some(me) = weak.upgrade() else { return glib::Propagation::Proceed };
            match key {
                gdk::Key::F11 => me.toggle_full(),
                gdk::Key::F9 => me.toggle_control(),
                gdk::Key::Escape if me.window.is_fullscreen() => me.window.unfullscreen(),
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        self.window.add_controller(keys);
    }

    fn connect_pointer(self: &Rc<Self>) {
        let motion = gtk::EventControllerMotion::new();
        let weak = self.weak();
        motion.connect_enter(move |_, x, y| {
            if let Some(me) = weak.upgrade() {
                me.pointer.set((x, y));
            }
        });
        let weak = self.weak();
        motion.connect_motion(move |_, x, y| {
            if let Some(me) = weak.upgrade() {
                me.pointer.set((x, y));
            }
        });
        self.picture.add_controller(motion);

        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
        let weak = self.weak();
        scroll.connect_scroll(move |c, dx, dy| {
            let Some(me) = weak.upgrade() else { return glib::Propagation::Proceed };
            let k = if c.unit() == gdk::ScrollUnit::Wheel { NOTCH } else { 1.0 };
            if me.scroll(dx * k, dy * k) {
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        self.picture.add_controller(scroll);

        // The events themselves rather than gestures: each finger goes to the phone as it is, and nothing here waits to
        // see whether it becomes a tap or a drag.
        let events = gtk::EventControllerLegacy::new();
        let weak = self.weak();
        events.connect_event(move |_, e| match weak.upgrade() {
            Some(me) if me.pointer_event(e) => glib::Propagation::Stop,
            _ => glib::Propagation::Proceed,
        });
        self.picture.add_controller(events);

        let focus = gtk::EventControllerFocus::new();
        let weak = self.weak();
        focus.connect_leave(move |_| {
            if let Some(me) = weak.upgrade() {
                me.lift_all();
            }
        });
        self.picture.add_controller(focus);
    }

    /// Where an event is on the picture (GDK gives positions on the window's surface).
    fn position(&self, e: &gdk::Event) -> Option<(f64, f64)> {
        let (x, y) = e.position()?;
        let native = self.picture.native()?;
        let (ox, oy) = native.surface_transform();
        let p = native.compute_point(&self.picture, &gtk::graphene::Point::new((x - ox) as f32, (y - oy) as f32))?;
        Some((p.x() as f64, p.y() as f64))
    }

    fn pointer_event(self: &Rc<Self>, e: &gdk::Event) -> bool {
        use gdk::EventType as E;
        let kind = e.event_type();
        let button = e.downcast_ref::<gdk::ButtonEvent>().map(|b| b.button());
        if kind == E::GrabBroken {
            self.lift_all();
            return false;
        }
        if matches!(kind, E::ButtonPress | E::TouchBegin) {
            self.picture.grab_focus();
            if !self.model.borrow().controlling() {
                // Full screen by touch: a tap brings the bars back, or puts them away.
                if self.window.is_fullscreen() && self.model.borrow().showing() {
                    self.reveal(!self.view.reveals_top_bars());
                }
                return false;
            }
        }
        // A finger is its sequence, which stays the same until it lifts.
        let finger = || {
            let sequence = e.event_sequence();
            let raw: *mut gdk::ffi::GdkEventSequence = sequence.to_glib_none().0;
            raw as usize as u64
        };
        let (pointer, phase) = match (kind, button) {
            (E::ButtonPress, Some(gdk::BUTTON_PRIMARY)) => (MOUSE, "down"),
            (E::ButtonRelease, Some(gdk::BUTTON_PRIMARY)) => (MOUSE, "up"),
            // A right click is Back, as with a mouse plugged into a phone.
            (E::ButtonPress, Some(gdk::BUTTON_SECONDARY)) => {
                self.navigate("back");
                return true;
            }
            (E::MotionNotify, _) if self.contacts.borrow().holds(MOUSE) => (MOUSE, "move"),
            (E::TouchBegin, _) => (finger(), "down"),
            (E::TouchUpdate, _) => (finger(), "move"),
            (E::TouchEnd | E::TouchCancel, _) => (finger(), "up"),
            _ => return false,
        };
        match self.position(e) {
            Some(at) => self.touch(pointer, phase, at),
            // A cancelled touch may come without a place: it lifts where it was.
            None => {
                self.lift(|p| p == pointer);
                true
            }
        }
    }

    fn connect_keys(self: &Rc<Self>) {
        let weak = self.weak();
        self.im.connect_commit(move |_, text| {
            if let Some(me) = weak.upgrade() {
                me.type_text(text);
            }
        });
        let weak = self.weak();
        self.keys.connect_key_pressed(move |_, key, code, state| match weak.upgrade() {
            Some(me) if me.key_pressed(key, code, state) => glib::Propagation::Stop,
            _ => glib::Propagation::Proceed,
        });
        let weak = self.weak();
        self.keys.connect_key_released(move |_, _, code, _| {
            if let Some(me) = weak.upgrade().filter(|me| me.held_key.get().is_some_and(|h| h.0 == code)) {
                me.held_key.set(None);
            }
        });
        self.picture.add_controller(self.keys.clone());
    }

    /// A key the input method left alone. True when it was the phone's.
    fn key_pressed(&self, key: gdk::Key, code: u32, state: gdk::ModifierType) -> bool {
        let m = self.model.borrow().clone();
        if !m.controlling() || !m.takes.keys || state.intersects(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK | gdk::ModifierType::SUPER_MASK) {
            return false;
        }
        let Some(name) = key_name(key) else { return false };
        let shift = state.contains(gdk::ModifierType::SHIFT_MASK);
        if let Some((held, at)) = self.held_key.get() {
            // Shift around a press is two more transitions.
            if held == code && at.elapsed() < if shift { REPEAT * 2 } else { REPEAT } {
                return true;
            }
        }
        self.held_key.set(Some((code, Instant::now())));
        self.taken(json!({"op": "press", "key": name, "shift": shift}));
        true
    }

    // MARK: Drawing

    fn draw(self: &Rc<Self>) {
        let m = self.model.borrow().clone();
        let name = self.name.borrow().clone();
        let title = tf("screen.title", &[&name]);
        self.window.set_title(Some(&title));
        self.title.set_title(&title);
        self.picture.update_property(&[gtk::accessible::Property::Label(&title)]);
        self.slower.set_visible(m.showing() && m.screenshots);

        let control_text = m.control_text(&name);
        appear(&self.strip, !control_text.is_empty());
        self.strip_text.set_label(&control_text);
        self.stop_control.set_visible(m.controlling() || m.asking_control());
        for w in [self.strip.upcast_ref::<gtk::Widget>(), self.picture.upcast_ref()] {
            if m.controlling() {
                w.add_css_class("controlling");
            } else {
                w.remove_css_class("controlling");
            }
        }

        let wait = m.asking() || (m.showing() && !m.drawn);
        appear(&self.panel, !m.showing() || !m.drawn);
        self.spinner.set_visible(wait);
        self.spinner.set_spinning(wait);
        self.status.set_label(&m.status);
        // The command can be copied out of it.
        self.status.set_selectable(m.no_decoder);
        self.status.set_visible(!m.status.is_empty());
        self.again.set_visible(m.phase == Phase::Ended);
        // Show again waits until the phone is back and offers its screen.
        let ready = self.app.state.borrow().device(&self.device).is_some_and(|d| d.screen_ready());
        self.again.set_sensitive(ready);

        self.control.set_visible(m.can_control());
        self.navigation.set_visible(m.controlling() && m.takes.navigation);
        self.stop.set_visible(m.phase != Phase::Ended);
        self.bar.set_visible(m.phase != Phase::Ended);
        if !m.showing() {
            self.reveal(true);
        }

        // A screen reader hears each change once.
        let say = if !m.status.is_empty() { m.status.clone() } else { control_text };
        if *self.said.borrow() != say {
            if !say.is_empty() {
                self.picture.announce(&say, gtk::AccessibleAnnouncementPriority::Medium);
            }
            *self.said.borrow_mut() = say;
        }
    }

    fn reveal(&self, on: bool) {
        self.view.set_reveal_top_bars(on);
        self.view.set_reveal_bottom_bars(on);
    }

    fn toggle_full(&self) {
        if self.window.is_fullscreen() {
            self.window.unfullscreen();
        } else {
            self.window.fullscreen();
        }
    }

    fn full_changed(&self) {
        let full = self.window.is_fullscreen();
        let label = t(if full { "screen.full_leave" } else { "screen.full" });
        self.full.set_icon_name(if full { "view-restore-symbolic" } else { "view-fullscreen-symbolic" });
        self.full.set_tooltip_text(Some(label));
        self.full.update_property(&[gtk::accessible::Property::Label(label)]);
        self.reveal(!full || !self.model.borrow().showing());
        if full {
            // Not on a button that has just gone.
            self.picture.grab_focus();
        }
    }

    /// Gives the window the phone's shape, and again when the phone turns, as large as it was. A window the person
    /// maximised or put in full screen keeps its size, and the picture fits in it.
    fn shape(&self, video: (i32, i32)) {
        if video.0 <= 0 || video.1 <= 0 {
            return;
        }
        let before = self.shaped.get();
        let same = before.0 > 0 && (video.0 as f64 / video.1 as f64 - before.0 as f64 / before.1 as f64).abs() < 0.02;
        if same || self.window.is_maximized() || self.window.is_fullscreen() {
            return;
        }
        self.shaped.set(video);
        let room = self.room();
        let chrome = [self.header.upcast_ref::<gtk::Widget>(), self.bar.upcast_ref()].iter().map(|w| w.measure(gtk::Orientation::Vertical, -1).1).sum::<i32>() as f64;
        let long = match scale(self.view_size(), before) {
            Some(k) => k * before.0.max(before.1) as f64,
            None => 760.0 - chrome,
        };
        let (w, h) = fit(video, long, (room.0, room.1 - chrome));
        self.window.set_default_size(w.max(MIN_WIDTH), h + chrome as i32);
    }

    /// The room for a window on its monitor, with some left for the desktop's panels.
    fn room(&self) -> (f64, f64) {
        let display = WidgetExt::display(&self.window);
        let monitor = self.window.surface().and_then(|s| display.monitor_at_surface(&s)).or_else(|| display.monitors().item(0).and_downcast::<gdk::Monitor>());
        let g = monitor.map(|m| m.geometry()).filter(|g| g.width() > 0 && g.height() > 0);
        g.map_or((1200.0, 720.0), |g| ((g.width() - 48).max(MIN_WIDTH) as f64, (g.height() - 96).max(320) as f64))
    }
}

// MARK: - Test hooks (control.rs)

/// The UI smoke test's commands: open, again, state, control, tap, type, key, back, close, screenshot.
pub fn test(app: &Rc<App>, arg: &str) -> Value {
    let (what, rest) = arg.split_once(' ').unwrap_or((arg, ""));
    let ready = app.state.borrow().devices.iter().find(|d| d.screen_ready()).map(|d| d.id.clone());
    if what == "open" {
        if let Some(d) = &ready {
            open(app, d);
        }
        return json!({"ok": ready.is_some()});
    }
    let Some(s) = all().into_iter().next() else { return json!({"ok": what == "state", "ready": ready.is_some(), "open": false}) };
    let m = s.model.borrow().clone();
    let ok = match what {
        "state" => {
            return json!({"ok": true, "ready": ready.is_some(), "open": true, "phase": format!("{:?}", m.phase), "status": m.status, "drawn": m.drawn,
                          "width": m.width, "height": m.height, "controlling": m.controlling(), "unlabelled": crate::control::unlabelled(s.window.upcast_ref())});
        }
        "control" => {
            s.toggle_control();
            true
        }
        "tap" => {
            let (w, h) = s.view_size();
            s.touch(MOUSE, "down", (w / 2.0, h / 2.0)) && s.touch(MOUSE, "up", (w / 2.0, h / 2.0))
        }
        "type" => {
            s.type_text(rest);
            m.controlling()
        }
        "key" => s.key_pressed(gdk::Key::Return, 36, gdk::ModifierType::empty()),
        "back" => {
            s.navigate("back");
            m.controlling()
        }
        "again" => {
            s.ask();
            true
        }
        "close" => {
            s.window.close();
            true
        }
        "screenshot" => crate::control::screenshot(&s.window, rest).is_ok(),
        _ => false,
    };
    json!({"ok": ok})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_are_fractions_of_the_picture_not_the_window() {
        // A 100 by 200 screen in a 300 by 200 view: the picture is the middle third.
        let (view, video) = ((300.0, 200.0), (100, 200));
        assert_eq!(fraction(view, video, (150.0, 100.0), false), Some((0.5, 0.5)));
        assert_eq!(fraction(view, video, (100.0, 0.0), false), Some((0.0, 0.0)));
        assert_eq!(fraction(view, video, (50.0, 100.0), false), None, "beside the picture");
        assert_eq!(fraction(view, video, (50.0, 100.0), true), Some((0.0, 0.5)), "a drag stays on the edge");
        assert_eq!(fraction((0.0, 0.0), video, (0.0, 0.0), true), None);
    }

    #[test]
    fn fingers_take_the_lowest_free_contact_up_to_ten() {
        let mut c = Contacts::default();
        assert_eq!((c.down(7, 0.1, 0.1), c.down(8, 0.2, 0.2)), (Some(0), Some(1)));
        assert_eq!(c.down(7, 0.3, 0.3), None, "already down");
        assert_eq!((c.up(7), c.up(7)), (Some(0), None));
        assert_eq!(c.down(9, 0.4, 0.4), Some(0));
        for p in 10..18 {
            assert!(c.down(p, 0.5, 0.5).is_some());
        }
        assert_eq!(c.down(99, 0.5, 0.5), None);
        assert_eq!(c.moved(8, 0.6, 0.7), Some(1));
        assert!(c.0.contains(&(8, 1, 0.6, 0.7)), "lifted where it was last");
    }

    #[test]
    fn typed_text_goes_in_pieces_the_phone_takes() {
        assert_eq!(pieces("Привет, 你好 👋"), ["Привет, 你好 👋"]);
        assert_eq!(pieces("a\u{7}\n"), ["a"]);
        assert!(pieces("\n").is_empty());
        let long = "👋".repeat(300);
        let p = pieces(&long);
        assert_eq!(p.concat(), long);
        assert!(p.iter().all(|x| bridgey_core::screen::valid_text(x)));
    }

    #[test]
    fn a_window_takes_the_phone_shape_and_fits_the_monitor() {
        assert_eq!(fit((1080, 2160), 700.0, (1800.0, 900.0)), (350, 700));
        assert_eq!(fit((2160, 1080), 700.0, (1800.0, 900.0)), (700, 350));
        assert_eq!(fit((1080, 2160), 700.0, (1800.0, 500.0)), (250, 500));
    }

    #[test]
    fn control_is_offered_only_when_the_phone_allows_it() {
        let mut m = Model { phase: Phase::Showing, ..Default::default() };
        m.control_changed(&json!({"capable": true, "allowed": false, "phase": "off", "input": {}, "note": null}));
        assert!(!m.can_control() && m.control_text("Phone").is_empty());
        m.control_changed(&json!({"capable": true, "allowed": true, "phase": "off", "input": {}, "note": "declined"}));
        assert!(m.can_control() && !m.control_text("Phone").is_empty());
        m.control_changed(&json!({"capable": true, "allowed": true, "phase": "active", "input": {"touch": true, "keys": true}, "note": null}));
        assert!(m.controlling() && !m.can_control() && m.takes.touch && !m.takes.text);
        m.phase = Phase::Ended;
        assert!(!m.controlling());
    }
}
