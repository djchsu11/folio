//! Renders Mermaid diagrams natively (via `merman`) on a background thread, so opening a
//! document never blocks on diagram layout.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;

use egui::{ColorImage, TextureHandle, TextureOptions, Vec2};
use merman::svg::export::{RasterFitBox, RasterOptions};
use merman::{OperationControl, PngRequest, RenderOutput, RenderRequest, Renderer, SvgRequest};

/// Diagrams are rasterized at this multiple of their logical size so they stay crisp on HiDPI
/// screens and when zoomed.
const RASTER_SCALE: f32 = 2.0;

pub enum Diagram {
    Pending,
    Ready { texture: TextureHandle, size: Vec2 },
    Failed(String),
}

struct Job {
    key: u64,
    source: String,
}

struct Rendered {
    key: u64,
    result: Result<ColorImage, String>,
}

pub struct MermaidRenderer {
    jobs: Sender<Job>,
    results: Receiver<Rendered>,
    diagrams: HashMap<u64, Diagram>,
}

impl MermaidRenderer {
    pub fn new(ctx: egui::Context) -> Self {
        let (jobs, job_rx) = channel::<Job>();
        let (result_tx, results) = channel();
        thread::Builder::new()
            .name("mermaid".into())
            .spawn(move || worker(job_rx, result_tx, ctx))
            .expect("spawn mermaid worker");
        Self {
            jobs,
            results,
            diagrams: HashMap::new(),
        }
    }

    /// Moves finished renders into textures. Call once per frame.
    pub fn poll(&mut self, ctx: &egui::Context) {
        while let Ok(Rendered { key, result }) = self.results.try_recv() {
            let diagram = match result {
                Ok(image) => {
                    let size = Vec2::new(image.size[0] as f32, image.size[1] as f32) / RASTER_SCALE;
                    let texture =
                        ctx.load_texture(format!("mermaid-{key}"), image, TextureOptions::LINEAR);
                    Diagram::Ready { texture, size }
                }
                Err(error) => Diagram::Failed(error),
            };
            self.diagrams.insert(key, diagram);
        }
    }

    pub fn get(&mut self, source: &str) -> &Diagram {
        let mut hasher = DefaultHasher::new();
        source.hash(&mut hasher);
        let key = hasher.finish();
        self.diagrams.entry(key).or_insert_with(|| {
            let _ = self.jobs.send(Job {
                key,
                source: source.to_owned(),
            });
            Diagram::Pending
        })
    }
}

fn worker(jobs: Receiver<Job>, results: Sender<Rendered>, ctx: egui::Context) {
    let renderer = Renderer::new();
    for Job { key, source } in jobs {
        let result = render(&renderer, &source);
        if results.send(Rendered { key, result }).is_err() {
            return;
        }
        ctx.request_repaint();
    }
}

fn render(renderer: &Renderer, source: &str) -> Result<ColorImage, String> {
    let options = RasterOptions::default()
        .with_fit_to(RasterFitBox::contain(4096, 8192))
        .with_scale(RASTER_SCALE)
        .with_background("white");
    let output = renderer
        .render(RenderRequest::png(
            source,
            OperationControl::new(),
            PngRequest {
                svg: SvgRequest::default(),
                options,
            },
        ))
        .map_err(|e| e.to_string())?;
    let RenderOutput::Png(Some(png)) = output else {
        return Err("No Mermaid diagram found in this block.".to_owned());
    };
    let image = image::load_from_memory_with_format(&png.bytes, image::ImageFormat::Png)
        .map_err(|e| e.to_string())?
        .to_rgba8();
    let size = [image.width() as usize, image.height() as usize];
    Ok(ColorImage::from_rgba_unmultiplied(size, image.as_raw()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::{Block, Document};

    fn mermaid_sources(blocks: &[Block], out: &mut Vec<String>) {
        for block in blocks {
            match block {
                Block::Mermaid(source) => out.push(source.clone()),
                Block::Quote(inner) => mermaid_sources(inner, out),
                Block::List { items, .. } => {
                    for item in items {
                        mermaid_sources(&item.blocks, out);
                    }
                }
                _ => {}
            }
        }
    }

    /// `FOLIO_MERMAID_DIR=~/notes cargo test -- --ignored renders_every_diagram`
    #[test]
    #[ignore]
    fn renders_every_diagram() {
        let dir = std::env::var("FOLIO_MERMAID_DIR").expect("set FOLIO_MERMAID_DIR");
        let renderer = Renderer::new();
        let mut failures = Vec::new();
        let mut count = 0;
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if !crate::tree::is_markdown(&path) {
                continue;
            }
            let doc = Document::parse(&std::fs::read_to_string(&path).unwrap());
            let mut sources = Vec::new();
            mermaid_sources(&doc.blocks, &mut sources);
            for source in sources {
                count += 1;
                let started = std::time::Instant::now();
                match render(&renderer, &source) {
                    Ok(image) => println!(
                        "{} ok {}x{} in {:?}",
                        path.display(),
                        image.size[0],
                        image.size[1],
                        started.elapsed()
                    ),
                    Err(error) => failures.push(format!("{}: {error}", path.display())),
                }
            }
        }
        assert!(count > 0, "no diagrams found");
        assert!(failures.is_empty(), "{failures:#?}");
    }
}
