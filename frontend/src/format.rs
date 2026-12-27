//! Sizes and dates as people read them.

use chrono::{DateTime, Utc};
use leptos::prelude::window;
use wasm_bindgen::JsValue;

pub fn size(bytes: i64) -> String {
    const UNITS: [&str; 6] = ["bytes", "KB", "MB", "GB", "TB", "PB"];
    if bytes == 1 {
        return "1 byte".into();
    }
    let mut value = bytes as f64;
    let mut unit = 0;
    // 1023.95 KB would be rounded to "1024.0 KB".
    while value >= 1023.95 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    match unit {
        0 => format!("{bytes} {}", UNITS[0]),
        _ if value >= 100.0 => format!("{value:.0} {}", UNITS[unit]),
        _ => format!("{value:.1} {}", UNITS[unit]),
    }
}

pub fn count(number: i64, one: &str, many: &str) -> String {
    match number {
        1 => format!("1 {one}"),
        _ => format!("{number} {many}"),
    }
}

/// Date and time in the language and time zone of the browser.
pub fn moment(time: DateTime<Utc>) -> String {
    localized(time, &[("dateStyle", "medium"), ("timeStyle", "short")])
}

pub fn date(time: DateTime<Utc>) -> String {
    localized(time, &[("dateStyle", "medium")])
}

fn localized(time: DateTime<Utc>, style: &[(&str, &str)]) -> String {
    let options = js_sys::Object::new();
    for (key, value) in style {
        let _ = js_sys::Reflect::set(&options, &JsValue::from_str(key), &JsValue::from_str(value));
    }
    let language = window()
        .navigator()
        .language()
        .unwrap_or_else(|| "en".into());
    let date = js_sys::Date::new(&JsValue::from_f64(time.timestamp_millis() as f64));
    String::from(date.to_locale_string(&language, &options))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(size(0), "0 bytes");
        assert_eq!(size(1), "1 byte");
        assert_eq!(size(1023), "1023 bytes");
        assert_eq!(size(1024), "1.0 KB");
        assert_eq!(size(1536), "1.5 KB");
        assert_eq!(size(1024 * 1024 - 1), "1.0 MB");
        assert_eq!(size(2 * 1024 * 1024 + 137), "2.0 MB");
        assert_eq!(size(150 * 1024 * 1024 * 1024), "150 GB");
    }

    #[test]
    fn counts() {
        assert_eq!(count(0, "item", "items"), "0 items");
        assert_eq!(count(1, "item", "items"), "1 item");
        assert_eq!(count(2, "item", "items"), "2 items");
    }
}
