//! Figma variables: collections (VARIABLE_SET), variables (VARIABLE), modes, bindings.

use crate::doc::{f, Guid};
use crate::edit::{self, g_of, guid_v, matrix_get, next_position, ty_of};
use crate::doc::guid_of;
use anyhow::{anyhow, bail, Result};
use fig_kiwi::V;
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq)]
pub enum Val {
    Color([f64; 4]),
    Float(f64),
    Str(String),
    Bool(bool),
    Alias(Guid),
}

#[derive(Clone, Debug)]
pub struct VSet {
    pub guid: Guid,
    pub name: String,
    pub modes: Vec<(Guid, String)>,
}

#[derive(Clone, Debug)]
pub struct Var {
    pub guid: Guid,
    pub name: String,
    pub set: Guid,
    pub ty: String,
    pub values: Vec<(Guid, Val)>,
}

#[derive(Default, Clone)]
pub struct Model {
    pub sets: Vec<VSet>,
    pub vars: Vec<Var>,
}

pub type Modes = HashMap<Guid, Guid>;

fn val_of(data: &V) -> Option<Val> {
    let v = data.get("value")?;
    if let Some(a) = v.get("alias").and_then(|a| a.get("guid")).and_then(guid_of) {
        return Some(Val::Alias(a));
    }
    if let Some(c) = v.get("colorValue") {
        return Some(Val::Color([f(c, "r")?, f(c, "g")?, f(c, "b")?, f(c, "a").unwrap_or(1.0)]));
    }
    if let Some(x) = v.get("floatValue").and_then(V::num) {
        return Some(Val::Float(x));
    }
    if let Some(V::Bool(b)) = v.get("boolValue") {
        return Some(Val::Bool(*b));
    }
    if let Some(s) = v.get("textValue").and_then(V::str) {
        return Some(Val::Str(s.to_string()));
    }
    None
}

fn data_of(val: &Val, ty: &str) -> V {
    let (value, dt) = match val {
        Val::Color(c) => (V::O(vec![("colorValue", V::O(vec![("r", V::N(c[0])), ("g", V::N(c[1])), ("b", V::N(c[2])), ("a", V::N(c[3]))]))]), "COLOR"),
        Val::Float(x) => (V::O(vec![("floatValue", V::N(*x))]), "FLOAT"),
        Val::Bool(b) => (V::O(vec![("boolValue", V::Bool(*b))]), "BOOLEAN"),
        Val::Str(s) => (V::O(vec![("textValue", V::s(s.clone()))]), "STRING"),
        Val::Alias(g) => (V::O(vec![("alias", V::O(vec![("guid", guid_v(*g))]))]), "ALIAS"),
    };
    V::O(vec![("value", value), ("dataType", V::s(dt)), ("resolvedDataType", V::s(ty))])
}

impl Model {
    pub fn from_nodes<'a>(ns: impl IntoIterator<Item = &'a V>) -> Model {
        let mut m = Model::default();
        for n in ns {
            if n.get("phase").and_then(V::str) == Some("REMOVED") {
                continue;
            }
            let Some(g) = g_of(n) else { continue };
            let name = n.get("name").and_then(V::str).unwrap_or("").to_string();
            match ty_of(n) {
                "VARIABLE_SET" => m.sets.push(VSet {
                    guid: g,
                    name,
                    modes: n
                        .get("variableSetModes")
                        .map(|a| a.arr())
                        .unwrap_or(&[])
                        .iter()
                        .filter_map(|x| Some((x.get("id").and_then(guid_of)?, x.get("name").and_then(V::str)?.to_string())))
                        .collect(),
                }),
                "VARIABLE" => {
                    let Some(set) = n.get("variableSetID").and_then(|s| s.get("guid")).and_then(guid_of) else { continue };
                    let values = n
                        .get("variableDataValues")
                        .and_then(|d| d.get("entries"))
                        .map(|a| a.arr())
                        .unwrap_or(&[])
                        .iter()
                        .filter_map(|e| Some((e.get("modeID").and_then(guid_of)?, val_of(e.get("variableData")?)?)))
                        .collect();
                    m.vars.push(Var { guid: g, name, set, ty: n.get("variableResolvedType").and_then(V::str).unwrap_or("").to_string(), values });
                }
                _ => {}
            }
        }
        m
    }

    pub fn var(&self, g: Guid) -> Option<&Var> {
        self.vars.iter().find(|v| v.guid == g)
    }
    pub fn set(&self, g: Guid) -> Option<&VSet> {
        self.sets.iter().find(|s| s.guid == g)
    }
    pub fn find_set(&self, name: &str) -> Option<&VSet> {
        self.sets.iter().find(|s| s.name == name)
    }
    /// A variable by id (`1:4`) or by name; names may be given as `Set/name` to disambiguate.
    pub fn find_var(&self, key: &str) -> Option<&Var> {
        if let Some(g) = crate::doc::parse_guid(key) {
            if let Some(v) = self.var(g) {
                return Some(v);
            }
        }
        self.vars.iter().find(|v| v.name == key).or_else(|| {
            let (s, n) = key.split_once('/')?;
            self.vars.iter().find(|v| v.name == n && self.set(v.set).map(|x| x.name == s).unwrap_or(false))
        })
    }

    /// Selected modes from `Set=Mode` pairs (sets without a selection use their first mode).
    pub fn parse_modes(&self, pairs: &[String]) -> Result<Modes> {
        let mut m = Modes::new();
        for p in pairs {
            let (s, md) = p.split_once('=').ok_or_else(|| anyhow!("--mode expects Set=Mode, got '{p}'"))?;
            let set = self.find_set(s).ok_or_else(|| anyhow!("no variable collection '{s}'"))?;
            let mode = set.modes.iter().find(|x| x.1 == md).ok_or_else(|| anyhow!("collection '{s}' has no mode '{md}'"))?;
            m.insert(set.guid, mode.0);
        }
        Ok(m)
    }

    pub fn resolve(&self, g: Guid, modes: &Modes) -> Option<Val> {
        self.resolve_depth(g, modes, 0)
    }
    fn resolve_depth(&self, g: Guid, modes: &Modes, depth: u32) -> Option<Val> {
        if depth > 16 {
            return None;
        }
        let var = self.var(g)?;
        let set = self.set(var.set)?;
        let mode = modes.get(&set.guid).copied().or_else(|| set.modes.first().map(|m| m.0))?;
        let val = var.values.iter().find(|(m, _)| *m == mode).or_else(|| var.values.first())?.1.clone();
        match val {
            Val::Alias(a) => self.resolve_depth(a, modes, depth + 1),
            v => Some(v),
        }
    }
}

pub fn fmt_val(v: &Val) -> String {
    match v {
        Val::Color(c) => {
            let h = |x: f64| (x * 255.0).round().clamp(0.0, 255.0) as u8;
            if (c[3] - 1.0).abs() < 1e-3 {
                format!("#{:02x}{:02x}{:02x}", h(c[0]), h(c[1]), h(c[2]))
            } else {
                format!("#{:02x}{:02x}{:02x}{:02x}", h(c[0]), h(c[1]), h(c[2]), h(c[3]))
            }
        }
        Val::Float(x) => {
            if x.fract() == 0.0 {
                format!("{}", *x as i64)
            } else {
                format!("{x}")
            }
        }
        Val::Str(s) => format!("{s:?}"),
        Val::Bool(b) => b.to_string(),
        Val::Alias(g) => format!("alias {}", crate::doc::fmt_guid(*g)),
    }
}

// ───────── applying variables to a node (render time) ─────────

fn set_corner(v: &mut V, field: &str, x: f64) {
    let corners = ["rectangleTopLeftCornerRadius", "rectangleTopRightCornerRadius", "rectangleBottomLeftCornerRadius", "rectangleBottomRightCornerRadius"];
    match field {
        "CORNER_RADIUS" => {
            v.set("cornerRadius", V::N(x));
            for c in corners {
                v.set(c, V::N(x));
            }
            v.set("rectangleCornerRadiiIndependent", V::Bool(false));
        }
        _ => {
            if !matches!(v.get("rectangleCornerRadiiIndependent"), Some(V::Bool(true))) {
                let base = f(v, "cornerRadius").unwrap_or(0.0);
                for c in corners {
                    v.set(c, V::N(base));
                }
            }
            v.set("rectangleCornerRadiiIndependent", V::Bool(true));
            let key = match field {
                "RECTANGLE_TOP_LEFT_CORNER_RADIUS" => corners[0],
                "RECTANGLE_TOP_RIGHT_CORNER_RADIUS" => corners[1],
                "RECTANGLE_BOTTOM_LEFT_CORNER_RADIUS" => corners[2],
                _ => corners[3],
            };
            v.set(key, V::N(x));
        }
    }
}

/// Returns a copy of `v` with variable bindings resolved, or `None` when nothing is bound.
pub fn apply(model: &Model, modes: &Modes, v: &V) -> Option<V> {
    let has_paint_var = ["fillPaints", "strokePaints"].iter().any(|k| v.get(k).map(|a| a.arr().iter().any(|p| p.get("colorVar").is_some())).unwrap_or(false));
    let entries = v.get("variableConsumptionMap").and_then(|m| m.get("entries")).map(|a| a.arr()).unwrap_or(&[]);
    if !has_paint_var && entries.is_empty() {
        return None;
    }
    let mut out = v.clone();
    for key in ["fillPaints", "strokePaints"] {
        let Some(V::A(ps)) = out.get_mut(key) else { continue };
        for p in ps.iter_mut() {
            let alias = p.get("colorVar").and_then(|c| c.get("value")).and_then(|x| x.get("alias")).and_then(|a| a.get("guid")).and_then(guid_of);
            if let Some(Val::Color(c)) = alias.and_then(|a| model.resolve(a, modes)) {
                p.set("color", V::O(vec![("r", V::N(c[0])), ("g", V::N(c[1])), ("b", V::N(c[2])), ("a", V::N(1.0))]));
                if c[3] < 1.0 {
                    let op = p.get("opacity").and_then(V::num).unwrap_or(1.0);
                    p.set("opacity", V::N(op * c[3]));
                }
            }
        }
    }
    for e in entries {
        let Some(field) = e.get("variableField").and_then(V::str) else { continue };
        let alias = e.get("variableData").and_then(|d| d.get("value")).and_then(|x| x.get("alias")).and_then(|a| a.get("guid")).and_then(guid_of);
        let Some(val) = alias.and_then(|a| model.resolve(a, modes)) else { continue };
        match (field, &val) {
            ("CORNER_RADIUS" | "RECTANGLE_TOP_LEFT_CORNER_RADIUS" | "RECTANGLE_TOP_RIGHT_CORNER_RADIUS" | "RECTANGLE_BOTTOM_LEFT_CORNER_RADIUS" | "RECTANGLE_BOTTOM_RIGHT_CORNER_RADIUS", Val::Float(x)) => set_corner(&mut out, field, *x),
            ("STROKE_WEIGHT", Val::Float(x)) => out.set("strokeWeight", V::N(*x)),
            ("OPACITY", Val::Float(x)) => out.set("opacity", V::N(*x)),
            ("FONT_SIZE", Val::Float(x)) => out.set("fontSize", V::N(*x)),
            ("WIDTH", Val::Float(x)) => {
                let (_, h) = edit::size_get(&out);
                edit::size_set(&mut out, *x, h)
            }
            ("HEIGHT", Val::Float(x)) => {
                let (w, _) = edit::size_get(&out);
                edit::size_set(&mut out, w, *x)
            }
            ("VISIBLE", Val::Bool(b)) => out.set("visible", V::Bool(*b)),
            ("TEXT_DATA", Val::Str(s)) => edit::set_text(&mut out, s),
            _ => {}
        }
    }
    Some(out)
}

// ───────── editing ─────────

fn internal_canvas(ns: &mut Vec<V>) -> Result<Guid> {
    if let Some(g) = ns.iter().find(|n| ty_of(n) == "CANVAS" && matches!(n.get("internalOnly"), Some(V::Bool(true)))).and_then(g_of) {
        return Ok(g);
    }
    let root = ns.iter().find(|n| ty_of(n) == "DOCUMENT").and_then(g_of).ok_or_else(|| anyhow!("no document node"))?;
    let g = edit::new_guid(ns, 0);
    let pos = next_position(ns, root);
    ns.push(V::O(vec![
        ("guid", guid_v(g)),
        ("phase", V::s("CREATED")),
        ("parentIndex", V::O(vec![("guid", guid_v(root)), ("position", V::s(format!("~{pos}")))])),
        ("type", V::s("CANVAS")),
        ("name", V::s("Internal Only Canvas")),
        ("visible", V::Bool(true)),
        ("opacity", V::N(1.0)),
        ("internalOnly", V::Bool(true)),
    ]));
    Ok(g)
}

pub fn add_collection(ns: &mut Vec<V>, name: &str, modes: &[String]) -> Result<Guid> {
    if Model::from_nodes(ns.iter()).find_set(name).is_some() {
        bail!("collection '{name}' already exists");
    }
    let canvas = internal_canvas(ns)?;
    let session = edit::doc_session(ns);
    let g = edit::new_guid(ns, session);
    // reserve ids: set, then modes
    let mut mode_nodes = Vec::new();
    let names: Vec<String> = if modes.is_empty() { vec!["Mode 1".into()] } else { modes.to_vec() };
    for (i, m) in names.iter().enumerate() {
        mode_nodes.push(V::O(vec![
            ("id", guid_v((session, g.1 + 1 + i as u32))),
            ("name", V::s(m.clone())),
            ("sortPosition", V::s("!".repeat(i + 1))),
        ]));
    }
    let pos = next_position(ns, canvas);
    ns.push(V::O(vec![
        ("guid", guid_v(g)),
        ("phase", V::s("CREATED")),
        ("parentIndex", V::O(vec![("guid", guid_v(canvas)), ("position", V::s(pos))])),
        ("type", V::s("VARIABLE_SET")),
        ("name", V::s(name)),
        ("variableSetModes", V::A(mode_nodes)),
    ]));
    Ok(g)
}

pub fn parse_val(ty: &str, s: &str, model: &Model) -> Result<Val> {
    if let Some(inner) = s.strip_prefix('{').and_then(|x| x.strip_suffix('}')) {
        let v = model.find_var(inner).ok_or_else(|| anyhow!("no variable '{inner}'"))?;
        return Ok(Val::Alias(v.guid));
    }
    Ok(match ty {
        "COLOR" => {
            let (r, g, b, a) = edit::parse_color(s)?;
            Val::Color([r, g, b, a])
        }
        "FLOAT" => Val::Float(s.trim_end_matches("px").parse().map_err(|_| anyhow!("'{s}' is not a number"))?),
        "BOOLEAN" => Val::Bool(matches!(s, "true" | "1" | "yes" | "on")),
        "STRING" => Val::Str(s.to_string()),
        t => bail!("unsupported variable type {t} (use COLOR, FLOAT, STRING or BOOLEAN)"),
    })
}

fn values_node(set: &VSet, ty: &str, vals: &HashMap<Guid, Val>, default: &Val) -> V {
    V::A(
        set.modes
            .iter()
            .map(|(m, _)| V::O(vec![("modeID", guid_v(*m)), ("variableData", data_of(vals.get(m).unwrap_or(default), ty))]))
            .collect(),
    )
}

/// `values`: `Mode=value` pairs or a bare value applied to every mode.
pub fn add_variable(ns: &mut Vec<V>, collection: &str, name: &str, ty: &str, values: &[String]) -> Result<Guid> {
    let model = Model::from_nodes(ns.iter());
    let set = model.find_set(collection).ok_or_else(|| anyhow!("no collection '{collection}' (create it with var-collection-add)"))?.clone();
    if model.vars.iter().any(|v| v.set == set.guid && v.name == name) {
        bail!("variable '{name}' already exists in '{collection}'");
    }
    let ty = ty.to_uppercase();
    let (vals, default) = parse_mode_values(&model, &set, &ty, values)?;
    let canvas = internal_canvas(ns)?;
    let session = edit::doc_session(ns);
    let g = edit::new_guid(ns, session);
    let pos = next_position(ns, canvas);
    ns.push(V::O(vec![
        ("guid", guid_v(g)),
        ("phase", V::s("CREATED")),
        ("parentIndex", V::O(vec![("guid", guid_v(canvas)), ("position", V::s(pos))])),
        ("type", V::s("VARIABLE")),
        ("name", V::s(name)),
        ("isPublishable", V::Bool(true)),
        ("variableSetID", V::O(vec![("guid", guid_v(set.guid))])),
        ("variableResolvedType", V::s(ty.clone())),
        ("variableDataValues", V::O(vec![("entries", values_node(&set, &ty, &vals, &default))])),
        ("variableScopes", V::A(vec![V::s("ALL_SCOPES")])),
    ]));
    Ok(g)
}

fn parse_mode_values(model: &Model, set: &VSet, ty: &str, values: &[String]) -> Result<(HashMap<Guid, Val>, Val)> {
    let mut vals = HashMap::new();
    let mut default: Option<Val> = None;
    for v in values {
        match v.split_once('=').filter(|(m, _)| set.modes.iter().any(|x| &x.1 == m)) {
            Some((m, raw)) => {
                let mode = set.modes.iter().find(|x| x.1 == m).unwrap().0;
                vals.insert(mode, parse_val(ty, raw, model)?);
            }
            None => default = Some(parse_val(ty, v, model)?),
        }
    }
    let default = default
        .or_else(|| set.modes.first().and_then(|m| vals.get(&m.0).cloned()))
        .unwrap_or(match ty {
            "COLOR" => Val::Color([0.0, 0.0, 0.0, 1.0]),
            "FLOAT" => Val::Float(0.0),
            "BOOLEAN" => Val::Bool(false),
            _ => Val::Str(String::new()),
        });
    Ok((vals, default))
}

pub fn set_variable(ns: &mut [V], key: &str, values: &[String]) -> Result<()> {
    let model = Model::from_nodes(ns.iter());
    let var = model.find_var(key).ok_or_else(|| anyhow!("no variable '{key}'"))?.clone();
    let set = model.set(var.set).ok_or_else(|| anyhow!("variable has no collection"))?.clone();
    let (new_vals, default) = parse_mode_values(&model, &set, &var.ty, values)?;
    let mut merged: HashMap<Guid, Val> = var.values.iter().cloned().collect();
    let explicit_default = values.iter().any(|v| !v.split_once('=').map(|(m, _)| set.modes.iter().any(|x| x.1 == m)).unwrap_or(false));
    for (m, _) in &set.modes {
        if let Some(v) = new_vals.get(m) {
            merged.insert(*m, v.clone());
        } else if explicit_default {
            merged.insert(*m, default.clone());
        }
    }
    let i = ns.iter().position(|n| g_of(n) == Some(var.guid)).unwrap();
    ns[i].set("variableDataValues", V::O(vec![("entries", values_node(&set, &var.ty, &merged, &default))]));
    Ok(())
}

pub fn delete_variable(ns: &mut Vec<V>, key: &str) -> Result<()> {
    let model = Model::from_nodes(ns.iter());
    let var = model.find_var(key).ok_or_else(|| anyhow!("no variable '{key}'"))?;
    let g = var.guid;
    ns.retain(|n| g_of(n) != Some(g));
    // drop bindings to it
    for n in ns.iter_mut() {
        let hits = |d: Option<&V>| d.and_then(|d| d.get("value")).and_then(|x| x.get("alias")).and_then(|a| a.get("guid")).and_then(guid_of) == Some(g);
        if let Some(V::O(items)) = n.get_mut("variableConsumptionMap") {
            if let Some((_, V::A(es))) = items.iter_mut().find(|(k, _)| *k == "entries") {
                es.retain(|e| !hits(e.get("variableData")));
            }
        }
        for key in ["fillPaints", "strokePaints"] {
            if let Some(V::A(ps)) = n.get_mut(key) {
                for p in ps.iter_mut() {
                    if hits(p.get("colorVar")) {
                        p.remove("colorVar");
                    }
                }
            }
        }
    }
    Ok(())
}

fn field_of(name: &str) -> Option<(&'static str, &'static str)> {
    // (VariableField, resolved type)
    Some(match name {
        "cornerRadius" => ("CORNER_RADIUS", "FLOAT"),
        "topLeftRadius" => ("RECTANGLE_TOP_LEFT_CORNER_RADIUS", "FLOAT"),
        "topRightRadius" => ("RECTANGLE_TOP_RIGHT_CORNER_RADIUS", "FLOAT"),
        "bottomLeftRadius" => ("RECTANGLE_BOTTOM_LEFT_CORNER_RADIUS", "FLOAT"),
        "bottomRightRadius" => ("RECTANGLE_BOTTOM_RIGHT_CORNER_RADIUS", "FLOAT"),
        "strokeWeight" => ("STROKE_WEIGHT", "FLOAT"),
        "opacity" => ("OPACITY", "FLOAT"),
        "fontSize" => ("FONT_SIZE", "FLOAT"),
        "width" => ("WIDTH", "FLOAT"),
        "height" => ("HEIGHT", "FLOAT"),
        "gap" => ("STACK_SPACING", "FLOAT"),
        "paddingLeft" => ("STACK_PADDING_LEFT", "FLOAT"),
        "paddingTop" => ("STACK_PADDING_TOP", "FLOAT"),
        "paddingRight" => ("STACK_PADDING_RIGHT", "FLOAT"),
        "paddingBottom" => ("STACK_PADDING_BOTTOM", "FLOAT"),
        "visible" => ("VISIBLE", "BOOLEAN"),
        "text" => ("TEXT_DATA", "STRING"),
        _ => return None,
    })
}

pub const BINDABLE: &str = "fill, fill[N], stroke, stroke[N], cornerRadius, topLeftRadius, topRightRadius, bottomLeftRadius, bottomRightRadius, strokeWeight, opacity, fontSize, width, height, gap, paddingLeft/Top/Right/Bottom, visible, text";

fn paint_field(field: &str) -> Option<(&'static str, usize)> {
    let (base, idx) = match field.split_once('[') {
        Some((b, r)) => (b, r.trim_end_matches(']').parse().ok()?),
        None => (field, 0),
    };
    match base {
        "fill" => Some(("fillPaints", idx)),
        "stroke" => Some(("strokePaints", idx)),
        _ => None,
    }
}

pub fn bind(ns: &mut [V], node: Guid, field: &str, var_key: &str) -> Result<()> {
    let model = Model::from_nodes(ns.iter());
    let var = model.find_var(var_key).ok_or_else(|| anyhow!("no variable '{var_key}'"))?.clone();
    let i = edit::index_of(ns, node)?;
    let current = model.resolve(var.guid, &Modes::new());
    if let Some((key, idx)) = paint_field(field) {
        if var.ty != "COLOR" {
            bail!("'{field}' needs a COLOR variable, '{}' is {}", var.name, var.ty);
        }
        let Some(V::A(ps)) = ns[i].get_mut(key) else { bail!("node has no {key} to bind (set a {} first)", field.split('[').next().unwrap()) };
        let p = ps.get_mut(idx).ok_or_else(|| anyhow!("node has no paint #{idx}"))?;
        if p.get("type").and_then(V::str) != Some("SOLID") {
            bail!("only solid paints can be bound to variables");
        }
        p.set("colorVar", V::O(vec![("value", V::O(vec![("alias", V::O(vec![("guid", guid_v(var.guid))]))])), ("dataType", V::s("ALIAS")), ("resolvedDataType", V::s("COLOR"))]));
        if let Some(Val::Color(c)) = current {
            p.set("color", V::O(vec![("r", V::N(c[0])), ("g", V::N(c[1])), ("b", V::N(c[2])), ("a", V::N(1.0))]));
        }
        return Ok(());
    }
    let (vf, rt) = field_of(field).ok_or_else(|| anyhow!("unknown field '{field}'. Bindable: {BINDABLE}"))?;
    if var.ty != rt {
        bail!("'{field}' needs a {rt} variable, '{}' is {}", var.name, var.ty);
    }
    let entry = V::O(vec![("variableData", data_of(&Val::Alias(var.guid), rt)), ("variableField", V::s(vf))]);
    let node_v = &mut ns[i];
    let mut entries: Vec<V> = node_v.get("variableConsumptionMap").and_then(|m| m.get("entries")).map(|a| a.arr().to_vec()).unwrap_or_default();
    entries.retain(|e| e.get("variableField").and_then(V::str) != Some(vf));
    entries.push(entry);
    node_v.set("variableConsumptionMap", V::O(vec![("entries", V::A(entries))]));
    // keep the stored value in sync with the variable's first mode
    if let Some(v) = apply(&model, &Modes::new(), node_v) {
        *node_v = v;
        // `apply` copies resolved values only; the consumption map was cloned along with them
    }
    Ok(())
}

pub fn unbind(ns: &mut [V], node: Guid, field: &str) -> Result<()> {
    let i = edit::index_of(ns, node)?;
    if let Some((key, idx)) = paint_field(field) {
        if let Some(V::A(ps)) = ns[i].get_mut(key) {
            if let Some(p) = ps.get_mut(idx) {
                p.remove("colorVar");
            }
        }
        return Ok(());
    }
    let (vf, _) = field_of(field).ok_or_else(|| anyhow!("unknown field '{field}'. Bindable: {BINDABLE}"))?;
    let mut entries: Vec<V> = ns[i].get("variableConsumptionMap").and_then(|m| m.get("entries")).map(|a| a.arr().to_vec()).unwrap_or_default();
    entries.retain(|e| e.get("variableField").and_then(V::str) != Some(vf));
    if entries.is_empty() {
        ns[i].remove("variableConsumptionMap");
    } else {
        ns[i].set("variableConsumptionMap", V::O(vec![("entries", V::A(entries))]));
    }
    Ok(())
}

/// Pins the modes of a node (and its subtree) to `Set=Mode` pairs.
pub fn set_node_modes(ns: &mut [V], node: Guid, pairs: &[String]) -> Result<()> {
    let model = Model::from_nodes(ns.iter());
    let modes = model.parse_modes(pairs)?;
    let i = edit::index_of(ns, node)?;
    let entries: Vec<V> = modes
        .iter()
        .map(|(s, m)| V::O(vec![("variableSetID", V::O(vec![("guid", guid_v(*s))])), ("variableModeID", guid_v(*m))]))
        .collect();
    if entries.is_empty() {
        ns[i].remove("variableModeBySetMap");
    } else {
        ns[i].set("variableModeBySetMap", V::O(vec![("entries", V::A(entries))]));
    }
    let _ = matrix_get;
    Ok(())
}

pub fn node_modes(v: &V) -> Vec<(Guid, Guid)> {
    v.get("variableModeBySetMap")
        .and_then(|m| m.get("entries"))
        .map(|a| a.arr())
        .unwrap_or(&[])
        .iter()
        .filter_map(|e| Some((e.get("variableSetID").and_then(|s| s.get("guid")).and_then(guid_of)?, e.get("variableModeID").and_then(guid_of)?)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Vec<V> {
        let mut ns = vec![V::O(vec![("guid", guid_v((0, 0))), ("phase", V::s("CREATED")), ("type", V::s("DOCUMENT")), ("name", V::s("D"))])];
        let page = edit::add_page(&mut ns, "P").unwrap();
        edit::create(&mut ns, page, &edit::CreateSpec { ty: "rectangle".into(), fill: Some("#0000ff".into()), ..Default::default() }).unwrap();
        ns
    }

    #[test]
    fn collection_variable_bind_resolve_modes() {
        let mut ns = base();
        add_collection(&mut ns, "Colors", &["Light".into(), "Dark".into()]).unwrap();
        let v = add_variable(&mut ns, "Colors", "brand/primary", "color", &["Light=#2548d0".into(), "Dark=#99b3ff".into()]).unwrap();
        let r = add_variable(&mut ns, "Colors", "radius", "float", &["8".into()]).unwrap();
        let rect = g_of(ns.last().unwrap()).unwrap();
        let _ = (v, r);
        let rect = ns.iter().rev().find(|n| ty_of(n) == "RECTANGLE").and_then(g_of).unwrap_or(rect);
        bind(&mut ns, rect, "fill", "brand/primary").unwrap();
        bind(&mut ns, rect, "cornerRadius", "radius").unwrap();
        let model = Model::from_nodes(ns.iter());
        let i = edit::index_of(&ns, rect).unwrap();
        let dark = model.parse_modes(&["Colors=Dark".into()]).unwrap();
        let eff = apply(&model, &dark, &ns[i]).unwrap();
        let c = eff.get("fillPaints").unwrap().arr()[0].get("color").unwrap();
        assert!((f(c, "r").unwrap() - 0.6).abs() < 0.01, "dark mode color");
        assert_eq!(f(&eff, "cornerRadius"), Some(8.0));
        // the Light mode is the default
        let light = apply(&model, &Modes::new(), &ns[i]).unwrap();
        assert!((f(light.get("fillPaints").unwrap().arr()[0].get("color").unwrap(), "r").unwrap() - 0.145).abs() < 0.01);
        // aliases
        add_variable(&mut ns, "Colors", "alias", "color", &["{brand/primary}".into()]).unwrap();
        let model = Model::from_nodes(ns.iter());
        let a = model.find_var("alias").unwrap().guid;
        assert!(matches!(model.resolve(a, &dark), Some(Val::Color(c)) if (c[0] - 0.6).abs() < 0.01));
        // type mismatch & unbind & delete
        assert!(bind(&mut ns, rect, "opacity", "brand/primary").is_err());
        unbind(&mut ns, rect, "cornerRadius").unwrap();
        delete_variable(&mut ns, "brand/primary").unwrap();
        assert!(Model::from_nodes(ns.iter()).find_var("brand/primary").is_none());
    }
}
