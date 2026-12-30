//! Downloads, uploads and whole folders: starting them in turn, following the phone's `download` and `upload` events,
//! and drawing them below the listing and in Activity. A name already in a folder is numbered by whichever side saves
//! the file, so nothing is overwritten.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use adw::prelude::*;
use bridgey_core::phone::Area;
use gtk::glib;
use serde_json::{json, Value};

use super::{name_widget, View};
use crate::app::App;
use crate::i18n::{t, tf};
use crate::model::phone_files::{Item, Job, JobKind, JobState, Page, MAX_DOWNLOAD};
use crate::platform;
use crate::state::Direction;
use crate::ui::widgets::{self, icon_button, text_button};

/// Finished transfers kept below the listing.
const FINISHED: usize = 20;

pub(super) struct JobRow {
    root: gtk::Box,
    title: gtk::Label,
    detail: gtk::Label,
    bar: gtk::ProgressBar,
    retry: gtk::Button,
    cancel: gtk::Button,
    show: gtk::Button,
    clear: gtk::Button,
}

/// A whole folder from this computer to a device, from Send folder, a drop, the file manager or the command line.
pub fn send_folder(app: &Rc<App>, device: &str, path: &Path) {
    let Some(v) = super::view(app) else { return };
    // The folder itself rather than a link to it, which is never followed.
    let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let Some(text) = path.to_str() else {
        app.toast(t("phone_files.folder.unreadable"));
        return;
    };
    let title = path.file_name().map_or_else(|| text.to_string(), |n| n.to_string_lossy().into_owned());
    let key = v.start(device, JobKind::SendFolder, title, json!({"op": "send_folder", "path": text}), true);
    let refused = v.jobs.borrow().get(key).filter(|j| j.state == JobState::Failed).map(|j| j.detail.clone());
    if let Some(why) = refused {
        app.toast(&why);
    }
    v.tidy();
}

/// Cancel on a transfer's row in Activity.
pub fn cancel(app: &Rc<App>, key: u64) {
    if let Some(v) = super::view(app) {
        v.cancel_job(key);
    }
}

/// Try again on a folder or files that were cut off.
pub fn retry(app: &Rc<App>, key: u64) {
    if let Some(v) = super::view(app) {
        v.retry_job(key);
    }
}

impl View {
    pub(super) fn download_items(self: &Rc<Self>, items: &[Rc<Item>], folder: Option<PathBuf>) {
        self.download(items, folder, true);
    }

    pub(super) fn download_for_drag(self: &Rc<Self>, items: &[Rc<Item>], folder: PathBuf) -> Vec<u64> {
        self.download(items, Some(folder), false)
    }

    fn download(self: &Rc<Self>, items: &[Rc<Item>], folder: Option<PathBuf>, listed: bool) -> Vec<u64> {
        let Some(device) = self.device_id() else { return vec![] };
        let folder = match folder.map(|f| f.to_str().map(str::to_string).ok_or(())).transpose() {
            Ok(f) => f,
            Err(()) => {
                self.say(t("phone_files.folder.unreadable"));
                return vec![];
            }
        };
        let items: Vec<&Rc<Item>> = items.iter().filter(|i| i.reference.is_some()).collect();
        let mut keys = Vec::new();
        for part in items.chunks(MAX_DOWNLOAD) {
            let title = if part.len() == 1 { part[0].name.clone() } else { tf("phone_files.items", &[&part.len().to_string()]) };
            let refs: Vec<&Option<Value>> = part.iter().map(|i| &i.reference).collect();
            let mut command = json!({"op": "download", "items": refs});
            if let Some(f) = &folder {
                command["folder"] = json!(f);
            }
            keys.push(self.start(&device, JobKind::Download, title, command, listed));
        }
        keys
    }

    /// Files from this computer into the folder `page` is in.
    pub(super) fn upload(self: &Rc<Self>, page: &Page, files: Vec<PathBuf>) {
        let (Some(device), Some((place, _))) = (self.device_id(), &page.place) else { return };
        let list: Vec<Value> = files
            .iter()
            .filter_map(|f| {
                // The phone composes names as the Mac does (NFC).
                let name = glib::normalize(f.file_name()?.to_str()?, glib::NormalizeMode::DefaultCompose);
                Some(json!({"path": f.to_str()?, "name": name.as_str()}))
            })
            .collect();
        if list.len() < files.len() {
            self.say(t("phone_files.upload.unreadable"));
        }
        let title = match list.as_slice() {
            [] => return,
            [one] => one["name"].as_str().unwrap_or("").to_string(),
            many => tf("phone_files.items", &[&many.len().to_string()]),
        };
        self.start(&device, JobKind::Upload, title, json!({"op": "upload", "placeId": place, "path": page.path, "files": list}), true);
    }

    fn start(self: &Rc<Self>, device: &str, kind: JobKind, title: String, command: Value, listed: bool) -> u64 {
        let key = self.jobs.borrow_mut().add(device, kind, title, command);
        if listed {
            self.list_in_activity(key);
        }
        self.changed(key);
        self.start_waiting();
        key
    }

    fn list_in_activity(&self, key: u64) {
        let Some(job) = self.jobs.borrow().get(key).cloned() else { return };
        let mut st = self.app.state.borrow_mut();
        let name = st.name_of(&job.device);
        let (direction, title) = match job.kind {
            JobKind::Download if job.pushed => (Direction::Received, tf("phone_files.activity.folder_from", &[&name])),
            JobKind::Download => (Direction::Received, tf("phone_files.activity.download", &[&name])),
            JobKind::Upload => (Direction::Sent, tf("phone_files.activity.upload", &[&name])),
            JobKind::SendFolder => (Direction::Sent, tf("phone_files.activity.folder_to", &[&name])),
        };
        let row = st.add_activity(direction, title, job.title, job.short);
        self.rows.borrow_mut().insert(key, row);
    }

    /// Starts every job whose turn it is.
    fn start_waiting(self: &Rc<Self>) {
        loop {
            let next = {
                let jobs = self.jobs.borrow();
                jobs.startable().and_then(|k| jobs.get(k)).cloned()
            };
            let Some(job) = next else { return };
            let answer = self.app.phone(Area::PhoneFiles, &job.device, &job.command);
            match answer[if job.download() { "requestId" } else { "uploadId" }].as_str() {
                Some(id) => self.jobs.borrow_mut().started(job.key, id),
                None => {
                    let name = self.app.state.borrow().name_of(&job.device);
                    if let Some(j) = self.jobs.borrow_mut().get_mut(job.key) {
                        j.fail(answer["error"].as_str().unwrap_or(""), &name);
                    }
                }
            }
            self.changed(job.key);
        }
    }

    pub(super) fn job_event(self: &Rc<Self>, device: &str, download: bool, d: &Value) {
        let name = self.app.state.borrow().name_of(device);
        let before = self.jobs.borrow().newest().count();
        let Some(key) = self.jobs.borrow_mut().apply(device, download, d, &name) else { return };
        if self.jobs.borrow().newest().count() > before {
            self.list_in_activity(key);
        }
        self.changed(key);
        self.start_waiting();
        self.tidy();
    }

    pub(super) fn cancel_job(self: &Rc<Self>, key: u64) {
        let Some(job) = self.jobs.borrow().get(key).filter(|j| j.active()).cloned() else { return };
        match &job.id {
            // The phone's answer to this ends the job.
            Some(id) if job.download() => {
                self.app.phone(Area::PhoneFiles, &job.device, &json!({"op": "cancel_download", "requestId": id}));
            }
            Some(id) => {
                self.app.phone(Area::PhoneFiles, &job.device, &json!({"op": "cancel_upload", "uploadId": id}));
            }
            None => {
                if let Some(j) = self.jobs.borrow_mut().get_mut(key) {
                    j.fail("cancelled", "");
                }
                self.changed(key);
            }
        }
        self.tidy();
    }

    pub(super) fn retry_job(self: &Rc<Self>, key: u64) {
        let Some(job) = self.jobs.borrow().get(key).filter(|j| j.can_retry()).cloned() else { return };
        // Away: it goes by itself when the device is back.
        self.app.phone(Area::PhoneFiles, &job.device, &json!({"op": "retry_upload", "uploadId": job.id}));
    }

    /// A job moved on or ended: its rows follow, and what waited for its end happens.
    fn changed(self: &Rc<Self>, key: u64) {
        let Some(job) = self.jobs.borrow().get(key).cloned() else { return };
        if let Some(row) = self.rows.borrow().get(&key) {
            if let Some(a) = self.app.state.borrow_mut().activity_mut(*row) {
                a.status = job.short.clone();
                a.progress = Some(job.progress).filter(|p| job.active() && p.1 > 0);
                a.job = job.active().then_some(key);
                a.job_paused = job.can_retry();
                if !job.active() && job.download() {
                    a.path = job.saved.first().cloned();
                }
            }
        }
        if !job.active() {
            self.ended(&job);
        }
        self.draw_jobs();
        self.app.queue_render();
    }

    fn ended(self: &Rc<Self>, job: &Job) {
        let fetch = self.drags.borrow_mut().remove(&job.key);
        if let Some(fetch) = fetch {
            fetch.ended(job.key, job.state, job.saved.clone());
        } else if job.download() && matches!(job.state, JobState::Done | JobState::Partial) {
            // Someone looking at Bridgey sees it here; a folder the phone sent on its own is news either way.
            let looking = self.root.is_mapped() && self.app.window().is_some_and(|w| w.is_active());
            if let Some(path) = job.saved.first().filter(|_| (job.pushed || !looking) && self.app.settings.borrow().file_notifications && self.rows.borrow().contains_key(&job.key)) {
                self.app.notifier.file(&job.title, &self.app.state.borrow().name_of(&job.device), path);
            }
        }
        // New files show in the folder they went to, if it is still on screen.
        let here = {
            let page = self.page.borrow();
            page.in_place() && page.place.as_ref().map(|p| (p.0.clone(), page.path.clone())) == job.destination
        };
        if here && self.shows(&job.device) && self.ready.get() && matches!(job.state, JobState::Done | JobState::Partial) {
            self.refresh();
        }
    }

    /// Forgets what nobody needs any more: whole folders and drags once they end (Activity and the drop have them), and
    /// the oldest finished ones past the limit.
    fn tidy(&self) {
        let gone: Vec<u64> = {
            let (jobs, rows) = (self.jobs.borrow(), self.rows.borrow());
            let finished = jobs.newest().filter(|j| !j.active());
            let mut kept = 0;
            finished
                .filter(|j| {
                    if j.kind == JobKind::SendFolder || (!rows.contains_key(&j.key) && j.state != JobState::Failed) {
                        return true;
                    }
                    kept += 1;
                    kept > FINISHED
                })
                .map(|j| j.key)
                .collect()
        };
        for key in gone {
            self.forget_job(key);
        }
        self.draw_jobs();
    }

    fn forget_job(&self, key: u64) {
        self.jobs.borrow_mut().remove(key);
        self.rows.borrow_mut().remove(&key);
    }

    // ---- Below the listing ----

    /// Rows are kept and changed in place, so Cancel stays under the pointer (and keeps the focus) while bytes move.
    fn draw_jobs(&self) {
        let jobs: Vec<Job> = self.jobs.borrow().newest().filter(|j| j.kind != JobKind::SendFolder).cloned().collect();
        let mut rows = self.job_rows.borrow_mut();
        rows.retain(|key, row| {
            let keep = jobs.iter().any(|j| j.key == *key);
            if !keep {
                self.jobs_box.remove(&row.root);
            }
            keep
        });
        for job in jobs.iter().rev() {
            let row = rows.entry(job.key).or_insert_with(|| {
                let row = self.job_row(job);
                self.jobs_box.prepend(&row.root);
                row
            });
            let title = match (job.active(), job.download()) {
                (false, _) => job.title.clone(),
                (true, true) => tf("phone_files.job.downloading", &[&job.title]),
                (true, false) => tf("phone_files.job.adding", &[&job.title]),
            };
            row.title.set_label(&title);
            name_widget(&row.root, &format!("{title}, {}", job.detail));
            row.detail.set_label(&job.detail);
            row.detail.set_tooltip_text(Some(&job.detail));
            row.bar.set_visible(job.active());
            row.bar.set_fraction(if job.progress.1 > 0 { job.progress.0 as f64 / job.progress.1 as f64 } else { 0.0 });
            row.retry.set_visible(job.can_retry());
            row.cancel.set_visible(job.active());
            row.show.set_visible(!job.active() && !job.saved.is_empty());
            row.clear.set_visible(!job.active());
        }
        self.jobs_scroll.set_visible(!jobs.is_empty());
    }

    fn job_row(&self, job: &Job) -> JobRow {
        let line = |classes: &[&str]| gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(classes.to_vec()).build();
        let (title, detail) = (line(&["heading"]), line(&["brand-dim"]));
        let text = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(2).hexpand(true).valign(gtk::Align::Center).build();
        text.append(&title);
        text.append(&detail);
        let retry = text_button(t("file.try_again"));
        let cancel = text_button(t("common.cancel"));
        let show = icon_button("folder-open-symbolic", t("file.show_in_folder"));
        let clear = icon_button("window-close-symbolic", &tf("phone_files.clear", &[&job.title]));
        let top = gtk::Box::builder().spacing(8).build();
        top.append(&text);
        for b in [&retry, &cancel, &show, &clear] {
            top.append(b);
        }
        let bar = gtk::ProgressBar::new();
        name_widget(&bar, &job.title);
        let root = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).css_classes(["card", "pf-job"]).build();
        root.set_accessible_role(gtk::AccessibleRole::Group);
        root.append(&top);
        root.append(&bar);

        let (app, key) = (self.app.clone(), job.key);
        cancel.connect_clicked(move |_| cancel_later(&app, key));
        let (app, key) = (self.app.clone(), job.key);
        retry.connect_clicked(move |_| {
            let app = app.clone();
            glib::idle_add_local_once(move || self::retry(&app, key));
        });
        let (app, key) = (self.app.clone(), job.key);
        show.connect_clicked(move |_| {
            let saved = super::view(&app).and_then(|v| v.jobs.borrow().get(key).and_then(|j| j.saved.first().cloned()));
            if let Some(path) = saved {
                if path.exists() {
                    platform::launch::show_in_folder(&path);
                } else if let Some(folder) = path.parent() {
                    platform::launch::open_file(folder);
                }
            }
        });
        let (app, key) = (self.app.clone(), job.key);
        clear.connect_clicked(move |_| {
            let app = app.clone();
            glib::idle_add_local_once(move || {
                if let Some(v) = super::view(&app) {
                    v.forget_job(key);
                    v.draw_jobs();
                }
            });
        });
        widgets::arrive(&root);
        JobRow { root, title, detail, bar, retry, cancel, show, clear }
    }
}

/// Not from inside the button's own click, because its row may go.
fn cancel_later(app: &Rc<App>, key: u64) {
    let app = app.clone();
    glib::idle_add_local_once(move || cancel(&app, key));
}
