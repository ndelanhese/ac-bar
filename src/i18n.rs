//! Rust-side i18n. Locale files are shared with the UI and embedded at build time.

use std::collections::HashMap;
use std::sync::OnceLock;

type Dict = HashMap<String, String>;

/// Supported locales: `(tag, embedded JSON)`. The first entry is the default and fallback.
const LOCALES: [(&str, &str); 2] = [
    ("en", include_str!("../locales/en.json")),
    ("pt-BR", include_str!("../locales/pt-BR.json")),
];

/// A supported locale tag (always one of `LOCALES`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Locale(&'static str);

impl Locale {
    pub fn tag(&self) -> &'static str {
        self.0
    }
}

fn dicts() -> &'static Vec<Dict> {
    static D: OnceLock<Vec<Dict>> = OnceLock::new();
    D.get_or_init(|| {
        LOCALES
            .iter()
            .map(|(tag, json)| {
                // Unreachable in practice: tests/i18n.rs parses every embedded file.
                serde_json::from_str(json)
                    .unwrap_or_else(|e| panic!("embedded locale {tag} is malformed: {e}"))
            })
            .collect()
    })
}

fn index(l: &Locale) -> usize {
    LOCALES.iter().position(|(t, _)| *t == l.0).unwrap_or(0)
}

/// Exact tag, then language prefix (`pt-PT` -> `pt-BR`), then `en`. Case/`_` tolerant.
pub fn resolve(tag: &str) -> Locale {
    let norm = tag.trim().replace('_', "-").to_ascii_lowercase();
    let lang = norm.split('-').next().unwrap_or("");
    let found = LOCALES
        .iter()
        .find(|(t, _)| t.to_ascii_lowercase() == norm)
        .or_else(|| {
            LOCALES
                .iter()
                .find(|(t, _)| !lang.is_empty() && t.to_ascii_lowercase().split('-').next() == Some(lang))
        });
    Locale(found.map_or(LOCALES[0].0, |(t, _)| t))
}

/// System language, read via `sys-locale`; unknown or unsupported -> `en`.
pub fn detect() -> Locale {
    resolve(&sys_locale::get_locale().unwrap_or_default())
}

fn lookup<'a>(dicts: &[&'a Dict], key: &str) -> Option<&'a str> {
    dicts.iter().find_map(|d| d.get(key)).map(String::as_str)
}

/// Translate `key`: locale string, else `en`, else the key itself. `{name}` placeholders
/// are replaced from `params`.
pub fn t(locale: &Locale, key: &str, params: &[(&str, &str)]) -> String {
    let d = dicts();
    let mut s = lookup(&[&d[index(locale)], &d[0]], key).unwrap_or(key).to_string();
    for (name, value) in params {
        s = s.replace(&format!("{{{name}}}"), value);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup_prefers_locale_then_fallback() {
        let a = Dict::from([("k".to_string(), "pt".to_string())]);
        let b = Dict::from([("k".to_string(), "en".to_string()), ("only_en".to_string(), "x".to_string())]);
        assert_eq!(lookup(&[&a, &b], "k"), Some("pt"));
        assert_eq!(lookup(&[&a, &b], "only_en"), Some("x"));
        assert_eq!(lookup(&[&a, &b], "none"), None);
    }
}
