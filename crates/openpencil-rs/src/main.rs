mod comp;
mod doc;
mod edit;
mod inspect;
mod render;
mod vars;

use anyhow::{anyhow, bail, Context, Result};
use clap::{Parser, Subcommand};
use doc::*;
use fig_kiwi::{container, V};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Rust CLI for Figma `.fig` files: inspect, edit and export (PNG/JPG).
#[derive(Parser)]
#[command(name = "openpencil-rs", version, about, after_help = "Node ids look like 1:10424 (see `tree`, `find`). Edit commands change FILE in place unless -o is given.")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Show document summary (pages, node counts, fonts)
    Info { file: PathBuf },
    /// List pages
    Pages { file: PathBuf },
    /// Print the node tree
    Tree {
        file: PathBuf,
        #[arg(long)]
        page: Option<String>,
        #[arg(long)]
        depth: Option<usize>,
    },
    /// Find nodes by name and/or type
    Find {
        file: PathBuf,
        /// Case-insensitive name substring
        #[arg(long)]
        name: Option<String>,
        /// Node type, e.g. FRAME, TEXT, RECTANGLE, VECTOR
        #[arg(long = "type")]
        ty: Option<String>,
        #[arg(long)]
        page: Option<String>,
        /// Case-insensitive substring of the text content (TEXT nodes)
        #[arg(long)]
        text: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Show all properties of a node
    Node {
        file: PathBuf,
        id: String,
        #[arg(long)]
        json: bool,
    },
    /// Report fonts used by the document and whether they are installed
    Fonts { file: PathBuf },
    /// Analyze colors, fonts, font sizes and radii in use
    Analyze {
        file: PathBuf,
        /// Print the colors and font sizes as CSS custom properties
        #[arg(long)]
        css: bool,
    },
    /// Lint the document for consistency / quality issues
    Lint {
        file: PathBuf,
        /// Exit with an error code when issues are found
        #[arg(long)]
        strict: bool,
    },
    /// Compare two documents (nodes are matched by name path)
    Diff { a: PathBuf, b: PathBuf },
    /// Split the top-level frames of a page into new pages, grouped by name suffix
    Split {
        file: PathBuf,
        #[arg(long)]
        page: String,
        /// Comma separated name suffixes, e.g. ciemny,jasny (one new page per suffix)
        #[arg(long, value_delimiter = ',')]
        by: Vec<String>,
        /// Keep the other pages of the file as well
        #[arg(long)]
        keep_others: bool,
        #[arg(short, long)]
        output: PathBuf,
    },
    /// Export a page or node to PNG or JPG (chosen by the output extension or --format)
    Export {
        file: PathBuf,
        #[arg(long, conflicts_with = "node")]
        page: Option<String>,
        /// Node id as printed by `tree`, e.g. 1:10424
        #[arg(long)]
        node: Option<String>,
        #[arg(short, long, default_value_t = 1.0)]
        scale: f32,
        /// png or jpg (default: from the output extension)
        #[arg(short, long)]
        format: Option<String>,
        /// JPG quality 1-100
        #[arg(short, long, default_value_t = 90)]
        quality: u8,
        /// Background color for JPG / page exports, e.g. #ffffff (JPG default: white)
        #[arg(long)]
        background: Option<String>,
        /// Variable mode selection, `Collection=Mode` (repeatable)
        #[arg(long = "mode")]
        modes: Vec<String>,
        #[arg(short, long)]
        output: PathBuf,
    },
    /// Export every top-level frame of a page (or of all pages) to PNG/JPG files in a directory
    ExportAll {
        file: PathBuf,
        #[arg(long)]
        page: Option<String>,
        #[arg(short, long, default_value_t = 1.0)]
        scale: f32,
        #[arg(short, long, default_value = "png")]
        format: String,
        #[arg(short, long, default_value_t = 90)]
        quality: u8,
        /// Variable mode selection, `Collection=Mode` (repeatable)
        #[arg(long = "mode")]
        modes: Vec<String>,
        #[arg(short, long)]
        output_dir: PathBuf,
    },
    /// Set properties: name, visible, opacity, x, y, width, height, rotation, fill, stroke, strokeWeight, cornerRadius, clip, text, fontSize, fontFamily, fontWeight, textColor, lineHeight, letterSpacing, textAlign, constraintH, constraintV
    Set {
        file: PathBuf,
        id: String,
        /// key=value pairs, e.g. fill=#ff0000 x=10 text="Hello"
        props: Vec<String>,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Create a new node inside a parent
    Create {
        file: PathBuf,
        #[arg(long)]
        parent: String,
        /// FRAME, RECTANGLE, ELLIPSE, TEXT or GROUP
        #[arg(long = "type")]
        ty: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long, default_value_t = 0.0, allow_negative_numbers = true)]
        x: f64,
        #[arg(long, default_value_t = 0.0, allow_negative_numbers = true)]
        y: f64,
        #[arg(long)]
        width: Option<f64>,
        #[arg(long)]
        height: Option<f64>,
        #[arg(long)]
        fill: Option<String>,
        #[arg(long)]
        text: Option<String>,
        #[arg(long)]
        radius: Option<f64>,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Delete nodes (with their children)
    Delete {
        file: PathBuf,
        ids: Vec<String>,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Duplicate a node with its subtree
    Clone {
        file: PathBuf,
        id: String,
        /// New parent (default: the same parent)
        #[arg(long)]
        to: Option<String>,
        #[arg(long, default_value_t = 0.0, allow_negative_numbers = true)]
        dx: f64,
        #[arg(long, default_value_t = 0.0, allow_negative_numbers = true)]
        dy: f64,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Move a node to another parent / position
    Move {
        file: PathBuf,
        id: String,
        #[arg(long)]
        to: String,
        /// Position among the new siblings (0 = bottom)
        #[arg(long)]
        index: Option<usize>,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// List components, variant sets and instance counts
    Components {
        file: PathBuf,
    },
    /// Turn a frame into a component
    ComponentCreate {
        file: PathBuf,
        id: String,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Combine components into a variant set (names like `State=Default`)
    VariantSet {
        file: PathBuf,
        #[arg(long)]
        name: String,
        /// Use the component names as values of this property (when names are not `Prop=Value`)
        #[arg(long)]
        property: Option<String>,
        /// Component ids (at least two)
        ids: Vec<String>,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Create an instance of a component
    Instance {
        file: PathBuf,
        component: String,
        #[arg(long)]
        parent: String,
        #[arg(long, default_value_t = 0.0, allow_negative_numbers = true)]
        x: f64,
        #[arg(long, default_value_t = 0.0, allow_negative_numbers = true)]
        y: f64,
        #[arg(long)]
        name: Option<String>,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Override properties of a node inside an instance (node id as inside the component; nested: a:b/c:d)
    InstanceOverride {
        file: PathBuf,
        instance: String,
        node: String,
        /// key=value pairs like in `set` (text, textColor, fill, visible, opacity, ...)
        props: Vec<String>,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Switch an instance to another variant, e.g. State=Hover
    InstanceVariant {
        file: PathBuf,
        instance: String,
        props: Vec<String>,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Point an instance at a different component
    InstanceSwap {
        file: PathBuf,
        instance: String,
        component: String,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Detach an instance: it becomes a plain frame with its own copy of the content
    Detach {
        file: PathBuf,
        instance: String,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// List variable collections, modes and values (optionally as CSS custom properties)
    Variables {
        file: PathBuf,
        #[arg(long)]
        css: bool,
        #[arg(long)]
        json: bool,
    },
    /// Create a variable collection with modes
    VarCollectionAdd {
        file: PathBuf,
        name: String,
        /// Comma separated mode names (default: one mode "Mode 1")
        #[arg(long, value_delimiter = ',')]
        modes: Vec<String>,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Create a variable: COLOR, FLOAT, STRING or BOOLEAN
    VarAdd {
        file: PathBuf,
        #[arg(long)]
        collection: String,
        #[arg(long)]
        name: String,
        #[arg(long = "type")]
        ty: String,
        /// `Mode=value` (repeatable) or a bare value for all modes; `{other/var}` makes an alias
        #[arg(long = "value")]
        values: Vec<String>,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Change a variable's value(s)
    VarSet {
        file: PathBuf,
        variable: String,
        /// `Mode=value` pairs or a bare value for all modes
        values: Vec<String>,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Delete a variable (bindings to it are removed)
    VarDelete {
        file: PathBuf,
        variable: String,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Bind a node property to a variable
    VarBind {
        file: PathBuf,
        node: String,
        /// fill, fill[1], stroke, cornerRadius, opacity, strokeWeight, fontSize, width, height, gap, visible, text, ...
        field: String,
        variable: String,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Remove a variable binding
    VarUnbind {
        file: PathBuf,
        node: String,
        field: String,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Pin the variable modes of a node and its subtree, e.g. Colors=Dark (no pairs = clear)
    VarMode {
        file: PathBuf,
        node: String,
        pairs: Vec<String>,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Add a page
    PageAdd {
        file: PathBuf,
        name: String,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Rename a page
    PageRename {
        file: PathBuf,
        name: String,
        new_name: String,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Delete a page with all its content
    PageDelete {
        file: PathBuf,
        name: String,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
}

fn load(p: &Path) -> Result<container::FigDoc> {
    container::read(&std::fs::read(p).with_context(|| format!("cannot read {}", p.display()))?)
}

fn save(d: &container::FigDoc, file: &Path, out: &Option<PathBuf>) -> Result<()> {
    let target = out.clone().unwrap_or_else(|| file.to_path_buf());
    let bytes = container::write(d)?;
    let tmp = target.with_extension("fig.tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, &target)?;
    println!("saved {}", target.display());
    Ok(())
}

fn gid(s: &str) -> Result<Guid> {
    parse_guid(s).ok_or_else(|| anyhow!("bad node id '{s}' (expected like 1:23)"))
}

fn font_installed(db: &fontdb::Database, fam: &str) -> bool {
    db.faces().any(|f| f.families.iter().any(|(n, _)| n.eq_ignore_ascii_case(fam)))
}

fn main() -> Result<()> {
    // quiet exit when the reader closes the pipe (e.g. `openpencil-rs tree f.fig | head`)
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let msg = info.to_string();
        if msg.contains("Broken pipe") {
            std::process::exit(0);
        }
        default_hook(info);
    }));
    match Cli::parse().cmd {
        Cmd::Info { file } => {
            let d = load(&file)?;
            let t = Tree::build(&d);
            let pages = t.pages();
            println!("{} pages, {} nodes\n", pages.len(), t.nodes.len());
            for &p in &pages {
                println!("{}  ({} nodes)", t.name(p), t.count_subtree(p));
            }
            let mut types: BTreeMap<&str, usize> = BTreeMap::new();
            let mut fonts: HashSet<String> = HashSet::new();
            for (i, n) in t.nodes.iter().enumerate() {
                *types.entry(t.ty(i)).or_default() += 1;
                if let Some(fam) = n.v.get("fontName").and_then(|f| f.get("family")).and_then(V::str) {
                    fonts.insert(fam.to_string());
                }
            }
            println!("\n{}", types.iter().map(|(k, v)| format!("{v} {k}")).collect::<Vec<_>>().join(", "));
            let mut fonts: Vec<_> = fonts.into_iter().collect();
            fonts.sort();
            println!("Fonts: {}", fonts.join(", "));
        }
        Cmd::Pages { file } => {
            let d = load(&file)?;
            let t = Tree::build(&d);
            for (i, p) in t.pages().into_iter().enumerate() {
                println!("[{i}] \"{}\" ({})", t.name(p), fmt_guid(t.nodes[p].guid));
            }
        }
        Cmd::Tree { file, page, depth } => {
            let d = load(&file)?;
            let t = Tree::build(&d);
            let pages = match page {
                Some(n) => vec![t.find_page(&n).ok_or_else(|| anyhow!("no page named {n}"))?],
                None => t.pages(),
            };
            fn walk(t: &Tree, i: usize, level: usize, max: Option<usize>) {
                println!("{}[{}] \"{}\" ({})", "  ".repeat(level), t.ty(i).to_lowercase(), t.name(i), fmt_guid(t.nodes[i].guid));
                if max.map(|m| level + 1 < m).unwrap_or(true) {
                    for &c in &t.nodes[i].children {
                        walk(t, c, level + 1, max);
                    }
                }
            }
            for p in pages {
                walk(&t, p, 0, depth.map(|d| d + 1));
            }
        }
        Cmd::Find { file, name, ty, page, text, json } => {
            if name.is_none() && ty.is_none() && text.is_none() {
                bail!("give --name, --type and/or --text");
            }
            let d = load(&file)?;
            let t = Tree::build(&d);
            let hits = inspect::find(&t, name.as_deref(), ty.as_deref(), page.as_deref(), text.as_deref());
            if json {
                let items: Vec<String> = hits.iter().map(|&i| format!("{{\"id\":\"{}\",\"type\":\"{}\",\"name\":{:?}}}", fmt_guid(t.nodes[i].guid), t.ty(i), t.name(i))).collect();
                println!("[{}]", items.join(","));
            } else {
                let parents = inspect::parent_map(&t);
                for &i in &hits {
                    println!("{}  {}", inspect::describe(&t, i), inspect::path_of(&t, &parents, i));
                }
                eprintln!("{} match(es)", hits.len());
            }
        }
        Cmd::Node { file, id, json } => {
            let d = load(&file)?;
            let t = Tree::build(&d);
            let g = gid(&id)?;
            let i = *t.index.get(&g).ok_or_else(|| anyhow!("no node {id}"))?;
            let mut s = String::new();
            inspect::to_json(t.nodes[i].v, &mut s, 0, true);
            if json {
                println!("{s}");
            } else {
                println!("{}  ({} children)", inspect::describe(&t, i), t.nodes[i].children.len());
                println!("{s}");
            }
        }
        Cmd::Fonts { file } => {
            let d = load(&file)?;
            let t = Tree::build(&d);
            let mut db = fontdb::Database::new();
            db.load_system_fonts();
            let mut m: BTreeMap<String, usize> = BTreeMap::new();
            for n in &t.nodes {
                if let Some(fo) = n.v.get("fontName") {
                    let k = format!("{}|{}", fo.get("family").and_then(V::str).unwrap_or("?"), fo.get("style").and_then(V::str).unwrap_or(""));
                    *m.entry(k).or_default() += 1;
                }
            }
            for (k, c) in &m {
                let (fam, st) = k.split_once('|').unwrap();
                println!("{:<24} {:<14} {:>6} text layers   {}", fam, st, c, if font_installed(&db, fam) { "installed" } else { "MISSING" });
            }
        }
        Cmd::Analyze { file, css } => {
            let d = load(&file)?;
            let t = Tree::build(&d);
            let a = inspect::analyze(&t);
            if css {
                println!(":root {{");
                for (i, (c, _)) in inspect::top(&a.fills, 64).iter().enumerate() {
                    println!("  --fill-{}: {c};", i + 1);
                }
                for (i, (c, _)) in inspect::top(&a.text_colors, 64).iter().enumerate() {
                    println!("  --text-{}: {c};", i + 1);
                }
                for (i, (c, _)) in inspect::top(&a.strokes, 64).iter().enumerate() {
                    println!("  --stroke-{}: {c};", i + 1);
                }
                for (s, _) in inspect::top(&a.sizes, 64) {
                    println!("  --font-size-{s}: {s}px;");
                }
                for (r, _) in inspect::top(&a.radii, 64) {
                    println!("  --radius-{r}: {r}px;");
                }
                println!("}}");
            } else {
                fn show<K: Clone + Ord + std::fmt::Display>(title: &str, m: &BTreeMap<K, usize>) {
                    println!("{title} ({} distinct)", m.len());
                    for (k, c) in inspect::top(m, 10) {
                        println!("  {k:<24} {c}");
                    }
                    println!();
                }
                show("Fill colors", &a.fills);
                show("Text colors", &a.text_colors);
                show("Stroke colors", &a.strokes);
                show("Fonts", &a.fonts);
                show("Font sizes (px)", &a.sizes);
                show("Corner radii (px)", &a.radii);
            }
        }
        Cmd::Lint { file, strict } => {
            let d = load(&file)?;
            let t = Tree::build(&d);
            let mut db = fontdb::Database::new();
            db.load_system_fonts();
            let issues = inspect::lint(&t, &|f| font_installed(&db, f));
            let parents = inspect::parent_map(&t);
            let mut by_rule: BTreeMap<&str, usize> = BTreeMap::new();
            for is in issues.iter().take(200) {
                println!("{:<14} {}  {}", is.rule, fmt_guid(t.nodes[is.node].guid), is.msg);
                let _ = &parents;
            }
            for is in &issues {
                *by_rule.entry(is.rule).or_default() += 1;
            }
            if issues.len() > 200 {
                println!("... and {} more", issues.len() - 200);
            }
            println!("\n{} issue(s): {}", issues.len(), by_rule.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(", "));
            if strict && !issues.is_empty() {
                std::process::exit(1);
            }
        }
        Cmd::Diff { a, b } => {
            let (da, db) = (load(&a)?, load(&b)?);
            let (ta, tb) = (Tree::build(&da), Tree::build(&db));
            let r = inspect::diff(&ta, &tb);
            for k in &r.removed {
                println!("- {k}");
            }
            for k in &r.added {
                println!("+ {k}");
            }
            for (k, ch) in &r.changed {
                println!("~ {k}");
                for c in ch {
                    println!("    {c}");
                }
            }
            println!("\n{} added, {} removed, {} changed", r.added.len(), r.removed.len(), r.changed.len());
            if !(r.added.is_empty() && r.removed.is_empty() && r.changed.is_empty()) {
                std::process::exit(1);
            }
        }
        Cmd::Split { file, page, by, keep_others, output } => {
            if by.is_empty() {
                bail!("--by needs at least one suffix");
            }
            let mut d = load(&file)?;
            let new_nodes = split(&d, &page, &by, keep_others)?;
            d.message.set("nodeChanges", V::A(new_nodes));
            std::fs::write(&output, container::write(&d)?)?;
            let d2 = load(&output)?;
            let t2 = Tree::build(&d2);
            for p in t2.pages() {
                println!("{}: {} nodes", t2.name(p), t2.count_subtree(p));
            }
            println!("written {}", output.display());
        }
        Cmd::Export { file, page, node, scale, format, quality, background, modes, output } => {
            let d = load(&file)?;
            let t = Tree::build(&d);
            let fmt = detect_format(format.as_deref(), &output)?;
            let (target, parent_t, page_bg) = if let Some(n) = node {
                let idx = *t.index.get(&gid(&n)?).ok_or_else(|| anyhow!("no node {n}"))?;
                (idx, parent_transform(&t, idx), None)
            } else {
                let p = match page {
                    Some(n) => t.find_page(&n).ok_or_else(|| anyhow!("no page named {n}"))?,
                    None => *t.pages().first().ok_or_else(|| anyhow!("no pages"))?,
                };
                (p, tiny_skia::Transform::identity(), t.nodes[p].v.get("backgroundColor").cloned())
            };
            let bg = match background {
                Some(c) => {
                    let (r, g, b, a) = edit::parse_color(&c)?;
                    Some((r as f32, g as f32, b as f32, a as f32))
                }
                None => page_bg.map(|c| (f(&c, "r").unwrap_or(1.0) as f32, f(&c, "g").unwrap_or(1.0) as f32, f(&c, "b").unwrap_or(1.0) as f32, 1.0)),
            };
            let mut r = render::Renderer::new(&t, d.blobs(), &d.extra);
            r.modes = r.model.parse_modes(&modes)?;
            render_to_file(&mut r, target, parent_t, scale, &fmt, quality, bg, &output)?;
            for w in &r.warnings {
                eprintln!("warning: {w}");
            }
        }
        Cmd::ExportAll { file, page, scale, format, quality, modes, output_dir } => {
            let d = load(&file)?;
            let t = Tree::build(&d);
            std::fs::create_dir_all(&output_dir)?;
            let fmt = detect_format(Some(&format), Path::new("x"))?;
            let pages = match page {
                Some(n) => vec![t.find_page(&n).ok_or_else(|| anyhow!("no page named {n}"))?],
                None => t.pages(),
            };
            let mut r = render::Renderer::new(&t, d.blobs(), &d.extra);
            r.modes = r.model.parse_modes(&modes)?;
            let mut used: HashMap<String, usize> = HashMap::new();
            let mut n = 0;
            for p in pages {
                for &c in &t.nodes[p].children {
                    if !matches!(t.ty(c), "FRAME" | "GROUP" | "SECTION" | "COMPONENT" | "SYMBOL") {
                        continue;
                    }
                    let base: String = t.name(c).chars().map(|ch| if ch.is_alphanumeric() || ch == '-' { ch } else { '_' }).collect();
                    let k = used.entry(base.clone()).or_default();
                    let name = if *k == 0 { base.clone() } else { format!("{base}_{k}") };
                    *k += 1;
                    let out = output_dir.join(format!("{name}.{}", if fmt == "jpg" { "jpg" } else { "png" }));
                    let bg = if fmt == "jpg" { Some((1.0, 1.0, 1.0, 1.0)) } else { None };
                    render_to_file(&mut r, c, tiny_skia::Transform::identity(), scale, &fmt, quality, bg, &out)?;
                    n += 1;
                }
            }
            for w in &r.warnings {
                eprintln!("warning: {w}");
            }
            println!("{n} file(s) written to {}", output_dir.display());
        }
        Cmd::Set { file, id, props, output } => {
            if props.is_empty() {
                bail!("give at least one key=value (settable: {})", edit::SETTABLE);
            }
            let mut d = load(&file)?;
            edit::set_many(edit::nodes(&mut d)?, gid(&id)?, &props)?;
            save(&d, &file, &output)?;
        }
        Cmd::Create { file, parent, ty, name, x, y, width, height, fill, text, radius, output } => {
            let mut d = load(&file)?;
            let spec = edit::CreateSpec { ty, name, x, y, width, height, fill, text, radius };
            let g = edit::create(edit::nodes(&mut d)?, gid(&parent)?, &spec)?;
            save(&d, &file, &output)?;
            println!("created {}", fmt_guid(g));
        }
        Cmd::Delete { file, ids, output } => {
            let mut d = load(&file)?;
            let mut total = 0;
            for id in &ids {
                total += edit::delete(edit::nodes(&mut d)?, gid(id)?)?;
            }
            save(&d, &file, &output)?;
            println!("deleted {total} node(s)");
        }
        Cmd::Clone { file, id, to, dx, dy, output } => {
            let mut d = load(&file)?;
            let to = to.map(|s| gid(&s)).transpose()?;
            let g = edit::clone_subtree(edit::nodes(&mut d)?, gid(&id)?, to, dx, dy)?;
            save(&d, &file, &output)?;
            println!("created {}", fmt_guid(g));
        }
        Cmd::Move { file, id, to, index, output } => {
            let mut d = load(&file)?;
            edit::move_node(edit::nodes(&mut d)?, gid(&id)?, gid(&to)?, index)?;
            save(&d, &file, &output)?;
        }
        Cmd::Components { file } => {
            let d = load(&file)?;
            let (sets, comps) = comp::list(d.node_changes());
            for st in &sets {
                println!("set {}  \"{}\"  {}", fmt_guid(st.guid), st.name, st.props.iter().map(|(k, v)| format!("{k}: {}", v.join(" | "))).collect::<Vec<_>>().join("; "));
                for c in comps.iter().filter(|c| c.set == Some(st.guid)) {
                    println!("  variant {}  {}  ({} instances)", fmt_guid(c.guid), c.props.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(", "), c.instances);
                }
            }
            for c in comps.iter().filter(|c| c.set.is_none()) {
                println!("component {}  \"{}\"  ({} instances)", fmt_guid(c.guid), c.name, c.instances);
            }
            println!("\n{} set(s), {} component(s)", sets.len(), comps.len());
        }
        Cmd::ComponentCreate { file, id, output } => {
            let mut d = load(&file)?;
            comp::create_component(edit::nodes(&mut d)?, gid(&id)?)?;
            save(&d, &file, &output)?;
        }
        Cmd::VariantSet { file, name, property, ids, output } => {
            let mut d = load(&file)?;
            let gs: Vec<Guid> = ids.iter().map(|s| gid(s)).collect::<Result<_>>()?;
            let g = comp::create_variant_set(edit::nodes(&mut d)?, &name, &gs, property.as_deref())?;
            save(&d, &file, &output)?;
            println!("created {}", fmt_guid(g));
        }
        Cmd::Instance { file, component, parent, x, y, name, output } => {
            let mut d = load(&file)?;
            let g = comp::create_instance(edit::nodes(&mut d)?, gid(&component)?, gid(&parent)?, x, y, name.as_deref())?;
            save(&d, &file, &output)?;
            println!("created {}", fmt_guid(g));
        }
        Cmd::InstanceOverride { file, instance, node, props, output } => {
            if props.is_empty() {
                bail!("give at least one key=value");
            }
            let mut d = load(&file)?;
            comp::set_override(edit::nodes(&mut d)?, gid(&instance)?, &comp::parse_path(&node)?, &props)?;
            save(&d, &file, &output)?;
        }
        Cmd::InstanceVariant { file, instance, props, output } => {
            let mut d = load(&file)?;
            let t = comp::set_variant(edit::nodes(&mut d)?, gid(&instance)?, &props)?;
            save(&d, &file, &output)?;
            println!("now uses {}", fmt_guid(t));
        }
        Cmd::InstanceSwap { file, instance, component, output } => {
            let mut d = load(&file)?;
            comp::swap(edit::nodes(&mut d)?, gid(&instance)?, gid(&component)?)?;
            save(&d, &file, &output)?;
        }
        Cmd::Detach { file, instance, output } => {
            let mut d = load(&file)?;
            let n = comp::detach(edit::nodes(&mut d)?, gid(&instance)?)?;
            save(&d, &file, &output)?;
            println!("detached ({n} node(s) copied)");
        }
        Cmd::Variables { file, css, json } => {
            let d = load(&file)?;
            let model = vars::Model::from_nodes(d.node_changes());
            print_variables(&model, css, json);
        }
        Cmd::VarCollectionAdd { file, name, modes, output } => {
            let mut d = load(&file)?;
            let g = vars::add_collection(edit::nodes(&mut d)?, &name, &modes)?;
            save(&d, &file, &output)?;
            println!("created {}", fmt_guid(g));
        }
        Cmd::VarAdd { file, collection, name, ty, values, output } => {
            let mut d = load(&file)?;
            let g = vars::add_variable(edit::nodes(&mut d)?, &collection, &name, &ty, &values)?;
            save(&d, &file, &output)?;
            println!("created {}", fmt_guid(g));
        }
        Cmd::VarSet { file, variable, values, output } => {
            if values.is_empty() {
                bail!("give a value or Mode=value pairs");
            }
            let mut d = load(&file)?;
            vars::set_variable(edit::nodes(&mut d)?, &variable, &values)?;
            save(&d, &file, &output)?;
        }
        Cmd::VarDelete { file, variable, output } => {
            let mut d = load(&file)?;
            vars::delete_variable(edit::nodes(&mut d)?, &variable)?;
            save(&d, &file, &output)?;
        }
        Cmd::VarBind { file, node, field, variable, output } => {
            let mut d = load(&file)?;
            vars::bind(edit::nodes(&mut d)?, gid(&node)?, &field, &variable)?;
            save(&d, &file, &output)?;
        }
        Cmd::VarUnbind { file, node, field, output } => {
            let mut d = load(&file)?;
            vars::unbind(edit::nodes(&mut d)?, gid(&node)?, &field)?;
            save(&d, &file, &output)?;
        }
        Cmd::VarMode { file, node, pairs, output } => {
            let mut d = load(&file)?;
            vars::set_node_modes(edit::nodes(&mut d)?, gid(&node)?, &pairs)?;
            save(&d, &file, &output)?;
        }
        Cmd::PageAdd { file, name, output } => {
            let mut d = load(&file)?;
            let g = edit::add_page(edit::nodes(&mut d)?, &name)?;
            save(&d, &file, &output)?;
            println!("created {}", fmt_guid(g));
        }
        Cmd::PageRename { file, name, new_name, output } => {
            let mut d = load(&file)?;
            let g = {
                let t = Tree::build(&d);
                t.nodes[t.find_page(&name).ok_or_else(|| anyhow!("no page named {name}"))?].guid
            };
            edit::set_many(edit::nodes(&mut d)?, g, &[format!("name={new_name}")])?;
            save(&d, &file, &output)?;
        }
        Cmd::PageDelete { file, name, output } => {
            let mut d = load(&file)?;
            let g = {
                let t = Tree::build(&d);
                t.nodes[t.find_page(&name).ok_or_else(|| anyhow!("no page named {name}"))?].guid
            };
            let n = edit::delete(edit::nodes(&mut d)?, g)?;
            save(&d, &file, &output)?;
            println!("deleted page with {n} node(s)");
        }
    }
    Ok(())
}

fn detect_format(fmt: Option<&str>, out: &Path) -> Result<String> {
    let f = fmt.map(|s| s.to_lowercase()).or_else(|| out.extension().map(|e| e.to_string_lossy().to_lowercase())).unwrap_or_else(|| "png".into());
    match f.as_str() {
        "png" => Ok("png".into()),
        "jpg" | "jpeg" => Ok("jpg".into()),
        o => bail!("unsupported export format '{o}' (use png or jpg)"),
    }
}

fn parent_transform(t: &Tree, idx: usize) -> tiny_skia::Transform {
    let mut chain = vec![];
    let mut cur = idx;
    while let Some(p) = t.nodes[cur].v.get("parentIndex").and_then(|p| p.get("guid")).and_then(guid_of).and_then(|g| t.index.get(&g)) {
        if matches!(t.ty(*p), "CANVAS" | "DOCUMENT") {
            break;
        }
        chain.push(*p);
        cur = *p;
    }
    let mut tr = tiny_skia::Transform::identity();
    for p in chain.into_iter().rev() {
        tr = tr.pre_concat(render::node_matrix(t.nodes[p].v));
    }
    tr
}

#[allow(clippy::too_many_arguments)]
fn render_to_file(r: &mut render::Renderer, target: usize, parent_t: tiny_skia::Transform, scale: f32, fmt: &str, quality: u8, bg: Option<(f32, f32, f32, f32)>, output: &Path) -> Result<()> {
    let (x0, y0, x1, y1) = r.bounds(target, parent_t).ok_or_else(|| anyhow!("nothing to render"))?;
    let (w, h) = (((x1 - x0) * scale).ceil() as u32, ((y1 - y0) * scale).ceil() as u32);
    if w == 0 || h == 0 || (w as u64) * (h as u64) > 400_000_000 {
        bail!("bad export size {w}x{h}");
    }
    let mut pm = tiny_skia::Pixmap::new(w, h).ok_or_else(|| anyhow!("cannot allocate {w}x{h} pixmap"))?;
    let bg = bg.or(if fmt == "jpg" { Some((1.0, 1.0, 1.0, 1.0)) } else { None });
    if let Some((r_, g, b, a)) = bg {
        pm.fill(tiny_skia::Color::from_rgba(r_, g, b, a).unwrap_or(tiny_skia::Color::WHITE));
    }
    let base = tiny_skia::Transform::from_scale(scale, scale).pre_translate(-x0, -y0);
    r.draw(target, base.pre_concat(parent_t), &mut pm, None);
    if fmt == "jpg" {
        let mut rgb = Vec::with_capacity((w * h * 3) as usize);
        for px in pm.pixels() {
            let c = px.demultiply();
            rgb.extend_from_slice(&[c.red(), c.green(), c.blue()]);
        }
        let mut out = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality.clamp(1, 100)).encode(&rgb, w, h, image::ExtendedColorType::Rgb8)?;
        std::fs::write(output, out)?;
    } else {
        pm.save_png(output).map_err(|e| anyhow!("{e}"))?;
    }
    println!("exported {}x{} -> {}", w, h, output.display());
    Ok(())
}

fn split(d: &container::FigDoc, page: &str, by: &[String], keep_others: bool) -> Result<Vec<V>> {
    let t = Tree::build(d);
    let src = t.find_page(page).ok_or_else(|| anyhow!("no page named {page}"))?;
    let root = t.root.ok_or_else(|| anyhow!("document has no root"))?;
    let root_guid = t.nodes[root].guid;
    let session = t.nodes[src].guid.0;
    let max_local = t.nodes.iter().filter(|n| n.guid.0 == session).map(|n| n.guid.1).max().unwrap_or(0);
    let mut keep: HashSet<usize> = HashSet::new();
    fn mark(t: &Tree, i: usize, set: &mut HashSet<usize>) {
        set.insert(i);
        for &c in &t.nodes[i].children {
            mark(t, c, set);
        }
    }
    let mut new_pages: Vec<(String, Guid)> = Vec::new();
    let mut reparent: HashMap<usize, Guid> = HashMap::new();
    for (k, suffix) in by.iter().enumerate() {
        let g = (session, max_local + 1 + k as u32);
        new_pages.push((format!("{page} – {suffix}"), g));
        for &c in &t.nodes[src].children {
            if t.name(c).trim_end().ends_with(suffix.as_str()) {
                mark(&t, c, &mut keep);
                reparent.insert(c, g);
            }
        }
    }
    if keep_others {
        for &p in &t.pages() {
            if p != src {
                mark(&t, p, &mut keep);
            }
        }
    }
    keep.insert(root);
    let gv = |g: Guid| V::O(vec![("sessionID", V::N(g.0 as f64)), ("localID", V::N(g.1 as f64))]);
    let mut out: Vec<V> = Vec::new();
    for (i, n) in t.nodes.iter().enumerate() {
        if !keep.contains(&i) {
            continue;
        }
        let mut v = n.v.clone();
        if let Some(g) = reparent.get(&i) {
            let pos = v.get("parentIndex").and_then(|p| p.get("position")).cloned().unwrap_or(V::s("!"));
            v.set("parentIndex", V::O(vec![("guid", gv(*g)), ("position", pos)]));
        }
        out.push(v);
    }
    for (k, (name, g)) in new_pages.iter().enumerate() {
        let mut v = t.nodes[src].v.clone();
        v.set("guid", gv(*g));
        v.set("name", V::s(name.clone()));
        v.set("parentIndex", V::O(vec![("guid", gv(root_guid)), ("position", V::s(format!("~{}", (b'!' + k as u8) as char)))]));
        out.push(v);
    }
    Ok(out)
}

fn css_name(set: &str, name: &str, multi: bool) -> String {
    let clean = |s: &str| s.to_lowercase().chars().map(|c| if c.is_alphanumeric() { c } else { '-' }).collect::<String>().replace("--", "-").trim_matches('-').to_string();
    if multi {
        format!("--{}-{}", clean(set), clean(name))
    } else {
        format!("--{}", clean(name))
    }
}

fn print_variables(model: &vars::Model, css: bool, json: bool) {
    if json {
        let mut out = String::from("[");
        for (i, s) in model.sets.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            out.push_str(&format!("{{\"collection\":{:?},\"modes\":[{}],\"variables\":[", s.name, s.modes.iter().map(|m| format!("{:?}", m.1)).collect::<Vec<_>>().join(",")));
            let vs: Vec<String> = model
                .vars
                .iter()
                .filter(|v| v.set == s.guid)
                .map(|v| {
                    let vals: Vec<String> = s
                        .modes
                        .iter()
                        .map(|(mg, mn)| {
                            let r = model.resolve(v.guid, &[(s.guid, *mg)].into_iter().collect());
                            format!("{:?}:{:?}", mn, r.map(|x| vars::fmt_val(&x)).unwrap_or_default())
                        })
                        .collect();
                    format!("{{\"name\":{:?},\"type\":{:?},\"values\":{{{}}}}}", v.name, v.ty, vals.join(","))
                })
                .collect();
            out.push_str(&vs.join(","));
            out.push_str("]}");
        }
        out.push(']');
        println!("{out}");
        return;
    }
    let multi = model.sets.len() > 1;
    if css {
        for s in &model.sets {
            for (k, (mg, mn)) in s.modes.iter().enumerate() {
                let sel = if k == 0 { ":root".to_string() } else { format!("[data-{}=\"{}\"]", css_name(&s.name, "x", false).trim_start_matches('-').trim_end_matches("-x"), mn) };
                println!("{sel} {{");
                let modes: vars::Modes = [(s.guid, *mg)].into_iter().collect();
                for v in model.vars.iter().filter(|v| v.set == s.guid) {
                    let own = v.values.iter().find(|(m, _)| m == mg).map(|x| &x.1);
                    let text = match own {
                        Some(vars::Val::Alias(a)) => model.var(*a).map(|t| format!("var({})", css_name(&model.set(t.set).map(|x| x.name.clone()).unwrap_or_default(), &t.name, multi))).unwrap_or_default(),
                        _ => match model.resolve(v.guid, &modes) {
                            Some(vars::Val::Float(x)) => format!("{}px", vars::fmt_val(&vars::Val::Float(x))),
                            Some(x) => vars::fmt_val(&x),
                            None => continue,
                        },
                    };
                    println!("  {}: {};", css_name(&s.name, &v.name, multi), text);
                }
                println!("}}");
            }
        }
        return;
    }
    for s in &model.sets {
        println!("{}  ({})  modes: {}", s.name, fmt_guid(s.guid), s.modes.iter().map(|m| m.1.as_str()).collect::<Vec<_>>().join(", "));
        for v in model.vars.iter().filter(|v| v.set == s.guid) {
            let vals: Vec<String> = s
                .modes
                .iter()
                .map(|(mg, mn)| {
                    let own = v.values.iter().find(|(m, _)| m == mg).map(|x| vars::fmt_val(&x.1)).unwrap_or("-".into());
                    format!("{mn}={own}")
                })
                .collect();
            println!("  {}  {:<28} {:<8} {}", fmt_guid(v.guid), v.name, v.ty, vals.join("  "));
        }
    }
    println!("\n{} collection(s), {} variable(s)", model.sets.len(), model.vars.len());
}
