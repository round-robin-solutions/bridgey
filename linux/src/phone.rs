//! What a phone offers this computer now, in one place for the pages, the device cards and the tray, and the way to ask
//! it (`App::phone`). The same rules as the Windows app (MainViewModel.cs).

use std::rc::Rc;

use bridgey_core::phone::Area;
use serde_json::Value;

use crate::app::App;
use crate::state::Device;
use crate::ui;

fn on(map: &std::collections::HashMap<String, bool>, key: &str) -> bool {
    map.get(key).copied().unwrap_or(false)
}

impl Device {
    /// Only an Android phone answers for messages, calls, contacts and its screen, or a device that has not said what it is.
    /// Computers and iPhones show the same keys because they use those features themselves. A guest has none of them.
    pub fn may_be_phone(&self) -> bool {
        matches!(self.platform.as_deref(), None | Some("" | "android")) && self.guest.is_none() && !on(&self.remote, "agent_draft1")
    }

    pub fn messages_ready(&self) -> bool {
        self.may_be_phone() && self.ready("sms_draft1")
    }

    pub fn calls_ready(&self) -> bool {
        self.may_be_phone() && (self.ready("dialer_draft1") || self.ready("calls"))
    }

    pub fn phone_files_ready(&self) -> bool {
        self.ready("files") && on(&self.remote, "files_browse_draft1")
    }

    /// It takes whole folders: phones show the first key, computers the second.
    pub fn folders_ready(&self) -> bool {
        self.ready("files") && (on(&self.remote, "folders_draft1") || on(&self.remote, "folders_receive_draft1"))
    }

    /// An iPhone or iPad shares its screen as a phone does (view only).
    pub fn screen_ready(&self) -> bool {
        (self.may_be_phone() || (self.platform.as_deref() == Some("ios") && self.guest.is_none())) && self.ready("screen_draft1")
    }
}

impl App {
    /// One command to a phone's area; the answer comes at once (`{"ok": true, ...}` or `{"ok": false, "error"}`), what
    /// the phone says later through the page's `on_phone`.
    pub fn phone(&self, area: Area, device_id: &str, command: &Value) -> Value {
        self.core.client.phone(area, device_id, command)
    }

    /// There is a copy of this phone's contacts here (rust/client/src/phonebook.rs).
    pub fn contacts_kept(&self, device_id: &str) -> bool {
        self.phone(Area::Phonebook, device_id, &serde_json::json!({"op": "state"}))["contacts"]["kept"] == true
    }

    /// Contacts and Call history: each its own switch and allowed phones, set for each device and never as a default. The
    /// library deletes a copy whose key goes off.
    pub fn apply_phonebook(&self) {
        let wanted: Vec<(String, &'static str, bool)> = {
            let (state, settings) = (self.state.borrow(), self.settings.borrow());
            let keys = |d: &Device| settings.phonebook().map(|(key, on, allowed)| (d.id.clone(), key, on && d.may_be_phone() && allowed.contains(&d.id), d.local_on(key)));
            state.devices.iter().flat_map(keys).filter(|(_, _, wanted, now)| wanted != now).map(|(id, key, wanted, _)| (id, key, wanted)).collect()
        };
        for (id, key, on) in &wanted {
            let _ = self.core.client.set_feature(Some(id), key, *on);
        }
        if !wanted.is_empty() {
            self.state.borrow_mut().load_snapshot(&self.core.client.snapshot());
        }
    }

    /// Hands a phone's answer to its page.
    pub fn on_phone(self: &Rc<Self>, area: Area, device_id: &str, what: &str, id: u64, json: &str) {
        let detail: Value = serde_json::from_str(json).unwrap_or(Value::Null);
        match area {
            Area::Sms => ui::messages::on_phone(self, device_id, what, id, &detail),
            Area::Calls => ui::calls::on_phone(self, device_id, what, id, &detail),
            Area::PhoneFiles => ui::phone_files::on_phone(self, device_id, what, id, &detail),
            Area::Screen => ui::phone_screen::on_phone(self, device_id, what, id, &detail),
            Area::Phonebook => ui::calls::on_phonebook(self, device_id, what),
            Area::Settings => self.on_settings(what, &detail),
            Area::Account => crate::account::on_event(self, device_id, what, &detail),
            // A Mac's screen is not shown on Linux yet, and this computer shares neither its own nor another's player.
            Area::Display | Area::Share | Area::Media => {}
        }
    }
}
