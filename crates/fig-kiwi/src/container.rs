//! `.fig` container: zip { canvas.fig, meta.json, thumbnail.png, images/* } where canvas.fig is
//! `"fig-kiwi"` + version + [deflated kiwi schema] + [compressed (deflate or zstd) message].

use crate::kiwi::{Schema, V};
use anyhow::{anyhow, bail, Context, Result};
use flate2::{read::DeflateDecoder, write::DeflateEncoder, Compression};
use std::io::{Read, Write};

pub struct FigDoc {
    /// Raw (inflated) Kiwi schema bytes of the file.
    pub schema_raw: Vec<u8>,
    pub version: u32,
    /// The decoded `Message` (nodeChanges, blobs, ...).
    pub message: V,
    /// Other archive entries (meta.json, thumbnail.png, images/...) kept verbatim.
    pub extra: Vec<(String, Vec<u8>)>,
}

impl FigDoc {
    pub fn node_changes(&self) -> &[V] {
        self.message.get("nodeChanges").map(|v| v.arr()).unwrap_or(&[])
    }
    pub fn blobs(&self) -> Vec<&[u8]> {
        self.message
            .get("blobs")
            .map(|b| b.arr().iter().map(|x| x.get("bytes").and_then(V::bytes).unwrap_or(&[])).collect())
            .unwrap_or_default()
    }
}

fn inflate(d: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    DeflateDecoder::new(d).read_to_end(&mut out).context("deflate")?;
    Ok(out)
}

fn decompress(d: &[u8]) -> Result<Vec<u8>> {
    if d.starts_with(&[0x28, 0xB5, 0x2F, 0xFD]) {
        let mut dec = ruzstd::decoding::StreamingDecoder::new(d).map_err(|e| anyhow!("zstd: {e}"))?;
        let mut out = Vec::new();
        dec.read_to_end(&mut out).context("zstd")?;
        Ok(out)
    } else {
        inflate(d)
    }
}

pub fn read(bytes: &[u8]) -> Result<FigDoc> {
    let (canvas, extra) = if bytes.starts_with(b"fig-") {
        (bytes.to_vec(), Vec::new())
    } else {
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).context("not a .fig archive")?;
        let mut canvas = None;
        let mut extra = Vec::new();
        for i in 0..zip.len() {
            let mut e = zip.by_index(i)?;
            if e.is_dir() {
                continue;
            }
            let name = e.name().to_string();
            let mut buf = Vec::new();
            e.read_to_end(&mut buf)?;
            if name == "canvas.fig" {
                canvas = Some(buf);
            } else {
                extra.push((name, buf));
            }
        }
        (canvas.ok_or_else(|| anyhow!("archive has no canvas.fig"))?, extra)
    };
    if canvas.len() < 12 || !canvas.starts_with(b"fig-") {
        bail!("canvas.fig has a bad header");
    }
    let version = u32::from_le_bytes(canvas[8..12].try_into()?);
    let mut p = 12;
    let mut chunks: Vec<&[u8]> = Vec::new();
    while p + 4 <= canvas.len() {
        let n = u32::from_le_bytes(canvas[p..p + 4].try_into()?) as usize;
        p += 4;
        let end = p.checked_add(n).filter(|e| *e <= canvas.len()).ok_or_else(|| anyhow!("chunk overruns file"))?;
        chunks.push(&canvas[p..end]);
        p = end;
    }
    if chunks.len() < 2 {
        bail!("canvas.fig lacks schema/data chunks");
    }
    let schema_raw = inflate(chunks[0]).context("schema chunk")?;
    let data = decompress(chunks[1]).context("data chunk")?;
    let schema = Schema::parse(&schema_raw)?;
    let message = schema.decode("Message", &data)?;
    Ok(FigDoc { schema_raw, version, message, extra })
}

fn deflate(data: &[u8]) -> Result<Vec<u8>> {
    let mut e = DeflateEncoder::new(Vec::new(), Compression::best());
    e.write_all(data)?;
    Ok(e.finish()?)
}

pub fn write(doc: &FigDoc) -> Result<Vec<u8>> {
    let schema = Schema::parse(&doc.schema_raw)?;
    let data = schema.encode("Message", &doc.message)?;
    let (schema_z, data_z) = (deflate(&doc.schema_raw)?, deflate(&data)?);
    let mut canvas = Vec::new();
    canvas.extend_from_slice(b"fig-kiwi");
    canvas.extend_from_slice(&doc.version.to_le_bytes());
    for chunk in [&schema_z, &data_z] {
        canvas.extend_from_slice(&(chunk.len() as u32).to_le_bytes());
        canvas.extend_from_slice(chunk);
    }
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    zip.start_file("canvas.fig", zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored))?;
    zip.write_all(&canvas)?;
    for (name, data) in &doc.extra {
        zip.start_file(name.as_str(), zip::write::SimpleFileOptions::default())?;
        zip.write_all(data)?;
    }
    Ok(zip.finish()?.into_inner())
}
