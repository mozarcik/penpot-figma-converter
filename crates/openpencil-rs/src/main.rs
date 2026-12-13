mod doc;
mod render;

use anyhow::{anyhow, bail, Context, Result};
use clap::{Parser, Subcommand};
use doc::*;
use fig_kiwi::{container, V};
use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;

/// Small Rust CLI for Figma `.fig` files: inspect, split pages, render PNG.
#[derive(Parser)]
#[command(name = "openpencil-rs", version, about)]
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
    /// Split the top-level frames of a page into new pages, grouped by name suffix
    Split {
        file: PathBuf,
        /// Name of the page to split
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
    /// Export a page or node to PNG
    Export {
        file: PathBuf,
        #[arg(long, conflicts_with = "node")]
        page: Option<String>,
        /// Node id as printed by `tree`, e.g. 1:10424
        #[arg(long)]
        node: Option<String>,
        #[arg(short, long, default_value_t = 1.0)]
        scale: f32,
        #[arg(short, long)]
        output: PathBuf,
    },
}

fn load(p: &PathBuf) -> Result<container::FigDoc> {
    container::read(&std::fs::read(p).with_context(|| format!("cannot read {}", p.display()))?)
}

fn main() -> Result<()> {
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
        Cmd::Split { file, page, by, keep_others, output } => {
            if by.is_empty() {
                bail!("--by needs at least one suffix");
            }
            let mut d = load(&file)?;
            let new_nodes = {
                let t = Tree::build(&d);
                let src = t.find_page(&page).ok_or_else(|| anyhow!("no page named {page}"))?;
                let root = t.root.ok_or_else(|| anyhow!("document has no root"))?;
                let root_guid = t.nodes[root].guid;
                let max_local = t.nodes.iter().filter(|n| n.guid.0 == t.nodes[src].guid.0).map(|n| n.guid.1).max().unwrap_or(0);
                let session = t.nodes[src].guid.0;
                let mut keep: HashSet<usize> = HashSet::new();
                fn mark(t: &Tree, i: usize, set: &mut HashSet<usize>) {
                    set.insert(i);
                    for &c in &t.nodes[i].children {
                        mark(t, c, set);
                    }
                }
                let mut new_pages: Vec<(String, (u32, u32))> = Vec::new();
                let mut reparent: HashMap<usize, (u32, u32)> = HashMap::new();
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
                let mut out: Vec<V> = Vec::new();
                for (i, n) in t.nodes.iter().enumerate() {
                    if !keep.contains(&i) {
                        continue;
                    }
                    let mut v = n.v.clone();
                    if let Some(g) = reparent.get(&i) {
                        let pos = v.get("parentIndex").and_then(|p| p.get("position")).cloned().unwrap_or(V::s("!"));
                        v.set("parentIndex", V::O(vec![("guid", V::O(vec![("sessionID", V::N(g.0 as f64)), ("localID", V::N(g.1 as f64))])), ("position", pos)]));
                    }
                    out.push(v);
                }
                // new canvases cloned from the source page
                for (k, (name, g)) in new_pages.iter().enumerate() {
                    let mut v = t.nodes[src].v.clone();
                    v.set("guid", V::O(vec![("sessionID", V::N(g.0 as f64)), ("localID", V::N(g.1 as f64))]));
                    v.set("name", V::s(name.clone()));
                    v.set(
                        "parentIndex",
                        V::O(vec![
                            ("guid", V::O(vec![("sessionID", V::N(root_guid.0 as f64)), ("localID", V::N(root_guid.1 as f64))])),
                            ("position", V::s(format!("{}{}", '!', (b'!' + 1 + k as u8) as char))),
                        ]),
                    );
                    out.push(v);
                }
                out
            };
            d.message.set("nodeChanges", V::A(new_nodes));
            std::fs::write(&output, container::write(&d)?)?;
            let d2 = load(&output)?;
            let t2 = Tree::build(&d2);
            for p in t2.pages() {
                println!("{}: {} nodes", t2.name(p), t2.count_subtree(p));
            }
            println!("written {}", output.display());
        }
        Cmd::Export { file, page, node, scale, output } => {
            let d = load(&file)?;
            let t = Tree::build(&d);
            let mut r = render::Renderer::new(&t, d.blobs());
            let (target, parent_t, bg) = if let Some(n) = node {
                let g = parse_guid(&n).ok_or_else(|| anyhow!("bad node id {n}"))?;
                let idx = *t.index.get(&g).ok_or_else(|| anyhow!("no node {n}"))?;
                // accumulate ancestor transforms
                let mut chain = vec![];
                let mut cur = idx;
                while let Some(p) = t.nodes[cur].v.get("parentIndex").and_then(|p| p.get("guid")).and_then(guid_of).and_then(|g| t.index.get(&g)) {
                    if t.ty(*p) == "CANVAS" || t.ty(*p) == "DOCUMENT" {
                        break;
                    }
                    chain.push(*p);
                    cur = *p;
                }
                let mut tr = tiny_skia::Transform::identity();
                for p in chain.into_iter().rev() {
                    tr = tr.pre_concat(render::node_matrix(t.nodes[p].v));
                }
                (idx, tr, None)
            } else {
                let p = match page {
                    Some(n) => t.find_page(&n).ok_or_else(|| anyhow!("no page named {n}"))?,
                    None => *t.pages().first().ok_or_else(|| anyhow!("no pages"))?,
                };
                let bg = t.nodes[p].v.get("backgroundColor").cloned();
                (p, tiny_skia::Transform::identity(), bg)
            };
            let (x0, y0, x1, y1) = r.bounds(target, parent_t).ok_or_else(|| anyhow!("nothing to render"))?;
            let (w, h) = (((x1 - x0) * scale).ceil() as u32, ((y1 - y0) * scale).ceil() as u32);
            if w == 0 || h == 0 || (w as u64) * (h as u64) > 400_000_000 {
                bail!("bad export size {w}x{h}");
            }
            let mut pm = tiny_skia::Pixmap::new(w, h).ok_or_else(|| anyhow!("cannot allocate {w}x{h} pixmap"))?;
            if let Some(c) = bg {
                let g = |k| f(&c, k).unwrap_or(1.0) as f32;
                pm.fill(tiny_skia::Color::from_rgba(g("r"), g("g"), g("b"), 1.0).unwrap());
            }
            let base = tiny_skia::Transform::from_scale(scale, scale).pre_translate(-x0, -y0);
            r.draw(target, base.pre_concat(parent_t), &mut pm, None);
            pm.save_png(&output).map_err(|e| anyhow!("{e}"))?;
            for w in &r.warnings {
                eprintln!("warning: {w}");
            }
            println!("exported {}x{} -> {}", w, h, output.display());
        }
    }
    Ok(())
}

use std::collections::HashMap;
