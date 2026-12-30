//! Dragging the phone's files out of the window. Nothing is downloaded when the drag begins: the app under the pointer
//! asks for the files (a file manager does so once it is over a folder of its own), and only then do they come, into a
//! folder of the cache that app copies them from. The drop waits until they are here; Transfers shows how far they are.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, gio, glib};

use super::View;
use crate::model::phone_files::{Item, JobState};
use crate::paths;

const URI_LIST: &str = "text/uri-list";

thread_local! {
    static COUNT: Cell<u32> = const { Cell::new(0) };
}

fn folder() -> PathBuf {
    paths::cache_dir().join("drag")
}

/// Removes what earlier runs left. This run's folders have names of their own.
pub(super) fn clean_up() {
    let old: Vec<PathBuf> = std::fs::read_dir(folder()).map(|d| d.flatten().map(|e| e.path()).collect()).unwrap_or_default();
    if !old.is_empty() {
        std::thread::spawn(move || {
            for path in old {
                let _ = std::fs::remove_dir_all(path);
            }
        });
    }
}

/// The files of one drag, fetched once however often they are asked for.
pub(super) struct Fetch {
    view: Rc<View>,
    items: Vec<Rc<Item>>,
    started: Cell<bool>,
    waiting: RefCell<HashSet<u64>>,
    saved: RefCell<Vec<PathBuf>>,
    waiters: RefCell<Vec<async_channel::Sender<()>>>,
}

impl Fetch {
    async fn files(self: Rc<Self>) -> Vec<PathBuf> {
        if !self.started.replace(true) {
            self.start();
        }
        if !self.waiting.borrow().is_empty() {
            let (tx, rx) = async_channel::bounded(1);
            self.waiters.borrow_mut().push(tx);
            let _ = rx.recv().await;
        }
        self.saved.borrow().clone()
    }

    fn start(self: &Rc<Self>) {
        let n = COUNT.with(|c| c.replace(c.get() + 1));
        let into = folder().join(format!("{}-{n}", std::process::id()));
        if std::fs::create_dir_all(&into).is_err() {
            return;
        }
        for key in self.view.download_for_drag(&self.items, into) {
            // One that could not even start has ended already.
            let running = self.view.jobs.borrow().get(key).is_some_and(|j| j.active());
            if running {
                self.waiting.borrow_mut().insert(key);
                self.view.drags.borrow_mut().insert(key, self.clone());
            }
        }
    }

    /// One of its downloads ended.
    pub(super) fn ended(&self, key: u64, state: JobState, saved: Vec<PathBuf>) {
        if matches!(state, JobState::Done | JobState::Partial) {
            self.saved.borrow_mut().extend(saved);
        }
        self.waiting.borrow_mut().remove(&key);
        if self.waiting.borrow().is_empty() {
            for waiter in self.waiters.borrow_mut().drain(..) {
                let _ = waiter.try_send(());
            }
        }
    }

    fn cancel(&self) {
        let keys: Vec<u64> = self.waiting.borrow().iter().copied().collect();
        for key in keys {
            self.view.cancel_job(key);
        }
    }
}

mod imp {
    use std::future::Future;
    use std::pin::Pin;

    use super::*;

    #[derive(Default)]
    pub struct PhoneDrag {
        pub(in crate::ui::phone_files) fetch: RefCell<Option<Rc<Fetch>>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for PhoneDrag {
        const NAME: &'static str = "BridgeyPhoneDrag";
        type Type = super::PhoneDrag;
        type ParentType = gdk::ContentProvider;
    }

    impl ObjectImpl for PhoneDrag {}

    impl ContentProviderImpl for PhoneDrag {
        fn formats(&self) -> gdk::ContentFormats {
            gdk::ContentFormats::new(&[URI_LIST])
        }

        fn write_mime_type_future(&self, _mime_type: &str, stream: &gio::OutputStream, priority: glib::Priority) -> Pin<Box<dyn Future<Output = Result<(), glib::Error>> + 'static>> {
            let (fetch, stream) = (self.fetch.borrow().clone(), stream.clone());
            Box::pin(async move {
                let files = match fetch {
                    Some(f) => f.files().await,
                    None => vec![],
                };
                if files.is_empty() {
                    return Err(glib::Error::new(gio::IOErrorEnum::Cancelled, "nothing was downloaded"));
                }
                let list: String = files.iter().map(|f| format!("{}\r\n", gio::File::for_path(f).uri())).collect();
                stream.write_all_future(list.into_bytes(), priority).await.map(|_| ()).map_err(|(_, e)| e)
            })
        }
    }
}

glib::wrapper! {
    pub struct PhoneDrag(ObjectSubclass<imp::PhoneDrag>) @extends gdk::ContentProvider;
}

pub(super) fn provider(view: &Rc<View>, items: Vec<Rc<Item>>) -> Option<gdk::ContentProvider> {
    if items.is_empty() {
        return None;
    }
    let provider: PhoneDrag = glib::Object::new();
    let fetch = Fetch { view: view.clone(), items, started: Cell::default(), waiting: RefCell::default(), saved: RefCell::default(), waiters: RefCell::default() };
    *provider.imp().fetch.borrow_mut() = Some(Rc::new(fetch));
    Some(provider.upcast())
}

pub(super) fn cancel(provider: &gdk::ContentProvider) {
    let fetch = provider.downcast_ref::<PhoneDrag>().and_then(|p| p.imp().fetch.borrow().clone());
    if let Some(fetch) = fetch {
        fetch.cancel();
    }
}
