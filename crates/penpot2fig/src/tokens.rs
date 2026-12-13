//! Penpot design tokens (W3C/DTCG JSON) and library colors -> Figma variable definitions.

use serde_json::Value;
use std::collections::{BTreeMap, HashMap};

#[derive(Clone, Debug)]
pub enum TokVal {
    Color([f64; 4]),
    Float(f64),
    Str(String),
    /// alias to another variable (by normalized name)
    Alias(String),
}

#[derive(Clone, Debug)]
pub struct TokVar {
    pub name: String,
    pub ty: &'static str, // COLOR | FLOAT | STRING
    /// one value per mode of the collection
    pub values: Vec<Option<TokVal>>,
}

#[derive(Clone, Debug)]
pub struct Collection {
    pub name: String,
    pub modes: Vec<String>,
    pub vars: Vec<TokVar>,
}

/// Penpot token names use dots (`color.brand.primary`); Figma groups with slashes.
pub fn norm_name(n: &str) -> String {
    n.trim().replace('.', "/")
}

pub fn parse_color(s: &str) -> Option<[f64; 4]> {
    let s = s.trim();
    if let Some(h) = s.strip_prefix('#') {
        let p = |a: usize| u8::from_str_radix(h.get(a..a + 2)?, 16).ok().map(|x| x as f64 / 255.0);
        return match h.len() {
            6 => Some([p(0)?, p(2)?, p(4)?, 1.0]),
            8 => Some([p(0)?, p(2)?, p(4)?, p(6)?]),
            3 => {
                let d = |i: usize| u8::from_str_radix(&h[i..i + 1], 16).ok().map(|x| x as f64 * 17.0 / 255.0);
                Some([d(0)?, d(1)?, d(2)?, 1.0])
            }
            _ => None,
        };
    }
    let inner = s.strip_prefix("rgba(").or_else(|| s.strip_prefix("rgb("))?.strip_suffix(')')?;
    let parts: Vec<f64> = inner.split(',').filter_map(|x| x.trim().trim_end_matches('%').parse().ok()).collect();
    (parts.len() >= 3).then(|| [parts[0] / 255.0, parts[1] / 255.0, parts[2] / 255.0, parts.get(3).copied().unwrap_or(1.0)])
}

fn parse_float(s: &str, ty: &str) -> Option<f64> {
    let t = s.trim();
    if let Some(p) = t.strip_suffix('%') {
        let v: f64 = p.trim().parse().ok()?;
        return Some(if ty == "opacity" { v / 100.0 } else { v });
    }
    t.trim_end_matches("px").trim_end_matches("rem").trim_end_matches("deg").trim().parse().ok()
}

fn tok_value(ty: &str, raw: &Value) -> Option<(&'static str, TokVal)> {
    let s = match raw {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        _ => return None,
    };
    if let Some(a) = s.strip_prefix('{').and_then(|x| x.strip_suffix('}')) {
        let rty = match ty {
            "color" => "COLOR",
            "fontFamilies" | "fontFamily" | "string" | "text" | "fontWeights" | "textCase" | "textDecoration" => "STRING",
            _ => "FLOAT",
        };
        return Some((rty, TokVal::Alias(norm_name(a))));
    }
    match ty {
        "color" => parse_color(&s).map(|c| ("COLOR", TokVal::Color(c))),
        "fontFamilies" | "fontFamily" | "string" | "text" | "fontWeights" | "textCase" | "textDecoration" => Some(("STRING", TokVal::Str(s))),
        "dimension" | "sizing" | "spacing" | "borderRadius" | "borderWidth" | "opacity" | "rotation" | "fontSizes" | "fontSize" | "number" | "letterSpacing" | "lineHeights" | "lineHeight" => {
            parse_float(&s, ty).map(|v| ("FLOAT", TokVal::Float(v)))
        }
        _ => None,
    }
}

struct Raw {
    name: String,
    ty: String,
    value: Value,
}

fn walk(set: &Value, path: &mut Vec<String>, out: &mut Vec<Raw>, inherited: Option<&str>) {
    let Value::Object(o) = set else { return };
    if o.contains_key("$value") || o.contains_key("value") && !o.values().any(|v| v.is_object()) {
        let v = o.get("$value").or_else(|| o.get("value")).cloned().unwrap_or(Value::Null);
        let ty = o.get("$type").or_else(|| o.get("type")).and_then(Value::as_str).or(inherited).unwrap_or("").to_string();
        out.push(Raw { name: path.join("/"), ty, value: v });
        return;
    }
    let ty = o.get("$type").and_then(Value::as_str).or(inherited);
    for (k, v) in o {
        if k.starts_with('$') {
            continue;
        }
        path.push(k.clone());
        walk(v, path, out, ty);
        path.pop();
    }
}

/// Builds the variable collection from a DTCG document. `warn` receives unsupported tokens.
pub fn from_dtcg(doc: &Value, warn: &mut dyn FnMut(String)) -> Option<Collection> {
    let Value::Object(top) = doc else { return None };
    let order: Vec<String> = doc["$metadata"]["tokenSetOrder"]
        .as_array()
        .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
        .unwrap_or_else(|| top.keys().filter(|k| !k.starts_with('$')).cloned().collect());
    let sets: Vec<String> = order.into_iter().filter(|s| top.contains_key(s)).collect();
    if sets.is_empty() {
        return None;
    }
    let mut raw: BTreeMap<String, Vec<Raw>> = BTreeMap::new();
    for s in &sets {
        let mut v = Vec::new();
        walk(&top[s], &mut vec![], &mut v, None);
        raw.insert(s.clone(), v);
    }
    // modes: themes (each activates a list of sets), otherwise one mode with every set active
    let themes: Vec<(String, HashMap<String, bool>)> = doc["$themes"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|t| {
                    let group = t["group"].as_str().unwrap_or("");
                    let nm = t["name"].as_str().unwrap_or("Theme");
                    let label = if group.is_empty() { nm.to_string() } else { format!("{group}/{nm}") };
                    let active = t["selectedTokenSets"]
                        .as_object()
                        .map(|m| m.iter().map(|(k, v)| (k.clone(), matches!(v.as_str(), Some("enabled") | Some("source")))).collect())
                        .unwrap_or_default();
                    (label, active)
                })
                .filter(|(n, _)| n != "/__PENPOT__" && !n.ends_with("__PENPOT__"))
                .collect()
        })
        .unwrap_or_default();
    let modes: Vec<(String, HashMap<String, bool>)> = if themes.is_empty() { vec![("Default".into(), sets.iter().map(|s| (s.clone(), true)).collect())] } else { themes };
    let mut names: Vec<String> = Vec::new();
    for s in &sets {
        for r in &raw[s] {
            if !names.contains(&r.name) {
                names.push(r.name.clone());
            }
        }
    }
    let mut vars = Vec::new();
    for n in names {
        let mut ty: Option<&'static str> = None;
        let mut values: Vec<Option<TokVal>> = Vec::new();
        let mut fallback: Option<TokVal> = None;
        for (_, active) in &modes {
            let mut cur: Option<TokVal> = None;
            for s in &sets {
                if let Some(r) = raw[s].iter().find(|r| r.name == n) {
                    if let Some((t, v)) = tok_value(&r.ty, &r.value) {
                        ty.get_or_insert(t);
                        if fallback.is_none() {
                            fallback = Some(v.clone());
                        }
                        if active.get(s).copied().unwrap_or(false) {
                            cur = Some(v);
                        }
                    }
                }
            }
            values.push(cur);
        }
        let Some(ty) = ty else {
            warn(format!("token '{n}' has an unsupported type and was skipped"));
            continue;
        };
        let fb = fallback;
        let values = values.into_iter().map(|v| v.or_else(|| fb.clone())).collect();
        vars.push(TokVar { name: norm_name(&n.replace('/', ".")), ty, values });
    }
    // names were already joined with '/', normalization above is idempotent for them
    Some(Collection { name: "Tokens".into(), modes: modes.into_iter().map(|m| m.0).collect(), vars })
}

/// Library colors (`files/<id>/colors/<id>.json`) as a single-mode collection.
pub fn from_library_colors(colors: &[Value]) -> Option<(Collection, HashMap<String, String>)> {
    let mut vars = Vec::new();
    let mut by_id = HashMap::new();
    for c in colors {
        let (Some(id), Some(name)) = (c["id"].as_str(), c["name"].as_str()) else { continue };
        let Some(hex) = c["color"].as_str() else { continue }; // gradients/images are not supported
        let Some(mut rgba) = parse_color(hex) else { continue };
        rgba[3] *= c["opacity"].as_f64().unwrap_or(1.0);
        let path = c["path"].as_str().unwrap_or("").trim_matches('/');
        let full = if path.is_empty() { name.to_string() } else { format!("{}/{}", path.replace(" / ", "/"), name) };
        by_id.insert(id.to_string(), full.clone());
        vars.push(TokVar { name: full, ty: "COLOR", values: vec![Some(TokVal::Color(rgba))] });
    }
    (!vars.is_empty()).then(|| (Collection { name: "Colors".into(), modes: vec!["Default".into()], vars }, by_id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn dtcg_with_themes_and_aliases() {
        let doc = json!({
            "$metadata": {"tokenSetOrder": ["core", "dark"]},
            "$themes": [
                {"name": "Light", "group": "", "selectedTokenSets": {"core": "enabled"}},
                {"name": "Dark", "group": "", "selectedTokenSets": {"core": "enabled", "dark": "enabled"}}
            ],
            "core": {"color": {"primary": {"$value": "#2548d0", "$type": "color"}, "alias": {"$value": "{color.primary}", "$type": "color"}},
                     "radius": {"$value": "8", "$type": "borderRadius"}},
            "dark": {"color": {"primary": {"$value": "#8aa0ff", "$type": "color"}}}
        });
        let mut w = vec![];
        let c = from_dtcg(&doc, &mut |m| w.push(m)).unwrap();
        assert_eq!(c.modes, vec!["Light", "Dark"]);
        let p = c.vars.iter().find(|v| v.name == "color/primary").unwrap();
        assert!(matches!(p.values[0], Some(TokVal::Color(x)) if (x[0] - 0.145).abs() < 0.01));
        assert!(matches!(p.values[1], Some(TokVal::Color(x)) if (x[0] - 0.541).abs() < 0.01));
        let a = c.vars.iter().find(|v| v.name == "color/alias").unwrap();
        assert!(matches!(&a.values[1], Some(TokVal::Alias(n)) if n == "color/primary"));
        assert_eq!(c.vars.iter().find(|v| v.name == "radius").unwrap().ty, "FLOAT");
    }
}
