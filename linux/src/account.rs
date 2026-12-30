//! The flows of the Account page: a person's own devices on one signed list, with an account or with Tailscale alone.
//! The session client holds the list, makes and checks every signature, and changes the pairings (`Area::Account`); this
//! asks the person, unlocks, and carries the locked box and the approval requests to the service. Nothing here decides
//! whom to trust. What the page shows is in `model/account.rs`.

use std::future::Future;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use adw::prelude::*;
use bridgey_core::phone::Area;
use bridgey_core::Event;
use gtk::{gio, glib};
use serde_json::{json, Value};

use crate::accounts::{locked, BoxState, Found, LockedBox, Service, Signed, Wrote};
use crate::app::App;
use crate::i18n::{t, tf};
use crate::model::account::{choices, key_pdf, last_four, own_before, own_data, problem as words, who, Account, Adding, Ask, Choice, Close, Fix, Joining, Place, Status, Step, Then, Via};
use crate::platform::tailscale::{self, Tailscale};
use crate::platform::unlock::{self, Unlock};
use crate::platform::rt;
use crate::state::Pairing;
use crate::ui;

/// This build has accounts and Continue with Tailscale (`ACCOUNTS_ENABLED`). Without them nothing here runs and nothing shows.
pub const ENABLED: bool = crate::edition::ACCOUNTS_ENABLED;

type Done = Result<(), String>;

const POLL: Duration = Duration::from_secs(3);
/// How long a request at the service lasts at most; the invite in it says exactly.
const REQUEST: Duration = Duration::from_secs(600);
const TAILSCALE_WITHIN: Duration = Duration::from_secs(600);
/// How long the other device's person has for the choice after the code.
const ANSWER_WITHIN: Duration = Duration::from_secs(180);
/// The session client keeps a yes for two minutes, for a device that has not asked to join yet.
const ASK_WITHIN: Duration = Duration::from_secs(150);
/// Between two reminders to save the recovery key (ms).
const REMIND: u64 = 86_400_000;

// ---- Small tools ----

fn with<R>(app: &Rc<App>, f: impl FnOnce(&mut Account) -> R) -> R {
    f(&mut app.account.borrow_mut())
}

fn core(app: &App, command: Value) -> Value {
    app.core.client.phone(Area::Account, "", &command)
}

/// The session client's answer, or its word for why not.
fn op(app: &App, command: Value) -> Result<Value, String> {
    let answer = core(app, command);
    if answer["ok"] == true {
        Ok(answer)
    } else {
        Err(answer["error"].as_str().unwrap_or("invalid").to_string())
    }
}

/// A call to a service, on a thread of its own.
async fn off<T: Send + 'static>(app: &Rc<App>, work: impl FnOnce(&Service) -> Result<T, String> + Send + 'static) -> Result<T, String> {
    let service = app.accounts.clone();
    let (tx, rx) = async_channel::bounded(1);
    std::thread::spawn(move || {
        let _ = tx.send_blocking(work(&service));
    });
    rx.recv().await.unwrap_or_else(|_| Err("unavailable".into()))
}

/// Runs and forgets: nothing waits for it and nothing shows when it fails.
fn quietly(app: &Rc<App>, work: impl FnOnce(&Service) -> Done + Send + 'static) {
    let service = app.accounts.clone();
    std::thread::spawn(move || {
        let _ = work(&service);
    });
}

fn show(app: &Rc<App>, step: Option<Step>) {
    with(app, |a| {
        a.step = step;
        a.value.clear();
        a.error.clear();
        a.only_here = false;
    });
    app.queue_render();
}

/// One sentence and one button, with Cancel to leave it.
fn trouble(app: &Rc<App>, code: &str, button: &'static str, then: Then) {
    show(app, Some(Step::Problem { text: words(code).into(), button: t(button).into(), then }));
}

/// One step at a time. A refusal goes under the field that caused it, or becomes its own sentence with Try again.
fn run(app: &Rc<App>, work: impl Future<Output = Done> + 'static) {
    if with(app, |a| std::mem::replace(&mut a.working, true)) {
        return;
    }
    with(app, |a| a.error.clear());
    app.queue_render();
    let app = app.clone();
    glib::spawn_future_local(async move {
        let result = work.await;
        with(&app, |a| a.working = false);
        if let Err(code) = result {
            fail(&app, &code);
        }
        app.queue_render();
    });
}

fn fail(app: &Rc<App>, code: &str) {
    if code == "cancelled" {
        return;
    }
    let (card, step, manages) = with(app, |a| (a.card(), a.step.clone(), a.manages()));
    let has_field = card.as_ref().is_some_and(|c| !c.field.is_empty());
    if has_field || (card.is_none() && !manages) {
        with(app, |a| a.error = words(code).into());
    } else if code == "signed_out" {
        trouble(app, code, "account.sign_in", Then::SignIn);
    } else {
        let back = step.filter(|_| card.is_some_and(|c| !c.busy));
        trouble(app, code, "pair.try_again", Then::Back(back.map(Box::new)));
    }
}

/// The person's own password, right before each op that needs it. The caller says "unlocked" in the very next command.
async fn unlocked(app: &Rc<App>) -> Result<bool, String> {
    app.present(None);
    let (tx, rx) = async_channel::bounded(1);
    rt().spawn(async move {
        let _ = tx.send(unlock::ask().await).await;
    });
    match rx.recv().await {
        Ok(Unlock::Yes) => Ok(true),
        Ok(Unlock::No) => Ok(false),
        _ => Err("no_lock".into()),
    }
}

async fn confirm(app: &Rc<App>, title: &str, body: &str, action: &str) -> bool {
    let dialog = adw::AlertDialog::new(Some(title), Some(body));
    ui::widgets::keep_after_close(&dialog);
    dialog.add_response("cancel", t("common.cancel"));
    dialog.add_response("yes", action);
    dialog.set_response_appearance("yes", adw::ResponseAppearance::Destructive);
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");
    let (tx, rx) = async_channel::bounded(1);
    dialog.connect_response(None, move |_, r| {
        let _ = tx.try_send(r == "yes");
    });
    dialog.present(app.window().as_ref());
    rx.recv().await.unwrap_or(false)
}

async fn save_as(app: &Rc<App>, name: &str) -> Option<std::path::PathBuf> {
    let dialog = gtk::FileDialog::builder().title(t("account.save_as")).initial_name(name).modal(true).build();
    let (tx, rx) = async_channel::bounded(1);
    dialog.save(app.window().as_ref(), None::<&gio::Cancellable>, move |r| {
        let _ = tx.try_send(r.ok().and_then(|f| f.path()));
    });
    rx.recv().await.ok().flatten()
}

/// Readable only by this user from the first byte.
fn write_private(path: &std::path::Path, bytes: &[u8]) -> Done {
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let file = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path);
    file.and_then(|mut f| {
        f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        f.write_all(bytes)
    })
    .map_err(|_| "save".to_string())
}

/// Copies the recovery key marked as a password, so neither Automatic clipboard nor a clipboard manager takes it.
pub fn copy_key(app: &Rc<App>) {
    let Some(Step::Key { key, .. }) = with(app, |a| a.step.clone()) else { return };
    let Some(display) = gtk::gdk::Display::default() else { return };
    let text = gtk::gdk::ContentProvider::for_value(&key.to_value());
    let secret = gtk::gdk::ContentProvider::for_bytes(crate::platform::clipboard::SECRET_HINT, &glib::Bytes::from_static(b"secret"));
    let _ = display.clipboard().set_content(Some(&gtk::gdk::ContentProvider::new_union(&[text, secret])));
}

pub fn save_key(app: &Rc<App>) {
    let Some(Step::Key { key, .. }) = with(app, |a| a.step.clone()) else { return };
    let me = app.clone();
    run(app, async move {
        let Some(path) = save_as(&me, &format!("{}.pdf", t("account.key.file"))).await else { return Ok(()) };
        write_private(&path, &key_pdf(&key))
    });
}

// ---- Status ----

/// The page came on screen: devices on Tailscale are looked for only then, and while this computer waits for one.
pub fn opened(app: &Rc<App>) {
    if with(app, |a| a.status.on() && a.status.by_tailscale()) {
        core(app, json!({"op": "tailscale"}));
    }
}

/// Once the window is there: what the session client has, the services, and the timer.
pub fn start(app: &Rc<App>) {
    if !ENABLED {
        return;
    }
    let client = app.core.client.clone();
    app.accounts.set_core(move |c| client.phone(Area::Account, "", &c));
    refresh(app);
    let state = with(app, |a| a.status.state.clone());
    // Bridgey was closed on the way to a list: a check by a computer still counts, anything else starts again.
    match state.as_str() {
        "waiting" => show(app, Some(Step::WaitForCheck)),
        "joining" => {
            core(app, json!({"op": "join.cancel"}));
        }
        _ => {}
    }
    if app.accounts.available() {
        let me = app.clone();
        glib::spawn_future_local(async move {
            if let Ok(options) = off(&me, Service::options).await {
                with(&me, |a| a.options = options);
                me.queue_render();
            }
        });
    }
    sync(app, false);
    let me = app.clone();
    let mut minutes = 0u32;
    glib::timeout_add_seconds_local(60, move || {
        minutes += 1;
        let (waiting, due) = with(&me, |a| (a.joining.as_ref().filter(|j| j.with.is_none()).map(|j| j.via), a.write_due && !a.wants_sign_in));
        if let Some(via) = waiting {
            allow_pairing(&me);
            if via == Via::Tailscale {
                core(&me, json!({"op": "tailscale"}));
            }
        }
        let now = crate::state::now_ms();
        if with(&me, |a| a.save_first() && a.step.is_none()) && now.saturating_sub(me.settings.borrow().account_key_asked_at) > REMIND {
            me.update_settings(|s| s.account_key_asked_at = now);
            notify(&me, t("account.key"), "");
        }
        if with(&me, |a| a.leaves.is_some()) {
            key_saved(&me);
        }
        if minutes.is_multiple_of(60) {
            refresh(&me);
            sync(&me, false);
        } else if due {
            sync(&me, true);
        }
        glib::ControlFlow::Continue
    });
}

pub fn refresh(app: &Rc<App>) {
    let status = Status::read(&core(app, json!({"op": "status"})));
    let service = &app.accounts;
    if service.take_ended() {
        app.update_settings(|s| s.account_sign_in_ended = true);
    }
    with(app, |a| {
        if let Some(status) = status {
            a.status = status;
        }
        a.services = service.available();
        a.signed_in = service.signed_in();
        a.signed_email = service.email();
    });
    take_own(app);
    share_own(app);
    app.queue_render();
}

// ---- This computer's own data on the list ----

/// What each device put on the list, once all of it is here.
fn own(app: &Rc<App>) -> Option<Value> {
    let data = core(app, json!({"op": "data"}));
    (data["ok"] == true && data["pending"] != true).then(|| data["own"].clone())
}

fn take_own(app: &Rc<App>) {
    if !with(app, |a| a.takes_own && a.status.on()) {
        return;
    }
    // Just joined: what the others have is still on its way.
    let Some(own) = own(app) else { return };
    let (muted, set) = {
        let (state, account) = (app.state.borrow(), app.account.borrow());
        own_before(&own, app.core.client.device_id(), &account.status.members, &state.devices, &state.defaults)
    };
    for (id, key, on) in &set {
        let _ = app.core.client.set_feature(Some(id), key, *on);
    }
    // Nothing is shared before all of it is taken.
    app.refresh();
    app.update_settings(|s| {
        for package in muted {
            if !s.muted_apps.contains(&package) {
                s.muted_apps.push(package);
            }
        }
    });
    with(app, |a| a.takes_own = false);
}

/// The muted apps and the switches set by hand come back on a computer that is set up again.
pub fn share_own(app: &Rc<App>) {
    if !ENABLED || !with(app, |a| a.status.on() && !a.takes_own) {
        return;
    }
    let Some(own) = own(app) else { return };
    let data = {
        let (state, account, settings) = (app.state.borrow(), app.account.borrow(), app.settings.borrow());
        own_data(&own[app.core.client.device_id()], &account.status.members, &state.devices, &state.defaults, &settings.muted_apps)
    };
    if let Some(data) = data {
        core(app, json!({"op": "own.put", "data": data}));
    }
}

// ---- Turning it on and signing in ----

/// From an empty Home: this computer joins the person's devices, and never makes a new account.
pub fn restore(app: &Rc<App>) {
    with(app, |a| a.restoring = !a.status.on());
    show(app, None);
    ui::prefs::open_account(app);
}

pub fn back(app: &Rc<App>) {
    with(app, |a| {
        a.signing_in = false;
        a.restoring = false;
        a.password.clear();
    });
    show(app, None);
}

pub fn sign_in_page(app: &Rc<App>) {
    with(app, |a| {
        a.signing_in = true;
        if !a.signed_email.is_empty() {
            a.email = a.signed_email.clone();
        }
    });
    show(app, None);
}

pub fn what_we_store(app: &Rc<App>) {
    show(app, Some(Step::Stored));
}

/// Email and password as typed. The mistakes found here read as the service would say them.
fn form(app: &Rc<App>) -> Result<(String, String), String> {
    let (email, password) = with(app, |a| (a.email.trim().to_string(), a.password.clone()));
    if email.find('@').unwrap_or(0) == 0 || password.is_empty() {
        return Err("invalid_grant".into());
    }
    Ok((email, password))
}

pub fn create(app: &Rc<App>) {
    let me = app.clone();
    run(app, async move {
        let (email, password) = form(&me)?;
        let min = with(&me, |a| a.options.min_password);
        if password.chars().count() < min {
            with(&me, |a| a.error = tf("account.error.short", &[&min.to_string()]));
            return Ok(());
        }
        off(&me, move |s| s.sign_up(&email)).await?;
        show(&me, Some(Step::EmailCode));
        Ok(())
    });
}

pub fn sign_in(app: &Rc<App>) {
    let me = app.clone();
    run(app, async move {
        let (email, password) = form(&me)?;
        off(&me, move |s| s.password(&email, &password)).await?;
        signed_in(&me).await
    });
}

pub fn forgot(app: &Rc<App>) {
    let me = app.clone();
    run(app, async move {
        let email = with(&me, |a| a.email.trim().to_string());
        if email.find('@').unwrap_or(0) == 0 {
            with(&me, |a| a.error = t("account.error.email_first").into());
            return Ok(());
        }
        off(&me, move |s| s.reset_password(&email)).await?;
        show(&me, Some(Step::ResetSent));
        Ok(())
    });
}

pub fn google(app: &Rc<App>) {
    let me = app.clone();
    run(app, async move {
        in_browser(&me).await?;
        signed_in(&me).await
    });
}

/// Signs in in the browser. `cancelled` when the person went back.
async fn in_browser(app: &Rc<App>) -> Done {
    let cancel = Arc::new(AtomicBool::new(false));
    show(app, Some(Step::Browser(cancel.clone())));
    let (tx, rx) = async_channel::bounded::<String>(1);
    let opener = app.clone();
    glib::spawn_future_local(async move {
        if let Ok(url) = rx.recv().await {
            opener.open_link(&url);
        }
    });
    let result = off(app, move |s| s.browser(|url| drop(tx.send_blocking(url)), &cancel)).await;
    if result.is_err() {
        show(app, None);
    }
    result?;
    app.present(None);
    Ok(())
}

/// Work the service may want a fresh sign-in for: then the person says who they are, and it goes on.
fn fresh(app: &Rc<App>, result: Done, then: Then) -> Done {
    match result {
        Err(code) if code == "sign_in_again" => {
            sign_in_again(app, then);
            Ok(())
        }
        other => other,
    }
}

fn sign_in_again(app: &Rc<App>, then: Then) {
    show(app, Some(Step::SignInAgain { browser: app.accounts.by_browser(), then }));
}

pub fn continue_signed_in(app: &Rc<App>) {
    let me = app.clone();
    run(app, async move { signed_in(&me).await });
}

pub fn use_another(app: &Rc<App>) {
    let me = app.clone();
    run(app, async move {
        sign_out(&me).await;
        sign_in_page(&me);
        Ok(())
    });
}

/// Whether the person has an account here is settled: nothing is left to say about the sign-in that ended.
fn settle_sign_in(app: &Rc<App>) {
    let said = app.settings.borrow().account_sign_in_ended;
    if said {
        app.update_settings(|s| s.account_sign_in_ended = false);
    }
}

/// Ends the sign-in only: this computer stays on the list and keeps its devices.
async fn sign_out(app: &Rc<App>) {
    let _ = off(app, |s| {
        s.sign_out();
        Ok(())
    })
    .await;
    settle_sign_in(app);
    refresh(app);
}

pub fn end_sign_in(app: &Rc<App>) {
    let me = app.clone();
    run(app, async move {
        sign_out(&me).await;
        Ok(())
    });
}

async fn signed_in(app: &Rc<App>) -> Done {
    with(app, |a| {
        a.password.clear();
        a.signing_in = false;
    });
    app.accounts.take_ended();
    settle_sign_in(app);
    refresh(app);
    match find_devices(app).await {
        Err(code) if code != "signed_out" => {
            trouble(app, &code, "pair.try_again", Then::FindDevices);
            Ok(())
        }
        other => other,
    }
}

async fn find_devices(app: &Rc<App>) -> Done {
    let (on, has_key, restoring) = with(app, |a| (a.status.on(), a.status.has_key(), a.restoring));
    if on && has_key {
        show(app, None);
        sync(app, true);
        return Ok(());
    }
    if !on {
        show(app, Some(Step::Looking));
    }
    let there = off(app, |s| s.read_box(None)).await? != Found::None;
    match (on, there) {
        // An account for a list that so far had only Tailscale.
        (true, false) => show(app, Some(Step::StartAgain { account: true })),
        (true, true) => trouble(app, "other_list", "account.sign_out", Then::SignOut),
        (false, true) => join(app, Via::Account).await?,
        (false, false) if restoring => show(app, Some(Step::NothingThere)),
        (false, false) => first(app, "account")?,
    }
    Ok(())
}

/// The first device.
fn first(app: &Rc<App>, via: &str) -> Done {
    let answer = op(app, json!({"op": "start", "via": via}))?;
    with(app, |a| a.restoring = false);
    refresh(app);
    if answer["recoveryKey"].is_string() {
        show_key(app, &answer, true)
    } else {
        offer(app);
        Ok(())
    }
}

fn show_key(app: &Rc<App>, answer: &Value, first: bool) -> Done {
    let key = answer["recoveryKey"].as_str().ok_or("invalid")?.to_string();
    // The next reminder comes in a day, not at once.
    app.update_settings(|s| s.account_key_asked_at = crate::state::now_ms());
    show(app, Some(Step::Key { key, first }));
    Ok(())
}

/// Bridgey was closed before the key was saved.
async fn show_saved_key(app: &Rc<App>) -> Done {
    if !unlocked(app).await? {
        return Ok(());
    }
    let answer = op(app, json!({"op": "recovery.show", "unlocked": true}))?;
    show_key(app, &answer, false)
}

/// The first box waited for the key. The box of a list left behind goes only now, and makes room for it.
fn key_saved(app: &Rc<App>) {
    let Some(call) = with(app, |a| a.leaves.clone()) else { return sync(app, true) };
    let ready = with(app, |a| {
        let ready = !a.status.key_unsaved() && a.signed_in && !a.syncing;
        a.syncing |= ready;
        ready
    });
    if !ready {
        return;
    }
    let app = app.clone();
    glib::spawn_future_local(async move {
        let gone = off(&app, move |s| {
            let gone = s.delete_box(Some(&call));
            s.reset();
            gone
        })
        .await;
        // Offline: again in a minute. Anything else: somebody wrote the old box meanwhile, and the page offers to replace it.
        let again = matches!(gone.err().as_deref(), Some("offline" | "unavailable" | "slow_down" | "signed_out"));
        with(&app, |a| {
            a.syncing = false;
            if !again {
                a.leaves = None;
            }
        });
        if !again {
            sync(&app, true);
        }
    });
}

/// This computer starts a list of its own.
async fn start_again(app: &Rc<App>) -> Done {
    let (by_account, signed_in) = with(app, |a| (a.status.by_account(), a.signed_in));
    let mut leaves = None;
    if by_account && signed_in {
        // The deletion is signed while this computer is still on the old list, and sent after the new key is saved.
        leaves = off(app, |s| match s.read_box(None)? {
            Found::Box(b) => Ok(s.sign("DELETE", "/v1/account".into(), json!({"revision": b.revision}).to_string()).ok()),
            _ => Ok(None),
        })
        .await?;
    }
    if !unlocked(app).await? {
        return Ok(());
    }
    let made = op(app, json!({"op": "recovery.new", "unlocked": true}))?;
    with(app, |a| a.leaves = leaves);
    quietly(app, |s| {
        s.reset();
        Ok(())
    });
    refresh(app);
    show_key(app, &made, false)
}

pub fn continue_with_tailscale(app: &Rc<App>) {
    let me = app.clone();
    run(app, async move {
        let (tx, rx) = async_channel::bounded(1);
        std::thread::spawn(move || {
            let _ = tx.send_blocking(tailscale::state());
        });
        match rx.recv().await.unwrap_or(Tailscale::NoService) {
            // Two first devices would make two lists, so this has to be asked.
            Tailscale::Ready if with(&me, |a| a.restoring) => join(&me, Via::Tailscale).await?,
            Tailscale::Ready => show(&me, Some(Step::FirstOrNext)),
            missing => show(&me, Some(Step::Tailscale(missing))),
        }
        Ok(())
    });
}

// ---- This computer joins ----

fn allow_pairing(app: &App) {
    app.core.client.allow_pairing(Duration::from_secs(120));
}

/// The name stays out of an invite that goes through the service, which can read it.
fn make_invite(app: &App) -> Result<Value, String> {
    let made = app.core.client.invite(&json!({"op": "make", "name": ""}));
    if made["ok"] == true {
        Ok(made)
    } else {
        Err(made["error"].as_str().unwrap_or("invalid").to_string())
    }
}

/// With an account: asks a device the person has. Nothing is pushed: it looks when Bridgey opens there. On the Tailscale
/// way the person's other devices there are offered to choose from, and a listed computer may find this one.
async fn join(app: &Rc<App>, via: Via) -> Done {
    stop_joining(app);
    op(app, json!({"op": "join.start", "via": if via == Via::Account { "account" } else { "tailscale" }}))?;
    let id = with(app, |a| {
        a.next_id += 1;
        a.joining = Some(Joining { id: a.next_id, via, pairing: None, invite: None, approval: None, with: None });
        a.next_id
    });
    if via == Via::Tailscale {
        allow_pairing(app);
        show(app, Some(Step::Waiting { note: String::new() }));
        // The person's other devices there, to choose from.
        core(app, json!({"op": "tailscale"}));
        expire(app, id, TAILSCALE_WITHIN);
        return Ok(());
    }
    let made = match make_invite(app) {
        Err(code) if code == "connect_off" => {
            stop_joining(app);
            connect_off(app, Then::Join(via));
            return Ok(());
        }
        made => made?,
    };
    let invite = made["id"].as_u64();
    with(app, |a| {
        if let Some(j) = &mut a.joining {
            (j.invite, j.pairing) = (invite, invite);
        }
    });
    allow_pairing(app);
    let asked = match op(app, json!({"op": "request.make", "link": made["link"]})) {
        Ok(request) => {
            let offer = request["offer"].as_str().unwrap_or_default().to_string();
            off(app, move |s| s.ask(&offer)).await
        }
        Err(code) => Err(code),
    };
    match asked {
        Ok(approval) => {
            let current = with(app, |a| match &mut a.joining {
                Some(j) if j.id == id => {
                    j.approval = Some(approval.clone());
                    true
                }
                _ => false,
            });
            // Left while it was asked: the request goes again.
            if !current {
                quietly(app, move |s| s.withdraw(&approval));
                return Ok(());
            }
            show(app, Some(Step::Waiting { note: String::new() }));
            let ends = made["expiresAt"].as_i64().unwrap_or(0);
            poll(app, id, approval, ends);
        }
        Err(code) if code == "sign_in_again" => {
            stop_joining(app);
            sign_in_again(app, Then::Join(via));
        }
        // The recovery key works without anyone's answer, and so does pairing on the same network.
        Err(code) => {
            show(app, Some(Step::Waiting { note: words(&code).into() }));
            expire(app, id, REQUEST);
        }
    }
    Ok(())
}

fn connect_off(app: &Rc<App>, then: Then) {
    trouble(app, "connect_off", "account.turn_it_on", Then::TurnOnConnect(Box::new(then)));
}

/// Still this attempt, and no code has come yet.
fn waits(app: &Rc<App>, id: u64) -> bool {
    with(app, |a| a.joining.as_ref().is_some_and(|j| j.id == id && j.with.is_none()))
}

fn poll(app: &Rc<App>, id: u64, approval: String, ends_ms: i64) {
    let app = app.clone();
    glib::spawn_future_local(async move {
        loop {
            glib::timeout_future(POLL).await;
            if !waits(&app, id) {
                return;
            }
            if crate::state::now_ms() as i64 >= ends_ms {
                break;
            }
            let which = approval.clone();
            let now = off(&app, move |s| s.approval(&which)).await;
            if !waits(&app, id) {
                return;
            }
            match now {
                Ok(Some(a)) if a.state == "declined" => {
                    stop_joining(&app);
                    trouble(&app, "declined", "account.use_key", Then::UseKey);
                    return;
                }
                // The other device is on its way over the invite, which says itself when it ends.
                Ok(Some(a)) if a.state == "answered" => return,
                Ok(Some(_)) => {}
                Ok(None) => break,
                Err(code) if matches!(code.as_str(), "offline" | "unavailable" | "slow_down") => {}
                Err(code) => {
                    stop_joining(&app);
                    trouble(&app, &code, "account.ask_again", Then::Join(Via::Account));
                    return;
                }
            }
        }
        nobody(&app, id);
    });
}

/// Gives up on an attempt that got no answer. A code on the screen has its own time.
fn expire(app: &Rc<App>, id: u64, after: Duration) {
    let app = app.clone();
    glib::spawn_future_local(async move {
        glib::timeout_future(after).await;
        let idle = with(&app, |a| !matches!(a.step, Some(Step::TheirCode { .. })));
        if idle {
            nobody(&app, id);
        }
    });
}

fn nobody(app: &Rc<App>, id: u64) {
    let Some(via) = with(app, |a| a.joining.as_ref().filter(|j| j.id == id).map(|j| j.via)) else { return };
    stop_joining(app);
    show(app, Some(Step::Problem { text: t("account.nobody").into(), button: t("account.ask_again").into(), then: Then::Join(via) }));
}

/// Everything this computer started to get onto a list: the request, the invite, the pairing.
fn stop_joining(app: &Rc<App>) {
    let Some(j) = with(app, |a| a.joining.take()) else { return };
    let c = &app.core.client;
    for id in [j.pairing, j.invite.filter(|i| Some(*i) != j.pairing)].into_iter().flatten() {
        let _ = c.cancel_pairing(id);
    }
    core(app, json!({"op": "join.cancel"}));
    if !app.pairing_open.get() {
        c.allow_pairing(Duration::ZERO);
    }
    if let Some(id) = j.approval {
        quietly(app, move |s| s.withdraw(&id));
    }
}

/// A device of one's own on the same network, instead of waiting for it to look.
pub fn pair_with(app: &Rc<App>, device_id: Option<&str>, host: &str, port: u16) {
    match app.core.client.pair(device_id, Some(host), port) {
        Ok(pairing) => with(app, |a| {
            if let Some(j) = &mut a.joining {
                j.pairing = Some(pairing);
            }
        }),
        Err(e) => app.toast(&e.to_string()),
    }
}

// ---- The recovery key instead of a device ----

fn use_key(app: &Rc<App>) {
    stop_joining(app);
    show(app, Some(Step::UseKey));
}

/// Shows what the key opens before anything changes.
async fn preview(app: &Rc<App>, key: String) -> Done {
    op(app, json!({"op": "recovery.check", "recoveryKey": key}))?;
    let (found, opened) = opens(app, &key).await?;
    let rows = who(&opened);
    // On the list already, or without a box, all the key can do is start it again.
    if found.sealed.is_empty() || with(app, |a| a.status.on()) {
        choose_who(app, key, found, rows);
        return Ok(());
    }
    let names = choices(&opened["devices"]).into_iter().map(|c| c.name).collect();
    show(app, Some(Step::Preview { key, found, names, changed: opened["lastChange"].as_i64().unwrap_or(0), rows }));
    Ok(())
}

/// The account's box, or the one somebody deleted: a thief can put a box of their own in its place.
async fn opens(app: &Rc<App>, key: &str) -> Result<(LockedBox, Value), String> {
    let tries = |b: &LockedBox| op(app, json!({"op": "restore", "recoveryKey": key, "box": b.sealed, "revision": b.revision}));
    let now = match off(app, |s| s.read_box(None)).await? {
        Found::Box(b) => Some(b),
        _ => None,
    };
    if let Some(b) = &now {
        match tries(b) {
            Ok(opened) => return Ok((b.clone(), opened)),
            Err(code) if matches!(code.as_str(), "wrong_key" | "cannot_open") => {}
            Err(code) => return Err(code),
        }
    }
    let boxes = off(app, Service::deleted).await?;
    let answer = core(app, json!({"op": "box.deleted", "boxes": boxes, "recoveryKey": key}));
    let there = boxes.iter().find(|b| b["revision"].is_string() && b["revision"] == answer["found"]["revision"]).and_then(|b| locked(b).ok());
    if let Some(mut deleted) = there {
        deleted.put_back = Signed::read(&answer["found"]["call"]);
        if let Ok(opened) = tries(&deleted) {
            return Ok((deleted, opened));
        }
    }
    // A device that is on the list, or came off it lately, still knows it: enough to start it again.
    if let Ok(opened) = op(app, json!({"op": "restore", "recoveryKey": key, "clean": true})) {
        let revision = now.map(|b| b.revision).unwrap_or_default();
        return Ok((LockedBox { sealed: String::new(), revision, answer: Value::Null, put_back: None }, opened));
    }
    Err(if now.is_some() { "wrong_key" } else { "no_box" }.into())
}

/// Nothing is ticked beforehand: a ticked device is trusted without another yes.
fn choose_who(app: &Rc<App>, key: String, found: LockedBox, rows: Vec<(Choice, String)>) {
    with(app, |a| a.chosen.clear());
    show(app, Some(Step::Who { key, found, rows }));
}

/// `keep`: None restores the list as it is; else it starts again with these entries.
async fn accept(app: &Rc<App>, key: String, found: LockedBox, keep: Option<Vec<String>>) -> Done {
    if !unlocked(app).await? {
        return Ok(());
    }
    let mut command = json!({"op": "restore", "recoveryKey": key, "accept": true, "unlocked": true});
    for (part, value) in [("box", &found.sealed), ("revision", &found.revision)] {
        if !value.is_empty() {
            command[part] = json!(value);
        }
    }
    if let Some(keep) = keep {
        command["keep"] = json!(keep);
    }
    let was_on = with(app, |a| a.status.on());
    let answer = op(app, command)?;
    let (client, write, put_back) = (app.core.client.clone(), answer["write"].clone(), found.put_back);
    // The session client holds the restored list aside until the service has its box.
    let wrote = off(app, move |s| {
        if let Some(call) = put_back {
            match s.send_signed(&call) {
                // Back already, from a try that broke off after it. If it is not, the write below says so.
                Err(code) if code == "not_found" => {}
                other => drop(other?),
            }
        }
        s.put_restored(&|c| client.phone(Area::Account, "", &c), &write)
    })
    .await;
    if !matches!(wrote, Ok(Wrote::Written(_))) {
        core(app, json!({"op": "restore.cancel"}));
        return match wrote? {
            // Start over from what is there now.
            Wrote::Changed => preview(app, key).await,
            _ => Err("cannot_open".into()),
        };
    }
    with(app, |a| {
        a.restoring = false;
        a.leaves = None;
        a.takes_own = !was_on;
    });
    refresh(app);
    if answer["recoveryKey"].is_string() {
        return show_key(app, &answer, false);
    }
    show(app, None);
    Ok(())
}

// ---- A device to add here ----

fn ask(app: &Rc<App>, question: Ask) {
    with(app, |a| {
        a.asks.retain(|q| q.id() != question.id());
        // A list started again is why the box went, too: that question comes first.
        if matches!(question, Ask::Invited { again: true, .. }) {
            a.asks.push_front(question);
        } else {
            a.asks.push_back(question);
        }
    });
    app.queue_render();
}

fn answered(app: &Rc<App>, id: &str) {
    let gone = with(app, |a| {
        let before = a.asks.len();
        a.asks.retain(|q| q.id() != id);
        before != a.asks.len()
    });
    if gone {
        app.notifier.account_done();
        app.queue_render();
    }
}

/// Says it as a desktop notification, unless the page is in front already.
fn notify(app: &Rc<App>, title: &str, request: &str) {
    if !(app.window().is_some_and(|w| w.is_active()) && ui::account::is_open()) {
        app.notifier.account(title, request);
    }
}

/// Looks for a request at the service. The session client says when: at start, on reconnecting, every five minutes.
fn look(app: &Rc<App>) {
    let ready = with(app, |a| a.signed_in && a.status.on() && a.adding.is_none());
    if !ready {
        return;
    }
    let app = app.clone();
    glib::spawn_future_local(async move {
        let mut waiting = match off(&app, Service::approvals).await {
            Ok(waiting) => waiting,
            Err(code) => {
                // The box does not name this computer: what it holds now says why.
                if code == "not_a_writer" {
                    sync(&app, false);
                }
                return;
            }
        };
        waiting.retain(|a| a.state == "waiting");
        let known: Vec<String> = with(&app, |a| a.asks.iter().filter(|q| matches!(q, Ask::Request { .. })).map(|q| q.id().to_string()).collect());
        for gone in known.iter().filter(|id| !waiting.iter().any(|w| w.id == **id)) {
            answered(&app, gone);
        }
        for w in waiting.into_iter().filter(|w| !known.contains(&w.id)) {
            let read = core(&app, json!({"op": "request.read", "offer": w.offer}));
            let (true, Some(link)) = (read["ok"] == true, read["link"].as_str()) else { continue };
            let question = Ask::Request { id: w.id.clone(), link: link.to_string(), platform: read["platform"].as_str().unwrap_or_default().to_string() };
            notify(&app, &question.title(), &w.id);
            ask(&app, question);
        }
    });
}

/// Continue or Not me on the notification, or a click on it.
pub fn from_notice(app: &Rc<App>, request: &str, yes: Option<bool>, token: Option<&str>) {
    if !ENABLED {
        return;
    }
    let known = with(app, |a| a.asks.iter().find(|q| q.id() == request).cloned());
    match (known, yes) {
        (Some(q), Some(false)) => refuse(app, q),
        (known, _) => {
            app.present(token);
            ui::prefs::open_account(app);
            if let (Some(q), Some(true)) = (known, yes) {
                agree(app, q);
            }
        }
    }
}

/// The person said yes to a request: the two devices meet over its invite, and show the code.
async fn meet(app: &Rc<App>, id: String, link: String) -> Done {
    let met = app.core.client.invite(&json!({"op": "accept", "link": link}));
    if met["ok"] != true {
        if met["error"] == "connect_off" {
            connect_off(app, Then::Meet { id, link });
            return Ok(());
        }
        answered(app, &id);
        return Err("expired".into());
    }
    with(app, |a| a.adding = Some(Adding { pairing: met["id"].as_u64().unwrap_or(0), ..Default::default() }));
    answered(app, &id);
    show(app, Some(Step::Connecting));
    match off(app, move |s| s.answer(&id)).await {
        Err(code) if matches!(code.as_str(), "not_found" | "already_answered") => {
            stop_adding(app);
            Err(code)
        }
        // The invite is on its way in any case.
        _ => Ok(()),
    }
}

fn stop_adding(app: &Rc<App>) {
    if let Some(adding) = with(app, |a| a.adding.take()) {
        let _ = app.core.client.cancel_pairing(adding.pairing);
    }
    show(app, None);
}

/// Pairing events of a device that joins, here or there. True when they are ours, so the pairing dialog leaves them alone.
pub fn on_pairing(app: &Rc<App>, e: &Event) -> bool {
    if !ENABLED {
        return false;
    }
    match e {
        Event::PairingWaiting { pairing, .. } => with(app, |a| a.joining.as_ref().is_some_and(|j| j.pairing == Some(*pairing)) || a.adding.as_ref().is_some_and(|d| d.pairing == *pairing)),
        Event::PairingCode { pairing, device_id, name, code } => {
            let joins = with(app, |a| {
                let j = a.joining.as_mut()?;
                (j.pairing, j.with) = (Some(*pairing), Some(device_id.clone()));
                Some(())
            });
            if joins.is_some() {
                show(app, Some(Step::TheirCode { name: name.clone(), code: code.clone() }));
                return true;
            }
            let expected = with(app, |a| a.adding.as_ref().is_some_and(|d| d.pairing == *pairing));
            if !expected && !found_by_core(app) {
                return false;
            }
            let adding = Adding { pairing: *pairing, device_id: device_id.clone(), name: name.clone(), only_here: false };
            with(app, |a| a.adding = Some(adding.clone()));
            // Never in place of a step the person is on: a recovery key is shown only once.
            let free = with(app, |a| a.step.is_none() && !a.save_first() || a.card().is_some_and(|c| c.busy));
            if free {
                show(app, Some(Step::MyCode { code: code.clone() }));
            } else {
                ask(app, Ask::Code { adding, code: code.clone() });
            }
            notify(app, &tf("account.add.name", &[name]), "");
            true
        }
        Event::PairingFinished { pairing, device_id, name, ok, reason } => {
            let joining = with(app, |a| a.joining.as_ref().filter(|j| j.pairing == Some(*pairing) || j.invite == Some(*pairing)).map(|j| (j.id, j.via)));
            if let Some((id, via)) = joining {
                join_paired(app, id, via, device_id.clone().filter(|_| *ok), reason);
                return true;
            }
            let Some(mut adding) = with(app, |a| a.adding.take_if(|d| d.pairing == *pairing)) else { return false };
            adding.device_id = device_id.clone().unwrap_or(adding.device_id);
            adding.name = name.clone().filter(|n| !n.is_empty()).unwrap_or(adding.name);
            answered(app, "code");
            // The person's own step stays; the code that is over does not.
            let (free, working) = with(app, |a| (a.step.is_none() || matches!(a.step, Some(Step::MyCode { .. })) || a.card().is_some_and(|c| c.busy), a.working));
            if *ok && !working {
                with(app, |a| a.adding = Some(adding.clone()));
                let me = app.clone();
                run(app, async move { approve(&me, adding).await });
            } else if *ok {
                // In the middle of something else: the question waits its turn.
                ask(app, Ask::Question(adding));
            } else if free {
                let text = crate::state::pairing_reason(reason).to_string();
                show(app, (reason != "cancelled").then(|| Step::Problem { text, button: t("common.done").into(), then: Then::Close }));
            }
            true
        }
        _ => false,
    }
}

/// A code nobody here asked for: on the Tailscale way the session client looks for new devices by itself. A pairing from
/// outside needs Allow pairing on this computer, so with that off it can be nothing else.
fn found_by_core(app: &Rc<App>) -> bool {
    let busy = matches!(app.state.borrow().pairing, Some(Pairing::Waiting { .. } | Pairing::Invite { .. } | Pairing::Code { .. }));
    !busy && !app.pairing_open.get() && with(app, |a| a.status.on() && a.adding.is_none()) && app.core.client.snapshot()["allowPairingSeconds"] == 0
}

/// This computer paired with a device of the person's, or did not. From here the session client listens to that device
/// only, and its person chooses.
fn join_paired(app: &Rc<App>, id: u64, via: Via, device: Option<String>, reason: &str) {
    let Some(device) = device else {
        stop_joining(app);
        if reason == "cancelled" {
            show(app, None);
            return;
        }
        let text = if matches!(reason, "invite_expired" | "invite_unreached") { t("account.nobody") } else { crate::state::pairing_reason(reason) };
        show(app, Some(Step::Problem { text: text.into(), button: t("account.ask_again").into(), then: Then::Join(via) }));
        return;
    };
    with(app, |a| {
        if let Some(j) = &mut a.joining {
            (j.pairing, j.invite, j.approval, j.with) = (None, None, None, Some(device.clone()));
        }
    });
    app.refresh();
    expire(app, id, ANSWER_WITHIN);
}

/// The yes, after the lock. The session client knows the device's key, name and kind, gives it the usual features with the
/// screens off, and refuses a server, a guest or a device it knows only by a link.
async fn approve(app: &Rc<App>, adding: Adding) -> Done {
    app.refresh();
    let allowed = unlocked(app).await;
    if !matches!(allowed, Ok(true)) {
        // Paired, and nothing signed: the question stays until it is answered.
        with(app, |a| a.adding = None);
        ask(app, Ask::Question(adding));
        show(app, None);
        return allowed.map(|_| ());
    }
    let scope = if adding.only_here { "device" } else { "all" };
    let answer = op(app, json!({"op": "approve", "deviceId": adding.device_id, "scope": scope, "unlocked": true}));
    with(app, |a| a.adding = None);
    match answer {
        Err(code) => trouble(app, &code, "pair.try_again", Then::Approve(adding)),
        Ok(answer) => {
            answered(app, &adding.device_id);
            if answer["queued"] != true {
                approved(app, adding, answer["waiting"] == true);
                return Ok(());
            }
            show(app, Some(Step::Queued(adding.clone())));
            let app = app.clone();
            glib::spawn_future_local(async move {
                glib::timeout_future(ASK_WITHIN).await;
                if with(&app, |a| a.step == Some(Step::Queued(adding.clone()))) {
                    tell(&app, tf("account.did_not_ask", &[&adding.name]));
                }
            });
        }
    }
    Ok(())
}

/// News that needs no answer. It never takes the place of something the person is filling in, or of a recovery key.
fn tell(app: &Rc<App>, news: String) {
    if with(app, |a| a.card().is_none_or(|c| c.field.is_empty())) {
        show(app, Some(Step::Told(news)));
    }
}

fn approved(app: &Rc<App>, adding: Adding, waits: bool) {
    app.refresh();
    refresh(app);
    show(app, Some(Step::Added { name: adding.name, waits, unchecked: false }));
}

/// A device of the person's that Tailscale shows, such as a phone, which cannot look for this computer itself.
fn meet_on_tailscale(app: &Rc<App>, place: Place) -> Done {
    let pairing = app.core.client.pair(None, Some(&place.host), place.port).map_err(|_| "not_connected")?;
    with(app, |a| a.adding = Some(Adding { pairing, name: place.name.clone(), ..Default::default() }));
    show(app, Some(Step::Meeting { name: place.name }));
    Ok(())
}

// ---- Devices that are paired already ----

fn offer(app: &Rc<App>) {
    let devices: Vec<Choice> = {
        let (state, account) = (app.state.borrow(), app.account.borrow());
        account.may_add(&state.devices).filter(|d| d.connected).map(|d| Choice { id: d.id.clone(), name: d.name.clone(), ..Default::default() }).collect()
    };
    with(app, |a| a.chosen = devices.iter().map(|d| d.id.clone()).collect());
    show(app, (!devices.is_empty()).then_some(Step::Offer(devices)));
}

/// Asks devices that compared a code with this computer before. Nothing is signed until each has said yes.
async fn invite_paired(app: &Rc<App>, devices: Vec<(String, String)>) -> Done {
    if devices.is_empty() {
        show(app, None);
        return Ok(());
    }
    if !unlocked(app).await? {
        return Ok(());
    }
    for (id, _) in &devices {
        op(app, json!({"op": "invite.paired", "deviceId": id, "unlocked": true}))?;
    }
    let name = if let [(_, name)] = devices.as_slice() { name.clone() } else { String::new() };
    show(app, Some(Step::Asked { name }));
    Ok(())
}

/// Add, or Trust on all my devices, in the list.
pub fn add(app: &Rc<App>, id: &str) {
    let (me, id) = (app.clone(), id.to_string());
    run(app, async move {
        let place = with(&me, |a| a.places.iter().find(|p| p.host == id).cloned());
        if let Some(place) = place {
            return meet_on_tailscale(&me, place);
        }
        // Beside a second device with another one's ID: the one that added it.
        let adder = with(&me, |a| a.status.doubles.iter().find(|d| d.entry == id).and_then(|d| Some((d.by.clone()?, d.by_name.clone()?))));
        if let Some((by, name)) = adder {
            return ask_remove(&me, by, name).await;
        }
        let (name, connected, only_here) = {
            let state = me.state.borrow();
            let d = state.device(&id);
            (state.name_of(&id), d.is_some_and(|d| d.connected), d.is_some_and(|d| d.only_here))
        };
        if !connected {
            return Err("not_connected".into());
        }
        if !only_here {
            return invite_paired(&me, vec![(id, name)]).await;
        }
        if !unlocked(&me).await? {
            return Ok(());
        }
        op(&me, json!({"op": "approve", "deviceId": id, "scope": "all", "unlocked": true}))?;
        me.refresh();
        refresh(&me);
        Ok(())
    });
}

// ---- Managing ----

pub fn remove(app: &Rc<App>, id: &str, name: &str) {
    let (me, id, name) = (app.clone(), id.to_string(), name.to_string());
    let second = with(app, |a| a.status.doubles.iter().any(|d| d.entry == id));
    run(app, async move { if second { take_off(&me, "entry", id, name, None, None).await } else { ask_remove(&me, id, name).await } });
}

async fn ask_remove(app: &Rc<App>, id: String, name: String) -> Done {
    if !confirm(app, &tf("account.remove_title", &[&name]), t("account.remove_detail"), t("account.remove")).await {
        return Ok(());
    }
    take_off(app, "deviceId", id, name, None, None).await
}

/// `which`: "deviceId", or "entry" for a second device with the ID of another one. `keep`: of the devices it brought, the ones
/// that stay; None before the person was asked, and then nothing is removed yet. `yes`: when the person unlocked for this device,
/// as one Remove asks once, for a minute.
async fn take_off(app: &Rc<App>, which: &'static str, id: String, name: String, keep: Option<Vec<String>>, yes: Option<Instant>) -> Done {
    let yes = match yes.filter(|at| at.elapsed() < Duration::from_secs(60)) {
        Some(at) => at,
        None if unlocked(app).await? => Instant::now(),
        None => return Ok(()),
    };
    let off_list = |keep: Option<&Vec<String>>| {
        let mut command = json!({"op": "remove", "unlocked": true});
        command[which] = json!(id);
        if let Some(keep) = keep {
            command["keep"] = json!(keep);
        }
        core(app, command)
    };
    let mut answer = off_list(keep.as_ref());
    if keep.is_none() && answer["error"] == "brought" {
        // Those this computer itself stands on stay in any case, so there is nothing to ask about them.
        let asked: Vec<Value> = answer["devices"].as_array().into_iter().flatten().filter(|d| d["needed"] != true).cloned().collect();
        let devices = choices(&json!(asked));
        if !devices.is_empty() {
            with(app, |a| a.chosen = devices.iter().map(|d| d.id.clone()).collect());
            show(app, Some(Step::Brought { which, id, name, devices, yes }));
            return Ok(());
        }
        answer = off_list(Some(&vec![]));
    }
    if answer["ok"] != true {
        return Err(answer["error"].as_str().unwrap_or("invalid").to_string());
    }
    if which == "deviceId" {
        app.device_removed(&id);
    }
    show(app, None);
    refresh(app);
    if with(app, |a| a.signed_in) {
        // At once: until the box is written, the service still takes the removed device's word.
        sync_now(app, true).await;
        show(app, Some(Step::SignOutOthers));
    }
    Ok(())
}

async fn sign_out_others(app: &Rc<App>) -> Done {
    off(app, Service::sign_out_others).await?;
    show(app, None);
    Ok(())
}

pub fn new_key(app: &Rc<App>) {
    show(app, Some(Step::NewKey));
}

pub fn save_copy(app: &Rc<App>) {
    let me = app.clone();
    run(app, async move {
        let copy = op(&me, json!({"op": "export"}))?["copy"].clone();
        // Readable JSON either way: as an object, or as its text.
        let copy = copy.as_str().and_then(|s| serde_json::from_str(s).ok()).unwrap_or(copy);
        let mut file = json!({"devices": copy});
        if me.accounts.signed_in() {
            file["account"] = off(&me, Service::export).await?;
        }
        let Some(path) = save_as(&me, &format!("{}.json", t("account.copy.file"))).await else { return Ok(()) };
        write_private(&path, serde_json::to_string_pretty(&file).unwrap_or_default().as_bytes())
    });
}

/// Takes this computer off the list, on purpose. The sign-in is another matter and stays.
pub fn leave(app: &Rc<App>) {
    let me = app.clone();
    run(app, async move {
        let (alone, by_account) = with(&me, |a| (a.status.on() && a.status.members.iter().all(|m| m.this), a.status.by_account()));
        let body = match (alone, by_account) {
            (false, _) => "account.leave.others",
            (true, true) => "account.leave.key",
            (true, false) => "account.leave.gone",
        };
        if !confirm(&me, t("account.leave.title"), t(body), t("account.leave")).await {
            return Ok(());
        }
        op(&me, json!({"op": "leave"}))?;
        with(&me, |a| {
            (a.box_gone, a.went_back, a.conflict, a.wants_sign_in, a.write_due) = (false, false, false, false, false);
            (a.leaves, a.earlier, a.restarted) = (None, None, None);
            a.trouble.clear();
        });
        refresh(&me);
        Ok(())
    });
}

pub fn delete(app: &Rc<App>) {
    let browser = app.accounts.by_browser();
    show(app, Some(Step::Delete { browser }));
}

pub fn fix(app: &Rc<App>, what: Fix) {
    let me = app.clone();
    match what {
        Fix::SignIn => sign_in_page(app),
        Fix::SignInAgain => sign_in_again(app, Then::Write),
        Fix::UseKey => use_key(app),
        Fix::ReplaceEarlier => {
            let call = with(app, |a| a.earlier.clone().flatten());
            again(app, Then::ReplaceEarlier(call));
        }
        Fix::Answer(id) => {
            let question = with(app, |a| a.asks.iter().find(|q| q.id() == id).cloned());
            show(app, question.map(Step::Open));
        }
        Fix::RemakeBox => run(app, async move {
            op(&me, json!({"op": "box.gone"}))?;
            with(&me, |a| a.box_gone = false);
            sync(&me, true);
            Ok(())
        }),
    }
}

pub fn close_notice(app: &Rc<App>, which: Close) {
    match which {
        Close::Restarted => with(app, |a| a.restarted = None),
        Close::WentBack => with(app, |a| a.went_back = false),
        Close::Conflict => with(app, |a| a.conflict = false),
        Close::Differs => with(app, |a| {
            a.differs.remove(0);
        }),
    }
    app.queue_render();
}

// ---- The buttons of a card ----

/// Cancel on whatever is on its way.
fn close(app: &Rc<App>) {
    stop_joining(app);
    show(app, None);
}

pub fn primary(app: &Rc<App>) {
    let (step, question, value) = with(app, |a| (a.step.clone(), a.asked().cloned(), a.value.trim().to_string()));
    let me = app.clone();
    let Some(step) = step else {
        if with(app, |a| a.save_first()) {
            run(app, async move { show_saved_key(&me).await });
        } else if let Some(q) = question {
            agree(app, q);
        }
        return;
    };
    match step {
        Step::EmailCode => run(app, async move {
            let code: String = value.chars().filter(char::is_ascii_digit).collect();
            if code.len() != 6 {
                return Err("INVALID_CODE".into());
            }
            let (email, password) = form(&me)?;
            off(&me, move |s| s.email_code(&email, &code, &password)).await?;
            signed_in(&me).await
        }),
        Step::NothingThere => run(app, async move { first(&me, "account") }),
        Step::FirstOrNext => run(app, async move { join(&me, Via::Tailscale).await }),
        Step::Tailscale(Tailscale::Missing) => {
            app.open_link("https://tailscale.com/download/linux");
            show(app, None);
        }
        Step::Tailscale(_) => continue_with_tailscale(app),
        Step::Key { key, first } => {
            if last_four(&value) != last_four(&key) {
                with(app, |a| a.error = t("account.key.wrong_four").into());
                app.queue_render();
                return;
            }
            run(app, async move {
                op(&me, json!({"op": "recovery.saved"}))?;
                refresh(&me);
                show(&me, None);
                if first {
                    offer(&me);
                }
                key_saved(&me);
                Ok(())
            });
        }
        Step::NewKey => run(app, async move {
            op(&me, json!({"op": "recovery.check", "recoveryKey": value}))?;
            if !unlocked(&me).await? {
                return Ok(());
            }
            let made = op(&me, json!({"op": "recovery.new", "oldKey": value, "unlocked": true}))?;
            show_key(&me, &made, false)
        }),
        Step::StartAgain { .. } => run(app, async move { start_again(&me).await }),
        Step::TheirCode { name, .. } => {
            if let Some(pairing) = with(app, |a| a.joining.as_ref().and_then(|j| j.pairing)) {
                let _ = app.core.client.confirm_pairing(pairing, true);
            }
            show(app, Some(Step::WaitingFor { name, joining: true }));
        }
        Step::MyCode { .. } => codes_match(app),
        Step::UseKey => run(app, async move { preview(&me, value).await }),
        Step::Preview { key, found, .. } => again(app, Then::Accept { key, found, keep: None }),
        Step::Who { key, found, rows } => {
            let keep: Vec<(String, String)> = with(app, |a| rows.into_iter().filter(|(row, _)| a.chosen.contains(&row.id)).map(|(row, id)| (row.id, id)).collect());
            let devices: std::collections::HashSet<_> = keep.iter().map(|(_, id)| id).collect();
            if devices.len() < keep.len() {
                with(app, |a| a.error = t("account.error.two").into());
                app.queue_render();
                return;
            }
            again(app, Then::Accept { key, found, keep: Some(keep.into_iter().map(|(entry, _)| entry).collect()) });
        }
        Step::Offer(devices) => run(app, async move {
            let chosen = with(&me, |a| a.chosen.clone());
            invite_paired(&me, devices.into_iter().filter(|d| chosen.contains(&d.id)).map(|d| (d.id, d.name)).collect()).await
        }),
        Step::Brought { which, id, name, devices, yes } => run(app, async move {
            let chosen = with(&me, |a| a.chosen.clone());
            let keep = devices.into_iter().map(|d| d.id).filter(|id| !chosen.contains(id)).collect();
            take_off(&me, which, id, name, Some(keep), Some(yes)).await
        }),
        Step::SignOutOthers => again(app, Then::SignOutOthers),
        Step::SignInAgain { browser, then } => run(app, async move {
            if browser {
                in_browser(&me).await?;
            } else {
                let (email, password) = with(&me, |a| (a.signed_email.clone(), a.value.clone()));
                off(&me, move |s| s.password(&email, &password)).await?;
            }
            with(&me, |a| a.wants_sign_in = false);
            refresh(&me);
            show(&me, None);
            carry_on(&me, then).await
        }),
        Step::Open(question) => agree(app, question),
        Step::Delete { browser: true } => {
            app.open_link(&app.accounts.delete_page());
            show(app, None);
        }
        Step::Delete { browser: false } => run(app, async move {
            let password = with(&me, |a| a.value.clone());
            off(&me, move |s| s.delete(&password)).await?;
            refresh(&me);
            show(&me, None);
            Ok(())
        }),
        Step::Problem { then, .. } => again(app, then),
        Step::Browser(_) | Step::ResetSent | Step::Looking | Step::Stored | Step::Waiting { .. } | Step::WaitingFor { .. } | Step::WaitForCheck | Step::Connecting | Step::Meeting { .. } | Step::Queued(_) | Step::Added { .. } | Step::Told(_) | Step::Asked { .. } => show(app, None),
    }
}

/// What the button of a Problem does.
fn again(app: &Rc<App>, then: Then) {
    let me = app.clone();
    match then {
        Then::Back(step) => show(app, step.map(|s| *s)),
        Then::Close => close(app),
        Then::SignIn => sign_in_page(app),
        Then::FindDevices => continue_signed_in(app),
        Then::UseKey => use_key(app),
        Then::TurnOnConnect(then) => {
            app.update_settings(|s| s.connect_away = true);
            again(app, *then);
        }
        then => run(app, async move { carry_on(&me, then).await }),
    }
}

/// The steps that take a while, also right after a fresh sign-in.
async fn carry_on(app: &Rc<App>, then: Then) -> Done {
    match then.clone() {
        Then::Join(via) => join(app, via).await,
        Then::Meet { id, link } => meet(app, id, link).await,
        Then::SignOut => {
            sign_out(app).await;
            show(app, None);
            Ok(())
        }
        Then::Approve(adding) => {
            with(app, |a| a.adding = Some(adding.clone()));
            approve(app, adding).await
        }
        Then::Write => {
            sync(app, true);
            Ok(())
        }
        Then::ReplaceEarlier(call) => replace_earlier(app, call).await,
        Then::PutBack(call) => fresh(app, put_back(app, call).await, then),
        Then::SignOutOthers => fresh(app, sign_out_others(app).await, then),
        Then::Accept { key, found, keep } => fresh(app, accept(app, key, found, keep).await, then),
        Then::Back(_) | Then::Close | Then::SignIn | Then::FindDevices | Then::UseKey | Then::TurnOnConnect(_) => Ok(()),
    }
}

pub fn secondary(app: &Rc<App>) {
    let (step, question) = with(app, |a| (a.step.clone(), a.asked().cloned()));
    let me = app.clone();
    match (step, question) {
        (Some(Step::Open(q)), _) | (None, Some(q)) => refuse(app, q),
        (Some(Step::Browser(cancel)), _) => cancel.store(true, Ordering::Relaxed),
        (Some(Step::FirstOrNext), _) => run(app, async move { first(&me, "tailscale") }),
        (Some(Step::Connecting | Step::Meeting { .. } | Step::WaitingFor { joining: false, .. }), _) => stop_adding(app),
        (Some(Step::Queued(adding)), _) => {
            core(app, json!({"op": "decline", "deviceId": adding.device_id}));
            show(app, None);
        }
        (Some(Step::WaitForCheck), _) => {
            core(app, json!({"op": "join.cancel"}));
            refresh(app);
            show(app, None);
        }
        (Some(Step::TheirCode { .. }), _) => {
            reject_theirs(app);
            close(app);
        }
        (Some(Step::MyCode { .. }), _) => not_my_code(app),
        _ => close(app),
    }
}

pub fn link(app: &Rc<App>) {
    let me = app.clone();
    match with(app, |a| a.step.clone()) {
        Some(Step::EmailCode) => run(app, async move {
            let email = with(&me, |a| a.email.trim().to_string());
            off(&me, move |s| s.sign_up(&email)).await
        }),
        Some(Step::Waiting { .. }) => use_key(app),
        Some(Step::TheirCode { .. }) => {
            reject_theirs(app);
            use_key(app);
        }
        Some(Step::Preview { key, found, rows, .. }) => choose_who(app, key, found, rows),
        Some(Step::NewKey) => show(app, Some(Step::StartAgain { account: false })),
        _ => close(app),
    }
}

fn reject_theirs(app: &Rc<App>) {
    if let Some(pairing) = with(app, |a| a.joining.as_ref().and_then(|j| j.pairing)) {
        let _ = app.core.client.confirm_pairing(pairing, false);
    }
}

fn codes_match(app: &Rc<App>) {
    let Some(adding) = with(app, |a| {
        let only_here = a.only_here;
        a.adding.as_mut().map(|d| {
            d.only_here = only_here;
            d.clone()
        })
    }) else {
        return;
    };
    answered(app, "code");
    let _ = app.core.client.confirm_pairing(adding.pairing, true);
    show(app, Some(Step::WaitingFor { name: adding.name, joining: false }));
}

fn not_my_code(app: &Rc<App>) {
    answered(app, "code");
    if let Some(adding) = with(app, |a| a.adding.take()) {
        let _ = app.core.client.confirm_pairing(adding.pairing, false);
    }
    show(app, None);
}

/// Yes to a question from another device.
fn agree(app: &Rc<App>, question: Ask) {
    let me = app.clone();
    match question {
        Ask::Request { id, link, .. } => run(app, async move { meet(&me, id, link).await }),
        Ask::Code { .. } => codes_match(app),
        Ask::Question(mut adding) => {
            adding.only_here = with(app, |a| a.only_here);
            run(app, async move { approve(&me, adding).await });
        }
        Ask::Invited { from, .. } => answer_invite(app, &from, true),
        Ask::Left { key, .. } => answered(app, &key),
        Ask::BoxDeleted { call, .. } => again(app, Then::PutBack(call)),
    }
}

/// Not me.
fn refuse(app: &Rc<App>, question: Ask) {
    match question {
        Ask::Request { id, .. } => {
            answered(app, &id);
            quietly(app, move |s| s.decline(&id));
        }
        Ask::Code { .. } => not_my_code(app),
        Ask::Question(adding) => {
            answered(app, &adding.device_id);
            // Paired it stays, as a device of this computer only.
            core(app, json!({"op": "decline", "deviceId": adding.device_id}));
        }
        Ask::Invited { from, again, .. } => {
            answer_invite(app, &from, false);
            if again {
                // It can be why the box went, and that question may have waited for this answer.
                look_anew(app);
            }
        }
        Ask::Left { key, id, added, .. } => {
            answered(app, &key);
            let me = app.clone();
            run(app, async move { ask_remove(&me, id, added).await });
        }
        Ask::BoxDeleted { revision, .. } => {
            answered(app, "box");
            show(app, None);
            core(app, json!({"op": "box.deleted", "no": revision}));
            sync(app, false);
        }
    }
}

/// Reads the box again even when it has not changed.
fn look_anew(app: &Rc<App>) {
    let app = app.clone();
    glib::spawn_future_local(async move {
        let _ = off(&app, |s| {
            s.reset();
            Ok(())
        })
        .await;
        sync(&app, false);
    });
}

fn answer_invite(app: &Rc<App>, from: &str, yes: bool) {
    match op(app, json!({"op": "invite.answer", "deviceId": from, "yes": yes})) {
        Ok(_) => {
            answered(app, from);
            show(app, None);
        }
        Err(code) => fail(app, &code),
    }
}

// ---- The box ----

/// One at a time; what comes meanwhile runs after it. Offline, the next look or minute tries again.
fn sync(app: &Rc<App>, write: bool) {
    let app = app.clone();
    glib::spawn_future_local(async move { sync_now(&app, write).await });
}

async fn sync_now(app: &Rc<App>, write: bool) {
    let ready = with(app, |a| {
        a.write_due |= write;
        // The old list's box is still there and goes first.
        let ready = !a.syncing && a.signed_in && a.status.on() && a.leaves.is_none();
        a.syncing |= ready;
        ready
    });
    if !ready {
        return;
    }
    let (due, unsaved) = with(app, |a| {
        a.trouble.clear();
        (std::mem::take(&mut a.write_due) || a.status.write, a.status.key_unsaved())
    });
    let client = app.core.client.clone();
    let result = off(app, move |s| s.sync(&|c| client.phone(Area::Account, "", &c), due, unsaved)).await;
    with(app, |a| a.syncing = false);
    let reached = result.is_ok();
    match result {
        Ok(BoxState::Fine) => {
            with(app, |a| (a.box_gone, a.earlier, a.wants_sign_in) = (false, None, false));
        }
        Ok(BoxState::Earlier(call)) => with(app, |a| a.earlier = Some(call)),
        // `box_lost` says why, and what to do about it.
        Ok(BoxState::Lost) => {}
        Ok(BoxState::WentBack) => {
            // Once can be a restored backup. Again within a day is worth saying.
            let now = crate::state::now_ms();
            let last = app.settings.borrow().account_went_back_at;
            app.update_settings(|s| s.account_went_back_at = now);
            with(app, |a| a.went_back = last > 0 && now.saturating_sub(last) < 86_400_000);
        }
        Err(code) => with(app, |a| {
            a.write_due |= due;
            a.wants_sign_in = code == "sign_in_again";
            if matches!(code.as_str(), "newer" | "state") {
                a.trouble = words(&code).into();
            }
        }),
    }
    refresh(app);
    // Something changed while this ran.
    if reached && with(app, |a| a.write_due) {
        sync(app, true);
    }
}

/// Somebody deleted the box, or put another in its place: a stolen device can. The service keeps deleted ones for seven days,
/// and only the person puts one back.
fn box_lost(app: &Rc<App>, why: String) {
    let ready = with(app, |a| {
        let ready = a.signed_in && a.status.on() && !a.looking && a.leaves.is_none() && !a.asks.iter().any(|q| matches!(q, Ask::BoxDeleted { .. }));
        a.looking |= ready;
        ready
    });
    if !ready {
        return;
    }
    let app = app.clone();
    glib::spawn_future_local(async move {
        let boxes = off(&app, Service::deleted).await;
        with(&app, |a| a.looking = false);
        let Ok(boxes) = boxes else { return };
        let answer = core(&app, json!({"op": "box.deleted", "boxes": boxes}));
        if answer["ok"] != true {
            return;
        }
        let found = &answer["found"];
        if let Some(call) = Signed::read(&found["call"]) {
            let devices = found["devices"].as_array().into_iter().flatten().filter_map(|n| n.as_str().map(str::to_string)).collect();
            let question = Ask::BoxDeleted { on: found["deletedAt"].as_i64().unwrap_or(0), devices, revision: found["revision"].as_str().unwrap_or_default().to_string(), call };
            notify(&app, &question.title(), "");
            ask(&app, question);
            return;
        }
        with(&app, |a| {
            // No new box while a device asks this computer to its new list, which brings its own.
            a.box_gone = why == "no_box" && !a.asks.iter().any(Ask::careful);
        });
        app.queue_render();
    });
}

/// Then the page shows the list, so that the person can remove the device that did it.
async fn put_back(app: &Rc<App>, call: Signed) -> Done {
    off(app, move |s| {
        s.send_signed(&call)?;
        s.reset();
        Ok(())
    })
    .await?;
    answered(app, "box");
    show(app, None);
    sync_now(app, true).await;
    Ok(())
}

async fn replace_earlier(app: &Rc<App>, call: Option<Signed>) -> Done {
    let gone = off(app, move |s| {
        s.delete_box(call.as_ref())?;
        s.reset();
        Ok(())
    })
    .await;
    match gone {
        Err(code) if matches!(code.as_str(), "sign_in_again" | "not_a_writer") => {
            sign_in_again(app, Then::ReplaceEarlier(None));
            return Ok(());
        }
        other => other?,
    }
    with(app, |a| a.earlier = None);
    show(app, None);
    sync_now(app, true).await;
    Ok(())
}

// ---- Events ----

pub fn on_event(app: &Rc<App>, device_id: &str, what: &str, d: &Value) {
    if !ENABLED {
        return;
    }
    let id = d["deviceId"].as_str().filter(|s| !s.is_empty()).unwrap_or(device_id).to_string();
    let name = d["name"].as_str().filter(|s| !s.is_empty()).map(str::to_string).unwrap_or_else(|| app.state.borrow().name_of(&id));
    match what {
        "status" => refresh(app),
        "look" => {
            look(app);
            sync(app, false);
        }
        "write" => sync(app, true),
        "join_request" => {
            let known = with(app, |a| a.adding.as_ref().is_some_and(|x| x.device_id == id));
            if !known {
                let question = Ask::Question(Adding { device_id: id, name, ..Default::default() });
                notify(app, &question.title(), "");
                ask(app, question);
            }
        }
        "invited" => {
            let question = Ask::Invited { from: id, name, again: d["again"] == true };
            notify(app, &question.title(), "");
            ask(app, question);
        }
        "approved" => {
            let queued = with(app, |a| match &a.step {
                Some(Step::Queued(adding)) if adding.device_id == id => Some(adding.clone()),
                _ => None,
            });
            match (queued, d["error"].as_str()) {
                (Some(adding), Some(code)) => trouble(app, code, "pair.try_again", Then::Approve(adding)),
                (Some(adding), None) => approved(app, adding, d["waiting"] == true),
                _ => refresh(app),
            }
        }
        "declined" => {
            let via = with(app, |a| a.joining.as_ref().map(|j| j.via));
            if let Some(via) = via {
                stop_joining(app);
                refresh(app);
                trouble(app, "declined", "account.ask_again", Then::Join(via));
            } else {
                tell(app, tf("account.said_no", &[&name]));
            }
        }
        "expired" => {
            let id = with(app, |a| a.joining.as_ref().map(|j| j.id));
            if let Some(id) = id {
                nobody(app, id);
            }
        }
        "tailscale" => {
            with(app, |a| a.places = d["devices"].as_array().into_iter().flatten().filter_map(Place::read).collect());
        }
        "not_checked" => with(app, |a| {
            if let Some(Step::Added { name: shown, waits: true, unchecked }) = &mut a.step {
                *unchecked |= *shown == name;
            }
        }),
        "key_differs" => {
            with(app, |a| {
                if !a.differs.contains(&name) {
                    a.differs.push(name);
                }
            });
            refresh(app);
        }
        // Taken off by somebody, and brought back by a list started again with the recovery key.
        "joined" if d["again"] == true => {
            refresh(app);
            app.refresh();
            notify(app, t("account.back_again"), "");
        }
        "joined" => joined(app, d["waiting"] == true),
        "added" => {
            // Every device added elsewhere is said out loud, so one nobody expected is noticed.
            if d["here"] != true && id != app.core.client.device_id() {
                notify(app, &tf("account.added_elsewhere", &[&name]), "");
            }
            refresh(app);
        }
        "removed" => {
            answered(app, &format!("left {id}"));
            let me = id == app.core.client.device_id();
            if me {
                notify(app, t("account.removed"), "");
            } else {
                app.device_removed(&id);
            }
            refresh(app);
            if !me && d["left"] == true {
                notify(app, &tf("account.left", &[&name]), "");
                for b in choices(&d["brought"]) {
                    if with(app, |a| a.status.members.iter().any(|m| m.id == b.id && !m.this)) {
                        ask(app, Ask::Left { key: format!("left {}", b.id), name: name.clone(), id: b.id, added: b.name });
                    }
                }
            }
        }
        "same_id" => {
            refresh(app);
            let news = match d["byName"].as_str() {
                Some(by) => tf("account.second.news", &[&name, by]),
                None => tf("account.second.news_unknown", &[&name]),
            };
            notify(app, &news, "");
        }
        "restarted" => {
            let by = d["by"].as_str().unwrap_or_default();
            if by != app.core.client.device_id() {
                refresh(app);
                let who = with(app, |a| a.status.members.iter().find(|m| m.id == by).map(|m| m.name.clone())).unwrap_or_else(|| t("account.one_of_yours").into());
                notify(app, &tf("account.restarted", &[&who]), "");
                with(app, |a| a.restarted = Some(who));
                refresh(app);
            }
        }
        "box_lost" => box_lost(app, d["why"].as_str().unwrap_or_default().to_string()),
        "own" | "settings" => {
            take_own(app);
            share_own(app);
        }
        "conflict" => {
            with(app, |a| {
                if d["error"] == "newer" {
                    a.trouble = words("newer").into();
                } else {
                    a.conflict = true;
                }
            });
            refresh(app);
        }
        "reset" => {
            refresh(app);
            notify(app, t("account.reset"), "");
        }
        _ => {}
    }
}

fn joined(app: &Rc<App>, waiting: bool) {
    with(app, |a| {
        // Done: nothing left to cancel.
        a.joining = None;
        a.takes_own |= a.restoring && !waiting;
        a.restoring &= waiting;
    });
    if !app.pairing_open.get() {
        app.core.client.allow_pairing(Duration::ZERO);
    }
    refresh(app);
    app.refresh();
    show(app, waiting.then_some(Step::WaitForCheck));
    if !waiting {
        sync(app, false);
    }
}
