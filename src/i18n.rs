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
            LOCALES.iter().find(|(t, _)| {
                !lang.is_empty() && t.to_ascii_lowercase().split('-').next() == Some(lang)
            })
        });
    Locale(found.map_or(LOCALES[0].0, |(t, _)| t))
}

/// `<prefix>_zero` / `_one` / `_other`: the same rule as `summaryText` in ui/logic.js, so the
/// tray tooltip and the popover header agree (pt-BR CLDR rules put 0 in "one"; an explicit zero
/// key avoids "0 de 3 ligado"). ponytail: right for en and pt-BR; a language with more plural
/// categories needs CLDR rules here.
pub fn count_key(prefix: &str, n: usize) -> String {
    let cat = match n {
        0 => "zero",
        1 => "one",
        _ => "other",
    };
    format!("{prefix}_{cat}")
}

/// The raw embedded JSON dictionary of `locale` (sent as-is to the UI).
pub fn dict_json(locale: &Locale) -> &'static str {
    LOCALES[index(locale)].1
}

/// System language, read via `sys-locale`; unknown or unsupported -> `en`.
pub fn detect() -> Locale {
    resolve(&sys_locale::get_locale().unwrap_or_default())
}

fn lookup<'a>(dicts: &[&'a Dict], key: &str) -> Option<&'a str> {
    dicts.iter().find_map(|d| d.get(key)).map(String::as_str)
}

/// Single pass over the template: each `{name}` is replaced once; substituted text is never
/// re-scanned, unknown placeholders stay as-is.
fn substitute(template: &str, params: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        match after.find('}').map(|c| (&after[..c], c)) {
            Some((name, close)) if params.iter().any(|(n, _)| *n == name) => {
                out.push_str(
                    params
                        .iter()
                        .find(|(n, _)| *n == name)
                        .map_or("", |(_, v)| v),
                );
                rest = &after[close + 1..];
            }
            _ => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// `t` over explicit dictionaries (`all[0]` is the fallback); `t` goes through this.
fn t_in(all: &[Dict], locale_idx: usize, key: &str, params: &[(&str, &str)]) -> String {
    let template = lookup(&[&all[locale_idx], &all[0]], key).unwrap_or(key);
    substitute(template, params)
}

/// Translate `key`: locale string, else `en`, else the key itself. `{name}` placeholders
/// are replaced from `params`.
pub fn t(locale: &Locale, key: &str, params: &[(&str, &str)]) -> String {
    t_in(dicts(), index(locale), key, params)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup_prefers_locale_then_fallback() {
        let a = Dict::from([("k".to_string(), "pt".to_string())]);
        let b = Dict::from([
            ("k".to_string(), "en".to_string()),
            ("only_en".to_string(), "x".to_string()),
        ]);
        assert_eq!(lookup(&[&a, &b], "k"), Some("pt"));
        assert_eq!(lookup(&[&a, &b], "only_en"), Some("x"));
        assert_eq!(lookup(&[&a, &b], "none"), None);
    }

    fn dicts2() -> Vec<Dict> {
        let d = |kv: &[(&str, &str)]| {
            kv.iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect::<Dict>()
        };
        vec![
            d(&[
                ("both", "en {a}"),
                ("only_en", "only en"),
                ("sw", "{a}-{b}"),
            ]),
            d(&[("both", "pt {a}")]),
        ]
    }

    #[test]
    fn t_in_falls_back_to_en_then_key() {
        let all = dicts2();
        assert_eq!(t_in(&all, 1, "both", &[("a", "1")]), "pt 1");
        assert_eq!(t_in(&all, 1, "only_en", &[]), "only en");
        assert_eq!(t_in(&all, 1, "nowhere", &[]), "nowhere");
    }

    #[test]
    fn substitution_is_single_pass_and_order_independent() {
        let all = dicts2();
        let r1 = t_in(&all, 0, "sw", &[("a", "{b}"), ("b", "{a}")]);
        let r2 = t_in(&all, 0, "sw", &[("b", "{a}"), ("a", "{b}")]);
        assert_eq!(r1, "{b}-{a}");
        assert_eq!(r1, r2);
        assert_eq!(substitute("{x} {x} {y} {", &[("x", "1")]), "1 1 {y} {");
    }
}
