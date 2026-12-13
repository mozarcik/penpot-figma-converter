//! Penpot shape tree -> Figma `NodeChange` records.

use fig_kiwi::V;
use crate::penpot::{Page, Project, ROOT_ID};
use crate::tokens::{self, Collection, TokVal};
use std::collections::{HashMap, HashSet};
use serde_json::Value;
use std::collections::BTreeMap;

const SESSION: f64 = 1.0;

pub struct Output {
    pub nodes: Vec<V>,
    pub blobs: Vec<Vec<u8>>,
    pub warnings: BTreeMap<String, usize>,
    pub stats: BTreeMap<&'static str, usize>,
}

// ───────────────────────────── small helpers ─────────────────────────────

type Props = Vec<(&'static str, V)>;

fn n(x: f64) -> V {
    V::N(x)
}
fn e(s: &str) -> V {
    V::s(s)
}
fn vec2(x: f64, y: f64) -> V {
    V::O(vec![("x", n(x)), ("y", n(y))])
}
fn guid(local: u32) -> V {
    V::O(vec![("sessionID", n(SESSION)), ("localID", n(local as f64))])
}
fn num(v: &Value) -> Option<f64> {
    match v {
        Value::Number(x) => x.as_f64(),
        Value::String(s) => {
            let t: String = s.chars().take_while(|c| c.is_ascii_digit() || matches!(c, '.' | '-' | '+')).collect();
            t.parse().ok()
        }
        _ => None,
    }
}
fn f(v: &Value, key: &str) -> Option<f64> {
    num(&v[key])
}
fn st<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v[key].as_str()
}

fn parse_hex(s: &str) -> Option<(f64, f64, f64)> {
    let h = s.trim().trim_start_matches('#');
    let (r, g, b) = match h.len() {
        3 => {
            let c: Vec<u32> = h.chars().filter_map(|c| c.to_digit(16)).collect();
            if c.len() != 3 {
                return None;
            }
            (c[0] * 17, c[1] * 17, c[2] * 17)
        }
        6 | 8 => (
            u32::from_str_radix(&h[0..2], 16).ok()?,
            u32::from_str_radix(&h[2..4], 16).ok()?,
            u32::from_str_radix(&h[4..6], 16).ok()?,
        ),
        _ => return None,
    };
    Some((r as f64 / 255.0, g as f64 / 255.0, b as f64 / 255.0))
}
fn color(hex: &str, a: f64) -> V {
    let (r, g, b) = parse_hex(hex).unwrap_or((0.0, 0.0, 0.0));
    V::O(vec![("r", n(r)), ("g", n(g)), ("b", n(b)), ("a", n(a))])
}

fn position(i: usize) -> String {
    let (a, b) = (i / 90, i % 90);
    if a < 90 {
        [(33 + a as u8) as char, (33 + b as u8) as char].iter().collect()
    } else {
        [(33 + (a / 90) as u8) as char, (33 + (a % 90) as u8) as char, (33 + b as u8) as char]
            .iter()
            .collect()
    }
}

// ───────────────────────────── affine matrices ─────────────────────────────

#[derive(Clone, Copy)]
struct M {
    a: f64, // m00
    c: f64, // m01
    e: f64, // m02
    b: f64, // m10
    d: f64, // m11
    f: f64, // m12
}
impl M {
    const ID: M = M { a: 1.0, c: 0.0, e: 0.0, b: 0.0, d: 1.0, f: 0.0 };
    fn mul(&self, o: &M) -> M {
        M {
            a: self.a * o.a + self.c * o.b,
            c: self.a * o.c + self.c * o.d,
            e: self.a * o.e + self.c * o.f + self.e,
            b: self.b * o.a + self.d * o.b,
            d: self.b * o.c + self.d * o.d,
            f: self.b * o.e + self.d * o.f + self.f,
        }
    }
    fn inv(&self) -> M {
        let det = self.a * self.d - self.c * self.b;
        if det.abs() < 1e-12 {
            return M::ID;
        }
        let (a, c, b, d) = (self.d / det, -self.c / det, -self.b / det, self.a / det);
        M { a, c, b, d, e: -(a * self.e + c * self.f), f: -(b * self.e + d * self.f) }
    }
    fn to_v(&self) -> V {
        V::O(vec![
            ("m00", n(self.a)),
            ("m01", n(self.c)),
            ("m02", n(self.e)),
            ("m10", n(self.b)),
            ("m11", n(self.d)),
            ("m12", n(self.f)),
        ])
    }
}

/// Absolute transform (local unit space -> page space) of a Penpot shape.
fn abs_matrix(s: &Value) -> M {
    let pt = |i: usize| -> Option<(f64, f64)> {
        let p = s["points"].get(i)?;
        Some((f(p, "x")?, f(p, "y")?))
    };
    let (w, h) = size_of(s);
    if let (Some(p0), Some(p1), Some(p3)) = (pt(0), pt(1), pt(3)) {
        let (sw, sh) = (if w.abs() < 1e-9 { 1.0 } else { w }, if h.abs() < 1e-9 { 1.0 } else { h });
        return M {
            a: (p1.0 - p0.0) / sw,
            b: (p1.1 - p0.1) / sw,
            c: (p3.0 - p0.0) / sh,
            d: (p3.1 - p0.1) / sh,
            e: p0.0,
            f: p0.1,
        };
    }
    let (x, y) = origin_of(s);
    M { a: 1.0, c: 0.0, e: x, b: 0.0, d: 1.0, f: y }
}
fn size_of(s: &Value) -> (f64, f64) {
    let sr = &s["selrect"];
    (
        f(s, "width").or(f(sr, "width")).unwrap_or(0.0),
        f(s, "height").or(f(sr, "height")).unwrap_or(0.0),
    )
}
fn origin_of(s: &Value) -> (f64, f64) {
    let sr = &s["selrect"];
    (f(s, "x").or(f(sr, "x")).unwrap_or(0.0), f(s, "y").or(f(sr, "y")).unwrap_or(0.0))
}

// ───────────────────────────── paints / effects ─────────────────────────────

fn solid_paint(hex: &str, opacity: f64) -> V {
    let (r, g, b) = parse_hex(hex).unwrap_or((0.0, 0.0, 0.0));
    V::O(vec![
        ("type", e("SOLID")),
        ("color", V::O(vec![("r", n(r)), ("g", n(g)), ("b", n(b)), ("a", n(1.0))])),
        ("opacity", n(opacity)),
        ("visible", V::Bool(true)),
        ("blendMode", e("NORMAL")),
    ])
}

fn gradient_paint(g: &Value, opacity: f64) -> Option<V> {
    let kind = match st(g, "type")? {
        "linear" => "GRADIENT_LINEAR",
        "radial" => "GRADIENT_RADIAL",
        _ => return None,
    };
    let (sx, sy, ex, ey) = (f(g, "startX")?, f(g, "startY")?, f(g, "endX")?, f(g, "endY")?);
    let width = f(g, "width").unwrap_or(1.0);
    let mut stops = Vec::new();
    for s in g["stops"].as_array()? {
        let (r, gr, b) = parse_hex(st(s, "color")?)?;
        stops.push(V::O(vec![
            ("color", V::O(vec![("r", n(r)), ("g", n(gr)), ("b", n(b)), ("a", n(f(s, "opacity").unwrap_or(1.0)))])),
            ("position", n(f(s, "offset").unwrap_or(0.0))),
        ]));
    }
    // Unit-square -> gradient space transform (Figma convention).
    let (dx, dy) = (ex - sx, ey - sy);
    let l2 = (dx * dx + dy * dy).max(1e-12);
    let t = if kind == "GRADIENT_LINEAR" {
        let (ux, uy) = (dx / l2, dy / l2);
        let (vx, vy) = (-dy / l2, dx / l2);
        M { a: ux, c: uy, e: -(ux * sx + uy * sy), b: vx, d: vy, f: 0.5 - (vx * sx + vy * sy) }
    } else {
        // radial: centre (sx,sy), radius |d|, secondary axis scaled by `width`
        let r = l2.sqrt();
        let (ux, uy) = (dx / r, dy / r);
        let (vx, vy) = (-uy, ux);
        let k = 0.5 / r;
        let kw = 0.5 / (r * width.max(1e-6));
        M {
            a: ux * k,
            c: uy * k,
            e: 0.5 - k * (ux * sx + uy * sy),
            b: vx * kw,
            d: vy * kw,
            f: 0.5 - kw * (vx * sx + vy * sy),
        }
    };
    Some(V::O(vec![
        ("type", e(kind)),
        ("opacity", n(opacity)),
        ("visible", V::Bool(true)),
        ("blendMode", e("NORMAL")),
        ("stops", V::A(stops)),
        ("transform", t.to_v()),
    ]))
}

// ───────────────────────────── text ─────────────────────────────

#[derive(Clone, PartialEq)]
struct TextStyle {
    family: String,
    style: String,
    size: f64,
    fill_hex: String,
    fill_opacity: f64,
    letter_spacing: f64,
    line_height: f64, // multiplier
    decoration: &'static str,
    case: &'static str,
}

fn weight_name(w: u32, italic: bool) -> String {
    let base = match w {
        0..=149 => "Thin",
        150..=249 => "Extra Light",
        250..=349 => "Light",
        350..=449 => "Regular",
        450..=549 => "Medium",
        550..=649 => "Semi Bold",
        650..=749 => "Bold",
        750..=849 => "Extra Bold",
        _ => "Black",
    };
    match (italic, base) {
        (true, "Regular") => "Italic".into(),
        (true, b) => format!("{b} Italic"),
        (false, b) => b.into(),
    }
}

fn text_style(node: &Value, parent: &Value) -> TextStyle {
    let get = |k: &str| -> &Value {
        if !node[k].is_null() {
            &node[k]
        } else {
            &parent[k]
        }
    };
    let fill = node["fills"]
        .as_array()
        .or_else(|| parent["fills"].as_array())
        .and_then(|a| a.first())
        .cloned()
        .unwrap_or(Value::Null);
    TextStyle {
        family: get("fontFamily").as_str().unwrap_or("Inter").to_string(),
        style: weight_name(
            num(get("fontWeight")).unwrap_or(400.0) as u32,
            get("fontStyle").as_str() == Some("italic"),
        ),
        size: num(get("fontSize")).unwrap_or(14.0),
        fill_hex: fill["fillColor"].as_str().unwrap_or("#000000").to_string(),
        fill_opacity: f(&fill, "fillOpacity").unwrap_or(1.0),
        letter_spacing: num(get("letterSpacing")).unwrap_or(0.0),
        line_height: num(get("lineHeight")).unwrap_or(1.2),
        decoration: match get("textDecoration").as_str() {
            Some("underline") => "UNDERLINE",
            Some("line-through") => "STRIKETHROUGH",
            _ => "NONE",
        },
        case: match get("textTransform").as_str() {
            Some("uppercase") => "UPPER",
            Some("lowercase") => "LOWER",
            Some("capitalize") => "TITLE",
            _ => "ORIGINAL",
        },
    }
}

impl TextStyle {
    fn props(&self, p: &mut Props) {
        p.push(("fontSize", n(self.size)));
        p.push((
            "fontName",
            V::O(vec![("family", V::s(self.family.clone())), ("style", V::s(self.style.clone())), ("postscript", V::s(""))]),
        ));
        p.push(("fillPaints", V::A(vec![solid_paint(&self.fill_hex, self.fill_opacity)])));
        p.push(("letterSpacing", V::O(vec![("value", n(self.letter_spacing)), ("units", e("PIXELS"))])));
        p.push(("lineHeight", V::O(vec![("value", n(self.line_height * 100.0)), ("units", e("PERCENT"))])));
        p.push(("textDecoration", e(self.decoration)));
        p.push(("textCase", e(self.case)));
    }
}

// ───────────────────────────── vector paths ─────────────────────────────

#[derive(Default)]
struct Network {
    vertices: Vec<[f32; 2]>,
    segments: Vec<(u32, [f32; 2], u32, [f32; 2])>,
    regions: Vec<Vec<u32>>, // loops of segment indices (one loop each)
    geometry: Vec<u8>,
}

fn tokenize(d: &str) -> Vec<(char, Vec<f64>)> {
    let mut out: Vec<(char, Vec<f64>)> = Vec::new();
    let b: Vec<char> = d.chars().collect();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_alphabetic() {
            out.push((c, vec![]));
            i += 1;
        } else if c.is_ascii_digit() || matches!(c, '-' | '+' | '.') {
            let s = i;
            i += 1;
            let mut seen_dot = c == '.';
            while i < b.len() {
                let ch = b[i];
                if ch.is_ascii_digit() {
                    i += 1;
                } else if ch == '.' && !seen_dot {
                    seen_dot = true;
                    i += 1;
                } else if (ch == 'e' || ch == 'E') && i + 1 < b.len() {
                    i += 1;
                    if matches!(b[i], '-' | '+') {
                        i += 1;
                    }
                } else {
                    break;
                }
            }
            if let (Ok(v), Some(last)) = (b[s..i].iter().collect::<String>().parse::<f64>(), out.last_mut()) {
                last.1.push(v);
            }
        } else {
            i += 1;
        }
    }
    out
}

fn build_network(d: &str, ox: f64, oy: f64, want_regions: bool) -> Network {
    let mut net = Network::default();
    let (mut cx, mut cy) = (0.0, 0.0); // current point (absolute)
    let (mut sx, mut sy) = (0.0, 0.0); // subpath start
    let mut cur: Option<u32> = None; // current vertex
    let mut start_v: u32 = 0;
    let mut loop_segs: Vec<u32> = Vec::new();
    let mut last_ctrl: Option<(f64, f64)> = None;
    let mut have_sub = false;

    let geom = |g: &mut Vec<u8>, op: u8, pts: &[(f64, f64)]| {
        g.push(op);
        for (x, y) in pts {
            g.extend_from_slice(&((*x - ox) as f32).to_le_bytes());
            g.extend_from_slice(&((*y - oy) as f32).to_le_bytes());
        }
    };

    // finishes a subpath; `closed` = explicit Z
    fn finish(net: &mut Network, want: bool, closed: bool, cur: Option<u32>, start_v: u32, loop_segs: &mut Vec<u32>, p: (f64, f64), s: (f64, f64), ox: f64, oy: f64) {
        let Some(cv) = cur else { return };
        let same = (p.0 - s.0).abs() < 1e-4 && (p.1 - s.1).abs() < 1e-4;
        let mut is_closed = false;
        if closed || (same && loop_segs.len() >= 2) {
            if cv != start_v {
                if same {
                    // retarget last segment to the start vertex, drop the duplicate vertex
                    if let Some(last) = net.segments.last_mut() {
                        if last.2 == cv && cv as usize == net.vertices.len() - 1 {
                            last.2 = start_v;
                            net.vertices.pop();
                        }
                    }
                } else {
                    net.segments.push((cv, [0.0; 2], start_v, [0.0; 2]));
                    loop_segs.push(net.segments.len() as u32 - 1);
                    net.geometry.push(2);
                    net.geometry.extend_from_slice(&((s.0 - ox) as f32).to_le_bytes());
                    net.geometry.extend_from_slice(&((s.1 - oy) as f32).to_le_bytes());
                }
            }
            is_closed = !loop_segs.is_empty();
            if is_closed {
                net.geometry.push(0);
            }
        }
        if is_closed && want {
            net.regions.push(std::mem::take(loop_segs));
        }
        loop_segs.clear();
    }

    for (cmd, a) in tokenize(d) {
        let rel = cmd.is_ascii_lowercase();
        let up = cmd.to_ascii_uppercase();
        let (bx, by) = if rel { (cx, cy) } else { (0.0, 0.0) };
        match up {
            'M' => {
                let mut it = a.chunks_exact(2);
                let mut first = true;
                for p in &mut it {
                    let (x, y) = (p[0] + if rel { cx } else { 0.0 }, p[1] + if rel { cy } else { 0.0 });
                    if first {
                        if have_sub {
                            finish(&mut net, want_regions, false, cur, start_v, &mut loop_segs, (cx, cy), (sx, sy), ox, oy);
                        }
                        net.vertices.push([(x - ox) as f32, (y - oy) as f32]);
                        let v = net.vertices.len() as u32 - 1;
                        cur = Some(v);
                        start_v = v;
                        (sx, sy) = (x, y);
                        have_sub = true;
                        geom(&mut net.geometry, 1, &[(x, y)]);
                        first = false;
                    } else {
                        net.vertices.push([(x - ox) as f32, (y - oy) as f32]);
                        let v = net.vertices.len() as u32 - 1;
                        net.segments.push((cur.unwrap(), [0.0; 2], v, [0.0; 2]));
                        loop_segs.push(net.segments.len() as u32 - 1);
                        cur = Some(v);
                        geom(&mut net.geometry, 2, &[(x, y)]);
                    }
                    (cx, cy) = (x, y);
                }
                last_ctrl = None;
            }
            'L' | 'H' | 'V' => {
                let pts: Vec<(f64, f64)> = match up {
                    'L' => a.chunks_exact(2).map(|p| (p[0] + bx, p[1] + by)).collect(),
                    'H' => a.iter().map(|x| (x + bx, cy)).collect(),
                    _ => a.iter().map(|y| (cx, y + by)).collect(),
                };
                for (x, y) in pts {
                    if cur.is_none() {
                        continue;
                    }
                    net.vertices.push([(x - ox) as f32, (y - oy) as f32]);
                    let v = net.vertices.len() as u32 - 1;
                    net.segments.push((cur.unwrap(), [0.0; 2], v, [0.0; 2]));
                    loop_segs.push(net.segments.len() as u32 - 1);
                    cur = Some(v);
                    geom(&mut net.geometry, 2, &[(x, y)]);
                    (cx, cy) = (x, y);
                }
                last_ctrl = None;
            }
            'C' | 'S' | 'Q' => {
                let step = match up {
                    'C' => 6,
                    _ => 4,
                };
                for p in a.chunks_exact(step) {
                    if cur.is_none() {
                        break;
                    }
                    let (c1, c2, end) = match up {
                        'C' => ((p[0] + bx, p[1] + by), (p[2] + bx, p[3] + by), (p[4] + bx, p[5] + by)),
                        'S' => {
                            let c1 = last_ctrl.map(|(lx, ly)| (2.0 * cx - lx, 2.0 * cy - ly)).unwrap_or((cx, cy));
                            (c1, (p[0] + bx, p[1] + by), (p[2] + bx, p[3] + by))
                        }
                        _ => {
                            let q = (p[0] + bx, p[1] + by);
                            let end = (p[2] + bx, p[3] + by);
                            (
                                (cx + 2.0 / 3.0 * (q.0 - cx), cy + 2.0 / 3.0 * (q.1 - cy)),
                                (end.0 + 2.0 / 3.0 * (q.0 - end.0), end.1 + 2.0 / 3.0 * (q.1 - end.1)),
                                end,
                            )
                        }
                    };
                    net.vertices.push([(end.0 - ox) as f32, (end.1 - oy) as f32]);
                    let v = net.vertices.len() as u32 - 1;
                    net.segments.push((
                        cur.unwrap(),
                        [(c1.0 - cx) as f32, (c1.1 - cy) as f32],
                        v,
                        [(c2.0 - end.0) as f32, (c2.1 - end.1) as f32],
                    ));
                    loop_segs.push(net.segments.len() as u32 - 1);
                    cur = Some(v);
                    geom(&mut net.geometry, 4, &[c1, c2, end]);
                    last_ctrl = Some(if up == 'Q' { (c2.0, c2.1) } else { c2 });
                    (cx, cy) = end;
                }
            }
            'Z' => {
                finish(&mut net, want_regions, true, cur, start_v, &mut loop_segs, (cx, cy), (sx, sy), ox, oy);
                (cx, cy) = (sx, sy);
                cur = Some(start_v);
                have_sub = false;
                last_ctrl = None;
                // a following drawing command without M continues from the start vertex
                loop_segs.clear();
            }
            _ => {}
        }
    }
    if have_sub {
        finish(&mut net, want_regions, false, cur, start_v, &mut loop_segs, (cx, cy), (sx, sy), ox, oy);
    }
    net
}

fn network_blob(net: &Network) -> Vec<u8> {
    let mut b = Vec::new();
    let u = |b: &mut Vec<u8>, v: u32| b.extend_from_slice(&v.to_le_bytes());
    let fl = |b: &mut Vec<u8>, v: f32| b.extend_from_slice(&v.to_le_bytes());
    u(&mut b, net.vertices.len() as u32);
    u(&mut b, net.segments.len() as u32);
    u(&mut b, net.regions.len() as u32);
    for v in &net.vertices {
        u(&mut b, 0);
        fl(&mut b, v[0]);
        fl(&mut b, v[1]);
    }
    for (s, ts, en, te) in &net.segments {
        u(&mut b, 0);
        u(&mut b, *s);
        fl(&mut b, ts[0]);
        fl(&mut b, ts[1]);
        u(&mut b, *en);
        fl(&mut b, te[0]);
        fl(&mut b, te[1]);
    }
    for r in &net.regions {
        u(&mut b, 1); // NONZERO winding, style 0
        u(&mut b, 1); // one loop
        u(&mut b, r.len() as u32);
        for s in r {
            u(&mut b, *s);
        }
    }
    b
}

// ───────────────────────────── converter ─────────────────────────────

#[derive(Default)]
struct Shared {
    ids: HashMap<String, u32>,
    /// normalized variable name -> (guid, resolved type)
    vars: HashMap<String, (u32, &'static str)>,
    /// library color id -> variable name
    color_vars: HashMap<String, String>,
    existing: HashSet<String>,
    prop_next: u32,
    /// variant container shape id -> (property name, propDef local id)
    variant_defs: HashMap<String, Vec<(String, u32)>>,
}

struct Conv<'a> {
    comps: &'a HashMap<String, Value>,
    sh: Shared,
    variant_ctx: Option<String>,
    page: &'a Page,
    next: u32,
    nodes: Vec<V>,
    blobs: Vec<Vec<u8>>,
    warnings: BTreeMap<String, usize>,
    stats: BTreeMap<&'static str, usize>,
}

pub fn convert(project: &Project) -> Output {
    let mut nodes = Vec::new();
    let mut blobs = Vec::new();
    let mut warnings = BTreeMap::new();
    let mut stats = BTreeMap::new();
    nodes.push(V::O(vec![
        ("guid", V::O(vec![("sessionID", n(0.0)), ("localID", n(0.0))])),
        ("phase", e("CREATED")),
        ("type", e("DOCUMENT")),
        ("name", V::s(project.name.clone())),
        ("visible", V::Bool(true)),
        ("opacity", n(1.0)),
        ("transform", M::ID.to_v()),
        ("documentColorProfile", e("SRGB")),
    ]));
    let mut next = 1u32;
    let mut sh = Shared::default();
    for p in &project.pages {
        sh.existing.extend(p.objects.keys().cloned());
    }
    let mut var_nodes: Vec<V> = Vec::new();
    {
        let mut colls: Vec<Collection> = Vec::new();
        if let Some(t) = &project.tokens {
            let mut w = |m: String| *warnings.entry(m).or_default() += 1;
            if let Some(c) = tokens::from_dtcg(t, &mut w) {
                colls.push(c);
            }
        }
        if let Some((c, by_id)) = tokens::from_library_colors(&project.colors) {
            sh.color_vars = by_id;
            colls.push(c);
        }
        if !colls.is_empty() {
            emit_variables(&colls, &mut next, &mut sh, &mut var_nodes, &mut warnings);
            *stats.entry("variables").or_default() += colls.iter().map(|c| c.vars.len()).sum::<usize>();
        }
    }
    for page in &project.pages {
        let canvas = next;
        next += 1;
        nodes.push(V::O(vec![
            ("guid", guid(canvas)),
            ("phase", e("CREATED")),
            (
                "parentIndex",
                V::O(vec![
                    ("guid", V::O(vec![("sessionID", n(0.0)), ("localID", n(0.0))])),
                    ("position", V::s(position(page.index.max(0) as usize))),
                ]),
            ),
            ("type", e("CANVAS")),
            ("name", V::s(page.name.clone())),
            ("visible", V::Bool(true)),
            ("opacity", n(1.0)),
            ("transform", M::ID.to_v()),
            ("backgroundColor", color("#f5f5f5", 1.0)),
            ("backgroundOpacity", n(1.0)),
            ("backgroundEnabled", V::Bool(true)),
            ("pageType", e("DESIGN")),
        ]));
        let mut c = Conv { comps: &project.components, sh: std::mem::take(&mut sh), variant_ctx: None, page, next, nodes, blobs, warnings, stats };
        if let Some(root) = page.objects.get(ROOT_ID) {
            c.children(root, canvas, M::ID, None);
        }
        next = c.next;
        sh = std::mem::take(&mut c.sh);
        nodes = c.nodes;
        blobs = c.blobs;
        warnings = c.warnings;
        stats = c.stats;
    }
    nodes.extend(var_nodes);
    Output { nodes, blobs, warnings, stats }
}

fn prop_mut<'p>(p: &'p mut Props, key: &str) -> Option<&'p mut V> {
    p.iter_mut().find(|(k, _)| *k == key).map(|(_, v)| v)
}

fn alias_data(g: u32, rt: &str) -> V {
    V::O(vec![("value", V::O(vec![("alias", V::O(vec![("guid", guid(g))]))])), ("dataType", e("ALIAS")), ("resolvedDataType", e(rt))])
}

fn emit_variables(colls: &[Collection], next: &mut u32, sh: &mut Shared, out: &mut Vec<V>, warnings: &mut BTreeMap<String, usize>) {
    // internal canvas holding the variable nodes
    let canvas = *next;
    *next += 1;
    out.push(V::O(vec![
        ("guid", guid(canvas)),
        ("phase", e("CREATED")),
        ("parentIndex", V::O(vec![("guid", V::O(vec![("sessionID", n(0.0)), ("localID", n(0.0))])), ("position", V::s("~"))])),
        ("type", e("CANVAS")),
        ("name", V::s("Internal Only Canvas")),
        ("visible", V::Bool(true)),
        ("opacity", n(1.0)),
        ("internalOnly", V::Bool(true)),
    ]));
    struct A {
        set: u32,
        modes: Vec<u32>,
        vars: Vec<u32>,
    }
    let mut alloc: Vec<A> = Vec::new();
    for c in colls {
        let set = *next;
        *next += 1;
        let modes: Vec<u32> = c.modes.iter().map(|_| { let g = *next; *next += 1; g }).collect();
        let vars: Vec<u32> = c.vars.iter().map(|v| { let g = *next; *next += 1; sh.vars.insert(v.name.clone(), (g, v.ty)); g }).collect();
        alloc.push(A { set, modes, vars });
    }
    let mut pos = 0usize;
    for (c, a) in colls.iter().zip(&alloc) {
        out.push(V::O(vec![
            ("guid", guid(a.set)),
            ("phase", e("CREATED")),
            ("parentIndex", V::O(vec![("guid", guid(canvas)), ("position", V::s(position(pos)))])),
            ("type", e("VARIABLE_SET")),
            ("name", V::s(c.name.clone())),
            (
                "variableSetModes",
                V::A(c.modes.iter().zip(&a.modes).enumerate().map(|(i, (name, g))| V::O(vec![("id", guid(*g)), ("name", V::s(name.clone())), ("sortPosition", V::s("!".repeat(i + 1)))])).collect()),
            ),
        ]));
        pos += 1;
        for (v, vg) in c.vars.iter().zip(&a.vars) {
            let entries: Vec<V> = v
                .values
                .iter()
                .zip(&a.modes)
                .filter_map(|(val, mg)| {
                    let val = val.as_ref()?;
                    let data = match val {
                        TokVal::Color(c) => V::O(vec![("value", V::O(vec![("colorValue", V::O(vec![("r", n(c[0])), ("g", n(c[1])), ("b", n(c[2])), ("a", n(c[3]))]))])), ("dataType", e("COLOR")), ("resolvedDataType", e("COLOR"))]),
                        TokVal::Float(x) => V::O(vec![("value", V::O(vec![("floatValue", n(*x))])), ("dataType", e("FLOAT")), ("resolvedDataType", e("FLOAT"))]),
                        TokVal::Str(s) => V::O(vec![("value", V::O(vec![("textValue", V::s(s.clone()))])), ("dataType", e("STRING")), ("resolvedDataType", e("STRING"))]),
                        TokVal::Alias(name) => match sh.vars.get(name) {
                            Some((g, t)) if *t == v.ty => alias_data(*g, v.ty),
                            _ => {
                                *warnings.entry(format!("token alias '{name}' could not be resolved")).or_default() += 1;
                                return None;
                            }
                        },
                    };
                    Some(V::O(vec![("modeID", guid(*mg)), ("variableData", data)]))
                })
                .collect();
            out.push(V::O(vec![
                ("guid", guid(*vg)),
                ("phase", e("CREATED")),
                ("parentIndex", V::O(vec![("guid", guid(canvas)), ("position", V::s(position(pos)))])),
                ("type", e("VARIABLE")),
                ("name", V::s(v.name.clone())),
                ("isPublishable", V::Bool(true)),
                ("variableSetID", V::O(vec![("guid", guid(a.set))])),
                ("variableResolvedType", e(v.ty)),
                ("variableDataValues", V::O(vec![("entries", V::A(entries))])),
                ("variableScopes", V::A(vec![e("ALL_SCOPES")])),
            ]));
            pos += 1;
        }
    }
}

impl Conv<'_> {
    fn alloc(&mut self, sid: &str) -> u32 {
        if !sid.is_empty() {
            if let Some(&g) = self.sh.ids.get(sid) {
                return g;
            }
        }
        let g = self.next;
        self.next += 1;
        if !sid.is_empty() {
            self.sh.ids.insert(sid.to_string(), g);
        }
        g
    }

    /// Variant property values of a component main instance.
    fn variant_props(&self, s: &Value) -> Vec<(String, String)> {
        let comp = st(s, "componentId").and_then(|c| self.comps.get(c));
        let mut out = Vec::new();
        if let Some(vp) = comp.map(|c| &c["variantProperties"]).or(Some(&s["variantProperties"])) {
            match vp {
                Value::Array(a) => {
                    for it in a {
                        if let (Some(k), Some(v)) = (it["name"].as_str(), it["value"].as_str()) {
                            out.push((k.to_string(), v.to_string()));
                        }
                    }
                }
                Value::Object(m) => {
                    for (k, v) in m {
                        if let Some(v) = v.as_str() {
                            out.push((k.clone(), v.to_string()));
                        }
                    }
                }
                _ => {}
            }
        }
        if out.is_empty() {
            let name = st(s, "variantName").or(comp.and_then(|c| c["variantName"].as_str())).or(st(s, "name")).unwrap_or("");
            out = name.split(',').filter_map(|p| p.split_once('=')).map(|(k, v)| (k.trim().to_string(), v.trim().to_string())).collect();
        }
        out
    }

    /// Marks a Penpot variant container as a Figma component set.
    fn variant_container(&mut self, s: &Value, sid: &str, p: &mut Props) {
        let kids: Vec<&Value> = s["shapes"].as_array().into_iter().flatten().filter_map(|i| i.as_str()).filter_map(|i| self.page.objects.get(i)).filter(|k| k["mainInstance"].as_bool() == Some(true)).collect();
        let mut order: Vec<(String, Vec<String>)> = Vec::new();
        for k in &kids {
            for (pk, pv) in self.variant_props(k) {
                match order.iter_mut().find(|o| o.0 == pk) {
                    Some(o) => {
                        if !o.1.contains(&pv) {
                            o.1.push(pv)
                        }
                    }
                    None => order.push((pk, vec![pv])),
                }
            }
        }
        if order.is_empty() {
            self.warn("variant container without readable variant properties: imported as plain frame");
            return;
        }
        let mut defs = Vec::new();
        let mut def_nodes = Vec::new();
        for (name, vals) in &order {
            self.sh.prop_next += 1;
            let id = self.sh.prop_next;
            defs.push((name.clone(), id));
            let first = vals[0].clone();
            def_nodes.push(V::O(vec![
                ("id", V::O(vec![("sessionID", n(0.0)), ("localID", n(id as f64))])),
                ("name", V::s(name.clone())),
                ("initialValue", V::O(vec![("textValue", V::O(vec![("characters", V::s(first.clone()))]))])),
                ("type", e("VARIANT")),
                ("preferredValues", V::O(vec![("stringValues", V::A(vals.iter().cloned().map(V::S).collect()))])),
                ("varValue", V::O(vec![("value", V::O(vec![("textValue", V::s(first))])), ("dataType", e("STRING")), ("resolvedDataType", e("STRING"))])),
            ]));
        }
        self.sh.variant_defs.insert(sid.to_string(), defs);
        p.push(("isPublishable", V::Bool(false)));
        p.push(("isStateGroup", V::Bool(true)));
        p.push((
            "stateGroupPropertyValueOrders",
            V::A(order.iter().map(|(k, v)| V::O(vec![("property", V::s(k.clone())), ("values", V::A(v.iter().cloned().map(V::S).collect()))])).collect()),
        ));
        p.push(("componentPropDefs", V::A(def_nodes)));
        *self.stats.entry("variant_sets").or_default() += 1;
    }

    /// Binds colors/tokens used by a shape to the corresponding variables.
    fn bind_variables(&mut self, s: &Value, p: &mut Props) {
        let color_guid = |me: &Self, name: &str| me.sh.vars.get(&tokens::norm_name(name)).copied();
        // library colors referenced by fills / strokes
        for (key, src, ref_key) in [("fillPaints", "fills", "fillColorRefId"), ("strokePaints", "strokes", "strokeColorRefId")] {
            let refs: Vec<Option<String>> = s[src].as_array().into_iter().flatten().map(|x| x[ref_key].as_str().and_then(|id| self.sh.color_vars.get(id).cloned())).collect();
            if refs.iter().all(|r| r.is_none()) {
                continue;
            }
            let guids: Vec<Option<u32>> = refs.iter().map(|r| r.as_ref().and_then(|n| color_guid(self, n)).map(|x| x.0)).collect();
            if let Some(V::A(paints)) = prop_mut(p, key) {
                for (paint, g) in paints.iter_mut().zip(guids) {
                    if let (Some(g), V::O(items)) = (g, paint) {
                        items.retain(|(k, _)| *k != "colorVar");
                        items.push(("colorVar", alias_data(g, "COLOR")));
                    }
                }
            }
        }
        // design tokens applied on the shape
        let Some(applied) = s["appliedTokens"].as_object() else { return };
        let mut entries: Vec<V> = Vec::new();
        for (attr, tok) in applied {
            let Some(tok) = tok.as_str() else { continue };
            let Some((g, ty)) = color_guid(self, tok) else {
                self.warn(format!("applied token '{tok}' has no matching variable"));
                continue;
            };
            let paint_key = match attr.as_str() {
                "fill" => Some("fillPaints"),
                "stroke-color" => Some("strokePaints"),
                _ => None,
            };
            if let Some(key) = paint_key {
                if ty == "COLOR" {
                    if let Some(V::A(paints)) = prop_mut(p, key) {
                        if let Some(V::O(items)) = paints.first_mut() {
                            items.retain(|(k, _)| *k != "colorVar");
                            items.push(("colorVar", alias_data(g, "COLOR")));
                        }
                    }
                }
                continue;
            }
            let field = match attr.as_str() {
                "rx" | "ry" | "radius" => Some("CORNER_RADIUS"),
                "r1" => Some("RECTANGLE_TOP_LEFT_CORNER_RADIUS"),
                "r2" => Some("RECTANGLE_TOP_RIGHT_CORNER_RADIUS"),
                "r3" => Some("RECTANGLE_BOTTOM_RIGHT_CORNER_RADIUS"),
                "r4" => Some("RECTANGLE_BOTTOM_LEFT_CORNER_RADIUS"),
                "opacity" => Some("OPACITY"),
                "stroke-width" => Some("STROKE_WEIGHT"),
                "width" => Some("WIDTH"),
                "height" => Some("HEIGHT"),
                "font-size" => Some("FONT_SIZE"),
                "row-gap" | "column-gap" => Some("STACK_SPACING"),
                _ => None,
            };
            match field {
                Some(f) if ty == "FLOAT" => entries.push(V::O(vec![("variableData", alias_data(g, "FLOAT")), ("variableField", e(f))])),
                Some(_) => self.warn(format!("token '{tok}' has the wrong type for '{attr}'")),
                None => self.warn(format!("applied token attribute '{attr}' is not supported")),
            }
        }
        if !entries.is_empty() {
            p.push(("variableConsumptionMap", V::O(vec![("entries", V::A(entries))])));
        }
    }

    fn warn(&mut self, msg: impl Into<String>) {
        *self.warnings.entry(msg.into()).or_default() += 1;
    }

    fn children(&mut self, parent: &Value, parent_guid: u32, parent_abs: M, layout_parent: Option<&Value>) {
        let mut ids: Vec<String> = parent["shapes"]
            .as_array()
            .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
            .unwrap_or_default();
        // Penpot stores the children of a flex `row`/`column` in reverse layout order
        // (last shape is laid out first); Figma lists them in layout order.
        if layout_parent.is_some() && !st(parent, "layoutFlexDir").unwrap_or("row").ends_with("reverse") {
            ids.reverse();
        }
        let masked = parent["maskedGroup"].as_bool() == Some(true);
        let mut idx = 0;
        for (i, id) in ids.iter().enumerate() {
            let Some(shape) = self.page.objects.get(id) else {
                self.warn("child referenced but missing");
                continue;
            };
            self.variant_ctx = (parent["isVariantContainer"].as_bool() == Some(true)).then(|| st(parent, "id").unwrap_or("").to_string());
            self.shape(shape, parent_guid, parent_abs, idx, layout_parent, masked && i == 0);
            idx += 1;
        }
    }

    fn shape(&mut self, s: &Value, parent_guid: u32, parent_abs: M, idx: usize, layout_parent: Option<&Value>, is_mask: bool) {
        let ty = st(s, "type").unwrap_or("");
        let kind = match ty {
            "frame" => "FRAME",
            "group" => "GROUP",
            "rect" => "RECTANGLE",
            "circle" => "ELLIPSE",
            "path" => "VECTOR",
            "text" => "TEXT",
            "bool" => "BOOLEAN_OPERATION",
            other => {
                self.warn(format!("unsupported shape type '{other}' skipped"));
                return;
            }
        };
        let sid = st(s, "id").unwrap_or("").to_string();
        let vctx = self.variant_ctx.take();
        let is_main = s["mainInstance"].as_bool() == Some(true) && matches!(ty, "frame" | "group");
        let inst_of: Option<String> = if s["componentRoot"].as_bool() == Some(true) && !is_main && matches!(ty, "frame" | "group") {
            let cid = st(s, "componentId");
            let main = cid.and_then(|c| self.comps.get(c)).and_then(|c| c["mainInstanceId"].as_str());
            match main {
                Some(m) if self.sh.existing.contains(m) => Some(m.to_string()),
                _ => {
                    if cid.is_some() {
                        self.warn("component copy whose main component is not in the file (external library): imported as plain frame");
                    }
                    None
                }
            }
        } else {
            None
        };
        let kind = if is_main {
            "SYMBOL"
        } else if inst_of.is_some() {
            "INSTANCE"
        } else {
            kind
        };
        let id = self.alloc(&sid);
        *self.stats.entry(match kind {
            "SYMBOL" => "components",
            "INSTANCE" => "instances",
            "FRAME" => "frames",
            "GROUP" => "groups",
            "RECTANGLE" => "rectangles",
            "ELLIPSE" => "ellipses",
            "VECTOR" => "vectors",
            "TEXT" => "texts",
            _ => "booleans",
        })
        .or_default() += 1;

        let abs = abs_matrix(s);
        let rel = parent_abs.inv().mul(&abs);
        let (w, h) = size_of(s);

        let mut p: Props = vec![
            ("guid", guid(id)),
            ("phase", e("CREATED")),
            (
                "parentIndex",
                V::O(vec![("guid", guid(parent_guid)), ("position", V::s(position(idx)))]),
            ),
            ("type", e(kind)),
            ("name", V::s(st(s, "name").unwrap_or(ty))),
            ("visible", V::Bool(s["hidden"].as_bool() != Some(true))),
            ("opacity", n(f(s, "opacity").unwrap_or(1.0))),
            ("size", vec2(w, h)),
            ("transform", rel.to_v()),
        ];
        if is_mask {
            p.push(("mask", V::Bool(true)));
        }
        if let Some(bm) = st(s, "blendMode") {
            let m = match bm {
                "multiply" => "MULTIPLY",
                "screen" => "SCREEN",
                "overlay" => "OVERLAY",
                "darken" => "DARKEN",
                "lighten" => "LIGHTEN",
                "color-dodge" => "COLOR_DODGE",
                "color-burn" => "COLOR_BURN",
                "hard-light" => "HARD_LIGHT",
                "soft-light" => "SOFT_LIGHT",
                "difference" => "DIFFERENCE",
                "exclusion" => "EXCLUSION",
                "hue" => "HUE",
                "saturation" => "SATURATION",
                "color" => "COLOR",
                "luminosity" => "LUMINOSITY",
                _ => "PASS_THROUGH",
            };
            if m != "PASS_THROUGH" {
                p.push(("blendMode", e(m)));
            }
        }

        // constraints
        if !s["constraintsH"].is_null() {
            p.push((
                "horizontalConstraint",
                e(match st(s, "constraintsH") {
                    Some("right") => "MAX",
                    Some("leftright") => "STRETCH",
                    Some("center") => "CENTER",
                    Some("scale") => "SCALE",
                    _ => "MIN",
                }),
            ));
            p.push((
                "verticalConstraint",
                e(match st(s, "constraintsV") {
                    Some("bottom") => "MAX",
                    Some("topbottom") => "STRETCH",
                    Some("center") => "CENTER",
                    Some("scale") => "SCALE",
                    _ => "MIN",
                }),
            ));
        }

        // child-of-auto-layout properties
        if let Some(lp) = layout_parent {
            let horizontal = matches!(st(lp, "layoutFlexDir"), Some("row") | Some("row-reverse") | None);
            if s["layoutItemAbsolute"].as_bool() == Some(true) {
                p.push(("stackPositioning", e("ABSOLUTE")));
            } else {
                let (primary, counter) = if horizontal {
                    (st(s, "layoutItemHSizing"), st(s, "layoutItemVSizing"))
                } else {
                    (st(s, "layoutItemVSizing"), st(s, "layoutItemHSizing"))
                };
                if primary == Some("fill") {
                    p.push(("stackChildPrimaryGrow", n(1.0)));
                }
                if counter == Some("fill") || st(lp, "layoutAlignItems") == Some("stretch") {
                    p.push(("stackChildAlignSelf", e("STRETCH")));
                }
            }
        }

        // fills
        let mut fills = Vec::new();
        if ty != "group" {
            for fl in s["fills"].as_array().into_iter().flatten() {
                let op = f(fl, "fillOpacity").unwrap_or(1.0);
                if let Some(c) = st(fl, "fillColor") {
                    fills.push(solid_paint(c, op));
                } else if let Some(g) = fl.get("fillColorGradient").filter(|g| !g.is_null()) {
                    match gradient_paint(g, op) {
                        Some(pt) => fills.push(pt),
                        None => self.warn("unsupported gradient type"),
                    }
                } else if fl.get("fillImage").is_some_and(|x| !x.is_null()) {
                    self.warn("image fills are not supported (replaced by grey placeholder)");
                    fills.push(solid_paint("#d0d0d0", op));
                }
            }
        }
        if ty != "text" && ty != "group" {
            p.push(("fillPaints", V::A(fills.clone())));
        }

        // strokes
        let strokes = s["strokes"].as_array().cloned().unwrap_or_default();
        if !strokes.is_empty() && ty != "text" {
            let first = &strokes[0];
            let mut paints = Vec::new();
            for sk in &strokes {
                if let Some(c) = st(sk, "strokeColor") {
                    paints.push(solid_paint(c, f(sk, "strokeOpacity").unwrap_or(1.0)));
                } else if let Some(g) = sk.get("strokeColorGradient").filter(|g| !g.is_null()) {
                    if let Some(pt) = gradient_paint(g, f(sk, "strokeOpacity").unwrap_or(1.0)) {
                        paints.push(pt);
                    }
                }
            }
            if !paints.is_empty() {
                p.push(("strokePaints", V::A(paints)));
                let wd = f(first, "strokeWidth").unwrap_or(1.0);
                p.push(("strokeWeight", n(wd)));
                p.push((
                    "strokeAlign",
                    e(match st(first, "strokeAlignment") {
                        Some("inner") => "INSIDE",
                        Some("outer") => "OUTSIDE",
                        _ => "CENTER",
                    }),
                ));
                let cap = match st(first, "strokeCapStart").or(st(first, "strokeCapEnd")) {
                    Some("round") => "ROUND",
                    Some("square") => "SQUARE",
                    Some("line-arrow") => "ARROW_LINES",
                    Some("triangle-arrow") => "TRIANGLE_FILLED",
                    Some("circle-marker") => "CIRCLE_FILLED",
                    Some("diamond-marker") => "DIAMOND_FILLED",
                    _ => "NONE",
                };
                if cap != "NONE" {
                    p.push(("strokeCap", e(cap)));
                }
                p.push(("strokeJoin", e(if cap == "ROUND" { "ROUND" } else { "MITER" })));
                match st(first, "strokeStyle") {
                    Some("dashed") => p.push(("dashPattern", V::A(vec![n(wd * 3.0), n(wd * 2.0)]))),
                    Some("dotted") => p.push(("dashPattern", V::A(vec![n(wd), n(wd)]))),
                    _ => {}
                }
                let sides: Vec<f64> = ["strokeWidthTop", "strokeWidthRight", "strokeWidthBottom", "strokeWidthLeft"]
                    .iter()
                    .map(|k| f(first, k).unwrap_or(wd))
                    .collect();
                if matches!(ty, "frame" | "rect") && sides.iter().any(|x| (x - wd).abs() > 1e-6) {
                    p.push(("borderStrokeWeightsIndependent", V::Bool(true)));
                    p.push(("borderTopWeight", n(sides[0])));
                    p.push(("borderRightWeight", n(sides[1])));
                    p.push(("borderBottomWeight", n(sides[2])));
                    p.push(("borderLeftWeight", n(sides[3])));
                }
            }
        }

        // effects
        let mut effects = Vec::new();
        for sh in s["shadow"].as_array().into_iter().flatten() {
            let inner = st(sh, "style") == Some("inner-shadow");
            let c = &sh["color"];
            effects.push(V::O(vec![
                ("type", e(if inner { "INNER_SHADOW" } else { "DROP_SHADOW" })),
                ("color", color(st(c, "color").unwrap_or("#000000"), f(c, "opacity").unwrap_or(1.0))),
                ("offset", vec2(f(sh, "offsetX").unwrap_or(0.0), f(sh, "offsetY").unwrap_or(0.0))),
                ("radius", n(f(sh, "blur").unwrap_or(0.0))),
                ("spread", n(f(sh, "spread").unwrap_or(0.0))),
                ("visible", V::Bool(sh["hidden"].as_bool() != Some(true))),
                ("blendMode", e("NORMAL")),
                ("showShadowBehindNode", V::Bool(false)),
            ]));
        }
        if let Some(bl) = s.get("blur").filter(|b| b.is_object()) {
            let radius = f(bl, "value").unwrap_or(0.0);
            effects.push(V::O(vec![
                ("type", e("FOREGROUND_BLUR")),
                ("radius", n(radius)),
                ("visible", V::Bool(bl["hidden"].as_bool() != Some(true))),
                ("blendMode", e("NORMAL")),
            ]));
        }
        if !effects.is_empty() {
            p.push(("effects", V::A(effects)));
        }

        // type specific
        match kind {
            _ if matches!(ty, "frame" | "rect") => {
                let r = [f(s, "r1"), f(s, "r2"), f(s, "r3"), f(s, "r4")].map(|x| x.unwrap_or(0.0));
                if r.iter().any(|x| *x > 0.0) {
                    if r.iter().all(|x| (x - r[0]).abs() < 1e-9) {
                        p.push(("cornerRadius", n(r[0])));
                    } else {
                        p.push(("rectangleCornerRadiiIndependent", V::Bool(true)));
                    }
                    p.push(("rectangleTopLeftCornerRadius", n(r[0])));
                    p.push(("rectangleTopRightCornerRadius", n(r[1])));
                    p.push(("rectangleBottomRightCornerRadius", n(r[2])));
                    p.push(("rectangleBottomLeftCornerRadius", n(r[3])));
                }
            }
            _ => {}
        }
        if ty == "frame" {
            p.push(("frameMaskDisabled", V::Bool(s["showContent"].as_bool() == Some(true))));
            self.layout(s, &mut p);
        }
        if kind == "BOOLEAN_OPERATION" {
            p.push((
                "booleanOperation",
                e(match st(s, "boolType") {
                    Some("difference") => "SUBTRACT",
                    Some("exclude") => "XOR",
                    Some("intersection") => "INTERSECT",
                    _ => "UNION",
                }),
            ));
        }
        if kind == "VECTOR" {
            self.vector(s, &mut p, !fills.is_empty(), w, h);
        }
        if kind == "TEXT" {
            self.text(s, &mut p);
        }

        if let Some(main) = &inst_of {
            let sym = self.alloc(main);
            p.push(("symbolData", V::O(vec![("symbolID", guid(sym)), ("symbolOverrides", V::A(vec![]))])));
        }
        if is_main {
            p.push(("isSymbolPublishable", V::Bool(false)));
            if let Some(defs) = vctx.as_ref().and_then(|c| self.sh.variant_defs.get(c)).cloned() {
                let props = self.variant_props(s);
                let specs: Vec<V> = props
                    .iter()
                    .filter_map(|(k, v)| defs.iter().find(|d| &d.0 == k).map(|d| V::O(vec![("propDefId", V::O(vec![("sessionID", n(0.0)), ("localID", n(d.1 as f64))])), ("value", V::s(v.clone()))])))
                    .collect();
                if !specs.is_empty() {
                    let nm = props.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(", ");
                    if let Some((_, slot)) = p.iter_mut().find(|(k, _)| *k == "name") {
                        *slot = V::s(nm);
                    }
                    p.push(("variantPropSpecs", V::A(specs)));
                }
            }
        }
        if s["isVariantContainer"].as_bool() == Some(true) && ty == "frame" {
            self.variant_container(s, &sid, &mut p);
        }
        self.bind_variables(s, &mut p);
        self.nodes.push(V::O(p));

        if matches!(kind, "FRAME" | "GROUP" | "BOOLEAN_OPERATION" | "SYMBOL" | "INSTANCE") {
            let lp = (ty == "frame" && st(s, "layout") == Some("flex")).then_some(s);
            self.children(s, id, abs, lp);
        }
    }

    fn layout(&mut self, s: &Value, p: &mut Props) {
        match st(s, "layout") {
            Some("flex") => {}
            Some(_) => {
                self.warn("grid layouts are exported without auto-layout (positions are kept)");
                return;
            }
            None => return,
        }
        let dir = st(s, "layoutFlexDir").unwrap_or("row");
        let horizontal = matches!(dir, "row" | "row-reverse");
        if dir.ends_with("reverse") {
            self.warn("reversed flex direction: children order kept, direction not mirrored");
        }
        p.push(("stackMode", e(if horizontal { "HORIZONTAL" } else { "VERTICAL" })));
        let gap = &s["layoutGap"];
        let (rg, cg) = (f(gap, "rowGap").unwrap_or(0.0), f(gap, "columnGap").unwrap_or(0.0));
        p.push(("stackSpacing", n(if horizontal { cg } else { rg })));
        if st(s, "layoutWrapType") == Some("wrap") {
            p.push(("stackWrap", e("WRAP")));
            p.push(("stackCounterSpacing", n(if horizontal { rg } else { cg })));
        }
        let pad = &s["layoutPadding"];
        p.push(("stackVerticalPadding", n(f(pad, "p1").unwrap_or(0.0))));
        p.push(("stackPaddingRight", n(f(pad, "p2").unwrap_or(0.0))));
        p.push(("stackPaddingBottom", n(f(pad, "p3").unwrap_or(0.0))));
        p.push(("stackHorizontalPadding", n(f(pad, "p4").unwrap_or(0.0))));
        p.push((
            "stackPrimaryAlignItems",
            e(match st(s, "layoutJustifyContent") {
                Some("center") => "CENTER",
                Some("end") => "MAX",
                Some("space-between") => "SPACE_BETWEEN",
                Some("space-around") => "SPACE_AROUND",
                Some("space-evenly") => "SPACE_EVENLY",
                _ => "MIN",
            }),
        ));
        p.push((
            "stackCounterAlignItems",
            e(match st(s, "layoutAlignItems") {
                Some("center") => "CENTER",
                Some("end") => "MAX",
                _ => "MIN",
            }),
        ));
        let (ps, cs) = if horizontal {
            (st(s, "layoutItemHSizing"), st(s, "layoutItemVSizing"))
        } else {
            (st(s, "layoutItemVSizing"), st(s, "layoutItemHSizing"))
        };
        p.push(("stackPrimarySizing", e(if ps == Some("auto") { "RESIZE_TO_FIT" } else { "FIXED" })));
        p.push(("stackCounterSizing", e(if cs == Some("auto") { "RESIZE_TO_FIT" } else { "FIXED" })));
    }

    fn blob(&mut self, b: Vec<u8>) -> f64 {
        self.blobs.push(b);
        (self.blobs.len() - 1) as f64
    }

    fn vector(&mut self, s: &Value, p: &mut Props, has_fill: bool, w: f64, h: f64) {
        let content = s["content"].as_str().unwrap_or("");
        if content.is_empty() {
            self.warn("path without content");
        }
        let (ox, oy) = origin_of(s);
        let net = build_network(content, ox, oy, has_fill);
        let nb = self.blob(network_blob(&net));
        p.push((
            "vectorData",
            V::O(vec![("vectorNetworkBlob", n(nb)), ("normalizedSize", vec2(w, h))]),
        ));
        if has_fill && !net.geometry.is_empty() {
            let gb = self.blob(net.geometry);
            p.push(("fillGeometry", V::A(vec![V::O(vec![("windingRule", e("NONZERO")), ("commandsBlob", n(gb))])])));
        }
    }

    fn text(&mut self, s: &Value, p: &mut Props) {
        let root = &s["content"];
        let mut paragraphs: Vec<(Value, Vec<Value>)> = Vec::new();
        fn collect(v: &Value, out: &mut Vec<(Value, Vec<Value>)>) {
            match v["type"].as_str() {
                Some("paragraph") => out.push((
                    v.clone(),
                    v["children"].as_array().cloned().unwrap_or_default(),
                )),
                _ => {
                    for c in v["children"].as_array().into_iter().flatten() {
                        collect(c, out);
                    }
                }
            }
        }
        collect(root, &mut paragraphs);

        let base_style = paragraphs
            .iter()
            .flat_map(|(pp, ch)| ch.iter().map(move |c| text_style(c, pp)))
            .next()
            .unwrap_or_else(|| text_style(&Value::Null, &Value::Null));

        let mut chars = String::new();
        let mut char_styles: Vec<f64> = Vec::new();
        let mut table: Vec<TextStyle> = Vec::new();
        let mut lines = Vec::new();
        let mut any_override = false;
        let count = paragraphs.len();
        for (i, (pp, spans)) in paragraphs.iter().enumerate() {
            let mut last_id = 0.0;
            for sp in spans {
                let text = sp["text"].as_str().unwrap_or("");
                if text.is_empty() {
                    continue;
                }
                let style = text_style(sp, pp);
                let sid = if style == base_style {
                    0.0
                } else {
                    any_override = true;
                    match table.iter().position(|t| *t == style) {
                        Some(k) => (k + 1) as f64,
                        None => {
                            table.push(style);
                            table.len() as f64
                        }
                    }
                };
                last_id = sid;
                chars.push_str(text);
                char_styles.extend(std::iter::repeat(sid).take(text.encode_utf16().count()));
            }
            if i + 1 < count {
                chars.push('\n');
                char_styles.push(last_id);
            }
            lines.push(V::O(vec![
                ("lineType", e("PLAIN")),
                ("styleId", n(0.0)),
                ("indentationLevel", n(0.0)),
                ("sourceDirectionality", e("AUTO")),
                ("listStartOffset", n(0.0)),
                ("isFirstLineOfList", V::Bool(false)),
            ]));
        }

        base_style.props(p);
        let align = paragraphs
            .first()
            .and_then(|(pp, ch)| pp["textAlign"].as_str().or(ch.first().and_then(|c| c["textAlign"].as_str())))
            .unwrap_or("left");
        p.push((
            "textAlignHorizontal",
            e(match align {
                "center" => "CENTER",
                "right" => "RIGHT",
                "justify" => "JUSTIFIED",
                _ => "LEFT",
            }),
        ));
        let va = root["verticalAlign"]
            .as_str()
            .or_else(|| root["children"][0]["verticalAlign"].as_str())
            .unwrap_or("top");
        p.push((
            "textAlignVertical",
            e(match va {
                "center" => "CENTER",
                "bottom" => "BOTTOM",
                _ => "TOP",
            }),
        ));
        p.push((
            "textAutoResize",
            e(match st(s, "growType") {
                Some("auto-width") => "WIDTH_AND_HEIGHT",
                Some("auto-height") => "HEIGHT",
                _ => "NONE",
            }),
        ));

        let mut td: Props = vec![("characters", V::s(chars))];
        if any_override {
            td.push(("characterStyleIDs", V::A(char_styles.into_iter().map(n).collect())));
            let tbl = table
                .iter()
                .enumerate()
                .map(|(k, t)| {
                    let mut sp: Props = vec![("styleID", n((k + 1) as f64))];
                    t.props(&mut sp);
                    V::O(sp)
                })
                .collect();
            td.push(("styleOverrideTable", V::A(tbl)));
        }
        td.push(("lines", V::A(lines)));
        p.push(("textData", V::O(td)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closed_path_becomes_one_region() {
        let net = build_network("M0,0L10,0L10,10L0,10L0,0Z", 0.0, 0.0, true);
        assert_eq!(net.vertices.len(), 4);
        assert_eq!(net.segments.len(), 4);
        assert_eq!(net.regions.len(), 1);
    }

    #[test]
    fn open_path_has_no_region() {
        let net = build_network("M0,0L10,0L10,10", 0.0, 0.0, true);
        assert_eq!((net.vertices.len(), net.segments.len(), net.regions.len()), (3, 2, 0));
    }

    #[test]
    fn matrix_inverse_roundtrip() {
        let m = M { a: 2.0, c: 1.0, e: 5.0, b: 0.5, d: 3.0, f: -2.0 };
        let i = m.mul(&m.inv());
        assert!((i.a - 1.0).abs() < 1e-9 && i.e.abs() < 1e-9 && i.f.abs() < 1e-9);
    }
}

#[cfg(test)]
mod component_tests {
    use super::*;
    use serde_json::json;

    fn shape(id: &str, ty: &str, parent: &str, x: f64, extra: Value) -> Value {
        let mut v = json!({"id": id, "name": id, "type": ty, "x": x, "y": 0.0, "width": 50.0, "height": 20.0, "rotation": 0,
            "selrect": {"x": x, "y": 0.0, "width": 50.0, "height": 20.0}, "parentId": parent, "frameId": parent, "fills": [], "strokes": []});
        if let (Some(o), Some(e)) = (v.as_object_mut(), extra.as_object()) {
            o.extend(e.clone());
        }
        v
    }

    #[test]
    fn components_variants_instances() {
        let mut objects = HashMap::new();
        let r = ROOT_ID;
        objects.insert(r.to_string(), shape(r, "frame", r, 0.0, json!({"shapes": ["vc", "copy"]})));
        objects.insert("vc".into(), shape("vc", "frame", r, 0.0, json!({"isVariantContainer": true, "shapes": ["m1", "m2"]})));
        for (id, val, comp) in [("m1", "A", "c1"), ("m2", "B", "c2")] {
            objects.insert(id.into(), shape(id, "frame", "vc", 0.0, json!({"mainInstance": true, "componentRoot": true, "componentId": comp, "shapes": []})));
            let _ = val;
        }
        objects.insert("copy".into(), shape("copy", "frame", r, 100.0, json!({"componentRoot": true, "componentId": "c2", "shapes": []})));
        let mut components = HashMap::new();
        components.insert("c1".to_string(), json!({"id": "c1", "mainInstanceId": "m1", "variantProperties": [{"name": "Kind", "value": "A"}]}));
        components.insert("c2".to_string(), json!({"id": "c2", "mainInstanceId": "m2", "variantProperties": [{"name": "Kind", "value": "B"}]}));
        let project = Project { name: "T".into(), pages: vec![Page { id: "P".into(), name: "P".into(), index: 0, objects }], components, colors: vec![], tokens: None };
        let out = convert(&project);
        let ty = |v: &V| v.get("type").and_then(V::str).unwrap_or("").to_string();
        let count = |t: &str| out.nodes.iter().filter(|n| ty(n) == t).count();
        assert_eq!(count("SYMBOL"), 2);
        assert_eq!(count("INSTANCE"), 1);
        let set = out.nodes.iter().find(|n| matches!(n.get("isStateGroup"), Some(V::Bool(true)))).expect("variant set");
        assert_eq!(set.get("componentPropDefs").unwrap().arr().len(), 1);
        let sym = out.nodes.iter().find(|n| ty(n) == "SYMBOL" && n.get("name").and_then(V::str) == Some("Kind=B")).expect("named variant");
        let inst = out.nodes.iter().find(|n| ty(n) == "INSTANCE").unwrap();
        // the instance points at the variant it was copied from
        let local = |v: Option<&V>| v.and_then(|g| g.get("localID")).and_then(V::num);
        assert_eq!(local(inst.get("symbolData").and_then(|d| d.get("symbolID"))), local(sym.get("guid")));
        assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    }
}
