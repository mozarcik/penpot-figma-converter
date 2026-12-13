//! Scene tree built from the flat `nodeChanges` list of a `.fig` file.

use fig_kiwi::container::FigDoc;
use fig_kiwi::V;
use std::collections::HashMap;

pub type Guid = (u32, u32);

pub struct Node<'a> {
    pub v: &'a V,
    pub guid: Guid,
    pub children: Vec<usize>,
}

pub struct Tree<'a> {
    pub nodes: Vec<Node<'a>>,
    pub index: HashMap<Guid, usize>,
    pub root: Option<usize>,
}

pub fn guid_of(v: &V) -> Option<Guid> {
    Some((v.get("sessionID")?.num()? as u32, v.get("localID")?.num()? as u32))
}

pub fn fmt_guid(g: Guid) -> String {
    format!("{}:{}", g.0, g.1)
}

pub fn parse_guid(s: &str) -> Option<Guid> {
    let (a, b) = s.split_once(':')?;
    Some((a.parse().ok()?, b.parse().ok()?))
}

impl<'a> Tree<'a> {
    pub fn build(doc: &'a FigDoc) -> Tree<'a> {
        let mut nodes = Vec::new();
        let mut index = HashMap::new();
        for v in doc.node_changes() {
            if v.get("phase").and_then(V::str) == Some("REMOVED") {
                continue;
            }
            let Some(g) = v.get("guid").and_then(guid_of) else { continue };
            index.insert(g, nodes.len());
            nodes.push(Node { v, guid: g, children: vec![] });
        }
        let mut by_parent: HashMap<usize, Vec<(String, usize)>> = HashMap::new();
        let mut root = None;
        for (i, n) in nodes.iter().enumerate() {
            let pi = n.v.get("parentIndex");
            match pi.and_then(|p| p.get("guid")).and_then(guid_of).and_then(|g| index.get(&g)) {
                Some(&p) if p != i => by_parent
                    .entry(p)
                    .or_default()
                    .push((pi.and_then(|p| p.get("position")).and_then(V::str).unwrap_or("").to_string(), i)),
                _ => {
                    if n.v.get("type").and_then(V::str) == Some("DOCUMENT") {
                        root = Some(i);
                    }
                }
            }
        }
        for (p, mut ch) in by_parent {
            ch.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
            nodes[p].children = ch.into_iter().map(|(_, i)| i).collect();
        }
        Tree { nodes, index, root }
    }

    pub fn pages(&self) -> Vec<usize> {
        self.root
            .map(|r| self.nodes[r].children.iter().copied().filter(|&c| self.ty(c) == "CANVAS").collect())
            .unwrap_or_default()
    }

    pub fn ty(&self, i: usize) -> &str {
        self.nodes[i].v.get("type").and_then(V::str).unwrap_or("")
    }
    pub fn name(&self, i: usize) -> &str {
        self.nodes[i].v.get("name").and_then(V::str).unwrap_or("")
    }
    pub fn find_page(&self, name: &str) -> Option<usize> {
        self.pages().into_iter().find(|&p| self.name(p) == name)
    }
    pub fn count_subtree(&self, i: usize) -> usize {
        1 + self.nodes[i].children.iter().map(|&c| self.count_subtree(c)).sum::<usize>()
    }
}

pub fn f(v: &V, key: &str) -> Option<f64> {
    v.get(key).and_then(V::num)
}
