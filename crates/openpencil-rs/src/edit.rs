//! Editing operations on the flat `nodeChanges` list of a document.

use crate::doc::{fmt_guid, guid_of, Guid};
use anyhow::{anyhow, bail, Result};
use fig_kiwi::{container::FigDoc, V};
use std::collections::HashMap;

pub fn nodes(doc: &mut FigDoc) -> Result<&mut Vec<V>> {
    match doc.message.get_mut("nodeChanges") {
        Some(V::A(v)) => Ok(v),
        _ => bail!("document has no nodes"),
    }
}

pub fn g_of(v: &V) -> Option<Guid> {
    v.get("guid").and_then(guid_of)
}
pub fn parent_of(v: &V) -> Option<Guid> {
    v.get("parentIndex").and_then(|p| p.get("guid")).and_then(guid_of)
}
pub fn guid_v(g: Guid) -> V {
    V::O(vec![("sessionID", V::N(g.0 as f64)), ("localID", V::N(g.1 as f64))])
}
pub fn pos_of(v: &V) -> String {
    v.get("parentIndex").and_then(|p| p.get("position")).and_then(V::str).unwrap_or("").to_string()
}
pub fn ty_of(v: &V) -> &str {
    v.get("type").and_then(V::str).unwrap_or("")
}

pub fn index_of(ns: &[V], g: Guid) -> Result<usize> {
    ns.iter().position(|n| g_of(n) == Some(g)).ok_or_else(|| anyhow!("node {} not found", fmt_guid(g)))
}

/// Children indices of `g`, ordered by position.
pub fn children(ns: &[V], g: Guid) -> Vec<usize> {
    let mut c: Vec<(String, usize)> = ns.iter().enumerate().filter(|(_, n)| parent_of(n) == Some(g)).map(|(i, n)| (pos_of(n), i)).collect();
    c.sort();
    c.into_iter().map(|(_, i)| i).collect()
}

pub fn subtree(ns: &[V], g: Guid) -> Vec<usize> {
    let mut out = Vec::new();
    let mut stack = vec![g];
    while let Some(cur) = stack.pop() {
        if let Ok(i) = index_of(ns, cur) {
            out.push(i);
        }
        for c in children(ns, cur) {
            if let Some(cg) = g_of(&ns[c]) {
                stack.push(cg);
            }
        }
    }
    out
}

pub fn next_position(ns: &[V], parent: Guid) -> String {
    match children(ns, parent).last() {
        Some(&i) => format!("{}!", pos_of(&ns[i])),
        None => "!".into(),
    }
}

pub fn new_guid(ns: &[V], session: u32) -> Guid {
    let mut max = ns.iter().filter_map(g_of).filter(|g| g.0 == session).map(|g| g.1).max().unwrap_or(0);
    // ids that live in the same space but are not nodes: variable modes, component property definitions
    for n in ns {
        for m in n.get("variableSetModes").map(|a| a.arr()).unwrap_or(&[]) {
            if let Some(g) = m.get("id").and_then(guid_of).filter(|g| g.0 == session) {
                max = max.max(g.1);
            }
        }
        for d in n.get("componentPropDefs").map(|a| a.arr()).unwrap_or(&[]) {
            if let Some(g) = d.get("id").and_then(guid_of).filter(|g| g.0 == session) {
                max = max.max(g.1);
            }
        }
    }
    (session, max + 1)
}

/// Session id used for new objects that are not tied to a parent (variables, sets).
pub fn doc_session(ns: &[V]) -> u32 {
    ns.iter().filter_map(g_of).map(|g| g.0).find(|s| *s != 0).unwrap_or(1)
}

pub fn parse_color(s: &str) -> Result<(f64, f64, f64, f64)> {
    let h = s.trim().trim_start_matches('#');
    let p = |a: usize| u8::from_str_radix(h.get(a..a + 2).unwrap_or("zz"), 16).map(|x| x as f64 / 255.0).map_err(|_| anyhow!("bad color '{s}' (use #rrggbb or #rrggbbaa)"));
    match h.len() {
        6 => Ok((p(0)?, p(2)?, p(4)?, 1.0)),
        8 => Ok((p(0)?, p(2)?, p(4)?, p(6)?)),
        3 => {
            let d = |i: usize| u8::from_str_radix(&h[i..i + 1], 16).map(|x| x as f64 * 17.0 / 255.0).map_err(|_| anyhow!("bad color '{s}'"));
            Ok((d(0)?, d(1)?, d(2)?, 1.0))
        }
        _ => bail!("bad color '{s}' (use #rrggbb or #rrggbbaa)"),
    }
}

pub fn solid(s: &str) -> Result<V> {
    let (r, g, b, a) = parse_color(s)?;
    Ok(V::O(vec![
        ("type", V::s("SOLID")),
        ("color", V::O(vec![("r", V::N(r)), ("g", V::N(g)), ("b", V::N(b)), ("a", V::N(1.0))])),
        ("opacity", V::N(a)),
        ("visible", V::Bool(true)),
        ("blendMode", V::s("NORMAL")),
    ]))
}

pub fn paints(s: &str) -> Result<V> {
    if s == "none" || s.is_empty() {
        return Ok(V::A(vec![]));
    }
    Ok(V::A(s.split('+').map(solid).collect::<Result<_>>()?))
}

fn num(s: &str, key: &str) -> Result<f64> {
    s.trim().trim_end_matches("px").parse().map_err(|_| anyhow!("{key}: '{s}' is not a number"))
}
fn boolean(s: &str, key: &str) -> Result<bool> {
    match s {
        "true" | "1" | "yes" | "on" => Ok(true),
        "false" | "0" | "no" | "off" => Ok(false),
        _ => bail!("{key}: expected true/false"),
    }
}

pub fn matrix_get(v: &V) -> [f64; 6] {
    let m = v.get("transform");
    let g = |k: &str, d: f64| m.and_then(|m| m.get(k)).and_then(V::num).unwrap_or(d);
    [g("m00", 1.0), g("m01", 0.0), g("m02", 0.0), g("m10", 0.0), g("m11", 1.0), g("m12", 0.0)]
}
pub fn matrix_set(v: &mut V, m: [f64; 6]) {
    v.set(
        "transform",
        V::O(vec![("m00", V::N(m[0])), ("m01", V::N(m[1])), ("m02", V::N(m[2])), ("m10", V::N(m[3])), ("m11", V::N(m[4])), ("m12", V::N(m[5]))]),
    );
}
pub fn size_get(v: &V) -> (f64, f64) {
    let s = v.get("size");
    (s.and_then(|s| s.get("x")).and_then(V::num).unwrap_or(0.0), s.and_then(|s| s.get("y")).and_then(V::num).unwrap_or(0.0))
}
pub fn size_set(v: &mut V, w: f64, h: f64) {
    v.set("size", V::O(vec![("x", V::N(w)), ("y", V::N(h))]));
}

pub fn weight_name(w: u32) -> &'static str {
    match w {
        0..=149 => "Thin",
        150..=249 => "Extra Light",
        250..=349 => "Light",
        350..=449 => "Regular",
        450..=549 => "Medium",
        550..=649 => "Semi Bold",
        650..=749 => "Bold",
        750..=849 => "Extra Bold",
        _ => "Black",
    }
}

pub fn set_text(v: &mut V, text: &str) {
    let lines: Vec<V> = text
        .split('\n')
        .map(|_| {
            V::O(vec![
                ("lineType", V::s("PLAIN")),
                ("styleId", V::N(0.0)),
                ("indentationLevel", V::N(0.0)),
                ("sourceDirectionality", V::s("AUTO")),
                ("listStartOffset", V::N(0.0)),
                ("isFirstLineOfList", V::Bool(false)),
            ])
        })
        .collect();
    v.set("textData", V::O(vec![("characters", V::s(text)), ("lines", V::A(lines))]));
    v.remove("derivedTextData");
}

fn font_name(v: &V) -> (String, String) {
    let f = v.get("fontName");
    (
        f.and_then(|f| f.get("family")).and_then(V::str).unwrap_or("Inter").to_string(),
        f.and_then(|f| f.get("style")).and_then(V::str).unwrap_or("Regular").to_string(),
    )
}

/// Properties settable with `set key=value`.
pub const SETTABLE: &str = "name, visible, opacity, x, y, width, height, rotation, fill, stroke, strokeWeight, cornerRadius, clip, \
text, fontSize, fontFamily, fontWeight, textColor, lineHeight, letterSpacing, textAlign, constraintH, constraintV";

pub fn set_prop(v: &mut V, key: &str, val: &str) -> Result<()> {
    let ty = ty_of(v).to_string();
    match key {
        "name" => v.set("name", V::s(val)),
        "visible" => v.set("visible", V::Bool(boolean(val, key)?)),
        "opacity" => v.set("opacity", V::N(num(val, key)?.clamp(0.0, 1.0))),
        "x" | "y" => {
            let mut m = matrix_get(v);
            m[if key == "x" { 2 } else { 5 }] = num(val, key)?;
            matrix_set(v, m);
        }
        "width" | "height" => {
            let (mut w, mut h) = size_get(v);
            if key == "width" {
                w = num(val, key)?
            } else {
                h = num(val, key)?
            }
            size_set(v, w, h);
            if ty == "TEXT" {
                v.set("textAutoResize", V::s("NONE"));
                v.remove("derivedTextData");
            }
        }
        "rotation" => {
            let (w, h) = size_get(v);
            let m = matrix_get(v);
            let a = num(val, key)?.to_radians();
            // rotate around the node centre, keeping the centre in place
            let (cx, cy) = (m[0] * w / 2.0 + m[1] * h / 2.0 + m[2], m[3] * w / 2.0 + m[4] * h / 2.0 + m[5]);
            let (c, s) = (a.cos(), a.sin());
            let nm = [c, -s, cx - (c * w / 2.0 - s * h / 2.0), s, c, cy - (s * w / 2.0 + c * h / 2.0)];
            matrix_set(v, nm);
        }
        "fill" => {
            if ty == "TEXT" {
                v.set("fillPaints", paints(val)?)
            } else {
                v.set("fillPaints", paints(val)?)
            }
        }
        "textColor" => v.set("fillPaints", paints(val)?),
        "stroke" => {
            v.set("strokePaints", paints(val)?);
            if v.get("strokeWeight").is_none() {
                v.set("strokeWeight", V::N(1.0));
            }
            if v.get("strokeAlign").is_none() {
                v.set("strokeAlign", V::s("INSIDE"));
            }
        }
        "strokeWeight" => v.set("strokeWeight", V::N(num(val, key)?)),
        "cornerRadius" => {
            let r = num(val, key)?;
            v.set("cornerRadius", V::N(r));
            for k in ["rectangleTopLeftCornerRadius", "rectangleTopRightCornerRadius", "rectangleBottomLeftCornerRadius", "rectangleBottomRightCornerRadius"] {
                v.set(k, V::N(r));
            }
            v.set("rectangleCornerRadiiIndependent", V::Bool(false));
        }
        "clip" => v.set("frameMaskDisabled", V::Bool(!boolean(val, key)?)),
        "text" => {
            if ty != "TEXT" {
                bail!("'text' can only be set on TEXT nodes");
            }
            set_text(v, &val.replace("\\n", "\n"));
        }
        "fontSize" => {
            v.set("fontSize", V::N(num(val, key)?));
            v.remove("derivedTextData");
        }
        "fontFamily" => {
            let (_, st) = font_name(v);
            v.set("fontName", V::O(vec![("family", V::s(val)), ("style", V::s(st)), ("postscript", V::s(""))]));
            v.remove("derivedTextData");
        }
        "fontWeight" => {
            let (fam, _) = font_name(v);
            let st = match val.parse::<u32>() {
                Ok(w) => weight_name(w).to_string(),
                Err(_) => val.to_string(),
            };
            v.set("fontName", V::O(vec![("family", V::s(fam)), ("style", V::s(st)), ("postscript", V::s(""))]));
            v.remove("derivedTextData");
        }
        "lineHeight" => {
            v.set("lineHeight", V::O(vec![("value", V::N(num(val.trim_end_matches('%'), key)?)), ("units", V::s(if val.ends_with('%') { "PERCENT" } else { "PIXELS" }))]));
            v.remove("derivedTextData");
        }
        "letterSpacing" => {
            v.set("letterSpacing", V::O(vec![("value", V::N(num(val.trim_end_matches('%'), key)?)), ("units", V::s(if val.ends_with('%') { "PERCENT" } else { "PIXELS" }))]));
            v.remove("derivedTextData");
        }
        "textAlign" => v.set(
            "textAlignHorizontal",
            V::s(match val {
                "left" => "LEFT",
                "center" => "CENTER",
                "right" => "RIGHT",
                "justify" => "JUSTIFIED",
                _ => bail!("textAlign: left|center|right|justify"),
            }),
        ),
        "constraintH" => v.set("horizontalConstraint", V::s(constraint(val)?)),
        "constraintV" => v.set("verticalConstraint", V::s(constraint(val)?)),
        _ => bail!("unknown property '{key}'. Settable: {SETTABLE}"),
    }
    Ok(())
}

fn constraint(s: &str) -> Result<&'static str> {
    Ok(match s.to_lowercase().as_str() {
        "min" | "left" | "top" => "MIN",
        "max" | "right" | "bottom" => "MAX",
        "center" => "CENTER",
        "stretch" => "STRETCH",
        "scale" => "SCALE",
        _ => bail!("constraint: min|max|center|stretch|scale"),
    })
}

pub fn set_many(ns: &mut [V], g: Guid, pairs: &[String]) -> Result<()> {
    let i = index_of(ns, g)?;
    for p in pairs {
        let (k, v) = p.split_once('=').ok_or_else(|| anyhow!("expected key=value, got '{p}'"))?;
        set_prop(&mut ns[i], k.trim(), v)?;
    }
    Ok(())
}

#[derive(Default, Clone)]
pub struct CreateSpec {
    pub ty: String,
    pub name: Option<String>,
    pub x: f64,
    pub y: f64,
    pub width: Option<f64>,
    pub height: Option<f64>,
    pub fill: Option<String>,
    pub text: Option<String>,
    pub radius: Option<f64>,
}

pub fn create(ns: &mut Vec<V>, parent: Guid, spec: &CreateSpec) -> Result<Guid> {
    let pi = index_of(ns, parent)?;
    let pty = ty_of(&ns[pi]).to_string();
    if matches!(pty.as_str(), "TEXT" | "VECTOR" | "RECTANGLE" | "ELLIPSE") {
        bail!("cannot add children to a {pty}");
    }
    let ty = spec.ty.to_uppercase();
    if !matches!(ty.as_str(), "FRAME" | "RECTANGLE" | "ELLIPSE" | "TEXT" | "GROUP") {
        bail!("type must be one of FRAME, RECTANGLE, ELLIPSE, TEXT, GROUP");
    }
    let g = new_guid(ns, parent.0);
    let (dw, dh) = if ty == "TEXT" { (100.0, 20.0) } else { (100.0, 100.0) };
    let mut v = V::O(vec![
        ("guid", guid_v(g)),
        ("phase", V::s("CREATED")),
        ("parentIndex", V::O(vec![("guid", guid_v(parent)), ("position", V::s(next_position(ns, parent)))])),
        ("type", V::s(ty.clone())),
        ("name", V::s(spec.name.clone().unwrap_or_else(|| format!("{}{}", &ty[..1], ty[1..].to_lowercase())))),
        ("visible", V::Bool(true)),
        ("opacity", V::N(1.0)),
    ]);
    size_set(&mut v, spec.width.unwrap_or(dw), spec.height.unwrap_or(dh));
    matrix_set(&mut v, [1.0, 0.0, spec.x, 0.0, 1.0, spec.y]);
    match ty.as_str() {
        "TEXT" => {
            v.set("fontSize", V::N(14.0));
            v.set("fontName", V::O(vec![("family", V::s("Inter")), ("style", V::s("Regular")), ("postscript", V::s(""))]));
            v.set("textAlignHorizontal", V::s("LEFT"));
            v.set("textAlignVertical", V::s("TOP"));
            v.set("textAutoResize", V::s(if spec.width.is_some() { "HEIGHT" } else { "WIDTH_AND_HEIGHT" }));
            v.set("fillPaints", paints(spec.fill.as_deref().unwrap_or("#000000"))?);
            set_text(&mut v, spec.text.as_deref().unwrap_or("Text"));
        }
        "GROUP" => {}
        _ => {
            if let Some(f) = &spec.fill {
                v.set("fillPaints", paints(f)?);
            } else if ty != "FRAME" {
                v.set("fillPaints", paints("#d9d9d9")?);
            }
            if let Some(r) = spec.radius {
                set_prop(&mut v, "cornerRadius", &r.to_string())?;
            }
            if ty == "FRAME" {
                v.set("frameMaskDisabled", V::Bool(false));
            }
        }
    }
    ns.push(v);
    Ok(g)
}

pub fn delete(ns: &mut Vec<V>, g: Guid) -> Result<usize> {
    let ty = ty_of(&ns[index_of(ns, g)?]).to_string();
    if ty == "DOCUMENT" {
        bail!("cannot delete the document");
    }
    let mut idx = subtree(ns, g);
    idx.sort_unstable_by(|a, b| b.cmp(a));
    let n = idx.len();
    for i in idx {
        ns.remove(i);
    }
    Ok(n)
}

pub fn clone_subtree(ns: &mut Vec<V>, g: Guid, to: Option<Guid>, dx: f64, dy: f64) -> Result<Guid> {
    let src = index_of(ns, g)?;
    if ty_of(&ns[src]) == "DOCUMENT" {
        bail!("cannot clone the document");
    }
    let parent = to.or_else(|| parent_of(&ns[src])).ok_or_else(|| anyhow!("node has no parent"))?;
    index_of(ns, parent)?;
    let idx = subtree(ns, g);
    let session = parent.0;
    let mut next = new_guid(ns, session).1;
    let mut map: HashMap<Guid, Guid> = HashMap::new();
    for &i in &idx {
        map.insert(g_of(&ns[i]).unwrap(), (session, next));
        next += 1;
    }
    let mut copies = Vec::new();
    for &i in &idx {
        let mut v = ns[i].clone();
        let old = g_of(&v).unwrap();
        v.set("guid", guid_v(map[&old]));
        if old == g {
            v.set("parentIndex", V::O(vec![("guid", guid_v(parent)), ("position", V::s(next_position(ns, parent)))]));
            let mut m = matrix_get(&v);
            m[2] += dx;
            m[5] += dy;
            matrix_set(&mut v, m);
            let nm = format!("{} copy", v.get("name").and_then(V::str).unwrap_or(""));
            v.set("name", V::s(nm));
        } else if let Some(p) = parent_of(&v).and_then(|p| map.get(&p).copied()) {
            let pos = pos_of(&v);
            v.set("parentIndex", V::O(vec![("guid", guid_v(p)), ("position", V::s(pos))]));
        }
        v.remove("overrideKey");
        copies.push(v);
    }
    ns.extend(copies);
    Ok(map[&g])
}

pub fn move_node(ns: &mut [V], g: Guid, to: Guid, index: Option<usize>) -> Result<()> {
    let i = index_of(ns, g)?;
    index_of(ns, to)?;
    if subtree(ns, g).iter().any(|&k| g_of(&ns[k]) == Some(to)) {
        bail!("cannot move a node into itself or its descendants");
    }
    let pos = match index {
        Some(n) => {
            let sib: Vec<String> = children(ns, to).into_iter().filter(|&k| k != i).map(|k| pos_of(&ns[k])).collect();
            if n == 0 {
                match sib.first() {
                    Some(f) => format!("{}", prev_pos(f)),
                    None => "!".into(),
                }
            } else if n >= sib.len() {
                sib.last().map(|l| format!("{l}!")).unwrap_or("!".into())
            } else {
                between(&sib[n - 1], &sib[n])
            }
        }
        None => children(ns, to).last().map(|&k| format!("{}!", pos_of(&ns[k]))).unwrap_or("!".into()),
    };
    ns[i].set("parentIndex", V::O(vec![("guid", guid_v(to)), ("position", V::s(pos))]));
    Ok(())
}

fn prev_pos(first: &str) -> String {
    // a string that sorts before `first`
    let mut b: Vec<u8> = first.bytes().collect();
    if let Some(last) = b.last_mut() {
        if *last > b'!' {
            *last -= 1;
            b.push(b'~');
            return String::from_utf8_lossy(&b).into_owned();
        }
    }
    format!(" {first}")
}

fn between(a: &str, b: &str) -> String {
    // a < result < b : append to `a` a char below what b continues with
    let c = format!("{a}~");
    if c.as_str() < b {
        return c;
    }
    format!("{a}!")
}

pub fn add_page(ns: &mut Vec<V>, name: &str) -> Result<Guid> {
    let root = ns.iter().find(|n| ty_of(n) == "DOCUMENT").and_then(g_of).ok_or_else(|| anyhow!("no document node"))?;
    let session = ns.iter().filter(|n| ty_of(n) == "CANVAS").filter_map(g_of).map(|g| g.0).next().unwrap_or(1);
    let g = new_guid(ns, session);
    let pos = next_position(ns, root);
    ns.push(V::O(vec![
        ("guid", guid_v(g)),
        ("phase", V::s("CREATED")),
        ("parentIndex", V::O(vec![("guid", guid_v(root)), ("position", V::s(pos))])),
        ("type", V::s("CANVAS")),
        ("name", V::s(name)),
        ("visible", V::Bool(true)),
        ("opacity", V::N(1.0)),
        ("transform", V::O(vec![("m00", V::N(1.0)), ("m01", V::N(0.0)), ("m02", V::N(0.0)), ("m10", V::N(0.0)), ("m11", V::N(1.0)), ("m12", V::N(0.0))])),
        ("backgroundColor", V::O(vec![("r", V::N(0.96)), ("g", V::N(0.96)), ("b", V::N(0.96)), ("a", V::N(1.0))])),
        ("backgroundOpacity", V::N(1.0)),
        ("backgroundEnabled", V::Bool(true)),
        ("pageType", V::s("DESIGN")),
    ]));
    Ok(g)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc() -> Vec<V> {
        let mut ns = vec![V::O(vec![
            ("guid", guid_v((0, 0))),
            ("phase", V::s("CREATED")),
            ("type", V::s("DOCUMENT")),
            ("name", V::s("Doc")),
        ])];
        let page = add_page(&mut ns, "P").unwrap();
        create(&mut ns, page, &CreateSpec { ty: "frame".into(), width: Some(200.0), height: Some(100.0), ..Default::default() }).unwrap();
        ns
    }

    #[test]
    fn create_set_clone_delete() {
        let mut ns = doc();
        let frame = g_of(ns.last().unwrap()).unwrap();
        let r = create(&mut ns, frame, &CreateSpec { ty: "rectangle".into(), x: 5.0, y: 6.0, fill: Some("#ff0000".into()), ..Default::default() }).unwrap();
        set_many(&mut ns, r, &["x=10".into(), "opacity=0.5".into(), "name=Box".into(), "cornerRadius=4".into()]).unwrap();
        let i = index_of(&ns, r).unwrap();
        assert_eq!(matrix_get(&ns[i])[2], 10.0);
        assert_eq!(ns[i].get("name").and_then(V::str), Some("Box"));
        let c = clone_subtree(&mut ns, frame, None, 20.0, 0.0).unwrap();
        assert_eq!(subtree(&ns, c).len(), 2);
        assert_eq!(delete(&mut ns, frame).unwrap(), 2);
        assert!(index_of(&ns, frame).is_err());
        assert!(set_many(&mut ns, c, &["bogus=1".into()]).is_err());
    }

    #[test]
    fn container_roundtrip_with_edits() {
        let ns = doc();
        let mut d = FigDoc {
            schema_raw: fig_kiwi::SCHEMA.to_vec(),
            version: 101,
            message: V::O(vec![("type", V::s("NODE_CHANGES")), ("nodeChanges", V::A(ns))]),
            extra: vec![],
        };
        let bytes = fig_kiwi::container::write(&d).unwrap();
        let back = fig_kiwi::container::read(&bytes).unwrap();
        assert_eq!(back.node_changes().len(), d.node_changes().len());
        let _ = nodes(&mut d).unwrap();
    }

    #[test]
    fn move_with_index_orders_children() {
        let mut ns = doc();
        let frame = g_of(ns.last().unwrap()).unwrap();
        let a = create(&mut ns, frame, &CreateSpec { ty: "rectangle".into(), ..Default::default() }).unwrap();
        let b = create(&mut ns, frame, &CreateSpec { ty: "rectangle".into(), ..Default::default() }).unwrap();
        move_node(&mut ns, b, frame, Some(0)).unwrap();
        let order: Vec<Guid> = children(&ns, frame).into_iter().filter_map(|i| g_of(&ns[i])).collect();
        assert_eq!(order, vec![b, a]);
    }
}
