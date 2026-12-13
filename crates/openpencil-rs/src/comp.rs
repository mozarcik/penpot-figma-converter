//! Components (SYMBOL), instances (INSTANCE) and variants (component sets).

use crate::doc::{fmt_guid, guid_of, Guid};
use crate::edit::{self, children, g_of, guid_v, index_of, matrix_get, matrix_set, next_position, parent_of, pos_of, size_get, subtree, ty_of};
use anyhow::{anyhow, bail, Result};
use fig_kiwi::V;
use std::collections::HashMap;

pub struct CompInfo {
    pub guid: Guid,
    pub name: String,
    pub set: Option<Guid>,
    pub props: Vec<(String, String)>,
    pub instances: usize,
}

pub struct SetInfo {
    pub guid: Guid,
    pub name: String,
    /// property name -> ordered values
    pub props: Vec<(String, Vec<String>)>,
}

fn name_of(v: &V) -> String {
    v.get("name").and_then(V::str).unwrap_or("").to_string()
}

/// `A=B, C=D` -> pairs (variant naming convention used by Figma).
pub fn parse_variant_name(name: &str) -> Vec<(String, String)> {
    name.split(',').filter_map(|p| p.split_once('=')).map(|(k, v)| (k.trim().to_string(), v.trim().to_string())).collect()
}

fn is_set(v: &V) -> bool {
    matches!(v.get("isStateGroup"), Some(V::Bool(true)))
}

fn prop_defs(set: &V) -> HashMap<Guid, String> {
    set.get("componentPropDefs")
        .map(|a| a.arr())
        .unwrap_or(&[])
        .iter()
        .filter_map(|d| Some((d.get("id").and_then(guid_of)?, d.get("name").and_then(V::str)?.to_string())))
        .collect()
}

pub fn props_of(ns: &[V], sym: &V) -> Vec<(String, String)> {
    let specs = sym.get("variantPropSpecs").map(|a| a.arr()).unwrap_or(&[]);
    if specs.is_empty() {
        return parse_variant_name(&name_of(sym));
    }
    let defs = parent_of(sym).and_then(|p| ns.iter().find(|n| g_of(n) == Some(p))).map(prop_defs).unwrap_or_default();
    specs
        .iter()
        .filter_map(|s| Some((defs.get(&s.get("propDefId").and_then(guid_of)?)?.clone(), s.get("value").and_then(V::str)?.to_string())))
        .collect()
}

pub fn list(ns: &[V]) -> (Vec<SetInfo>, Vec<CompInfo>) {
    let mut inst: HashMap<Guid, usize> = HashMap::new();
    for n in ns {
        if ty_of(n) == "INSTANCE" {
            if let Some(s) = n.get("symbolData").and_then(|d| d.get("symbolID")).and_then(guid_of) {
                *inst.entry(s).or_default() += 1;
            }
        }
    }
    let mut sets = Vec::new();
    let mut comps = Vec::new();
    for n in ns {
        let Some(g) = g_of(n) else { continue };
        if ty_of(n) == "FRAME" && is_set(n) {
            let order = n.get("stateGroupPropertyValueOrders").map(|a| a.arr()).unwrap_or(&[]);
            sets.push(SetInfo {
                guid: g,
                name: name_of(n),
                props: order.iter().filter_map(|o| Some((o.get("property")?.str()?.to_string(), o.get("values")?.arr().iter().filter_map(|x| x.str().map(String::from)).collect()))).collect(),
            });
        }
        if ty_of(n) == "SYMBOL" {
            let set = parent_of(n).filter(|p| ns.iter().any(|x| g_of(x) == Some(*p) && is_set(x)));
            comps.push(CompInfo { guid: g, name: name_of(n), set, props: if set.is_some() { props_of(ns, n) } else { vec![] }, instances: inst.get(&g).copied().unwrap_or(0) });
        }
    }
    (sets, comps)
}

pub fn create_component(ns: &mut [V], g: Guid) -> Result<()> {
    let i = index_of(ns, g)?;
    match ty_of(&ns[i]) {
        "FRAME" => {
            ns[i].set("type", V::s("SYMBOL"));
            ns[i].set("isSymbolPublishable", V::Bool(false));
            Ok(())
        }
        "SYMBOL" => bail!("already a component"),
        t => bail!("only frames can become components (this is a {t}); wrap it in a frame first"),
    }
}

/// Properties of a component that an instance shares (visual appearance), not its identity.
fn copy_visuals(inst: &mut V, sym: &V) {
    const SKIP: &[&str] = &[
        "guid", "parentIndex", "type", "name", "transform", "isSymbolPublishable", "variantPropSpecs", "overrideKey", "componentPropDefs", "isStateGroup", "stateGroupPropertyValueOrders", "symbolData",
        "derivedSymbolData", "symbolDescription", "phase", "sharedSymbolReference", "sharedSymbolMappings", "sharedSymbolVersion", "componentPropRefs", "symbolLinks", "isPublishable",
    ];
    if let (V::O(dst), V::O(src)) = (inst, sym) {
        let keep: Vec<(&'static str, V)> = dst.iter().filter(|(k, _)| SKIP.contains(k)).cloned().collect();
        let mut fresh: Vec<(&'static str, V)> = src.iter().filter(|(k, _)| !SKIP.contains(k)).cloned().collect();
        fresh.extend(keep);
        *dst = fresh;
    }
}

pub fn create_instance(ns: &mut Vec<V>, comp: Guid, parent: Guid, x: f64, y: f64, name: Option<&str>) -> Result<Guid> {
    let ci = index_of(ns, comp)?;
    if ty_of(&ns[ci]) != "SYMBOL" {
        bail!("{} is not a component (use component-create first)", fmt_guid(comp));
    }
    let pi = index_of(ns, parent)?;
    if matches!(ty_of(&ns[pi]), "TEXT" | "VECTOR" | "RECTANGLE" | "ELLIPSE") {
        bail!("cannot add children to a {}", ty_of(&ns[pi]));
    }
    let sym = ns[ci].clone();
    let g = edit::new_guid(ns, parent.0);
    let mut v = V::O(vec![
        ("guid", guid_v(g)),
        ("phase", V::s("CREATED")),
        ("parentIndex", V::O(vec![("guid", guid_v(parent)), ("position", V::s(next_position(ns, parent)))])),
        ("type", V::s("INSTANCE")),
        ("name", V::s(name.map(String::from).unwrap_or_else(|| display_name(ns, &sym)))),
        ("symbolData", V::O(vec![("symbolID", guid_v(comp)), ("symbolOverrides", V::A(vec![]))])),
    ]);
    copy_visuals(&mut v, &sym);
    matrix_set(&mut v, [1.0, 0.0, x, 0.0, 1.0, y]);
    ns.push(v);
    Ok(g)
}

fn display_name(ns: &[V], sym: &V) -> String {
    match parent_of(sym).and_then(|p| ns.iter().find(|n| g_of(n) == Some(p))).filter(|p| is_set(p)) {
        Some(set) => name_of(set),
        None => name_of(sym),
    }
}

fn symbol_of(_ns: &[V], inst: &V) -> Result<Guid> {
    inst.get("symbolData").and_then(|d| d.get("symbolID")).and_then(guid_of).ok_or_else(|| anyhow!("node is not an instance"))
}

/// Parses `g1:g2/g3:g4` style paths of node ids inside the component.
pub fn parse_path(s: &str) -> Result<Vec<Guid>> {
    s.split('/').map(|p| crate::doc::parse_guid(p).ok_or_else(|| anyhow!("bad node id '{p}' in path"))).collect()
}

/// Sets override fields (same keys as `set`) for a node inside the instance's component.
pub fn set_override(ns: &mut [V], inst: Guid, path: &[Guid], pairs: &[String]) -> Result<()> {
    let ii = index_of(ns, inst)?;
    let sym = symbol_of(ns, &ns[ii])?;
    // type of the overridden node (needed by `text`), searching the component subtree
    let target = *path.last().ok_or_else(|| anyhow!("empty path"))?;
    let ty = subtree(ns, sym).into_iter().find(|&k| g_of(&ns[k]) == Some(target)).map(|k| ty_of(&ns[k]).to_string()).ok_or_else(|| anyhow!("{} is not inside the component {}", fmt_guid(target), fmt_guid(sym)))?;
    let guid_path = V::O(vec![("guids", V::A(path.iter().map(|g| guid_v(*g)).collect()))]);
    let mut entries: Vec<V> = ns[ii].get("symbolData").and_then(|d| d.get("symbolOverrides")).map(|a| a.arr().to_vec()).unwrap_or_default();
    let same = |e: &V| e.get("guidPath").and_then(|p| p.get("guids")).map(|a| a.arr().iter().filter_map(guid_of).collect::<Vec<_>>()) == Some(path.to_vec());
    let pos = entries.iter().position(same);
    let mut entry = match pos {
        Some(p) => entries.remove(p),
        None => V::O(vec![("guidPath", guid_path)]),
    };
    entry.set("type", V::s(ty));
    for p in pairs {
        let (k, v) = p.split_once('=').ok_or_else(|| anyhow!("expected key=value, got '{p}'"))?;
        if matches!(k, "x" | "y" | "width" | "height" | "rotation") {
            bail!("layout properties cannot be overridden on instance children");
        }
        edit::set_prop(&mut entry, k.trim(), v)?;
    }
    entry.remove("type");
    entries.push(entry);
    let d = ns[ii].get_mut("symbolData").ok_or_else(|| anyhow!("not an instance"))?;
    d.set("symbolOverrides", V::A(entries));
    Ok(())
}

pub fn swap(ns: &mut [V], inst: Guid, comp: Guid) -> Result<()> {
    let ii = index_of(ns, inst)?;
    if ty_of(&ns[ii]) != "INSTANCE" {
        bail!("{} is not an instance", fmt_guid(inst));
    }
    let ci = index_of(ns, comp)?;
    if ty_of(&ns[ci]) != "SYMBOL" {
        bail!("{} is not a component", fmt_guid(comp));
    }
    let sym = ns[ci].clone();
    let d = ns[ii].get_mut("symbolData").ok_or_else(|| anyhow!("not an instance"))?;
    d.set("symbolID", guid_v(comp));
    d.set("symbolOverrides", V::A(vec![]));
    copy_visuals(&mut ns[ii], &sym);
    ns[ii].remove("derivedSymbolData");
    Ok(())
}

/// Switches an instance to the variant with the requested property values.
pub fn set_variant(ns: &mut [V], inst: Guid, wanted: &[String]) -> Result<Guid> {
    let ii = index_of(ns, inst)?;
    let cur = symbol_of(ns, &ns[ii])?;
    let ci = index_of(ns, cur)?;
    let set = parent_of(&ns[ci]).filter(|p| ns.iter().any(|x| g_of(x) == Some(*p) && is_set(x))).ok_or_else(|| anyhow!("the instance's component is not part of a variant set"))?;
    let mut want: Vec<(String, String)> = props_of(ns, &ns[ci]);
    for w in wanted {
        let (k, v) = w.split_once('=').ok_or_else(|| anyhow!("expected Property=Value, got '{w}'"))?;
        match want.iter_mut().find(|(pk, _)| pk == k.trim()) {
            Some(slot) => slot.1 = v.trim().to_string(),
            None => bail!("variant set has no property '{}' (has: {})", k.trim(), want.iter().map(|p| p.0.as_str()).collect::<Vec<_>>().join(", ")),
        }
    }
    let target = children(ns, set)
        .into_iter()
        .find(|&k| ty_of(&ns[k]) == "SYMBOL" && {
            let mut p = props_of(ns, &ns[k]);
            p.sort();
            let mut w = want.clone();
            w.sort();
            p == w
        })
        .and_then(|k| g_of(&ns[k]))
        .ok_or_else(|| anyhow!("no variant matches {}", want.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(", ")))?;
    swap(ns, inst, target)?;
    Ok(target)
}

pub fn detach(ns: &mut Vec<V>, inst: Guid) -> Result<usize> {
    let ii = index_of(ns, inst)?;
    if ty_of(&ns[ii]) != "INSTANCE" {
        bail!("{} is not an instance", fmt_guid(inst));
    }
    let sym = symbol_of(ns, &ns[ii])?;
    let overrides: Vec<V> = ns[ii].get("symbolData").and_then(|d| d.get("symbolOverrides")).map(|a| a.arr().to_vec()).unwrap_or_default();
    ns[ii].remove("symbolData");
    ns[ii].remove("derivedSymbolData");
    ns[ii].set("type", V::s("FRAME"));
    // an instance that already carries its own children has nothing to materialize
    if !children(ns, inst).is_empty() {
        return Ok(0);
    }
    // clone the component's descendants under the instance
    let sym_idx = index_of(ns, sym)?;
    let all: Vec<usize> = subtree(ns, sym).into_iter().filter(|&k| k != sym_idx).collect();
    let mut next = edit::new_guid(ns, inst.0).1;
    let mut map: HashMap<Guid, Guid> = HashMap::new();
    for &k in &all {
        map.insert(g_of(&ns[k]).unwrap(), (inst.0, next));
        next += 1;
    }
    let mut copies = Vec::new();
    for &k in &all {
        let mut v = ns[k].clone();
        let old = g_of(&v).unwrap();
        v.set("guid", guid_v(map[&old]));
        let parent = parent_of(&v).unwrap();
        let new_parent = if parent == sym { inst } else { map[&parent] };
        let pos = pos_of(&v);
        v.set("parentIndex", V::O(vec![("guid", guid_v(new_parent)), ("position", V::s(pos))]));
        v.remove("overrideKey");
        // overrides addressed by [old guid] (direct path)
        for o in &overrides {
            let path: Vec<Guid> = o.get("guidPath").and_then(|p| p.get("guids")).map(|a| a.arr().iter().filter_map(guid_of).collect()).unwrap_or_default();
            if path == vec![old] {
                if let V::O(items) = o {
                    for (key, val) in items {
                        if !matches!(*key, "guidPath" | "guid" | "parentIndex" | "phase" | "type") {
                            v.set(key, val.clone());
                        }
                    }
                }
            }
        }
        copies.push(v);
    }
    let n = copies.len();
    ns.extend(copies);
    Ok(n)
}

/// Combines components into one variant set (a frame with `isStateGroup`).
pub fn create_variant_set(ns: &mut Vec<V>, name: &str, comps: &[Guid], property: Option<&str>) -> Result<Guid> {
    if comps.len() < 2 {
        bail!("a variant set needs at least two components");
    }
    let parent = {
        let i = index_of(ns, comps[0])?;
        parent_of(&ns[i]).ok_or_else(|| anyhow!("component has no parent"))?
    };
    // property values per component
    let mut specs: Vec<Vec<(String, String)>> = Vec::new();
    for c in comps {
        let i = index_of(ns, *c)?;
        if ty_of(&ns[i]) != "SYMBOL" {
            bail!("{} is not a component (use component-create first)", fmt_guid(*c));
        }
        if parent_of(&ns[i]) != Some(parent) {
            bail!("all components must share the same parent");
        }
        let nm = name_of(&ns[i]);
        let p = parse_variant_name(&nm);
        specs.push(if !p.is_empty() {
            p
        } else if let Some(prop) = property {
            vec![(prop.to_string(), nm)]
        } else {
            bail!("component '{nm}' has no 'Property=Value' name; pass --property NAME to use the component name as the value");
        });
    }
    let mut prop_names: Vec<String> = Vec::new();
    for s in &specs {
        for (k, _) in s {
            if !prop_names.contains(k) {
                prop_names.push(k.clone());
            }
        }
    }
    let session = parent.0;
    let g = edit::new_guid(ns, session);
    let defs: Vec<(String, Guid)> = prop_names.iter().enumerate().map(|(i, n)| (n.clone(), (0, 1 + i as u32 + max_prop_local(ns)))).collect();
    // bounding box of the components in the parent's space
    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for c in comps {
        let v = &ns[index_of(ns, *c)?];
        let m = matrix_get(v);
        let (w, h) = size_get(v);
        x0 = x0.min(m[2]);
        y0 = y0.min(m[5]);
        x1 = x1.max(m[2] + w);
        y1 = y1.max(m[5] + h);
    }
    let order: Vec<V> = prop_names
        .iter()
        .map(|n| {
            let mut vals: Vec<String> = Vec::new();
            for s in &specs {
                if let Some((_, v)) = s.iter().find(|(k, _)| k == n) {
                    if !vals.contains(v) {
                        vals.push(v.clone());
                    }
                }
            }
            V::O(vec![("property", V::s(n.clone())), ("values", V::A(vals.into_iter().map(V::S).collect()))])
        })
        .collect();
    let prop_defs: Vec<V> = defs
        .iter()
        .map(|(n, id)| {
            let first = specs.iter().find_map(|s| s.iter().find(|(k, _)| k == n).map(|(_, v)| v.clone())).unwrap_or_default();
            let all: Vec<V> = order.iter().find(|o| o.get("property").and_then(V::str) == Some(n)).and_then(|o| o.get("values")).map(|a| a.arr().to_vec()).unwrap_or_default();
            V::O(vec![
                ("id", guid_v(*id)),
                ("name", V::s(n.clone())),
                ("initialValue", V::O(vec![("textValue", V::O(vec![("characters", V::s(first.clone()))]))])),
                ("type", V::s("VARIANT")),
                ("preferredValues", V::O(vec![("stringValues", V::A(all))])),
                ("varValue", V::O(vec![("value", V::O(vec![("textValue", V::s(first))])), ("dataType", V::s("STRING")), ("resolvedDataType", V::s("STRING"))])),
            ])
        })
        .collect();
    let pos = pos_of(&ns[index_of(ns, comps[0])?]);
    let mut set = V::O(vec![
        ("guid", guid_v(g)),
        ("phase", V::s("CREATED")),
        ("parentIndex", V::O(vec![("guid", guid_v(parent)), ("position", V::s(pos))])),
        ("type", V::s("FRAME")),
        ("name", V::s(name)),
        ("visible", V::Bool(true)),
        ("opacity", V::N(1.0)),
        ("isPublishable", V::Bool(false)),
        ("isStateGroup", V::Bool(true)),
        ("stateGroupPropertyValueOrders", V::A(order)),
        ("componentPropDefs", V::A(prop_defs)),
        ("frameMaskDisabled", V::Bool(true)),
    ]);
    edit::size_set(&mut set, x1 - x0, y1 - y0);
    matrix_set(&mut set, [1.0, 0.0, x0, 0.0, 1.0, y0]);
    for (k, c) in comps.iter().enumerate() {
        let i = index_of(ns, *c)?;
        let mut m = matrix_get(&ns[i]);
        m[2] -= x0;
        m[5] -= y0;
        matrix_set(&mut ns[i], m);
        let pos = format!("{}", "!".repeat(k + 1));
        ns[i].set("parentIndex", V::O(vec![("guid", guid_v(g)), ("position", V::s(pos))]));
        let specs_v: Vec<V> = specs[k]
            .iter()
            .map(|(pn, val)| V::O(vec![("propDefId", guid_v(defs.iter().find(|d| &d.0 == pn).unwrap().1)), ("value", V::s(val.clone()))]))
            .collect();
        ns[i].set("variantPropSpecs", V::A(specs_v));
    }
    ns.push(set);
    Ok(g)
}

fn max_prop_local(ns: &[V]) -> u32 {
    ns.iter()
        .flat_map(|n| n.get("componentPropDefs").map(|a| a.arr()).unwrap_or(&[]).iter().filter_map(|d| d.get("id").and_then(guid_of)).filter(|g| g.0 == 0).map(|g| g.1))
        .max()
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (Vec<V>, Guid, Guid, Guid) {
        let mut ns = vec![V::O(vec![("guid", guid_v((0, 0))), ("phase", V::s("CREATED")), ("type", V::s("DOCUMENT")), ("name", V::s("D"))])];
        let page = edit::add_page(&mut ns, "P").unwrap();
        let mk = |ns: &mut Vec<V>, name: &str, fill: &str, x: f64| {
            let f = edit::create(ns, page, &edit::CreateSpec { ty: "frame".into(), name: Some(name.into()), x, width: Some(100.0), height: Some(40.0), fill: Some(fill.into()), ..Default::default() }).unwrap();
            edit::create(ns, f, &edit::CreateSpec { ty: "text".into(), text: Some("Click".into()), ..Default::default() }).unwrap();
            create_component(ns, f).unwrap();
            f
        };
        let a = mk(&mut ns, "State=Default", "#0000ff", 0.0);
        let b = mk(&mut ns, "State=Hover", "#ff0000", 200.0);
        (ns, page, a, b)
    }

    #[test]
    fn variants_instances_overrides_detach() {
        let (mut ns, page, a, b) = setup();
        let set = create_variant_set(&mut ns, "Button", &[a, b], None).unwrap();
        let (sets, comps) = list(&ns);
        assert_eq!(sets.len(), 1);
        assert_eq!(sets[0].props, vec![("State".to_string(), vec!["Default".to_string(), "Hover".to_string()])]);
        assert_eq!(comps.iter().filter(|c| c.set == Some(set)).count(), 2);
        let inst = create_instance(&mut ns, a, page, 10.0, 200.0, None).unwrap();
        let text_id = children(&ns, a).first().and_then(|&i| g_of(&ns[i])).unwrap();
        set_override(&mut ns, inst, &[text_id], &["text=Send".into()]).unwrap();
        let t = set_variant(&mut ns, inst, &["State=Hover".into()]).unwrap();
        assert_eq!(t, b);
        assert!(set_variant(&mut ns, inst, &["State=Nope".into()]).is_err());
        assert!(set_variant(&mut ns, inst, &["Size=L".into()]).is_err());
        let n = detach(&mut ns, inst).unwrap();
        assert_eq!(n, 1);
        let i = index_of(&ns, inst).unwrap();
        assert_eq!(ty_of(&ns[i]), "FRAME");
        assert!(create_instance(&mut ns, page, page, 0.0, 0.0, None).is_err());
    }

    #[test]
    fn override_applies_on_detach() {
        let (mut ns, page, a, _b) = setup();
        let inst = create_instance(&mut ns, a, page, 0.0, 100.0, None).unwrap();
        let text_id = children(&ns, a).first().and_then(|&i| g_of(&ns[i])).unwrap();
        set_override(&mut ns, inst, &[text_id], &["text=Send".into(), "textColor=#ff0000".into()]).unwrap();
        detach(&mut ns, inst).unwrap();
        let kid = children(&ns, inst)[0];
        assert_eq!(ns[kid].get("textData").and_then(|d| d.get("characters")).and_then(V::str), Some("Send"));
    }
}
