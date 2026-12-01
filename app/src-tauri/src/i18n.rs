//! Server-side texts in the chosen language (port of lib/i18n.rb). Russian is the source; English comes from
//! assets/en_text.json (exported from the Ruby app). t("Текст {n}", &[("n", "5")]).
use serde_json::{Map, Value};
use std::sync::{LazyLock, RwLock};

static EN: LazyLock<Map<String, Value>> =
    LazyLock::new(|| serde_json::from_str::<Value>(include_str!("../assets/en_text.json")).ok().and_then(|v| v.as_object().cloned()).unwrap_or_default());
static LANG: RwLock<&'static str> = RwLock::new("ru");

pub fn set_language(l: &str) {
    *LANG.write().unwrap() = if l == "en" { "en" } else { "ru" };
}

pub fn language() -> &'static str {
    *LANG.read().unwrap()
}

pub fn t(key: &str, params: &[(&str, String)]) -> String {
    let base = if language() == "en" { EN.get(key).and_then(|v| v.as_str()).unwrap_or(key) } else { key };
    let mut s = base.to_string();
    for (k, v) in params {
        s = s.replace(&format!("{{{k}}}"), v);
    }
    s
}

/// t without parameters
pub fn t0(key: &str) -> String {
    t(key, &[])
}

#[macro_export]
macro_rules! tr {
    ($key:expr) => { $crate::i18n::t0($key) };
    ($key:expr, $($k:ident = $v:expr),+ $(,)?) => {
        $crate::i18n::t($key, &[$((stringify!($k), ($v).to_string())),+])
    };
}

pub fn has_en(key: &str) -> bool {
    EN.contains_key(key)
}
