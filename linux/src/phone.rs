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
    /// A phone or tablet, or a device that has not said what it is.
    pub fn may_be_phone(&self) -> bool {
        !matches!(self.platform.as_deref(), Some("macos" | "windows" | "linux")) && !on(&self.remote, "agent_draft1")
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

    pub fn screen_ready(&self) -> bool {
        self.may_be_phone() && self.ready("screen_draft1")
    }
}

impl App {
    /// One command to a phone's area; the answer comes at once (`{"ok": true, ...}` or `{"ok": false, "error"}`), what
    /// the phone says later through the page's `on_phone`.
    pub fn phone(&self, area: Area, device_id: &str, command: &Value) -> Value {
        self.core.client.phone(area, device_id, command)
    }

    /// Hands a phone's answer to its page.
    pub fn on_phone(self: &Rc<Self>, area: Area, device_id: &str, what: &str, id: u64, json: &str) {
        let detail: Value = serde_json::from_str(json).unwrap_or(Value::Null);
        match area {
            Area::Sms => ui::messages::on_phone(self, device_id, what, id, &detail),
            Area::Calls => ui::calls::on_phone(self, device_id, what, id, &detail),
            Area::PhoneFiles => ui::phone_files::on_phone(self, device_id, what, id, &detail),
            Area::Screen => ui::phone_screen::on_phone(self, device_id, what, id, &detail),
            // A Mac's screen is not shown on Linux yet.
            Area::Display => {}
        }
    }
}
