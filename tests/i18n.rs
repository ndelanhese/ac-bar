use ac_bar::i18n::{count_key, resolve, t, Locale};
use ac_bar::model::ErrorCode;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

const EN: &str = include_str!("../locales/en.json");
const PT: &str = include_str!("../locales/pt-BR.json");

fn load(s: &str) -> BTreeMap<String, String> {
    serde_json::from_str(s).expect("locale is a flat string map")
}

fn both() -> [(&'static str, BTreeMap<String, String>); 2] {
    [("en", load(EN)), ("pt-BR", load(PT))]
}

fn placeholders(s: &str) -> BTreeSet<String> {
    s.split('{')
        .skip(1)
        .filter_map(|p| p.split_once('}').map(|(n, _)| n.to_string()))
        .collect()
}

#[test]
fn embedded_locales_parse() {
    for (_, m) in both() {
        assert!(!m.is_empty());
    }
    // the runtime path must also work on every shipped locale
    assert_eq!(t(&resolve("pt-BR"), "app.quit", &[]), "Sair");
}

#[test]
fn locales_have_identical_key_sets() {
    let [(_, en), (_, pt)] = both();
    let a: BTreeSet<_> = en.keys().collect();
    let b: BTreeSet<_> = pt.keys().collect();
    assert_eq!(a, b, "keys differ: {:?}", a.symmetric_difference(&b));
}

#[test]
fn placeholders_match_between_locales() {
    let [(_, en), (_, pt)] = both();
    for (k, v) in &en {
        assert_eq!(
            placeholders(v),
            placeholders(&pt[k]),
            "placeholders differ for {k}"
        );
    }
}

#[test]
fn every_value_is_non_empty() {
    for (name, m) in both() {
        for (k, v) in m {
            assert!(!v.trim().is_empty(), "{name}: {k} is empty");
        }
    }
}

#[test]
fn error_keys_cover_every_error_code() {
    // exhaustive match: adding a variant breaks compilation here until listed
    let all = |c: ErrorCode| match c {
        ErrorCode::Unreachable
        | ErrorCode::Auth
        | ErrorCode::Remote
        | ErrorCode::SetupNeeded
        | ErrorCode::Io
        | ErrorCode::Invalid => c,
    };
    let variants = [
        ErrorCode::Unreachable,
        ErrorCode::Auth,
        ErrorCode::Remote,
        ErrorCode::SetupNeeded,
        ErrorCode::Io,
        ErrorCode::Invalid,
    ]
    .map(all);
    for c in variants {
        let name = match serde_json::to_value(c).unwrap() {
            Value::String(s) => s,
            v => panic!("unexpected {v}"),
        };
        for (loc, m) in both() {
            assert!(
                m.contains_key(&format!("error.{name}")),
                "{loc} lacks error.{name}"
            );
        }
    }
}

#[test]
fn resolve_falls_back() {
    // [RF 5]
    assert_eq!(resolve("pt-PT").tag(), "pt-BR");
    assert_eq!(resolve("pt_BR").tag(), "pt-BR");
    assert_eq!(resolve("pt-br").tag(), "pt-BR");
    assert_eq!(resolve("fr-FR").tag(), "en");
    assert_eq!(resolve("").tag(), "en");
    assert_eq!(resolve("EN-us").tag(), "en");
}

#[test]
fn missing_key_falls_back_to_en_then_key() {
    // [RF 5]
    let pt: Locale = resolve("pt-BR");
    assert_eq!(t(&pt, "no.such.key", &[]), "no.such.key");
    assert_eq!(t(&resolve("en"), "no.such.key", &[]), "no.such.key");
}

#[test]
fn t_substitutes_params() {
    assert_eq!(
        t(
            &resolve("en"),
            "tray.tooltip_other",
            &[("count", "2"), ("total", "3")]
        ),
        "2 of 3 on"
    );
    assert_eq!(
        t(
            &resolve("pt-BR"),
            "tray.tooltip_other",
            &[("count", "2"), ("total", "3")]
        ),
        "2 de 3 ligados"
    );
}

#[test]
fn param_values_are_emitted_literally() {
    let out = t(
        &resolve("en"),
        "tray.tooltip_other",
        &[("count", "{total}"), ("total", "3")],
    );
    assert_eq!(out, "{total} of 3 on");
    let out = t(
        &resolve("en"),
        "tray.tooltip_other",
        &[("total", "3"), ("count", "{total}")],
    );
    assert_eq!(out, "{total} of 3 on");
}

#[test]
fn tray_tooltip_has_singular_form_in_every_locale() {
    let p = [("count", "1"), ("total", "3")];
    assert_eq!(t(&resolve("en"), "tray.tooltip_one", &p), "1 of 3 on");
    assert_eq!(
        t(&resolve("pt-BR"), "tray.tooltip_one", &p),
        "1 de 3 ligado"
    );
    for (name, m) in both() {
        assert!(
            m.contains_key("tray.tooltip_one"),
            "{name} lacks tray.tooltip_one"
        );
    }
}

#[test]
fn setup_detail_tokens_have_messages() {
    for token in ac_bar::setup::DETAIL_TOKENS {
        for (loc, m) in both() {
            assert!(
                m.contains_key(&format!("error.detail.{token}")),
                "{loc} lacks error.detail.{token}"
            );
        }
    }
}

#[test]
fn tuya_regions_have_labels() {
    for (id, url) in ac_bar::config::TUYA_REGIONS {
        assert!(url.starts_with("https://openapi"), "{url}");
        for (loc, m) in both() {
            assert!(
                m.contains_key(&format!("setup.region.{id}")),
                "{loc} lacks setup.region.{id}"
            );
        }
    }
}

#[test]
fn every_locale_file_matches_en_and_is_registered() {
    // A new locales/<tag>.json is checked even before it is added to src/i18n.rs.
    let en = load(EN);
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("locales");
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let tag = path.file_stem().unwrap().to_str().unwrap().to_string();
        let m = load(&std::fs::read_to_string(&path).unwrap());
        let a: BTreeSet<_> = en.keys().collect();
        let b: BTreeSet<_> = m.keys().collect();
        assert_eq!(a, b, "{tag}: keys differ: {:?}", a.symmetric_difference(&b));
        for (k, v) in &en {
            assert_eq!(
                placeholders(v),
                placeholders(&m[k]),
                "{tag}: placeholders differ for {k}"
            );
            assert!(!m[k].trim().is_empty(), "{tag}: {k} is empty");
        }
        assert_eq!(
            resolve(&tag).tag(),
            tag,
            "{tag} is not registered in src/i18n.rs LOCALES"
        );
    }
}

#[test]
fn secret_unknown_key_in_every_locale() {
    // Neutral wording for a secret whose Keychain state could not be read.
    for (loc, m) in both() {
        for key in ["setup.secret.unknown", "setup.secret.unknown_short"] {
            let v = m.get(key).unwrap_or_else(|| panic!("{loc} lacks {key}"));
            assert!(!v.trim().is_empty());
            assert_ne!(
                Some(v),
                m.get("setup.secret.saved"),
                "{loc}: unknown must not claim saved"
            );
        }
    }
}

#[test]
fn rf6_every_hint_token_has_locale_key() {
    // [RF 6] Every network failure token the drivers emit has VPN-aware hint copy in both locales.
    for token in ac_bar::net::HINT_TOKENS {
        for (loc, m) in both() {
            assert!(
                m.contains_key(&format!("error.hint.{token}")),
                "{loc} lacks error.hint.{token}"
            );
        }
    }
}

#[test]
fn rf6_ambiguous_hint_tokens_have_lan_and_cloud_variants() {
    // Tokens both drivers emit get a LAN (Midea) and a cloud (Tuya) variant; the UI falls back to
    // the neutral `error.hint.<token>` for an unknown kind.
    for token in ac_bar::net::PER_KIND_HINT_TOKENS {
        assert!(ac_bar::net::HINT_TOKENS.contains(token), "{token}");
        for (loc, m) in both() {
            for side in ["lan", "cloud"] {
                let k = format!("error.hint.{side}.{token}");
                assert!(m.contains_key(&k), "{loc} lacks {k}");
            }
        }
    }
}

/// The string items of `const <name> = [...]` in ui/logic.js.
fn js_array(name: &str) -> Vec<String> {
    let src = include_str!("../ui/logic.js");
    let start = src
        .find(&format!("const {name} = ["))
        .unwrap_or_else(|| panic!("{name} not in ui/logic.js"));
    let rest = &src[start..];
    let body = &rest[rest.find('[').unwrap() + 1..rest.find(']').unwrap()];
    body.split(',')
        .map(|s| s.trim().trim_matches('\'').trim_matches('"').to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

#[test]
fn ui_hint_token_lists_match_rust() {
    // ui/logic.js keeps its own copy of the hint token lists: they must not drift.
    assert_eq!(js_array("HINT_TOKENS"), ac_bar::net::HINT_TOKENS);
    assert_eq!(
        js_array("PER_KIND_HINT_TOKENS"),
        ac_bar::net::PER_KIND_HINT_TOKENS
    );
}

#[test]
fn tray_tooltip_and_header_summary_agree_for_zero_one_many() {
    // One rule on both sides (Rust count_key, JS summaryText): 0 -> _zero, 1 -> _one, else
    // _other. pt-BR Intl.PluralRules maps 0 to "one" ("0 de 3 ligado"), so 0 has its own key.
    let cases = [
        (0, "0 of 3 on", "0 de 3 ligados"),
        (1, "1 of 3 on", "1 de 3 ligado"),
        (2, "2 of 3 on", "2 de 3 ligados"),
    ];
    for (n, en, pt) in cases {
        let c = n.to_string();
        let p = [("count", c.as_str()), ("total", "3")];
        assert_eq!(t(&resolve("en"), &count_key("tray.tooltip", n), &p), en);
        assert_eq!(t(&resolve("pt-BR"), &count_key("tray.tooltip", n), &p), pt);
    }
    for (loc, m) in both() {
        for suffix in ["zero", "one", "other"] {
            let (tray, header) = (
                format!("tray.tooltip_{suffix}"),
                format!("app.summary_{suffix}"),
            );
            assert_eq!(
                m.get(&tray),
                m.get(&header),
                "{loc}: {tray} differs from {header}"
            );
            assert!(m.contains_key(&tray), "{loc} lacks {tray}");
        }
    }
}

#[test]
fn tuya_and_discovery_detail_tokens_have_messages() {
    let tokens = ac_bar::drivers::tuya_ir::DETAIL_TOKENS
        .iter()
        .chain(ac_bar::discovery::DETAIL_TOKENS)
        .chain(ac_bar::ipc::DETAIL_TOKENS)
        .chain(ac_bar::midea_cloud::DETAIL_TOKENS);
    for token in tokens {
        for (loc, m) in both() {
            assert!(
                m.contains_key(&format!("error.detail.{token}")),
                "{loc} lacks error.detail.{token}"
            );
        }
    }
}
