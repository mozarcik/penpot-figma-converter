//! `.fig` container: zip { canvas.fig, meta.json }, where canvas.fig is
//! `"fig-kiwi"` + version + [deflated kiwi schema] + [deflated kiwi message].

use crate::convert::Output;
use crate::kiwi::{Schema, V};
use anyhow::Result;
use flate2::{write::DeflateEncoder, Compression};
use std::io::Write;

const SCHEMA: &[u8] = include_bytes!("../assets/figma.kiwi");
const VERSION: u32 = 101;

fn deflate(data: &[u8]) -> Result<Vec<u8>> {
    let mut e = DeflateEncoder::new(Vec::new(), Compression::best());
    e.write_all(data)?;
    Ok(e.finish()?)
}

pub fn write(name: &str, out: &Output) -> Result<Vec<u8>> {
    let schema = Schema::parse(SCHEMA)?;
    let msg = V::O(vec![
        ("type", V::s("NODE_CHANGES")),
        ("sessionID", V::N(0.0)),
        ("ackID", V::N(0.0)),
        ("nodeChanges", V::A(out.nodes.clone())),
        (
            "blobs",
            V::A(out.blobs.iter().map(|b| V::O(vec![("bytes", V::Bytes(b.clone()))])).collect()),
        ),
    ]);
    let data = schema.encode("Message", &msg)?;

    let schema_z = deflate(SCHEMA)?;
    let data_z = deflate(&data)?;
    let mut canvas = Vec::new();
    canvas.extend_from_slice(b"fig-kiwi");
    canvas.extend_from_slice(&VERSION.to_le_bytes());
    canvas.extend_from_slice(&(schema_z.len() as u32).to_le_bytes());
    canvas.extend_from_slice(&schema_z);
    canvas.extend_from_slice(&(data_z.len() as u32).to_le_bytes());
    canvas.extend_from_slice(&data_z);

    let meta = serde_json::json!({
        "client_meta": {
            "background_color": {"r": 0.96, "g": 0.96, "b": 0.96, "a": 1},
            "thumbnail_size": {"width": 400, "height": 225},
            "render_coordinates": {"x": 0, "y": 0, "width": 1280, "height": 800}
        },
        "file_name": name,
        "developer_related_links": [],
        "exported_at": "2026-01-01T00:00:00.000Z"
    });

    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let stored = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    zip.start_file("canvas.fig", stored)?;
    zip.write_all(&canvas)?;
    zip.start_file("meta.json", zip::write::SimpleFileOptions::default())?;
    zip.write_all(meta.to_string().as_bytes())?;
    Ok(zip.finish()?.into_inner())
}
