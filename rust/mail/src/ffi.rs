//! The app interface: JSON commands in, JSON events out, with the same calls as the Connect core: start, command, next
//! event (a blocking poll with a timeout), stop and free, plus the provider list. Panics never cross the boundary.
//!
//! Start: `{"microsoftClientId": "..."}`; empty means no Microsoft sign-in.
//!
//! | Command `c` | Fields | |
//! | --- | --- | --- |
//! | `accounts` | `accounts`: `[{id, auth, host, port, user, secret}]` | watches exactly these; send the list without an account to pause or remove it |
//! | `test` | `test` (an ID for the answer), `account` | connects, signs in, opens the inbox, reads nothing |
//! | `signin` | `signin` (an ID) | starts Microsoft's device sign-in |
//! | `signin.cancel` | `signin` | |
//! | `retry` | `id` | tries an account again now |
//! | `network` | | the computer woke or the network changed |
//!
//! | Event `e` | Fields |
//! | --- | --- |
//! | `status` | `id`, `state`: `connecting`, `connected` or a [`crate::Failure`] word |
//! | `mail` | `id`, `sender`, `address`, `text` (at most 600 UTF-16 units), `at` (Unix ms) |
//! | `test` | `test`, `result`: `ok` or a failure word |
//! | `signin` | `signin`, `state`: `code` (with `url`, `code`, `expiresIn`), `done` (with `user`, `secret`) or a failure word |
//! | `secret` | `id`, `secret`: Microsoft replaced the refresh token; keep this one |

use crate::watch::{Account, Watcher};
use crate::{microsoft, Failure};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::task::JoinHandle;

struct Handle {
    watcher: Arc<Watcher>,
    signins: Mutex<HashMap<String, JoinHandle<()>>>,
    events: Mutex<mpsc::Receiver<String>>,
}

fn runtime() -> &'static tokio::runtime::Runtime {
    static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| tokio::runtime::Builder::new_multi_thread().worker_threads(1).thread_name("bridgey-mail").enable_all().build().expect("runtime"))
}

fn handles() -> &'static Mutex<HashMap<u64, Arc<Handle>>> {
    static HANDLES: OnceLock<Mutex<HashMap<u64, Arc<Handle>>>> = OnceLock::new();
    HANDLES.get_or_init(|| Mutex::new(HashMap::new()))
}

static NEXT: AtomicU64 = AtomicU64::new(1);

fn ok() -> String {
    json!({"ok": true}).to_string()
}

fn error(message: &str) -> String {
    json!({"ok": false, "error": message}).to_string()
}

fn guarded(f: impl FnOnce() -> String) -> String {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or_else(|_| error("internal error"))
}

/// `[{id, name, host, port, auth, helpUrl, stripSpaces}]`, in the order to offer them.
pub fn providers() -> String {
    serde_json::to_string(crate::providers::PROVIDERS).unwrap_or_else(|_| "[]".into())
}

/// `{"ok":true,"handle":N}` or `{"ok":false,"error":...}`.
pub fn start(config: &str) -> String {
    guarded(|| {
        let Ok(config) = serde_json::from_str::<Value>(config) else { return error("config") };
        let client_id = config.get("microsoftClientId").and_then(Value::as_str).unwrap_or("");
        let (tx, rx) = mpsc::channel::<String>();
        let tx = Mutex::new(tx);
        let watcher = Watcher::new(client_id, Arc::new(move |event: Value| {
            let _ = tx.lock().unwrap().send(event.to_string());
        }));
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        handles().lock().unwrap().insert(id, Arc::new(Handle { watcher, signins: Mutex::new(HashMap::new()), events: Mutex::new(rx) }));
        json!({"ok": true, "handle": id}).to_string()
    })
}

fn handle(id: u64) -> Option<Arc<Handle>> {
    handles().lock().unwrap().get(&id).cloned()
}

/// Errors name the field, never its value: a command can hold a password.
pub fn command(id: u64, text: &str) -> String {
    guarded(|| {
        let Some(h) = handle(id) else { return error("not running") };
        let Ok(command) = serde_json::from_str::<Value>(text) else { return error("not JSON") };
        let field = |key: &str| command.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
        let _runtime = runtime().enter();
        match field("c").as_str() {
            "accounts" => {
                let Ok(accounts) = serde_json::from_value::<Vec<Account>>(command.get("accounts").cloned().unwrap_or(Value::Null)) else { return error("accounts") };
                h.watcher.set_accounts(accounts);
                ok()
            }
            "test" => {
                let Ok(account) = serde_json::from_value::<Account>(command.get("account").cloned().unwrap_or(Value::Null)) else { return error("account") };
                let (watcher, test) = (h.watcher.clone(), field("test"));
                tokio::spawn(async move {
                    let result = watcher.test(&account).await.map(|_| "ok").unwrap_or_else(Failure::word);
                    (watcher.emit)(json!({"e": "test", "test": test, "result": result}));
                });
                ok()
            }
            "signin" => {
                if h.watcher.client_id.is_empty() {
                    return error("no Microsoft client ID in this build");
                }
                let signin = field("signin");
                let task = tokio::spawn(sign_in(h.watcher.clone(), signin.clone()));
                if let Some(old) = h.signins.lock().unwrap().insert(signin, task) {
                    old.abort();
                }
                ok()
            }
            "signin.cancel" => {
                if let Some(task) = h.signins.lock().unwrap().remove(&field("signin")) {
                    task.abort();
                }
                ok()
            }
            "retry" => {
                h.watcher.retry(&field("id"));
                ok()
            }
            "network" => {
                h.watcher.network_changed();
                ok()
            }
            _ => error("unknown command"),
        }
    })
}

async fn sign_in(watcher: Arc<Watcher>, id: String) {
    let failed = |failure: Failure| json!({"e": "signin", "signin": id, "state": failure.word()});
    let code = match microsoft::begin(&watcher.tls, &watcher.client_id).await {
        Ok(code) => code,
        Err(failure) => return (watcher.emit)(failed(failure)),
    };
    (watcher.emit)(json!({"e": "signin", "signin": id, "state": "code", "url": code.url, "code": code.code, "expiresIn": code.expires.as_secs()}));
    (watcher.emit)(match microsoft::finish(&watcher.tls, &watcher.client_id, &code).await {
        Ok(signed) => json!({"e": "signin", "signin": id, "state": "done", "user": signed.user, "secret": signed.refresh_token.as_str()}),
        Err(failure) => failed(failure),
    });
}

/// The next event, or `None` after `timeout_ms` without one.
pub fn next_event(id: u64, timeout_ms: u32) -> Option<String> {
    let h = handle(id)?;
    let events = h.events.lock().ok()?;
    events.recv_timeout(Duration::from_millis(u64::from(timeout_ms))).ok()
}

pub fn stop(id: u64) {
    let handle = handles().lock().unwrap().remove(&id);
    if let Some(h) = handle {
        h.watcher.stop();
        for (_, task) in h.signins.lock().unwrap().drain() {
            task.abort();
        }
    }
}

mod c_abi {
    use std::ffi::{c_char, CStr, CString};

    fn take(ptr: *const c_char) -> String {
        if ptr.is_null() {
            return String::new();
        }
        // SAFETY: the caller passes a NUL-terminated UTF-8 string that outlives the call.
        unsafe { CStr::from_ptr(ptr) }.to_string_lossy().into_owned()
    }

    fn give(text: String) -> *mut c_char {
        CString::new(text).map(CString::into_raw).unwrap_or(std::ptr::null_mut())
    }

    #[no_mangle]
    pub extern "C" fn bridgey_mail_providers() -> *mut c_char {
        give(super::providers())
    }

    #[no_mangle]
    pub extern "C" fn bridgey_mail_start(config: *const c_char) -> *mut c_char {
        give(super::start(&take(config)))
    }

    #[no_mangle]
    pub extern "C" fn bridgey_mail_command(handle: u64, json: *const c_char) -> *mut c_char {
        give(super::command(handle, &take(json)))
    }

    #[no_mangle]
    pub extern "C" fn bridgey_mail_next_event(handle: u64, timeout_ms: u32) -> *mut c_char {
        std::panic::catch_unwind(|| super::next_event(handle, timeout_ms)).ok().flatten().map(give).unwrap_or(std::ptr::null_mut())
    }

    #[no_mangle]
    pub extern "C" fn bridgey_mail_stop(handle: u64) {
        let _ = std::panic::catch_unwind(|| super::stop(handle));
    }

    /// Frees a string returned by this library.
    #[no_mangle]
    pub extern "C" fn bridgey_mail_free(text: *mut c_char) {
        if !text.is_null() {
            // SAFETY: `text` came from CString::into_raw in this library and is freed once.
            drop(unsafe { CString::from_raw(text) });
        }
    }
}
