//! Lint: user-visible text must live in locales/*.json.
//!
//! Heuristics (deliberately simple; ceilings noted):
//! - HTML (`ui/*.html`): any non-whitespace text node with no `data-i18n*` ancestor is flagged,
//!   as is a literal `title`/`aria-label`/`placeholder` attribute without the matching
//!   `data-i18n-<attr>`. `<script>`, `<style>`, `<title>` and comments are ignored.
//! - JS (`ui/*.js`): a non-empty string literal assigned (`=`) to `textContent`, `innerText`,
//!   `innerHTML`, `placeholder` or `title`, or passed as the value to
//!   `setAttribute('aria-label'|'title'|'placeholder', ...)`, is flagged. `t(...)` calls pass.
//! - Rust (`src/**/*.rs`): a string literal passed directly (depth 1) to a fixed list of
//!   user-facing sinks (`SINKS`) is flagged. Literals nested in calls like `t(..)` pass; `Some(..)` is transparent. Log
//!   macros are not sinks. Add sinks when new UI-facing APIs are used.
//! - Exceptions go in tests/i18n_allowlist.txt as `path: literal`.

use std::fs;
use std::path::{Path, PathBuf};

const SINKS: &[&str] = &[
    "MenuItem::new(",
    "CheckMenuItem::new(",
    "Submenu::new(",
    ".set_text(",
    ".set_title(",
    ".set_tooltip(",
    ".set_description(",
    "MessageDialog::new(",
];

const TEXT_PROPS: &[&str] = &[
    "textContent",
    "innerText",
    "innerHTML",
    "placeholder",
    "title",
];
const TEXT_ATTRS: &[&str] = &["aria-label", "title", "placeholder"];

/// Reads a quoted literal starting at `s[0]` (a quote char); returns (contents, rest).
fn read_literal(s: &str) -> Option<(&str, &str)> {
    let q = s.chars().next().filter(|c| matches!(c, '"' | '\'' | '`'))?;
    let body = &s[1..];
    let mut esc = false;
    for (i, c) in body.char_indices() {
        if esc {
            esc = false;
        } else if c == '\\' {
            esc = true;
        } else if c == q {
            return Some((&body[..i], &body[i + 1..]));
        }
    }
    None
}

pub fn scan_js(src: &str) -> Vec<String> {
    let mut out = vec![];
    for prop in TEXT_PROPS {
        let mut rest = src;
        while let Some(i) = rest.find(prop) {
            let after = rest[i + prop.len()..].trim_start();
            rest = &rest[i + prop.len()..];
            let Some(v) = after.strip_prefix('=') else {
                continue;
            };
            if v.starts_with('=') {
                continue;
            }
            if let Some((lit, _)) = read_literal(v.trim_start()) {
                if !lit.is_empty() {
                    out.push(lit.to_string());
                }
            }
        }
    }
    let mut rest = src;
    while let Some(i) = rest.find("setAttribute(") {
        rest = &rest[i + "setAttribute(".len()..];
        let Some((name, after)) = read_literal(rest.trim_start()) else {
            continue;
        };
        if !TEXT_ATTRS.contains(&name) {
            continue;
        }
        let Some(v) = after.trim_start().strip_prefix(',') else {
            continue;
        };
        if let Some((lit, _)) = read_literal(v.trim_start()) {
            if !lit.is_empty() {
                out.push(lit.to_string());
            }
        }
    }
    out
}

fn strip_block(src: &str, open: &str, close: &str) -> String {
    let mut out = String::new();
    let mut rest = src;
    while let Some(i) = rest.find(open) {
        out.push_str(&rest[..i]);
        rest = match rest[i..].find(close) {
            Some(j) => &rest[i + j + close.len()..],
            None => "",
        };
    }
    out.push_str(rest);
    out
}

fn attr_value<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let needle = format!("{name}=");
    let mut from = 0;
    while let Some(i) = tag[from..].find(&needle) {
        let at = from + i;
        let boundary = tag[..at].chars().last().is_none_or(|c| c.is_whitespace());
        if boundary {
            return read_literal(&tag[at + needle.len()..]).map(|(v, _)| v);
        }
        from = at + needle.len();
    }
    None
}

pub fn scan_html(src: &str) -> Vec<String> {
    let mut s = strip_block(src, "<!--", "-->");
    for el in ["script", "style", "title"] {
        s = strip_block(&s, &format!("<{el}"), &format!("</{el}>"));
    }
    const VOID: &[&str] = &["meta", "link", "br", "hr", "img", "input", "!doctype"];
    let mut out = vec![];
    let mut stack: Vec<(String, bool)> = vec![];
    let mut rest = s.as_str();
    while !rest.is_empty() {
        if let Some(tag_body) = rest.strip_prefix('<') {
            let end = tag_body.find('>').unwrap_or(tag_body.len());
            let tag = &tag_body[..end];
            rest = tag_body.get(end + 1..).unwrap_or("");
            if let Some(name) = tag.strip_prefix('/') {
                let name = name.trim().to_ascii_lowercase();
                if let Some(p) = stack.iter().rposition(|(n, _)| *n == name) {
                    stack.truncate(p);
                }
                continue;
            }
            let name = tag
                .split(|c: char| c.is_whitespace() || c == '/')
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            for attr in TEXT_ATTRS {
                if let Some(v) = attr_value(tag, attr) {
                    if !v.trim().is_empty() && !tag.contains(&format!("data-i18n-{attr}")) {
                        out.push(v.to_string());
                    }
                }
            }
            if !VOID.contains(&name.as_str()) && !tag.ends_with('/') {
                stack.push((name, tag.contains("data-i18n")));
            }
        } else {
            let end = rest.find('<').unwrap_or(rest.len());
            let text = rest[..end].trim();
            if !text.is_empty() && !stack.iter().any(|(_, i18n)| *i18n) {
                out.push(text.to_string());
            }
            rest = &rest[end..];
        }
    }
    out
}

pub fn scan_rust(src: &str) -> Vec<String> {
    let code: String = src
        .lines()
        .map(|l| l.split("//").next().unwrap_or(""))
        .collect::<Vec<_>>()
        .join("\n");
    let mut out = vec![];
    for sink in SINKS {
        let mut rest = code.as_str();
        while let Some(i) = rest.find(sink) {
            rest = &rest[i + sink.len()..];
            // `open` holds one flag per nested paren: true when it is a transparent `Some(`.
            let (mut open, mut cur, mut prev) = (vec![false], rest, "");
            while !open.is_empty() {
                let Some(c) = cur.chars().next() else { break };
                if c == '"' {
                    match read_literal(cur) {
                        Some((lit, r)) => {
                            if open.iter().skip(1).all(|t| *t) && !lit.is_empty() {
                                out.push(lit.to_string());
                            }
                            cur = r;
                            continue;
                        }
                        None => break,
                    }
                }
                match c {
                    '(' => open.push(prev.ends_with("Some")),
                    ')' => {
                        open.pop();
                    }
                    _ => {}
                }
                prev = &rest[..rest.len() - cur.len() + c.len_utf8()];
                cur = &cur[c.len_utf8()..];
            }
        }
    }
    out
}

fn files(dir: &Path, exts: &[&str], recursive: bool, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            if recursive {
                files(&p, exts, recursive, out);
            }
        } else if p
            .extension()
            .and_then(|x| x.to_str())
            .is_some_and(|x| exts.contains(&x))
        {
            out.push(p);
        }
    }
}

fn allowlist(root: &Path) -> Vec<(String, String)> {
    fs::read_to_string(root.join("tests/i18n_allowlist.txt"))
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| l.split_once(": "))
        .map(|(p, lit)| (p.trim().to_string(), lit.trim().to_string()))
        .collect()
}

#[test]
fn no_hardcoded_user_visible_strings() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let allow = allowlist(root);
    let mut paths = vec![];
    files(&root.join("src"), &["rs"], true, &mut paths);
    files(&root.join("ui"), &["html", "js"], false, &mut paths);
    let mut bad = vec![];
    for p in paths {
        let rel = p
            .strip_prefix(root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let src = fs::read_to_string(&p).unwrap();
        let found = match p.extension().and_then(|x| x.to_str()) {
            Some("rs") => scan_rust(&src),
            Some("html") => scan_html(&src),
            _ => scan_js(&src),
        };
        for lit in found {
            if !allow.contains(&(rel.clone(), lit.clone())) {
                bad.push(format!("{rel}: {lit}"));
            }
        }
    }
    assert!(
        bad.is_empty(),
        "hard-coded user-visible strings (use locales/*.json):\n{}",
        bad.join("\n")
    );
}

#[test]
fn scanner_flags_bad_and_passes_good() {
    // JS
    assert_eq!(scan_js("el.textContent = 'Hello';"), ["Hello"]);
    assert_eq!(scan_js("el.title = \"Tip\""), ["Tip"]);
    assert_eq!(scan_js("b.setAttribute('aria-label', 'Close');"), ["Close"]);
    assert!(scan_js("el.textContent = i18n.t('app.title');").is_empty());
    assert!(scan_js("el.textContent = t('a');el.innerHTML = '';").is_empty());
    assert!(scan_js("if (x.title === 'a') {} b.setAttribute('data-id', 'x');").is_empty());
    // HTML
    assert_eq!(scan_html("<div><p>Hello</p></div>"), ["Hello"]);
    assert_eq!(
        scan_html("<button aria-label=\"Close\"></button>"),
        ["Close"]
    );
    assert_eq!(scan_html("<input placeholder=\"Name\">"), ["Name"]);
    assert!(scan_html("<p data-i18n=\"a\">Hello <b>x</b></p>\n").is_empty());
    assert!(scan_html("<button data-i18n-aria-label=\"a\" aria-label=\"\"></button>").is_empty());
    assert!(scan_html(
        "<title>x</title><style>a{}</style><script>var a='Hi';</script><!-- c --><br>\n"
    )
    .is_empty());
    // Rust
    assert_eq!(
        scan_rust("let m = MenuItem::new(\"Quit\", true, None);"),
        ["Quit"]
    );
    assert_eq!(scan_rust("tray.set_tooltip(Some(\"Hi\"));"), ["Hi"]);
    assert!(scan_rust("tray.set_tooltip(Some(t(&l, \"tray.tooltip\", &[])));").is_empty());
    assert!(scan_rust("tracing::info!(\"started\"); // MenuItem::new(\"x\")").is_empty());
}

#[test]
fn allowlist_parses_comments_and_entries() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("tests")).unwrap();
    fs::write(
        dir.path().join("tests/i18n_allowlist.txt"),
        "# c\n\nui/a.js: foo\n",
    )
    .unwrap();
    assert_eq!(
        allowlist(dir.path()),
        [("ui/a.js".to_string(), "foo".to_string())]
    );
}
