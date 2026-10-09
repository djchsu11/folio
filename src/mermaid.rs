//! Renders Mermaid diagrams natively (via `merman`) on a background thread, so opening a
//! document never blocks on diagram layout.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;

use egui::{Color32, ColorImage, TextureHandle, TextureOptions, Vec2};
use merman::svg::export::{RasterFitBox, RasterOptions};
use merman::svg::{
    HostTheme, HostThemeAppearance, Presentation, PresentationRenderPolicy,
    RootBackgroundPostprocessor, SvgPipeline, ThemeRole,
};
use merman::{
    Engine, OperationControl, PngRequest, RenderOutput, RenderRequest, Renderer, SvgRequest,
};

use crate::render::Palette;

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
    dark: bool,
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

    pub fn get(&mut self, source: &str, dark: bool) -> &Diagram {
        let mut hasher = DefaultHasher::new();
        source.hash(&mut hasher);
        dark.hash(&mut hasher);
        let key = hasher.finish();
        self.diagrams.entry(key).or_insert_with(|| {
            let _ = self.jobs.send(Job {
                key,
                source: source.to_owned(),
                dark,
            });
            Diagram::Pending
        })
    }
}

/// A merman renderer whose Mermaid theme is derived from the app palette, so diagrams sit on
/// the same surface as code blocks.
struct ThemedRenderer {
    renderer: Renderer,
    policy: PresentationRenderPolicy,
    background: String,
}

impl ThemedRenderer {
    fn new(dark: bool) -> Self {
        let palette = Palette::new(dark);
        let background = hex(palette.code_bg);
        let resolved = Presentation::new()
            .with_theme(theme(dark, &palette))
            .resolve();
        Self {
            renderer: Renderer::new().with_engine(resolved.materialize_engine(Engine::new())),
            policy: resolved.render_policy(),
            background,
        }
    }

    fn svg_request(&self) -> SvgRequest {
        SvgRequest {
            presentation: self.policy,
            // Mermaid hard-codes a white root background, which would cover the raster fill.
            pipeline: Some(
                SvgPipeline::resvg_safe()
                    .with_postprocessor(RootBackgroundPostprocessor::new(&self.background)),
            ),
            ..SvgRequest::default()
        }
    }
}

fn hex(color: Color32) -> String {
    format!("#{:02x}{:02x}{:02x}", color.r(), color.g(), color.b())
}

fn theme(dark: bool, palette: &Palette) -> HostTheme {
    let canvas = hex(palette.code_bg);
    let text = hex(palette.text);
    let muted = hex(palette.muted);
    let border = hex(palette.border);
    let (appearance, specific, series): (_, [(ThemeRole, &str); 15], [&str; 8]) = if dark {
        (
            HostThemeAppearance::Dark,
            [
                (ThemeRole::Surface, "#262b34"),
                (ThemeRole::SurfaceAlt, "#2c313a"),
                (ThemeRole::SurfaceMuted, "#343a45"),
                (ThemeRole::Border, "#56606f"),
                (ThemeRole::ClusterBackground, "#232831"),
                (ThemeRole::NoteBackground, "#3a2f1b"),
                (ThemeRole::NoteBorder, "#e6c07b"),
                (ThemeRole::NoteText, "#f0dca4"),
                (ThemeRole::ActorBackground, "#262b34"),
                (ThemeRole::ActorBorder, "#56606f"),
                (ThemeRole::ActivationBackground, "#343a45"),
                (ThemeRole::ActivationBorder, "#5c6675"),
                (ThemeRole::Error, "#e06c75"),
                (ThemeRole::Warning, "#e6c07b"),
                (ThemeRole::Success, "#98c379"),
            ],
            [
                "#6cb6ff", "#98c379", "#e6c07b", "#c678dd", "#56b6c2", "#e06c75", "#d19a66",
                "#a3e635",
            ],
        )
    } else {
        (
            HostThemeAppearance::Light,
            [
                (ThemeRole::Surface, "#ffffff"),
                (ThemeRole::SurfaceAlt, "#eaeef2"),
                (ThemeRole::SurfaceMuted, "#eef1f4"),
                (ThemeRole::Border, "#8c959f"),
                (ThemeRole::ClusterBackground, "#eef1f4"),
                (ThemeRole::NoteBackground, "#fff8c5"),
                (ThemeRole::NoteBorder, "#d4a72c"),
                (ThemeRole::NoteText, "#633c01"),
                (ThemeRole::ActorBackground, "#ffffff"),
                (ThemeRole::ActorBorder, "#8c959f"),
                (ThemeRole::ActivationBackground, "#eaeef2"),
                (ThemeRole::ActivationBorder, "#8c959f"),
                (ThemeRole::Error, "#cf222e"),
                (ThemeRole::Warning, "#9a6700"),
                (ThemeRole::Success, "#1a7f37"),
            ],
            [
                "#0969da", "#1a7f37", "#9a6700", "#8250df", "#1b7c83", "#cf222e", "#bc4c00",
                "#4d7c0f",
            ],
        )
    };
    let shared = [
        (ThemeRole::Canvas, canvas.as_str()),
        (ThemeRole::EdgeLabelBackground, canvas.as_str()),
        (ThemeRole::Text, text.as_str()),
        (ThemeRole::ActorText, text.as_str()),
        (ThemeRole::SubtleText, muted.as_str()),
        (ThemeRole::Line, muted.as_str()),
        (ThemeRole::ClusterBorder, border.as_str()),
    ];
    let mut theme = HostTheme::new().with_appearance(appearance);
    for (role, value) in shared.into_iter().chain(specific) {
        theme = theme.try_with_role(role, value).expect("valid theme color");
    }
    theme
        .try_with_series_palette(series)
        .expect("valid series palette")
}

fn worker(jobs: Receiver<Job>, results: Sender<Rendered>, ctx: egui::Context) {
    let mut renderers: [Option<ThemedRenderer>; 2] = [None, None];
    for Job { key, source, dark } in jobs {
        let renderer = renderers[dark as usize].get_or_insert_with(|| ThemedRenderer::new(dark));
        let result = render(renderer, &source);
        if results.send(Rendered { key, result }).is_err() {
            return;
        }
        ctx.request_repaint();
    }
}

fn render(themed: &ThemedRenderer, source: &str) -> Result<ColorImage, String> {
    let options = RasterOptions::default()
        .with_fit_to(RasterFitBox::contain(4096, 8192))
        .with_scale(RASTER_SCALE)
        .with_background(themed.background.as_str());
    let output = themed
        .renderer
        .render(RenderRequest::png(
            source,
            OperationControl::new(),
            PngRequest {
                svg: themed.svg_request(),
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
    /// (set `FOLIO_MERMAID_OUT=<dir>` to also save the rendered PNGs)
    #[test]
    #[ignore]
    fn renders_every_diagram() {
        let dir = std::env::var("FOLIO_MERMAID_DIR").expect("set FOLIO_MERMAID_DIR");
        let renderers = [ThemedRenderer::new(false), ThemedRenderer::new(true)];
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
            for (source, renderer) in sources
                .iter()
                .flat_map(|s| renderers.iter().map(move |r| (s, r)))
            {
                count += 1;
                let started = std::time::Instant::now();
                match render(renderer, source) {
                    Ok(image) => {
                        if let Ok(out) = std::env::var("FOLIO_MERMAID_OUT") {
                            let name = format!("{out}/diagram-{count}.png");
                            image::save_buffer(
                                &name,
                                image.as_raw(),
                                image.size[0] as u32,
                                image.size[1] as u32,
                                image::ColorType::Rgba8,
                            )
                            .unwrap();
                        }
                        println!(
                            "{} ok {}x{} in {:?}",
                            path.display(),
                            image.size[0],
                            image.size[1],
                            started.elapsed()
                        )
                    }
                    Err(error) => failures.push(format!("{}: {error}", path.display())),
                }
            }
        }
        assert!(count > 0, "no diagrams found");
        assert!(failures.is_empty(), "{failures:#?}");
    }
}
