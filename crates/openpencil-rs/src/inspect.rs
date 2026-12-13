//! Read-only analysis commands: node, find, fonts, analyze, lint, diff.

use crate::doc::{f, fmt_guid, Tree};
use fig_kiwi::V;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write;

pub fn to_json(v: &V, out: &mut String, level: usize, pretty: bool) {
    let nl = |out: &mut String, l: usize| {
        if pretty {
            out.push('\n');
            out.push_str(&"  ".repeat(l));
        }
    };
    match v {
        V::Bool(b) => out.push_str(&b.to_string()),
        V::N(n) => {
            if n.fract() == 0.0 && n.abs() < 1e15 {
                let _ = write!(out, "{}", *n as i64);
            } else {
                let _ = write!(out, "{}", (*n * 1e4).round() / 1e4);
            }
        }
        V::S(s) => {
            out.push('"');
            for c in s.chars() {
                match c {
                    '"' => out.push_str("\\\""),
                    '\\' => out.push_str("\\\\"),
                    '\n' => out.push_str("\\n"),
                    c if (c as u32) < 0x20 => {
                        let _ = write!(out, "\\u{:04x}", c as u32);
                    }
                    c => out.push(c),
                }
            }
            out.push('"');
        }
        V::Bytes(b) => {
            let _ = write!(out, "\"<{} bytes>\"", b.len());
        }
        V::A(a) => {
            if a.is_empty() {
                out.push_str("[]");
                return;
            }
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                nl(out, level + 1);
                to_json(x, out, level + 1, pretty);
            }
            nl(out, level);
            out.push(']');
        }
        V::O(o) => {
            if o.is_empty() {
                out.push_str("{}");
                return;
            }
            out.push('{');
            for (i, (k, x)) in o.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                nl(out, level + 1);
                let _ = write!(out, "\"{k}\":{}", if pretty { " " } else { "" });
                to_json(x, out, level + 1, pretty);
            }
            nl(out, level);
            out.push('}');
        }
    }
}

/// Path of a node: `Page / Frame / Child`.
pub fn path_of(t: &Tree, parents: &HashMap<usize, usize>, mut i: usize) -> String {
    let mut parts = vec![t.name(i).to_string()];
    while let Some(&p) = parents.get(&i) {
        if t.ty(p) == "DOCUMENT" {
            break;
        }
        parts.push(t.name(p).to_string());
        i = p;
    }
    parts.reverse();
    parts.join(" / ")
}

pub fn parent_map(t: &Tree) -> HashMap<usize, usize> {
    let mut m = HashMap::new();
    for (i, n) in t.nodes.iter().enumerate() {
        for &c in &n.children {
            m.insert(c, i);
        }
    }
    m
}

pub fn find(t: &Tree, name: Option<&str>, ty: Option<&str>, page: Option<&str>, text: Option<&str>) -> Vec<usize> {
    let roots: Vec<usize> = match page {
        Some(p) => t.find_page(p).into_iter().collect(),
        None => t.pages(),
    };
    let mut out = Vec::new();
    fn walk(t: &Tree, i: usize, name: Option<&str>, ty: Option<&str>, text: Option<&str>, out: &mut Vec<usize>) {
        let ok_name = name.map(|n| t.name(i).to_lowercase().contains(&n.to_lowercase())).unwrap_or(true);
        let ok_ty = ty.map(|x| t.ty(i).eq_ignore_ascii_case(x)).unwrap_or(true);
        let ok_text = text
            .map(|x| t.nodes[i].v.get("textData").and_then(|d| d.get("characters")).and_then(V::str).map(|c| c.to_lowercase().contains(&x.to_lowercase())).unwrap_or(false))
            .unwrap_or(true);
        if ok_name && ok_ty && ok_text && t.ty(i) != "CANVAS" {
            out.push(i);
        }
        for &c in &t.nodes[i].children {
            walk(t, c, name, ty, text, out);
        }
    }
    for r in roots {
        walk(t, r, name, ty, text, &mut out);
    }
    out
}

fn hex_of(c: &V) -> String {
    let g = |k: &str| (f(c, k).unwrap_or(0.0) * 255.0).round().clamp(0.0, 255.0) as u8;
    format!("#{:02x}{:02x}{:02x}", g("r"), g("g"), g("b"))
}

fn solid_colors(v: &V, key: &str) -> Vec<String> {
    v.get(key)
        .map(|a| a.arr())
        .unwrap_or(&[])
        .iter()
        .filter(|p| p.get("type").and_then(V::str) == Some("SOLID") && !matches!(p.get("visible"), Some(V::Bool(false))))
        .filter_map(|p| p.get("color").map(hex_of))
        .collect()
}

pub struct Analysis {
    pub fills: BTreeMap<String, usize>,
    pub strokes: BTreeMap<String, usize>,
    pub text_colors: BTreeMap<String, usize>,
    pub fonts: BTreeMap<String, usize>,
    pub sizes: BTreeMap<u32, usize>,
    pub radii: BTreeMap<u32, usize>,
}

pub fn analyze(t: &Tree) -> Analysis {
    let mut a = Analysis { fills: Default::default(), strokes: Default::default(), text_colors: Default::default(), fonts: Default::default(), sizes: Default::default(), radii: Default::default() };
    for (i, n) in t.nodes.iter().enumerate() {
        let v = n.v;
        let ty = t.ty(i);
        if ty == "TEXT" {
            for c in solid_colors(v, "fillPaints") {
                *a.text_colors.entry(c).or_default() += 1;
            }
            if let Some(fo) = v.get("fontName") {
                let k = format!("{} {}", fo.get("family").and_then(V::str).unwrap_or("?"), fo.get("style").and_then(V::str).unwrap_or(""));
                *a.fonts.entry(k).or_default() += 1;
            }
            if let Some(s) = f(v, "fontSize") {
                *a.sizes.entry(s.round() as u32).or_default() += 1;
            }
        } else if ty != "CANVAS" && ty != "DOCUMENT" {
            for c in solid_colors(v, "fillPaints") {
                *a.fills.entry(c).or_default() += 1;
            }
            for c in solid_colors(v, "strokePaints") {
                *a.strokes.entry(c).or_default() += 1;
            }
            if let Some(r) = f(v, "cornerRadius").filter(|r| *r > 0.0) {
                *a.radii.entry(r.round() as u32).or_default() += 1;
            }
        }
    }
    a
}

pub fn top<K: Clone + Ord + std::fmt::Display>(m: &BTreeMap<K, usize>, n: usize) -> Vec<(K, usize)> {
    let mut v: Vec<(K, usize)> = m.iter().map(|(k, c)| (k.clone(), *c)).collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    v.truncate(n);
    v
}

pub struct Issue {
    pub rule: &'static str,
    pub node: usize,
    pub msg: String,
}

pub fn lint(t: &Tree, installed: &dyn Fn(&str) -> bool) -> Vec<Issue> {
    let mut out = Vec::new();
    let default_name = |s: &str| {
        let (head, tail) = s.rsplit_once(' ').unwrap_or((s, ""));
        matches!(head, "Frame" | "Rectangle" | "Ellipse" | "Group" | "Vector" | "Text" | "Line" | "Polygon" | "Star") && tail.parse::<u32>().is_ok() || matches!(s, "Frame" | "Rectangle" | "Ellipse" | "Group" | "Vector")
    };
    let mut missing_fonts: HashSet<String> = HashSet::new();
    for (i, n) in t.nodes.iter().enumerate() {
        let v = n.v;
        let ty = t.ty(i);
        if matches!(ty, "DOCUMENT" | "CANVAS") {
            continue;
        }
        let (w, h) = v.get("size").map(|s| (f(s, "x").unwrap_or(0.0), f(s, "y").unwrap_or(0.0))).unwrap_or((0.0, 0.0));
        if default_name(t.name(i)) && matches!(ty, "FRAME" | "GROUP") {
            out.push(Issue { rule: "default-name", node: i, msg: format!("{ty} still has the default name \"{}\"", t.name(i)) });
        }
        if matches!(ty, "FRAME" | "RECTANGLE" | "ELLIPSE") && (w <= 0.0 || h <= 0.0) {
            out.push(Issue { rule: "zero-size", node: i, msg: format!("{ty} has zero size ({w}x{h})") });
        }
        if ty == "TEXT" {
            if let Some(s) = f(v, "fontSize").filter(|s| *s < 10.0) {
                out.push(Issue { rule: "tiny-text", node: i, msg: format!("font size {s}px is below 10px") });
            }
            if v.get("textData").and_then(|d| d.get("characters")).and_then(V::str).map(|s| s.trim().is_empty()).unwrap_or(true) {
                out.push(Issue { rule: "empty-text", node: i, msg: "text layer is empty".into() });
            }
            if let Some(fam) = v.get("fontName").and_then(|f| f.get("family")).and_then(V::str) {
                if !installed(fam) && missing_fonts.insert(fam.to_string()) {
                    out.push(Issue { rule: "missing-font", node: i, msg: format!("font '{fam}' is not installed on this machine") });
                }
            }
        }
        if matches!(v.get("visible"), Some(V::Bool(false))) {
            out.push(Issue { rule: "hidden-layer", node: i, msg: format!("hidden {ty}") });
        }
        if f(v, "opacity").map(|o| o <= 0.0).unwrap_or(false) {
            out.push(Issue { rule: "invisible", node: i, msg: "opacity is 0".into() });
        }
        if ty == "FRAME" && n.children.is_empty() && v.get("fillPaints").map(|p| p.arr().is_empty()).unwrap_or(true) && v.get("strokePaints").map(|p| p.arr().is_empty()).unwrap_or(true) {
            out.push(Issue { rule: "empty-frame", node: i, msg: "frame has no children, fills or strokes".into() });
        }
    }
    out
}

/// Compact signature of a node's interesting properties, for diffing.
fn signature(v: &V) -> BTreeMap<&'static str, String> {
    let mut m = BTreeMap::new();
    for k in [
        "type", "name", "visible", "opacity", "size", "transform", "fillPaints", "strokePaints", "strokeWeight", "cornerRadius", "effects", "fontSize", "fontName", "lineHeight",
        "letterSpacing", "stackMode", "stackSpacing", "frameMaskDisabled", "horizontalConstraint", "verticalConstraint",
    ] {
        if let Some(x) = v.get(k) {
            let mut s = String::new();
            to_json(x, &mut s, 0, false);
            m.insert(k, s);
        }
    }
    if let Some(c) = v.get("textData").and_then(|d| d.get("characters")) {
        let mut s = String::new();
        to_json(c, &mut s, 0, false);
        m.insert("characters", s);
    }
    m
}

pub struct DiffResult {
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub changed: Vec<(String, Vec<String>)>,
}

/// Nodes are matched by path (names), with `#n` to disambiguate equally named siblings.
fn keyed(t: &Tree) -> BTreeMap<String, usize> {
    let mut out = BTreeMap::new();
    fn walk(t: &Tree, i: usize, prefix: &str, out: &mut BTreeMap<String, usize>) {
        let mut seen: HashMap<String, usize> = HashMap::new();
        for &c in &t.nodes[i].children {
            let nm = format!("{}[{}]", t.name(c), t.ty(c).to_lowercase());
            let n = seen.entry(nm.clone()).or_default();
            let key = format!("{prefix}/{nm}#{n}");
            *n += 1;
            out.insert(key.clone(), c);
            walk(t, c, &key, out);
        }
    }
    if let Some(r) = t.root {
        walk(t, r, "", &mut out);
    }
    out
}

pub fn diff(a: &Tree, b: &Tree) -> DiffResult {
    let (ka, kb) = (keyed(a), keyed(b));
    let mut r = DiffResult { added: vec![], removed: vec![], changed: vec![] };
    for (k, &i) in &ka {
        match kb.get(k) {
            None => r.removed.push(k.clone()),
            Some(&j) => {
                let (sa, sb) = (signature(a.nodes[i].v), signature(b.nodes[j].v));
                let mut ch = Vec::new();
                for key in sa.keys().chain(sb.keys()).collect::<HashSet<_>>() {
                    let (x, y) = (sa.get(key), sb.get(key));
                    if x != y {
                        ch.push(format!("{key}: {} -> {}", x.map(|s| trunc(s)).unwrap_or("-".into()), y.map(|s| trunc(s)).unwrap_or("-".into())));
                    }
                }
                ch.sort();
                if !ch.is_empty() {
                    r.changed.push((k.clone(), ch));
                }
            }
        }
    }
    for k in kb.keys() {
        if !ka.contains_key(k) {
            r.added.push(k.clone());
        }
    }
    r
}

fn trunc(s: &str) -> String {
    if s.chars().count() > 60 {
        format!("{}…", s.chars().take(60).collect::<String>())
    } else {
        s.to_string()
    }
}

pub fn describe(t: &Tree, i: usize) -> String {
    format!("{} {} \"{}\"", fmt_guid(t.nodes[i].guid), t.ty(i).to_lowercase(), t.name(i))
}
