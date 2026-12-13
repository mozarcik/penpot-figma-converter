//! Builds the `.fig` archive from converted nodes.

use crate::convert::Output;
use anyhow::Result;
use fig_kiwi::{container, V};

pub fn write(name: &str, out: &Output) -> Result<Vec<u8>> {
    let message = V::O(vec![
        ("type", V::s("NODE_CHANGES")),
        ("sessionID", V::N(0.0)),
        ("ackID", V::N(0.0)),
        ("nodeChanges", V::A(out.nodes.clone())),
        (
            "blobs",
            V::A(out.blobs.iter().map(|b| V::O(vec![("bytes", V::Bytes(b.clone()))])).collect()),
        ),
    ]);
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
    container::write(&container::FigDoc {
        schema_raw: fig_kiwi::SCHEMA.to_vec(),
        version: 101,
        message,
        extra: vec![("meta.json".into(), meta.to_string().into_bytes())],
    })
}
