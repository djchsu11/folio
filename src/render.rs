//! Draws a parsed [`Document`] with egui.

use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

use egui::epaint::text::VariationCoords;
use egui::text::{LayoutJob, TextFormat};
use egui::text_selection::LabelSelectionState;
use egui::{
    Align, CollapsingHeader, Color32, CornerRadius, CursorIcon, FontFamily, FontId, Frame, Label,
    Layout, Margin, Rangef, Rect, RichText, ScrollArea, Sense, Stroke, StrokeKind, TextureHandle,
    Ui, UiBuilder, Vec2, pos2,
};
use egui::scroll_area::{DragScroll, ScrollAreaOutput, ScrollBarVisibility, ScrollSource};

use crate::doc::{self, Block, Document, Inline, ListItem, Style};
use crate::fonts::{self, FontCaps};
use crate::highlight;
use crate::mermaid::{Diagram, MermaidRenderer};

pub const BODY_SIZE: f32 = 16.0;
const LINE_SPACING: f32 = 1.55;
/// Width of the gradient hinting that a table scrolls further in that direction.
const OVERFLOW_FADE: f32 = 48.0;

pub struct Palette {
    pub page_bg: Color32,
    pub text: Color32,
    pub heading: Color32,
    pub muted: Color32,
    pub link: Color32,
    pub code_bg: Color32,
    pub inline_code_bg: Color32,
    pub code_text: Color32,
    pub border: Color32,
    pub quote_bar: Color32,
}

impl Palette {
    pub fn new(dark: bool) -> Self {
        if dark {
            Self {
                page_bg: Color32::from_rgb(0x17, 0x1a, 0x20),
                text: Color32::from_rgb(0xd4, 0xd7, 0xdd),
                heading: Color32::from_rgb(0xf2, 0xf4, 0xf8),
                muted: Color32::from_rgb(0x8b, 0x93, 0xa1),
                link: Color32::from_rgb(0x6c, 0xb6, 0xff),
                code_bg: Color32::from_rgb(0x1e, 0x22, 0x2a),
                inline_code_bg: Color32::from_rgb(0x2c, 0x31, 0x3a),
                code_text: Color32::from_rgb(0xe6, 0xc0, 0x7b),
                border: Color32::from_rgb(0x3a, 0x40, 0x4b),
                quote_bar: Color32::from_rgb(0x4a, 0x55, 0x66),
            }
        } else {
            Self {
                page_bg: Color32::WHITE,
                text: Color32::from_rgb(0x24, 0x29, 0x2f),
                heading: Color32::from_rgb(0x11, 0x14, 0x18),
                muted: Color32::from_rgb(0x65, 0x6d, 0x76),
                link: Color32::from_rgb(0x09, 0x69, 0xda),
                code_bg: Color32::from_rgb(0xf6, 0xf8, 0xfa),
                inline_code_bg: Color32::from_rgb(0xeb, 0xee, 0xf1),
                code_text: Color32::from_rgb(0xa3, 0x3d, 0x2e),
                border: Color32::from_rgb(0xd0, 0xd7, 0xde),
                quote_bar: Color32::from_rgb(0xd0, 0xd7, 0xde),
            }
        }
    }
}

/// Things the user did inside the document that the app must act on.
pub enum Action {
    OpenLink(String),
    OpenDiagram { texture: TextureHandle, size: Vec2 },
}

/// Per-document caches that survive across frames. Cleared when the document changes.
#[derive(Default)]
pub struct DocCache {
    code_jobs: HashMap<(usize, bool), Arc<LayoutJob>>,
}

pub struct Renderer<'a> {
    pub palette: &'a Palette,
    pub caps: FontCaps,
    pub dark: bool,
    pub base_dir: &'a Path,
    pub cache: &'a mut DocCache,
    pub mermaid: &'a mut MermaidRenderer,
    pub scroll_to_anchor: &'a mut Option<String>,
    /// Horizontal extent wide content (diagrams) may grow into beyond the text column.
    pub wide: Rangef,
    pub actions: Vec<Action>,
}

impl Renderer<'_> {
    pub fn document(&mut self, ui: &mut Ui, document: &Document) {
        ui.spacing_mut().item_spacing.y = 0.0;
        self.blocks(ui, &document.blocks, BlockSpacing::Normal);
    }

    fn blocks(&mut self, ui: &mut Ui, blocks: &[Block], spacing: BlockSpacing) {
        let gap = match spacing {
            BlockSpacing::Normal => BODY_SIZE * 0.9,
            BlockSpacing::Tight => BODY_SIZE * 0.35,
        };
        for (i, block) in blocks.iter().enumerate() {
            if i > 0 {
                ui.add_space(gap);
            }
            self.block(ui, block);
        }
    }

    fn block(&mut self, ui: &mut Ui, block: &Block) {
        match block {
            Block::Heading {
                level,
                inlines,
                slug,
            } => self.heading(ui, *level, inlines, slug),
            Block::Paragraph(inlines) => self.paragraph(ui, inlines, BODY_SIZE, self.palette.text),
            Block::Code { lang, text } => self.code_block(ui, lang, text),
            Block::Mermaid(source) => self.mermaid(ui, source),
            Block::List { start, items } => self.list(ui, *start, items),
            Block::Quote(inner) => self.quote(ui, inner),
            Block::Table {
                aligns,
                header,
                rows,
            } => self.table(ui, aligns, header, rows),
            Block::Details {
                summary,
                open,
                blocks,
            } => self.details(ui, summary, *open, blocks),
            Block::Rule => {
                ui.add_space(BODY_SIZE * 0.4);
                let width = ui.available_width();
                let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 1.0), Sense::hover());
                ui.painter().rect_filled(rect, 0.0, self.palette.border);
                ui.add_space(BODY_SIZE * 0.4);
            }
            Block::Html(html) => {
                ui.label(
                    RichText::new(html)
                        .monospace()
                        .size(BODY_SIZE * 0.85)
                        .color(self.palette.muted),
                );
            }
        }
    }

    fn details(&mut self, ui: &mut Ui, summary: &str, open: bool, blocks: &[Block]) {
        Frame::new()
            .fill(self.palette.code_bg)
            .stroke(Stroke::new(1.0, self.palette.border))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                CollapsingHeader::new(
                    RichText::new(summary)
                        .strong()
                        .size(BODY_SIZE)
                        .color(self.palette.heading),
                )
                .id_salt(details_salt(summary, blocks))
                .default_open(open)
                .show(ui, |ui| {
                    ui.add_space(BODY_SIZE * 0.35);
                    self.blocks(ui, blocks, BlockSpacing::Normal);
                });
            });
    }

    fn heading(&mut self, ui: &mut Ui, level: u8, inlines: &[Inline], slug: &str) {
        let scale = match level {
            1 => 2.0,
            2 => 1.55,
            3 => 1.28,
            4 => 1.1,
            5 => 1.0,
            _ => 0.92,
        };
        if level <= 2 {
            ui.add_space(BODY_SIZE * 0.4);
        }
        let base = Style {
            bold: true,
            ..Style::default()
        };
        let (job, links) = self.layout_job(inlines, BODY_SIZE * scale, base, self.palette.heading);
        let response = self.rich_label(ui, job, &links);

        if level <= 2 {
            ui.add_space(BODY_SIZE * 0.3);
            let width = ui.available_width();
            let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 1.0), Sense::hover());
            ui.painter().rect_filled(rect, 0.0, self.palette.border);
        }

        if self.scroll_to_anchor.as_deref() == Some(slug) {
            response.scroll_to_me(Some(Align::TOP));
            *self.scroll_to_anchor = None;
        }
    }

    fn paragraph(&mut self, ui: &mut Ui, inlines: &[Inline], size: f32, color: Color32) {
        // Images break a paragraph into text runs laid out above and below them.
        let mut run: Vec<Inline> = Vec::new();
        for inline in inlines {
            if let Inline::Image { url, alt } = inline {
                self.flush_run(ui, &mut run, size, color);
                self.image(ui, url, alt);
            } else {
                run.push(inline.clone());
            }
        }
        self.flush_run(ui, &mut run, size, color);
    }

    fn flush_run(&mut self, ui: &mut Ui, run: &mut Vec<Inline>, size: f32, color: Color32) {
        if run.is_empty() {
            return;
        }
        let (job, links) = self.layout_job(run, size, Style::default(), color);
        self.rich_label(ui, job, &links);
        run.clear();
    }

    fn image(&mut self, ui: &mut Ui, url: &str, alt: &str) {
        if url.starts_with("http://") || url.starts_with("https://") {
            let text = if alt.is_empty() { url } else { alt };
            let job = self.layout_job(
                &[Inline::Text {
                    text: format!("🖼 {text}"),
                    style: Style::default(),
                    link: Some(url.to_owned()),
                }],
                BODY_SIZE,
                Style::default(),
                self.palette.text,
            );
            self.rich_label(ui, job.0, &job.1);
            return;
        }
        let path = self.base_dir.join(percent_decode(url));
        let uri = format!("file://{}", path.display());
        let max_width = ui.available_width();
        ui.add(
            egui::Image::new(uri)
                .max_width(max_width)
                .corner_radius(CornerRadius::same(4)),
        )
        .on_hover_text(alt);
    }

    fn code_block(&mut self, ui: &mut Ui, lang: &str, text: &str) {
        let key = (text.as_ptr() as usize, self.dark);
        let job = self
            .cache
            .code_jobs
            .entry(key)
            .or_insert_with(|| Arc::new(code_job(text, lang, self.dark, self.palette)))
            .clone();

        Frame::new()
            .fill(self.palette.code_bg)
            .stroke(Stroke::new(1.0, self.palette.border))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::symmetric(14, 12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    if !lang.is_empty() {
                        ui.label(
                            RichText::new(lang)
                                .size(BODY_SIZE * 0.75)
                                .color(self.palette.muted),
                        );
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let copy = ui.add(
                            egui::Button::new(RichText::new("Copy").size(BODY_SIZE * 0.75))
                                .frame(false),
                        );
                        if copy.clicked() {
                            ui.ctx().copy_text(text.to_owned());
                        }
                    });
                });
                ui.add_space(6.0);
                // Not selectable: drag is reserved for horizontal pan (Copy is above).
                let scroll = drag_pan_x(ui, key, |ui| {
                    ui.add(Label::new((*job).clone()).selectable(false).extend());
                });
                paint_overflow_fades(ui, &scroll, self.palette.page_bg);
            });
    }

    /// Draws a rendered diagram, breaking out of the text column (up to `self.wide`) when it is
    /// wider than the column. Clicking opens it in the zoomable viewer.
    fn diagram(&mut self, ui: &mut Ui, texture: TextureHandle, size: Vec2) {
        const PAD: f32 = 12.0;
        let column = ui.available_width();
        let image_width = size.x.min(self.wide.span() - 2.0 * PAD).max(1.0);
        let image_size = size * (image_width / size.x);
        let (slot, _) =
            ui.allocate_exact_size(Vec2::new(column, image_size.y + 2.0 * PAD), Sense::hover());

        let frame_width = (image_width + 2.0 * PAD).max(column);
        let left = (slot.center().x - frame_width / 2.0)
            .min(self.wide.max - frame_width)
            .max(self.wide.min);
        let frame = Rect::from_min_size(
            pos2(left, slot.top()),
            Vec2::new(frame_width, slot.height()),
        );
        let response = ui.interact(frame, ui.id().with(texture.id()), Sense::click());

        let border = if response.hovered() {
            self.palette.link
        } else {
            self.palette.border
        };
        let painter = ui.painter();
        painter.rect(
            frame,
            CornerRadius::same(6),
            self.palette.code_bg,
            Stroke::new(1.0, border),
            StrokeKind::Inside,
        );
        painter.image(
            texture.id(),
            Rect::from_center_size(frame.center(), image_size),
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            Color32::WHITE,
        );

        if response.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::ZoomIn);
            let hint = egui::WidgetText::from(
                RichText::new("Click to zoom")
                    .size(BODY_SIZE * 0.75)
                    .color(self.palette.muted),
            )
            .into_galley(
                ui,
                Some(egui::TextWrapMode::Extend),
                f32::INFINITY,
                FontId::proportional(BODY_SIZE * 0.75),
            );
            let pos = frame.right_top() + Vec2::new(-hint.size().x - 10.0, 6.0);
            ui.painter().galley(pos, hint, self.palette.muted);
        }
        if response.clicked() {
            self.actions.push(Action::OpenDiagram { texture, size });
        }
    }

    fn mermaid(&mut self, ui: &mut Ui, source: &str) {
        match self.mermaid.get(source, self.dark) {
            Diagram::Pending => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new("Rendering diagram…").color(self.palette.muted));
                });
            }
            Diagram::Ready { texture, size } => {
                let texture = texture.clone();
                let size = *size;
                self.diagram(ui, texture, size);
            }
            Diagram::Failed(error) => {
                let error = error.clone();
                ui.label(
                    RichText::new(format!("Couldn't render Mermaid diagram: {error}"))
                        .color(Color32::from_rgb(0xe0, 0x6c, 0x75)),
                );
                ui.add_space(BODY_SIZE * 0.4);
                self.code_block(ui, "mermaid", source);
            }
        }
    }

    fn list(&mut self, ui: &mut Ui, start: Option<u64>, items: &[ListItem]) {
        let row_height = BODY_SIZE * LINE_SPACING;
        let marker_width = if start.is_some() {
            BODY_SIZE * 2.0
        } else {
            BODY_SIZE * 1.4
        };
        for (i, item) in items.iter().enumerate() {
            if i > 0 {
                ui.add_space(BODY_SIZE * 0.3);
            }
            ui.with_layout(Layout::left_to_right(Align::TOP), |ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                let (rect, _) =
                    ui.allocate_exact_size(Vec2::new(marker_width, row_height), Sense::hover());
                let painter = ui.painter();
                let anchor = rect.right_center() - Vec2::new(BODY_SIZE * 0.45, 0.0);
                match (item.checked, start) {
                    (Some(checked), _) => {
                        let box_rect = egui::Rect::from_center_size(
                            anchor - Vec2::new(BODY_SIZE * 0.1, 0.0),
                            Vec2::splat(BODY_SIZE * 0.8),
                        );
                        painter.rect_stroke(
                            box_rect,
                            CornerRadius::same(3),
                            Stroke::new(1.5, self.palette.muted),
                            egui::StrokeKind::Inside,
                        );
                        if checked {
                            let r = box_rect.shrink(BODY_SIZE * 0.18);
                            painter.line(
                                vec![
                                    r.left_center(),
                                    egui::pos2(r.center().x - r.width() * 0.1, r.bottom()),
                                    r.right_top(),
                                ],
                                Stroke::new(2.0, self.palette.link),
                            );
                        }
                    }
                    (None, Some(first)) => {
                        painter.text(
                            anchor + Vec2::new(BODY_SIZE * 0.35, 0.0),
                            egui::Align2::RIGHT_CENTER,
                            format!("{}.", first + i as u64),
                            FontId::proportional(BODY_SIZE),
                            self.palette.muted,
                        );
                    }
                    (None, None) => {
                        painter.circle_filled(anchor, BODY_SIZE * 0.17, self.palette.muted);
                    }
                }
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    self.blocks(ui, &item.blocks, BlockSpacing::Tight);
                });
            });
        }
    }

    fn quote(&mut self, ui: &mut Ui, inner: &[Block]) {
        let response = Frame::new()
            .inner_margin(Margin {
                left: 18,
                right: 0,
                top: 2,
                bottom: 2,
            })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                self.blocks(ui, inner, BlockSpacing::Normal);
            })
            .response;
        let rect = response.rect;
        let bar = egui::Rect::from_min_size(rect.min, Vec2::new(4.0, rect.height()));
        ui.painter()
            .rect_filled(bar, CornerRadius::same(2), self.palette.quote_bar);
    }

    fn table(
        &mut self,
        ui: &mut Ui,
        aligns: &[doc::Align],
        header: &[Vec<Inline>],
        rows: &[Vec<Vec<Inline>>],
    ) {
        let columns = header
            .len()
            .max(rows.iter().map(Vec::len).max().unwrap_or(0));
        if columns == 0 {
            return;
        }
        const GAP: f32 = 20.0;
        const MIN_COL: f32 = 120.0;
        let size = BODY_SIZE * 0.92;
        let header_style = Style {
            bold: true,
            ..Style::default()
        };

        let mut jobs: Vec<Vec<(LayoutJob, Vec<(Range<usize>, String)>)>> =
            Vec::with_capacity(rows.len() + 1);
        jobs.push(
            header
                .iter()
                .map(|cell| self.layout_job(cell, size, header_style, self.palette.heading))
                .collect(),
        );
        for row in rows {
            jobs.push(
                row.iter()
                    .map(|cell| self.layout_job(cell, size, Style::default(), self.palette.text))
                    .collect(),
            );
        }

        // Size columns like an HTML auto-layout table: natural width when everything fits,
        // otherwise shrink each column in proportion to how much it can give up.
        let mut natural = vec![0.0f32; columns];
        ui.fonts_mut(|fonts| {
            for row in &jobs {
                for (c, (job, _)) in row.iter().enumerate() {
                    let width = fonts.layout_job(job.clone()).size().x.ceil() + 1.0;
                    natural[c] = natural[c].max(width);
                }
            }
        });
        let minimum: Vec<f32> = natural.iter().map(|w| w.min(MIN_COL)).collect();
        let frame_margin = Margin::symmetric(12, 8);
        let natural_total: f32 = natural.iter().sum();
        let chrome = frame_margin.sum().x + GAP * (columns.saturating_sub(1)) as f32;

        // Like diagrams, wide tables break out of the text column (up to `self.wide`).
        let column = ui.available_width();
        let frame_width = (natural_total + chrome).min(self.wide.span()).max(column);
        let available = frame_width - chrome;
        let origin = ui.cursor().min;
        let left = if frame_width > column {
            (origin.x + (column - frame_width) / 2.0)
                .min(self.wide.max - frame_width)
                .max(self.wide.min)
        } else {
            origin.x
        };
        let minimum_total: f32 = minimum.iter().sum();
        let widths: Vec<f32> = if natural_total <= available {
            natural
        } else if available <= minimum_total {
            minimum
        } else {
            let t = (available - minimum_total) / (natural_total - minimum_total);
            natural
                .iter()
                .zip(&minimum)
                .map(|(n, m)| (m + (n - m) * t).floor())
                .collect()
        };

        let stripe = self.palette.inline_code_bg.gamma_multiply(0.5);
        let id = ui.next_auto_id();
        let viewport_clip = ui.clip_rect();
        let mut slot = ui.new_child(UiBuilder::new().id_salt(id).max_rect(Rect::from_min_size(
            pos2(left, origin.y),
            Vec2::new(frame_width, f32::INFINITY),
        )));
        slot.shrink_clip_rect(viewport_clip);
        Frame::new()
            .stroke(Stroke::new(1.0, self.palette.border))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(frame_margin)
            .show(&mut slot, |ui| {
                ui.shrink_clip_rect(viewport_clip);
                let scroll = drag_pan_x(ui, id, |ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(GAP, 0.0);
                    for (r, row) in jobs.into_iter().enumerate() {
                        let background = ui.painter().add(egui::Shape::Noop);
                        let row_rect = ui
                            .horizontal_top(|ui| {
                                for (c, (job, links)) in row.into_iter().enumerate() {
                                    let width = widths[c];
                                    let align = match aligns.get(c) {
                                        Some(doc::Align::Center) => Align::Center,
                                        Some(doc::Align::Right) => Align::Max,
                                        _ => Align::Min,
                                    };
                                    ui.allocate_ui_with_layout(
                                        Vec2::new(width, 0.0),
                                        Layout::top_down(align),
                                        |ui| {
                                            ui.set_width(width);
                                            ui.add_space(6.0);
                                            self.rich_label_ex(ui, job, &links, false);
                                            ui.add_space(6.0);
                                        },
                                    );
                                }
                            })
                            .response
                            .rect;
                        let band = row_rect.expand2(Vec2::new(8.0, 0.0));
                        if r == 0 {
                            ui.painter().hline(
                                band.x_range(),
                                band.bottom(),
                                Stroke::new(1.0, self.palette.border),
                            );
                        } else if r % 2 == 0 {
                            ui.painter().set(
                                background,
                                egui::Shape::rect_filled(band, CornerRadius::same(3), stripe),
                            );
                        }
                    }
                });
                paint_overflow_fades(ui, &scroll, self.palette.page_bg);
            });
        ui.allocate_exact_size(Vec2::new(column, slot.min_rect().height()), Sense::hover());
    }

    /// Builds a single layout job for a run of inlines, returning the character ranges of links
    /// so clicks can be hit-tested against the laid-out galley.
    fn layout_job(
        &self,
        inlines: &[Inline],
        size: f32,
        base: Style,
        color: Color32,
    ) -> (LayoutJob, Vec<(Range<usize>, String)>) {
        let mut job = LayoutJob::default();
        let mut links = Vec::new();
        let mut chars = 0usize;
        for inline in inlines {
            let (text, style, link) = match inline {
                Inline::Text { text, style, link } => (text.as_str(), *style, link.as_ref()),
                Inline::LineBreak => ("\n", Style::default(), None),
                Inline::Image { alt, .. } => (alt.as_str(), Style::default(), None),
            };
            let style = Style {
                bold: style.bold || base.bold,
                italic: style.italic || base.italic,
                strike: style.strike || base.strike,
                code: style.code || base.code,
            };
            let format = self.text_format(style, link.is_some(), size, color);
            job.append(text, 0.0, format);
            let len = text.chars().count();
            if let Some(url) = link {
                links.push((chars..chars + len, url.clone()));
            }
            chars += len;
        }
        (job, links)
    }

    fn text_format(&self, style: Style, is_link: bool, size: f32, color: Color32) -> TextFormat {
        let mut format = TextFormat {
            font_id: FontId::proportional(size),
            color,
            line_height: Some((size * LINE_SPACING).round()),
            ..TextFormat::default()
        };
        if style.code {
            format.font_id = FontId::monospace(size * 0.88);
            format.background = self.palette.inline_code_bg;
            format.color = self.palette.code_text;
        } else {
            let family = match (style.bold, style.italic) {
                (true, true) => Some(fonts::BOLD_ITALIC),
                (true, false) => Some(fonts::BOLD),
                (false, true) => Some(fonts::ITALIC),
                (false, false) => None,
            };
            if let Some(family) = family {
                format.font_id = FontId::new(size, FontFamily::Name(family.into()));
            }
            if style.bold && self.caps.bold_via_weight_axis {
                format.coords = VariationCoords::new([(b"wght", 700.0)]);
            }
            format.italics = style.italic && self.caps.synthetic_italic;
        }
        if style.strike {
            format.strikethrough = Stroke::new(1.0, format.color);
        }
        if is_link {
            format.color = self.palette.link;
            format.underline = Stroke::new(1.0, self.palette.link.gamma_multiply(0.5));
        }
        format
    }

    /// A label whose link ranges are clickable. When `selectable` is false, drag is free for
    /// parent horizontal pan (used inside wide tables/code).
    fn rich_label(
        &mut self,
        ui: &mut Ui,
        job: LayoutJob,
        links: &[(Range<usize>, String)],
    ) -> egui::Response {
        self.rich_label_ex(ui, job, links, true)
    }

    fn rich_label_ex(
        &mut self,
        ui: &mut Ui,
        job: LayoutJob,
        links: &[(Range<usize>, String)],
        selectable: bool,
    ) -> egui::Response {
        let (pos, galley, mut response) = Label::new(job).selectable(selectable).layout_in_ui(ui);

        if !links.is_empty()
            && let Some(hover) = response.hover_pos()
        {
            let cursor = galley.cursor_from_pos(hover - pos);
            let boundary_x = galley.pos_from_cursor(cursor).min.x + pos.x;
            let index = if hover.x >= boundary_x {
                cursor.index.0
            } else {
                cursor.index.0.saturating_sub(1)
            };
            if let Some((_, url)) = links.iter().find(|(range, _)| range.contains(&index)) {
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                if response.clicked() {
                    self.actions.push(Action::OpenLink(url.clone()));
                }
                response = response.on_hover_text_at_pointer(url);
            }
        }

        if selectable {
            LabelSelectionState::label_text_selection(
                ui,
                &response,
                pos,
                galley,
                self.palette.text,
                Stroke::NONE,
            );
        } else if ui.is_rect_visible(response.rect) {
            // layout_in_ui does not paint; selection path did that before.
            ui.painter()
                .add(egui::epaint::TextShape::new(pos, galley, self.palette.text));
        }
        response
    }
}

/// Horizontal scroll area that pans by click-drag (no scrollbar).
fn drag_pan_x<R>(
    ui: &mut Ui,
    id_salt: impl egui::AsIdSalt,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> ScrollAreaOutput<R> {
    ScrollArea::horizontal()
        .id_salt(id_salt)
        .auto_shrink([true, true])
        .scroll_bar_visibility(ScrollBarVisibility::AlwaysHidden)
        .scroll_source(ScrollSource {
            scroll_bar: false,
            drag: DragScroll::Always,
            mouse_wheel: true,
        })
        .on_hover_cursor(CursorIcon::Grab)
        .on_drag_cursor(CursorIcon::Grabbing)
        .show(ui, add_contents)
}

fn paint_overflow_fades<R>(ui: &Ui, scroll: &ScrollAreaOutput<R>, page_bg: Color32) {
    let view = Rect::from_min_size(
        scroll.inner_rect.min,
        Vec2::new(scroll.inner_rect.width(), scroll.content_size.y),
    )
    .intersect(ui.clip_rect());
    if view.height() <= 1.0 {
        return;
    }
    let hidden_left = scroll.state.offset.x;
    let hidden_right = scroll.content_size.x - scroll.inner_rect.width() - hidden_left;
    for (hidden, toward_right) in [(hidden_left, false), (hidden_right, true)] {
        if hidden > 0.5 {
            let fade = OVERFLOW_FADE.min(view.width() / 3.0);
            let rect = if toward_right {
                Rect::from_x_y_ranges(view.right() - fade..=view.right(), view.y_range())
            } else {
                Rect::from_x_y_ranges(view.left()..=view.left() + fade, view.y_range())
            };
            edge_fade(ui.painter(), rect, page_bg, toward_right);
        }
    }
}

#[derive(Clone, Copy)]
enum BlockSpacing {
    Normal,
    Tight,
}

fn code_job(text: &str, lang: &str, dark: bool, palette: &Palette) -> LayoutJob {
    let font = FontId::monospace(BODY_SIZE * 0.86);
    let mut job = LayoutJob::default();
    let line_height = Some((BODY_SIZE * 0.86 * 1.45).round());
    match highlight::highlight(text, lang, dark) {
        Some(runs) => {
            for (run, color) in runs {
                job.append(
                    &run,
                    0.0,
                    TextFormat {
                        font_id: font.clone(),
                        color,
                        line_height,
                        ..TextFormat::default()
                    },
                );
            }
        }
        None => job.append(
            text,
            0.0,
            TextFormat {
                font_id: font,
                color: palette.text,
                line_height,
                ..TextFormat::default()
            },
        ),
    }
    job.wrap.max_width = f32::INFINITY;
    job
}

fn details_salt(summary: &str, blocks: &[Block]) -> u64 {
    let mut hasher = DefaultHasher::new();
    summary.hash(&mut hasher);
    blocks.len().hash(&mut hasher);
    for block in blocks {
        std::mem::discriminant(block).hash(&mut hasher);
        match block {
            Block::Code { lang, text } => {
                lang.hash(&mut hasher);
                text.hash(&mut hasher);
            }
            Block::Mermaid(text) => text.hash(&mut hasher),
            Block::Paragraph(inlines) | Block::Heading { inlines, .. } => {
                for inline in inlines {
                    if let Inline::Text { text, .. } = inline {
                        text.hash(&mut hasher);
                    }
                }
            }
            Block::Html(html) => html.hash(&mut hasher),
            Block::Details {
                summary,
                blocks: inner,
                ..
            } => {
                summary.hash(&mut hasher);
                details_salt(summary, inner).hash(&mut hasher);
            }
            _ => {}
        }
    }
    hasher.finish()
}

/// Paints a horizontal gradient from transparent to `color`, opaque at the right edge when
/// `toward_right`, otherwise at the left.
fn edge_fade(painter: &egui::Painter, rect: Rect, color: Color32, toward_right: bool) {
    let (left, right) = if toward_right {
        (Color32::TRANSPARENT, color)
    } else {
        (color, Color32::TRANSPARENT)
    };
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.left_top(), left);
    mesh.colored_vertex(rect.right_top(), right);
    mesh.colored_vertex(rect.right_bottom(), right);
    mesh.colored_vertex(rect.left_bottom(), left);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(mesh);
}

pub fn percent_decode(input: &str) -> String {
    let hex = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex(bytes[i + 1]), hex(bytes[i + 2]))
        {
            out.push(hi << 4 | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}
