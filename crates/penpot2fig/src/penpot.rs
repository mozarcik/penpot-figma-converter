//! Reader for Penpot binary-less export archives (`.penpot` zip, v3 layout):
//!
//! ```text
//! files/<file-id>.json                          file metadata
//! files/<file-id>/pages/<page-id>.json          page metadata (id, name, index)
//! files/<file-id>/pages/<page-id>/<shape>.json  one JSON document per shape
//! ```

use anyhow::{bail, Context, Result};
use serde_json::Value;
use std::collections::HashMap;
use std::io::Read;
use std::path::Path;

pub const ROOT_ID: &str = "00000000-0000-0000-0000-000000000000";

pub struct Page {
    pub id: String,
    pub name: String,
    pub index: i64,
    pub objects: HashMap<String, Value>,
}

pub struct Project {
    pub name: String,
    pub pages: Vec<Page>,
}

#[derive(Default)]
struct RawFile {
    meta: Option<Value>,
    pages: HashMap<String, RawPage>,
}

#[derive(Default)]
struct RawPage {
    meta: Option<Value>,
    objects: HashMap<String, Value>,
}

pub fn load(path: &Path) -> Result<Project> {
    let mut files: HashMap<String, RawFile> = HashMap::new();
    if path.is_dir() {
        let mut stack = vec![path.to_path_buf()];
        while let Some(dir) = stack.pop() {
            for e in std::fs::read_dir(&dir)? {
                let p = e?.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().is_some_and(|x| x == "json") {
                    let rel = p.strip_prefix(path)?.to_string_lossy().replace('\\', "/");
                    let data = std::fs::read(&p)?;
                    ingest(&mut files, &rel, &data)?;
                }
            }
        }
    } else {
        let f = std::fs::File::open(path).with_context(|| format!("cannot open {}", path.display()))?;
        let mut zip = zip::ZipArchive::new(f).context("input is not a valid .penpot (zip) archive")?;
        for i in 0..zip.len() {
            let mut entry = zip.by_index(i)?;
            let name = entry.name().to_string();
            if !name.ends_with(".json") {
                continue;
            }
            let mut data = Vec::new();
            entry.read_to_end(&mut data)?;
            ingest(&mut files, &name, &data)?;
        }
    }

    let mut name = String::from("Penpot");
    let mut pages = Vec::new();
    for (_, file) in files {
        if let Some(n) = file.meta.as_ref().and_then(|m| m["name"].as_str()) {
            name = n.to_string();
        }
        for (pid, rp) in file.pages {
            let meta = rp.meta.unwrap_or(Value::Null);
            pages.push(Page {
                name: meta["name"].as_str().unwrap_or("Page").to_string(),
                index: meta["index"].as_i64().unwrap_or(0),
                id: pid,
                objects: rp.objects,
            });
        }
    }
    if pages.is_empty() {
        bail!("no pages found in {} - is this a Penpot export?", path.display());
    }
    pages.sort_by_key(|p| p.index);
    Ok(Project { name, pages })
}

fn ingest(files: &mut HashMap<String, RawFile>, rel: &str, data: &[u8]) -> Result<()> {
    let parts: Vec<&str> = rel.split('/').collect();
    // find "files" component (archives may carry a top-level folder)
    let Some(at) = parts.iter().position(|p| *p == "files") else { return Ok(()) };
    let rest = &parts[at + 1..];
    let parse = |d: &[u8]| -> Result<Value> {
        serde_json::from_slice(d).with_context(|| format!("invalid JSON in {rel}"))
    };
    match rest {
        [f] if f.ends_with(".json") => {
            files.entry(f.trim_end_matches(".json").into()).or_default().meta = Some(parse(data)?);
        }
        [fid, "pages", p] if p.ends_with(".json") => {
            let pid = p.trim_end_matches(".json").to_string();
            files.entry((*fid).into()).or_default().pages.entry(pid).or_default().meta = Some(parse(data)?);
        }
        [fid, "pages", pid, s] if s.ends_with(".json") => {
            let sid = s.trim_end_matches(".json").to_string();
            files
                .entry((*fid).into())
                .or_default()
                .pages
                .entry((*pid).into())
                .or_default()
                .objects
                .insert(sid, parse(data)?);
        }
        _ => {}
    }
    Ok(())
}
