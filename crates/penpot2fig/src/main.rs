mod convert;
mod figfile;
mod penpot;
mod tokens;

use anyhow::{Context, Result};
use clap::Parser;
use std::path::PathBuf;

/// Convert a Penpot (.penpot) file into a Figma (.fig) file.
#[derive(Parser)]
#[command(version, about)]
struct Cli {
    /// Input Penpot file (.penpot archive, or an already unpacked export directory)
    input: PathBuf,
    /// Output Figma file (defaults to the input name with a .fig extension)
    #[arg(short, long)]
    output: Option<PathBuf>,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let output = cli.output.unwrap_or_else(|| cli.input.with_extension("fig"));

    let project = penpot::load(&cli.input)?;
    let out = convert::convert(&project);
    let bytes = figfile::write(&project.name, &out)?;
    std::fs::write(&output, &bytes).with_context(|| format!("cannot write {}", output.display()))?;

    eprintln!(
        "{} pages, {} nodes -> {} ({} KiB)",
        project.pages.len(),
        out.nodes.len(),
        output.display(),
        bytes.len() / 1024
    );
    let stats: Vec<String> = out.stats.iter().map(|(k, v)| format!("{k}: {v}")).collect();
    eprintln!("  {}", stats.join(", "));
    for (w, c) in &out.warnings {
        eprintln!("  warning: {w} (x{c})");
    }
    Ok(())
}
