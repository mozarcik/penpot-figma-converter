//! Software renderer for a subset of the Figma scene graph (tiny-skia based).

use crate::doc::{f, guid_of, Guid, Tree};
use crate::vars::{self, Modes};
use fig_kiwi::V;
use std::collections::HashMap;
use std::rc::Rc;
use tiny_skia::*;

pub struct Renderer<'a> {
    pub tree: &'a Tree<'a>,
    pub blobs: Vec<&'a [u8]>,
    db: fontdb::Database,
    font_cache: HashMap<fontdb::ID, Vec<u8>>,
    pub model: vars::Model,
    pub modes: Modes,
    ovr: HashMap<Vec<Guid>, &'a V>,
    path: Vec<Guid>,
    symbol_ctx: bool,
    depth: u32,
    extra: &'a [(String, Vec<u8>)],
    images: HashMap<String, Option<Rc<Pixmap>>>,
    pub warnings: Vec<String>,
}

fn matrix(v: &V) -> Transform {
    match v.get("transform") {
        Some(m) => Transform::from_row(
            f(m, "m00").unwrap_or(1.0) as f32,
            f(m, "m10").unwrap_or(0.0) as f32,
            f(m, "m01").unwrap_or(0.0) as f32,
            f(m, "m11").unwrap_or(1.0) as f32,
            f(m, "m02").unwrap_or(0.0) as f32,
            f(m, "m12").unwrap_or(0.0) as f32,
        ),
        None => Transform::identity(),
    }
}

pub fn node_matrix(v: &V) -> Transform {
    matrix(v)
}

fn size(v: &V) -> (f32, f32) {
    v.get("size").map(|s| (f(s, "x").unwrap_or(0.0) as f32, f(s, "y").unwrap_or(0.0) as f32)).unwrap_or((0.0, 0.0))
}

fn rgba(c: &V, extra: f32) -> Color {
    let g = |k| f(c, k).unwrap_or(0.0) as f32;
    Color::from_rgba(g("r").clamp(0.0, 1.0), g("g").clamp(0.0, 1.0), g("b").clamp(0.0, 1.0), (f(c, "a").unwrap_or(1.0) as f32 * extra).clamp(0.0, 1.0))
        .unwrap_or(Color::BLACK)
}

fn weight_of(style: &str) -> u16 {
    let s = style.to_lowercase().replace(' ', "");
    for (k, w) in [("thin", 100), ("extralight", 200), ("light", 300), ("medium", 500), ("semibold", 600), ("extrabold", 800), ("black", 900), ("bold", 700)] {
        if s.contains(k) {
            return w;
        }
    }
    400
}

#[derive(Clone)]
struct Style {
    family: String,
    weight: u16,
    italic: bool,
    size: f32,
    paints: Vec<V>,
    letter: f32,
    line_height: Option<f32>, // px
}

impl<'a> Renderer<'a> {
    pub fn new(tree: &'a Tree<'a>, blobs: Vec<&'a [u8]>, extra: &'a [(String, Vec<u8>)]) -> Self {
        let mut db = fontdb::Database::new();
        db.load_system_fonts();
        Renderer { tree, blobs, model: vars::Model::from_nodes(tree.nodes.iter().map(|n| n.v)), modes: Modes::new(), ovr: HashMap::new(), path: vec![], symbol_ctx: false, depth: 0, db, font_cache: HashMap::new(), extra, images: HashMap::new(), warnings: vec![] }
    }

    fn warn(&mut self, m: &str) {
        if !self.warnings.iter().any(|w| w == m) {
            self.warnings.push(m.to_string());
        }
    }

    /// Axis-aligned bounds of a node subtree in the coordinate space of `parent`.
    pub fn bounds(&self, idx: usize, parent: Transform) -> Option<(f32, f32, f32, f32)> {
        let v = self.tree.nodes[idx].v;
        let t = parent.pre_concat(matrix(v));
        let (w, h) = size(v);
        let mut pts = vec![(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)];
        for p in &mut pts {
            let (x, y) = (p.0, p.1);
            *p = (t.sx * x + t.kx * y + t.tx, t.ky * x + t.sy * y + t.ty);
        }
        let mut b = (
            pts.iter().map(|p| p.0).fold(f32::MAX, f32::min),
            pts.iter().map(|p| p.1).fold(f32::MAX, f32::min),
            pts.iter().map(|p| p.0).fold(f32::MIN, f32::max),
            pts.iter().map(|p| p.1).fold(f32::MIN, f32::max),
        );
        if self.tree.ty(idx) == "CANVAS" {
            b = (f32::MAX, f32::MIN, f32::MIN, f32::MIN);
            b.1 = f32::MAX;
        }
        for &c in &self.tree.nodes[idx].children {
            if let Some(cb) = self.bounds(c, t) {
                b = (b.0.min(cb.0), b.1.min(cb.1), b.2.max(cb.2), b.3.max(cb.3));
            }
        }
        (b.0 <= b.2 && b.1 <= b.3).then_some(b)
    }

    pub fn draw(&mut self, idx: usize, parent: Transform, pm: &mut Pixmap, clip: Option<&Mask>) {
        let tree = self.tree;
        if self.depth > 40 {
            self.warn("component nesting too deep (possible cycle)");
            return;
        }
        let orig = tree.nodes[idx].v;
        let eff = self.effective(orig);
        let v: &V = eff.as_ref().unwrap_or(orig);
        if v.get("visible").and_then(|x| if let V::Bool(b) = x { Some(*b) } else { None }) == Some(false) {
            return;
        }
        let pinned = vars::node_modes(v);
        let saved_modes = if pinned.is_empty() {
            None
        } else {
            let old = self.modes.clone();
            self.modes.extend(pinned);
            Some(old)
        };
        self.depth += 1;
        let ty = tree.ty(idx);
        let t = if ty == "CANVAS" { parent } else { parent.pre_concat(matrix(v)) };
        let opacity = f(v, "opacity").unwrap_or(1.0) as f32;
        let blur = v
            .get("effects")
            .map(|e| e.arr())
            .unwrap_or(&[])
            .iter()
            .filter(|e| e.get("type").and_then(V::str) == Some("FOREGROUND_BLUR") && !matches!(e.get("visible"), Some(V::Bool(false))))
            .filter_map(|e| f(e, "radius"))
            .fold(0.0f64, f64::max) as f32;
        if opacity < 0.999 || blur > 0.0 {
            let mut layer = Pixmap::new(pm.width(), pm.height()).unwrap();
            self.draw_inner(idx, v, t, &mut layer, clip);
            if blur > 0.0 {
                box_blur(&mut layer, blur / 2.0 * t.sx.abs().max(t.kx.abs()).max(0.0001));
            }
            pm.draw_pixmap(0, 0, layer.as_ref(), &PixmapPaint { opacity, ..Default::default() }, Transform::identity(), None);
        } else {
            self.draw_inner(idx, v, t, pm, clip);
        }
        self.depth -= 1;
        if let Some(m) = saved_modes {
            self.modes = m;
        }
    }

    /// The node with instance overrides and variable bindings applied (None = unchanged).
    fn effective(&self, orig: &'a V) -> Option<V> {
        let mut cur: Option<V> = None;
        if self.symbol_ctx && !self.ovr.is_empty() {
            if let Some(o) = self.ovr.get(&self.path) {
                let mut c = orig.clone();
                if let V::O(items) = o {
                    for (k, val) in items {
                        if !matches!(*k, "guidPath" | "guid" | "parentIndex" | "phase" | "type") {
                            c.set(k, val.clone());
                        }
                    }
                }
                cur = Some(c);
            }
        }
        let base = cur.as_ref().unwrap_or(orig);
        if let Some(a) = vars::apply(&self.model, &self.modes, base) {
            cur = Some(a);
        }
        cur
    }

    fn draw_inner(&mut self, idx: usize, v: &V, t: Transform, pm: &mut Pixmap, clip: Option<&Mask>) {
        let tree = self.tree;
        let ty = tree.ty(idx);
        let (w, h) = size(v);

        if ty == "TEXT" {
            self.draw_text(v, t, pm, clip);
            return;
        }
        let mut new_clip: Option<Mask> = None;
        if matches!(ty, "FRAME" | "RECTANGLE" | "ROUNDED_RECTANGLE" | "ELLIPSE" | "VECTOR" | "STAR" | "LINE" | "REGULAR_POLYGON" | "SYMBOL" | "INSTANCE") {
            let paths = self.shape_paths(v, ty, w, h);
            // shadows
            for e in v.get("effects").map(|e| e.arr()).unwrap_or(&[]) {
                match e.get("type").and_then(V::str) {
                    Some("DROP_SHADOW") if e.get("visible").map(|x| !matches!(x, V::Bool(false))).unwrap_or(true) => {
                        self.drop_shadow(e, &paths, t, pm, clip)
                    }
                    Some("BACKGROUND_BLUR") if e.get("visible").map(|x| !matches!(x, V::Bool(false))).unwrap_or(true) => {
                        let sigma = f(e, "radius").unwrap_or(0.0) as f32 / 2.0 * t.sx.abs().max(t.kx.abs()).max(0.0001);
                        let mut layer = pm.clone();
                        box_blur(&mut layer, sigma);
                        let mask = shape_mask(pm, &paths, t, clip);
                        pm.draw_pixmap(0, 0, layer.as_ref(), &PixmapPaint::default(), Transform::identity(), Some(&mask));
                    }
                    _ => {}
                }
            }
            let fills = v.get("fillPaints").map(|a| a.arr()).unwrap_or(&[]);
            for p in &paths {
                for fl in fills {
                    self.fill_path(p, fl, t, w, h, pm, clip, FillRule::Winding);
                }
            }
            for e in v.get("effects").map(|e| e.arr()).unwrap_or(&[]) {
                if e.get("type").and_then(V::str) == Some("INNER_SHADOW") && !matches!(e.get("visible"), Some(V::Bool(false))) {
                    self.inner_shadow(e, &paths, t, pm, clip);
                }
            }
            self.draw_strokes(v, ty, &paths, t, w, h, pm, clip);
            if ty == "FRAME" || ty == "SYMBOL" || ty == "INSTANCE" {
                let disabled = matches!(v.get("frameMaskDisabled"), Some(V::Bool(true)));
                if !disabled {
                    if let Some(p) = paths.first() {
                        let mut m = match clip {
                            Some(c) => c.clone(),
                            None => {
                                let mut m = Mask::new(pm.width(), pm.height()).unwrap();
                                m.fill_path(&PathBuilder::from_rect(Rect::from_xywh(-1e5, -1e5, 2e5, 2e5).unwrap()), FillRule::Winding, false, Transform::identity());
                                m
                            }
                        };
                        m.intersect_path(p, FillRule::Winding, true, t);
                        new_clip = Some(m);
                    }
                }
            }
        } else if ty == "BOOLEAN_OPERATION" {
            let paths: Vec<Path> = self.bool_paths(idx).into_iter().collect();
            let mut fills = v.get("fillPaints").map(|a| a.arr().to_vec()).unwrap_or_default();
            if fills.is_empty() {
                if let Some(&c) = tree.nodes[idx].children.first() {
                    fills = tree.nodes[c].v.get("fillPaints").map(|a| a.arr().to_vec()).unwrap_or_default();
                }
            }
            for p in &paths {
                for fl in &fills {
                    self.fill_path(p, fl, t, w, h, pm, clip, FillRule::EvenOdd);
                }
            }
            self.draw_strokes(v, "BOOLEAN_OPERATION", &paths, t, w, h, pm, clip);
            return;
        }
        let clip_ref = new_clip.as_ref().or(clip);
        // an instance without stored children is drawn from its component
        let mut kids: Vec<usize> = tree.nodes[idx].children.clone();
        let mut entered: Option<(HashMap<Vec<Guid>, &V>, Vec<Guid>, bool)> = None;
        if ty == "INSTANCE" && kids.is_empty() {
            let sd = tree.nodes[idx].v.get("symbolData");
            if let Some(sym) = sd.and_then(|d| d.get("symbolID")).and_then(guid_of).and_then(|g| tree.index.get(&g).copied()) {
                kids = tree.nodes[sym].children.clone();
                let mut map: HashMap<Vec<Guid>, &V> = HashMap::new();
                for o in sd.and_then(|d| d.get("symbolOverrides")).map(|a| a.arr()).unwrap_or(&[]) {
                    let p: Vec<Guid> = o.get("guidPath").and_then(|p| p.get("guids")).map(|a| a.arr().iter().filter_map(guid_of).collect()).unwrap_or_default();
                    if !p.is_empty() {
                        map.insert(p, o);
                    }
                }
                entered = Some((std::mem::replace(&mut self.ovr, map), std::mem::take(&mut self.path), std::mem::replace(&mut self.symbol_ctx, true)));
            }
        }
        for c in kids {
            if self.symbol_ctx {
                self.path.push(tree.nodes[c].guid);
            }
            self.draw(c, t, pm, clip_ref);
            if self.symbol_ctx {
                self.path.pop();
            }
        }
        if let Some((o, p, c)) = entered {
            self.ovr = o;
            self.path = p;
            self.symbol_ctx = c;
        }
    }

    fn shape_paths(&mut self, v: &V, ty: &str, w: f32, h: f32) -> Vec<Path> {
        let mut out = Vec::new();
        match ty {
            "ELLIPSE" => {
                if let Some(r) = Rect::from_xywh(0.0, 0.0, w.max(0.01), h.max(0.01)) {
                    out.extend(PathBuilder::from_oval(r));
                }
            }
            "VECTOR" | "STAR" | "LINE" | "REGULAR_POLYGON" => {
                for g in v.get("fillGeometry").map(|a| a.arr()).unwrap_or(&[]) {
                    if let Some(b) = f(g, "commandsBlob").and_then(|i| self.blobs.get(i as usize)) {
                        out.extend(geometry_path(b));
                    }
                }
                if out.is_empty() {
                    if let Some(b) = v.get("vectorData").and_then(|d| f(d, "vectorNetworkBlob")).and_then(|i| self.blobs.get(i as usize)) {
                        let ns = v.get("vectorData").and_then(|d| d.get("normalizedSize"));
                        let sx = ns.and_then(|n| f(n, "x")).filter(|x| *x > 0.0).map(|x| w as f64 / x).unwrap_or(1.0) as f32;
                        let sy = ns.and_then(|n| f(n, "y")).filter(|x| *x > 0.0).map(|x| h as f64 / x).unwrap_or(1.0) as f32;
                        out.extend(network_path(b, sx, sy, true));
                    }
                }
                if ty == "LINE" && out.is_empty() {
                    let mut pb = PathBuilder::new();
                    pb.move_to(0.0, 0.0);
                    pb.line_to(w, 0.0);
                    out.extend(pb.finish());
                }
            }
            _ => {
                let r = |k: &str| f(v, k).unwrap_or(0.0) as f32;
                let base = r("cornerRadius");
                let ind = matches!(v.get("rectangleCornerRadiiIndependent"), Some(V::Bool(true)));
                let (tl, tr, br, bl) = if ind {
                    (r("rectangleTopLeftCornerRadius"), r("rectangleTopRightCornerRadius"), r("rectangleBottomRightCornerRadius"), r("rectangleBottomLeftCornerRadius"))
                } else {
                    (base, base, base, base)
                };
                out.extend(rounded_rect(w, h, tl, tr, br, bl));
            }
        }
        out
    }

    fn paint_for<'p>(&self, paint: &V, t: Transform, w: f32, h: f32, opacity: f32) -> Option<Paint<'p>> {
        if matches!(paint.get("visible"), Some(V::Bool(false))) {
            return None;
        }
        let op = f(paint, "opacity").unwrap_or(1.0) as f32 * opacity;
        let mut p = Paint::default();
        p.anti_alias = true;
        match paint.get("type").and_then(V::str) {
            Some("SOLID") => p.set_color(rgba(paint.get("color")?, op)),
            Some(k) if k.starts_with("GRADIENT_") => {
                let stops: Vec<GradientStop> = paint
                    .get("stops")?
                    .arr()
                    .iter()
                    .map(|s| GradientStop::new(f(s, "position").unwrap_or(0.0) as f32, rgba(s.get("color").unwrap_or(&V::A(vec![])), op)))
                    .collect();
                if stops.len() < 2 {
                    return None;
                }
                let g = paint.get("transform");
                let gm = g
                    .map(|m| {
                        Transform::from_row(
                            f(m, "m00").unwrap_or(1.0) as f32,
                            f(m, "m10").unwrap_or(0.0) as f32,
                            f(m, "m01").unwrap_or(0.0) as f32,
                            f(m, "m11").unwrap_or(1.0) as f32,
                            f(m, "m02").unwrap_or(0.0) as f32,
                            f(m, "m12").unwrap_or(0.0) as f32,
                        )
                    })
                    .unwrap_or(Transform::identity());
                let inv = gm.invert()?;
                let _ = t;
                let st = Transform::from_scale(w, h).pre_concat(inv);
                p.shader = if k == "GRADIENT_LINEAR" {
                    LinearGradient::new(Point::from_xy(0.0, 0.5), Point::from_xy(1.0, 0.5), stops, SpreadMode::Pad, st)?
                } else {
                    RadialGradient::new(Point::from_xy(0.5, 0.5), 0.0, Point::from_xy(0.5, 0.5), 0.5, stops, SpreadMode::Pad, st)?
                };
            }
            _ => {
                return None;
            }
        }
        Some(p)
    }

    #[allow(clippy::too_many_arguments)]
    fn fill_path(&mut self, path: &Path, paint: &V, t: Transform, w: f32, h: f32, pm: &mut Pixmap, clip: Option<&Mask>, rule: FillRule) {
        if paint.get("type").and_then(V::str) == Some("IMAGE") {
            if matches!(paint.get("visible"), Some(V::Bool(false))) {
                return;
            }
            let Some(pix) = self.image(paint) else {
                self.warn("image fill could not be loaded (missing image data)");
                return;
            };
            let (iw, ih) = (pix.width() as f32, pix.height() as f32);
            let mode = paint.get("imageScaleMode").and_then(V::str).unwrap_or("FILL");
            let (sx, sy, tx, ty) = match mode {
                "STRETCH" => (w / iw, h / ih, 0.0, 0.0),
                "FIT" => {
                    let s = (w / iw).min(h / ih);
                    (s, s, (w - iw * s) / 2.0, (h - ih * s) / 2.0)
                }
                "TILE" => {
                    let s = f(paint, "scale").unwrap_or(1.0) as f32;
                    (s, s, 0.0, 0.0)
                }
                _ => {
                    let s = (w / iw).max(h / ih);
                    (s, s, (w - iw * s) / 2.0, (h - ih * s) / 2.0)
                }
            };
            let pat = Pattern::new(
                Pixmap::as_ref(&pix),
                if mode == "TILE" { SpreadMode::Repeat } else { SpreadMode::Pad },
                FilterQuality::Bilinear,
                f(paint, "opacity").unwrap_or(1.0) as f32,
                Transform::from_row(sx, 0.0, 0.0, sy, tx, ty),
            );
            let mut pt = Paint::default();
            pt.shader = pat;
            pt.anti_alias = true;
            // keep the image inside the shape
            let mut m = shape_mask(pm, std::slice::from_ref(path), t, clip);
            let _ = &mut m;
            pm.fill_path(path, &pt, rule, t, Some(&m));
            return;
        }
        if let Some(p) = self.paint_for(paint, t, w, h, 1.0) {
            pm.fill_path(path, &p, rule, t, clip);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_strokes(&mut self, v: &V, ty: &str, paths: &[Path], t: Transform, w: f32, h: f32, pm: &mut Pixmap, clip: Option<&Mask>) {
        let strokes = v.get("strokePaints").map(|a| a.arr()).unwrap_or(&[]);
        let weight = f(v, "strokeWeight").unwrap_or(0.0) as f32;
        if strokes.is_empty() || weight <= 0.0 {
            return;
        }
        let align = v.get("strokeAlign").and_then(V::str).unwrap_or("CENTER");
        let cap = match v.get("strokeCap").and_then(V::str) {
            Some("ROUND") => LineCap::Round,
            Some("SQUARE") => LineCap::Square,
            _ => LineCap::Butt,
        };
        let join = match v.get("strokeJoin").and_then(V::str) {
            Some("ROUND") => LineJoin::Round,
            Some("BEVEL") => LineJoin::Bevel,
            _ => LineJoin::Miter,
        };
        // independent border widths on boxes
        if matches!(v.get("borderStrokeWeightsIndependent"), Some(V::Bool(true))) && matches!(ty, "FRAME" | "RECTANGLE") {
            let (tw, rw, bw, lw) = (
                f(v, "borderTopWeight").unwrap_or(0.0) as f32,
                f(v, "borderRightWeight").unwrap_or(0.0) as f32,
                f(v, "borderBottomWeight").unwrap_or(0.0) as f32,
                f(v, "borderLeftWeight").unwrap_or(0.0) as f32,
            );
            for s in strokes {
                if let Some(p) = self.paint_for(s, t, w, h, 1.0) {
                    for (x, y, rw_, rh_) in [(0.0, 0.0, w, tw), (w - rw, 0.0, rw, h), (0.0, h - bw, w, bw), (0.0, 0.0, lw, h)] {
                        if let Some(r) = Rect::from_xywh(x, y, rw_, rh_) {
                            pm.fill_rect(r, &p, t, clip);
                        }
                    }
                }
            }
            return;
        }
        let dash = v.get("dashPattern").map(|d| d.arr().iter().filter_map(V::num).map(|x| x as f32).collect::<Vec<_>>()).filter(|d| d.len() >= 2);
        for path in paths {
            let closed_fill_shape = !matches!(ty, "VECTOR" | "LINE") || !v.get("fillPaints").map(|a| a.arr().is_empty()).unwrap_or(true);
            let eff = if closed_fill_shape && align != "CENTER" { weight * 2.0 } else { weight };
            let mut stroke = Stroke { width: eff, line_cap: cap, line_join: join, ..Default::default() };
            if let Some(d) = &dash {
                stroke.dash = StrokeDash::new(d.clone(), 0.0);
            }
            // Vector strokes come from the vector network (open paths included).
            let mut owned: Vec<Path> = Vec::new();
            let target: &[Path] = if ty == "VECTOR" {
                if let Some(b) = v.get("vectorData").and_then(|d| f(d, "vectorNetworkBlob")).and_then(|i| self.blobs.get(i as usize)) {
                    let ns = v.get("vectorData").and_then(|d| d.get("normalizedSize"));
                    let sx = ns.and_then(|n| f(n, "x")).filter(|x| *x > 0.0).map(|x| w as f64 / x).unwrap_or(1.0) as f32;
                    let sy = ns.and_then(|n| f(n, "y")).filter(|x| *x > 0.0).map(|x| h as f64 / x).unwrap_or(1.0) as f32;
                    owned.extend(network_path(b, sx, sy, false));
                }
                if owned.is_empty() { std::slice::from_ref(path) } else { &owned }
            } else {
                std::slice::from_ref(path)
            };
            let mut mask_holder: Option<Mask> = None;
            let mut use_clip = clip;
            if closed_fill_shape && align == "INSIDE" || align == "OUTSIDE" && closed_fill_shape {
                let mut m = match clip {
                    Some(c) => c.clone(),
                    None => {
                        let mut m = Mask::new(pm.width(), pm.height()).unwrap();
                        m.fill_path(&PathBuilder::from_rect(Rect::from_xywh(-1e5, -1e5, 2e5, 2e5).unwrap()), FillRule::Winding, false, Transform::identity());
                        m
                    }
                };
                if align == "INSIDE" {
                    m.intersect_path(path, FillRule::Winding, true, t);
                } else {
                    // outside: keep everything except the shape's interior
                    let mut inner = Mask::new(pm.width(), pm.height()).unwrap();
                    inner.fill_path(path, FillRule::Winding, true, t);
                    inner.invert();
                    let data = inner.data().to_vec();
                    for (d, s) in m.data_mut().iter_mut().zip(data) {
                        *d = ((*d as u16 * s as u16) / 255) as u8;
                    }
                }
                mask_holder = Some(m);
                use_clip = mask_holder.as_ref();
            }
            for s in strokes {
                if let Some(p) = self.paint_for(s, t, w, h, 1.0) {
                    for tp in target {
                        pm.stroke_path(tp, &p, &stroke, t, use_clip);
                    }
                }
            }
            let _ = &mask_holder;
            if ty == "VECTOR" {
                break;
            }
        }
    }

    fn image(&mut self, paint: &V) -> Option<Rc<Pixmap>> {
        let hash = paint.get("image")?.get("hash")?.bytes()?;
        let key: String = hash.iter().map(|b| format!("{b:02x}")).collect();
        if let Some(c) = self.images.get(&key) {
            return c.clone();
        }
        let bytes = self.extra.iter().find(|(n, _)| n == &format!("images/{key}") || n.rsplit('/').next() == Some(key.as_str())).map(|(_, b)| b.as_slice());
        let decoded = bytes.and_then(|b| image::load_from_memory(b).ok()).and_then(|img| {
            let rgba = img.to_rgba8();
            let mut pm = Pixmap::new(rgba.width(), rgba.height())?;
            for (dst, src) in pm.pixels_mut().iter_mut().zip(rgba.pixels()) {
                *dst = ColorU8::from_rgba(src[0], src[1], src[2], src[3]).premultiply();
            }
            Some(Rc::new(pm))
        });
        self.images.insert(key, decoded.clone());
        decoded
    }

    fn inner_shadow(&mut self, e: &V, paths: &[Path], t: Transform, pm: &mut Pixmap, clip: Option<&Mask>) {
        let off = e.get("offset");
        let (dx, dy) = (off.and_then(|o| f(o, "x")).unwrap_or(0.0) as f32, off.and_then(|o| f(o, "y")).unwrap_or(0.0) as f32);
        let sigma = f(e, "radius").unwrap_or(0.0) as f32 / 2.0 * t.sx.abs().max(t.kx.abs()).max(0.0001);
        let mut layer = Pixmap::new(pm.width(), pm.height()).unwrap();
        let mut p = Paint::default();
        p.set_color(rgba(e.get("color").unwrap_or(&V::A(vec![])), 1.0));
        layer.fill_rect(Rect::from_xywh(0.0, 0.0, pm.width() as f32, pm.height() as f32).unwrap(), &p, Transform::identity(), None);
        let mut cut = Paint::default();
        cut.blend_mode = BlendMode::Clear;
        for path in paths {
            layer.fill_path(path, &cut, FillRule::Winding, t.pre_translate(dx, dy), None);
        }
        box_blur(&mut layer, sigma);
        let mask = shape_mask(pm, paths, t, clip);
        pm.draw_pixmap(0, 0, layer.as_ref(), &PixmapPaint::default(), Transform::identity(), Some(&mask));
    }

    /// Boolean combination of the children of a BOOLEAN_OPERATION node, in the node's space.
    fn bool_paths(&mut self, idx: usize) -> Option<Path> {
        use geo::BooleanOps;
        let tree = self.tree;
        let v = tree.nodes[idx].v;
        let op = v.get("booleanOperation").and_then(V::str).unwrap_or("UNION").to_string();
        let mut acc: Option<geo::MultiPolygon<f64>> = None;
        for &c in &tree.nodes[idx].children {
            let cv = tree.nodes[c].v;
            if matches!(cv.get("visible"), Some(V::Bool(false))) {
                continue;
            }
            let ty = tree.ty(c);
            let (w, h) = size(cv);
            let child_paths: Vec<Path> = if ty == "BOOLEAN_OPERATION" { self.bool_paths(c).into_iter().collect() } else { self.shape_paths(cv, ty, w, h) };
            let m = matrix(cv);
            let mut mp = geo::MultiPolygon::new(vec![]);
            for p in child_paths {
                let Some(p) = p.transform(m) else { continue };
                for ring in flatten(&p) {
                    mp.0.push(geo::Polygon::new(geo::LineString::from(ring), vec![]));
                }
            }
            acc = Some(match acc {
                None => mp,
                Some(a) => match op.as_str() {
                    "SUBTRACT" => a.difference(&mp),
                    "INTERSECT" => a.intersection(&mp),
                    "XOR" => a.xor(&mp),
                    _ => a.union(&mp),
                },
            });
        }
        let mut pb = PathBuilder::new();
        for poly in acc?.0 {
            for ring in std::iter::once(poly.exterior()).chain(poly.interiors()) {
                for (i, c) in ring.coords().enumerate() {
                    if i == 0 {
                        pb.move_to(c.x as f32, c.y as f32);
                    } else {
                        pb.line_to(c.x as f32, c.y as f32);
                    }
                }
                pb.close();
            }
        }
        pb.finish()
    }

    fn drop_shadow(&mut self, e: &V, paths: &[Path], t: Transform, pm: &mut Pixmap, clip: Option<&Mask>) {
        let off = e.get("offset");
        let (dx, dy) = (off.and_then(|o| f(o, "x")).unwrap_or(0.0) as f32, off.and_then(|o| f(o, "y")).unwrap_or(0.0) as f32);
        let radius = f(e, "radius").unwrap_or(0.0) as f32;
        let mut layer = Pixmap::new(pm.width(), pm.height()).unwrap();
        let mut p = Paint::default();
        p.anti_alias = true;
        p.set_color(rgba(e.get("color").unwrap_or(&V::A(vec![])), 1.0));
        let spread = f(e, "spread").unwrap_or(0.0) as f32;
        for path in paths {
            let tt = t.pre_translate(dx, dy);
            layer.fill_path(path, &p, FillRule::Winding, tt, None);
            if spread > 0.0 {
                layer.stroke_path(path, &p, &Stroke { width: spread * 2.0, ..Default::default() }, tt, None);
            }
        }
        let sigma_px = radius / 2.0 * (t.sx.abs().max(0.0001));
        box_blur(&mut layer, sigma_px);
        pm.draw_pixmap(0, 0, layer.as_ref(), &PixmapPaint::default(), Transform::identity(), clip);
    }

    // ───────── text ─────────

    fn font_for(&mut self, st: &Style) -> Option<fontdb::ID> {
        let lower = st.family.to_lowercase();
        let mono = lower.contains("mono") || lower.contains("code") || lower.contains("courier");
        let families = [
            fontdb::Family::Name(&st.family),
            if mono { fontdb::Family::Monospace } else { fontdb::Family::SansSerif },
        ];
        let q = fontdb::Query {
            families: &families,
            weight: fontdb::Weight(st.weight),
            stretch: fontdb::Stretch::Normal,
            style: if st.italic { fontdb::Style::Italic } else { fontdb::Style::Normal },
        };
        let id = self.db.query(&q);
        if let Some(id) = id {
            let fam_ok = self.db.face(id).map(|f| f.families.iter().any(|(n, _)| n.eq_ignore_ascii_case(&st.family))).unwrap_or(false);
            if !fam_ok {
                self.warn(&format!("font '{}' not installed, using a fallback", st.family));
            }
        }
        id
    }

    fn style_from(&self, base: &V, over: Option<&V>) -> Style {
        let pick = |k: &str| over.and_then(|o| o.get(k)).or_else(|| base.get(k));
        let font = pick("fontName");
        let style_name = font.and_then(|f| f.get("style")).and_then(V::str).unwrap_or("Regular");
        let size = pick("fontSize").and_then(V::num).unwrap_or(14.0) as f32;
        let lh = pick("lineHeight").and_then(|l| {
            let val = f(l, "value")? as f32;
            match l.get("units").and_then(V::str) {
                Some("PIXELS") => Some(val),
                Some("PERCENT") => Some(val / 100.0 * size),
                _ => None,
            }
        });
        let ls = pick("letterSpacing")
            .map(|l| {
                let val = f(l, "value").unwrap_or(0.0) as f32;
                if l.get("units").and_then(V::str) == Some("PERCENT") { val / 100.0 * size } else { val }
            })
            .unwrap_or(0.0);
        Style {
            family: font.and_then(|f| f.get("family")).and_then(V::str).unwrap_or("Inter").to_string(),
            weight: weight_of(style_name),
            italic: style_name.to_lowercase().contains("italic"),
            size,
            paints: pick("fillPaints").map(|p| p.arr().to_vec()).unwrap_or_default(),
            letter: ls,
            line_height: lh,
        }
    }

    fn draw_text(&mut self, v: &V, t: Transform, pm: &mut Pixmap, clip: Option<&Mask>) {
        let Some(td) = v.get("textData") else { return };
        let chars: Vec<char> = td.get("characters").and_then(V::str).unwrap_or("").chars().collect();
        if chars.is_empty() {
            return;
        }
        let (w, h) = size(v);
        let ids: Vec<u32> = td.get("characterStyleIDs").map(|a| a.arr().iter().filter_map(V::num).map(|x| x as u32).collect()).unwrap_or_default();
        let table: Vec<(u32, &V)> = td
            .get("styleOverrideTable")
            .map(|a| a.arr().iter().filter_map(|o| Some((f(o, "styleID")? as u32, o))).collect())
            .unwrap_or_default();
        let base = self.style_from(v, None);
        let mut styles: HashMap<u32, Style> = HashMap::new();
        styles.insert(0, base.clone());
        for (id, o) in &table {
            styles.insert(*id, self.style_from(v, Some(o)));
        }
        // per-char (utf16 index) style lookup
        let mut utf16 = 0usize;
        struct G {
            ch: char,
            style: u32,
        }
        let mut gl = Vec::new();
        for &c in &chars {
            let sid = ids.get(utf16).copied().unwrap_or(0);
            gl.push(G { ch: c, style: if styles.contains_key(&sid) { sid } else { 0 } });
            utf16 += c.len_utf16();
        }
        // font data & faces
        let mut ids_used: HashMap<u32, Option<fontdb::ID>> = HashMap::new();
        for (sid, st) in &styles {
            let id = self.font_for(st);
            if let Some(i) = id {
                if !self.font_cache.contains_key(&i) {
                    if let Some(d) = self.db.with_face_data(i, |d, _| d.to_vec()) {
                        self.font_cache.insert(i, d);
                    }
                }
            }
            ids_used.insert(*sid, id);
        }
        let face_index = |id: fontdb::ID, db: &fontdb::Database| db.face(id).map(|f| f.index).unwrap_or(0);
        let faces: HashMap<u32, ttf_parser::Face> = ids_used
            .iter()
            .filter_map(|(sid, id)| {
                let id = (*id)?;
                let data = self.font_cache.get(&id)?;
                Some((*sid, ttf_parser::Face::parse(data, face_index(id, &self.db)).ok()?))
            })
            .collect();
        if faces.is_empty() {
            return;
        }
        let adv = |g: &G| -> f32 {
            let st = &styles[&g.style];
            match faces.get(&g.style) {
                Some(face) => {
                    let s = st.size / face.units_per_em() as f32;
                    face.glyph_index(g.ch).and_then(|gi| face.glyph_hor_advance(gi)).unwrap_or(0) as f32 * s + st.letter
                }
                None => st.size * 0.55,
            }
        };
        let auto_w = v.get("textAutoResize").and_then(V::str) == Some("WIDTH_AND_HEIGHT");
        // line breaking
        let mut lines: Vec<Vec<usize>> = vec![vec![]];
        let mut cur_w = 0.0f32;
        let mut last_space: Option<usize> = None;
        let mut i = 0;
        while i < gl.len() {
            if gl[i].ch == '\n' {
                lines.push(vec![]);
                cur_w = 0.0;
                last_space = None;
                i += 1;
                continue;
            }
            let a = adv(&gl[i]);
            if !auto_w && cur_w + a > w + 0.01 && !lines.last().unwrap().is_empty() {
                if let Some(ls) = last_space {
                    let line = lines.last_mut().unwrap();
                    let tail: Vec<usize> = line.split_off(ls + 1);
                    lines.push(tail);
                    cur_w = lines.last().unwrap().iter().map(|&k| adv(&gl[k])).sum();
                } else {
                    lines.push(vec![]);
                    cur_w = 0.0;
                }
                last_space = None;
            }
            if gl[i].ch == ' ' {
                last_space = Some(lines.last().unwrap().len());
            }
            lines.last_mut().unwrap().push(i);
            cur_w += a;
            i += 1;
        }
        // metrics
        let line_h = |line: &Vec<usize>| -> f32 {
            let mut m = 0.0f32;
            for &k in line {
                let st = &styles[&gl[k].style];
                let natural = faces.get(&gl[k].style).map(|f| (f.ascender() - f.descender() + f.line_gap()) as f32 / f.units_per_em() as f32 * st.size).unwrap_or(st.size * 1.2);
                m = m.max(st.line_height.unwrap_or(natural));
            }
            if line.is_empty() {
                m = base.line_height.unwrap_or(base.size * 1.2);
            }
            m
        };
        let total_h: f32 = lines.iter().map(line_h).sum();
        let va = v.get("textAlignVertical").and_then(V::str).unwrap_or("TOP");
        let mut y = match va {
            "CENTER" => (h - total_h) / 2.0,
            "BOTTOM" => h - total_h,
            _ => 0.0,
        };
        let ha = v.get("textAlignHorizontal").and_then(V::str).unwrap_or("LEFT");
        for line in &lines {
            let lh = line_h(line);
            let lw: f32 = line.iter().map(|&k| adv(&gl[k])).sum();
            let mut x = match ha {
                "CENTER" => (w - lw) / 2.0,
                "RIGHT" => w - lw,
                _ => 0.0,
            };
            for &k in line {
                let g = &gl[k];
                let st = &styles[&g.style];
                if let Some(face) = faces.get(&g.style) {
                    let upm = face.units_per_em() as f32;
                    let s = st.size / upm;
                    let natural = (face.ascender() - face.descender() + face.line_gap()) as f32 * s;
                    let baseline = y + (lh - natural) / 2.0 + (face.ascender() as f32 + face.line_gap() as f32 / 2.0) * s;
                    if let Some(gi) = face.glyph_index(g.ch) {
                        let mut pb = PathBuilder::new();
                        struct Sink<'b>(&'b mut PathBuilder);
                        impl ttf_parser::OutlineBuilder for Sink<'_> {
                            fn move_to(&mut self, x: f32, y: f32) { self.0.move_to(x, y) }
                            fn line_to(&mut self, x: f32, y: f32) { self.0.line_to(x, y) }
                            fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) { self.0.quad_to(x1, y1, x, y) }
                            fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) { self.0.cubic_to(x1, y1, x2, y2, x, y) }
                            fn close(&mut self) { self.0.close() }
                        }
                        if face.outline_glyph(gi, &mut Sink(&mut pb)).is_some() {
                            if let Some(path) = pb.finish() {
                                let gt = t.pre_concat(Transform::from_row(s, 0.0, 0.0, -s, x, baseline));
                                for paint in &st.paints {
                                    let solid;
                                    let paint = if paint.get("type").and_then(V::str).map(|k| k.starts_with("GRADIENT")).unwrap_or(false) {
                                        let c = paint.get("stops").and_then(|s| s.arr().first()).and_then(|s| s.get("color")).cloned().unwrap_or(V::A(vec![]));
                                        solid = V::O(vec![("type", V::s("SOLID")), ("color", c), ("opacity", V::N(f(paint, "opacity").unwrap_or(1.0)))]);
                                        &solid
                                    } else {
                                        paint
                                    };
                                    if let Some(p) = self.paint_for(paint, t, w, h, 1.0) {
                                        pm.fill_path(&path, &p, FillRule::Winding, gt, clip);
                                    }
                                }
                            }
                        }
                    }
                }
                x += adv(g);
            }
            y += lh;
        }
    }
}

// ───────── geometry helpers ─────────

fn shape_mask(pm: &Pixmap, paths: &[Path], t: Transform, clip: Option<&Mask>) -> Mask {
    let mut m = Mask::new(pm.width(), pm.height()).unwrap();
    for p in paths {
        m.fill_path(p, FillRule::Winding, true, t);
    }
    if let Some(c) = clip {
        for (d, s) in m.data_mut().iter_mut().zip(c.data()) {
            *d = ((*d as u16 * *s as u16) / 255) as u8;
        }
    }
    m
}

/// Flattens a path into closed polylines (curves subdivided).
fn flatten(p: &Path) -> Vec<Vec<(f64, f64)>> {
    let mut rings: Vec<Vec<(f64, f64)>> = Vec::new();
    let mut cur: Vec<(f64, f64)> = Vec::new();
    let mut last = (0.0f64, 0.0f64);
    let flush = |rings: &mut Vec<Vec<(f64, f64)>>, cur: &mut Vec<(f64, f64)>| {
        if cur.len() >= 3 {
            let f = cur[0];
            cur.push(f);
            rings.push(std::mem::take(cur));
        } else {
            cur.clear();
        }
    };
    for seg in p.segments() {
        match seg {
            PathSegment::MoveTo(a) => {
                flush(&mut rings, &mut cur);
                last = (a.x as f64, a.y as f64);
                cur.push(last);
            }
            PathSegment::LineTo(a) => {
                last = (a.x as f64, a.y as f64);
                cur.push(last);
            }
            PathSegment::QuadTo(c, a) => {
                let (p0, c1, p1) = (last, (c.x as f64, c.y as f64), (a.x as f64, a.y as f64));
                for i in 1..=12 {
                    let t = i as f64 / 12.0;
                    let u = 1.0 - t;
                    cur.push((u * u * p0.0 + 2.0 * u * t * c1.0 + t * t * p1.0, u * u * p0.1 + 2.0 * u * t * c1.1 + t * t * p1.1));
                }
                last = p1;
            }
            PathSegment::CubicTo(c1, c2, a) => {
                let (p0, q1, q2, p1) = (last, (c1.x as f64, c1.y as f64), (c2.x as f64, c2.y as f64), (a.x as f64, a.y as f64));
                for i in 1..=16 {
                    let t = i as f64 / 16.0;
                    let u = 1.0 - t;
                    let b = |a: f64, b: f64, c: f64, d: f64| u * u * u * a + 3.0 * u * u * t * b + 3.0 * u * t * t * c + t * t * t * d;
                    cur.push((b(p0.0, q1.0, q2.0, p1.0), b(p0.1, q1.1, q2.1, p1.1)));
                }
                last = p1;
            }
            PathSegment::Close => flush(&mut rings, &mut cur),
        }
    }
    flush(&mut rings, &mut cur);
    rings
}

fn rounded_rect(w: f32, h: f32, tl: f32, tr: f32, br: f32, bl: f32) -> Option<Path> {
    let lim = (w.min(h) / 2.0).max(0.0);
    let (tl, tr, br, bl) = (tl.min(lim), tr.min(lim), br.min(lim), bl.min(lim));
    if tl + tr + br + bl <= 0.0 {
        return Some(PathBuilder::from_rect(Rect::from_xywh(0.0, 0.0, w.max(0.01), h.max(0.01))?));
    }
    const K: f32 = 0.552_284_75;
    let mut pb = PathBuilder::new();
    pb.move_to(tl, 0.0);
    pb.line_to(w - tr, 0.0);
    pb.cubic_to(w - tr + tr * K, 0.0, w, tr - tr * K, w, tr);
    pb.line_to(w, h - br);
    pb.cubic_to(w, h - br + br * K, w - br + br * K, h, w - br, h);
    pb.line_to(bl, h);
    pb.cubic_to(bl - bl * K, h, 0.0, h - bl + bl * K, 0.0, h - bl);
    pb.line_to(0.0, tl);
    pb.cubic_to(0.0, tl - tl * K, tl - tl * K, 0.0, tl, 0.0);
    pb.close();
    pb.finish()
}

/// Figma geometry blob: command byte (0 close, 1 move, 2 line, 3 quad, 4 cubic) + f32 pairs.
fn geometry_path(b: &[u8]) -> Option<Path> {
    let mut pb = PathBuilder::new();
    let mut p = 0;
    let rd = |p: usize| -> Option<f32> { Some(f32::from_le_bytes(b.get(p..p + 4)?.try_into().ok()?)) };
    while p < b.len() {
        let c = b[p];
        p += 1;
        let n = match c {
            0 => 0,
            1 | 2 => 1,
            3 => 2,
            4 => 3,
            _ => break,
        };
        let mut pts = [0f32; 6];
        for k in 0..n * 2 {
            pts[k] = rd(p + k * 4)?;
        }
        p += n * 8;
        match c {
            0 => pb.close(),
            1 => pb.move_to(pts[0], pts[1]),
            2 => pb.line_to(pts[0], pts[1]),
            3 => pb.quad_to(pts[0], pts[1], pts[2], pts[3]),
            _ => pb.cubic_to(pts[0], pts[1], pts[2], pts[3], pts[4], pts[5]),
        }
    }
    pb.finish()
}

/// Path from a Figma vector network blob; `regions` selects filled loops, otherwise all segments.
fn network_path(b: &[u8], sx: f32, sy: f32, regions: bool) -> Option<Path> {
    let u = |p: usize| -> Option<u32> { Some(u32::from_le_bytes(b.get(p..p + 4)?.try_into().ok()?)) };
    let fl = |p: usize| -> Option<f32> { Some(f32::from_le_bytes(b.get(p..p + 4)?.try_into().ok()?)) };
    let (nv, ns, nr) = (u(0)? as usize, u(4)? as usize, u(8)? as usize);
    let mut p = 12;
    let mut verts = Vec::new();
    for _ in 0..nv {
        verts.push((fl(p + 4)? * sx, fl(p + 8)? * sy));
        p += 12;
    }
    let mut segs = Vec::new();
    for _ in 0..ns {
        let s = u(p + 4)? as usize;
        let ts = (fl(p + 8)? * sx, fl(p + 12)? * sy);
        let e = u(p + 16)? as usize;
        let te = (fl(p + 20)? * sx, fl(p + 24)? * sy);
        segs.push((s, ts, e, te));
        p += 28;
    }
    let mut pb = PathBuilder::new();
    let seg_to = |pb: &mut PathBuilder, i: usize, move_first: bool| -> Option<()> {
        let (s, ts, e, te) = *segs.get(i)?;
        let (a, z) = (*verts.get(s)?, *verts.get(e)?);
        if move_first {
            pb.move_to(a.0, a.1);
        }
        if ts == (0.0, 0.0) && te == (0.0, 0.0) {
            pb.line_to(z.0, z.1);
        } else {
            pb.cubic_to(a.0 + ts.0, a.1 + ts.1, z.0 + te.0, z.1 + te.1, z.0, z.1);
        }
        Some(())
    };
    if regions && nr > 0 {
        for _ in 0..nr {
            let _style = u(p)?;
            let nl = u(p + 4)? as usize;
            p += 8;
            for _ in 0..nl {
                let cnt = u(p)? as usize;
                p += 4;
                for k in 0..cnt {
                    seg_to(&mut pb, u(p)? as usize, k == 0);
                    p += 4;
                }
                pb.close();
            }
        }
    } else {
        let mut last_end: Option<usize> = None;
        for i in 0..segs.len() {
            let start_new = last_end != Some(segs[i].0);
            seg_to(&mut pb, i, start_new);
            last_end = Some(segs[i].2);
        }
    }
    pb.finish()
}

fn box_blur(pm: &mut Pixmap, sigma: f32) {
    if sigma < 0.5 {
        return;
    }
    let r = (sigma.round() as i32).max(1);
    let (w, h) = (pm.width() as i32, pm.height() as i32);
    let data = pm.data_mut();
    let mut tmp = vec![0u8; data.len()];
    for _ in 0..3 {
        for horizontal in [true, false] {
            let (outer, inner) = if horizontal { (h, w) } else { (w, h) };
            for o in 0..outer {
                let idx = |i: i32| -> usize { (if horizontal { o * w + i } else { i * w + o }) as usize * 4 };
                let mut acc = [0i32; 4];
                let win = 2 * r + 1;
                for i in -r..=r {
                    let j = i.clamp(0, inner - 1);
                    for c in 0..4 {
                        acc[c] += data[idx(j) + c] as i32;
                    }
                }
                for i in 0..inner {
                    for c in 0..4 {
                        tmp[idx(i) + c] = (acc[c] / win) as u8;
                    }
                    let add = (i + r + 1).clamp(0, inner - 1);
                    let sub = (i - r).clamp(0, inner - 1);
                    for c in 0..4 {
                        acc[c] += data[idx(add) + c] as i32 - data[idx(sub) + c] as i32;
                    }
                }
            }
            data.copy_from_slice(&tmp);
        }
    }
}
