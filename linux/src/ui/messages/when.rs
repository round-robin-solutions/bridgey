//! Dates as the page shows them, in the desktop's own words for days and months.

use gtk::glib;

use crate::i18n::t;

fn local(ms: i64) -> Option<glib::DateTime> {
    glib::DateTime::from_unix_local(ms / 1000).ok().filter(|_| ms > 0)
}

fn format(at: &glib::DateTime, format: &str) -> String {
    at.format(format).map(|s| s.trim().to_string()).unwrap_or_default()
}

/// Whole days back from today: 0 today, 1 yesterday; None for more than a week or a time ahead.
fn days_back(at: &glib::DateTime) -> Option<i32> {
    let now = glib::DateTime::now_local().ok()?;
    (0..7).find(|n| now.add_days(-n).is_ok_and(|d| d.ymd() == at.ymd()))
}

fn this_year(at: &glib::DateTime) -> bool {
    glib::DateTime::now_local().is_ok_and(|n| n.year() == at.year())
}

/// "15:20".
pub fn time(ms: i64) -> String {
    local(ms).map(|at| format(&at, "%H:%M")).unwrap_or_default()
}

/// For the list: "15:20", "Yesterday", "Monday", "3 Nov", "3 Nov 2025".
pub fn short(ms: i64) -> String {
    let Some(at) = local(ms) else { return String::new() };
    match days_back(&at) {
        Some(0) => format(&at, "%H:%M"),
        Some(1) => t("messages.yesterday").into(),
        Some(_) => format(&at, "%A"),
        None => format(&at, if this_year(&at) { "%e %b" } else { "%e %b %Y" }),
    }
}

/// The heading above a day's messages: "Today", "Yesterday", "Monday 3 November".
pub fn day(ms: i64) -> String {
    let Some(at) = local(ms) else { return String::new() };
    match days_back(&at) {
        Some(0) => t("messages.today").into(),
        Some(1) => t("messages.yesterday").into(),
        _ => format(&at, if this_year(&at) { "%A %e %B" } else { "%A %e %B %Y" }).replace("  ", " "),
    }
}

pub fn same_day(a: i64, b: i64) -> bool {
    match (local(a), local(b)) {
        (Some(a), Some(b)) => a.ymd() == b.ymd(),
        _ => false,
    }
}
