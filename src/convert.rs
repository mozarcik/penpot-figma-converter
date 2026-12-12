//! Penpot shape tree -> Figma `NodeChange` records.

use crate::kiwi::V;
use crate::penpot::{Page, Project, ROOT_ID};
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

struct Conv<'a> {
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
        let mut c = Conv { page, next, nodes, blobs, warnings, stats };
        if let Some(root) = page.objects.get(ROOT_ID) {
            c.children(root, canvas, M::ID, None);
        }
        next = c.next;
        nodes = c.nodes;
        blobs = c.blobs;
        warnings = c.warnings;
        stats = c.stats;
    }
    Output { nodes, blobs, warnings, stats }
}

impl Conv<'_> {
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
        let id = self.next;
        self.next += 1;
        *self.stats.entry(match kind {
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
                if (matches!(kind, "FRAME" | "RECTANGLE")) && sides.iter().any(|x| (x - wd).abs() > 1e-6) {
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
            "FRAME" | "RECTANGLE" => {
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
        if kind == "FRAME" {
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

        self.nodes.push(V::O(p));

        if matches!(kind, "FRAME" | "GROUP" | "BOOLEAN_OPERATION") {
            let lp = (kind == "FRAME" && st(s, "layout") == Some("flex")).then_some(s);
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
