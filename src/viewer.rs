//! Full-window overlay for inspecting a diagram: wheel/pinch to zoom around the pointer, drag to
//! pan, double-click to toggle between fit and actual size.

use egui::{
    Align2, Color32, CornerRadius, CursorIcon, FontId, Id, Key, Order, Rect, Sense, Stroke,
    TextureHandle, Ui, Vec2, pos2,
};

use crate::render::Palette;

const MIN_ZOOM: f32 = 0.1;
const MAX_ZOOM: f32 = 6.0;
const MARGIN: f32 = 32.0;
const BUTTON_STEP: f32 = 1.25;

pub struct DiagramViewer {
    texture: TextureHandle,
    /// Logical size of the diagram at zoom 1.0.
    size: Vec2,
    /// `None` means "fit to window", recomputed every frame so resizing keeps it fitted.
    zoom: Option<f32>,
    /// Offset of the image center from the viewport center.
    offset: Vec2,
}

impl DiagramViewer {
    pub fn new(texture: TextureHandle, size: Vec2) -> Self {
        Self {
            texture,
            size,
            zoom: None,
            offset: Vec2::ZERO,
        }
    }

    /// Draws the overlay. Returns `false` once the user closes it.
    pub fn show(&mut self, ctx: &egui::Context, palette: &Palette) -> bool {
        let mut open = true;
        let viewport = ctx.content_rect();
        egui::Area::new(Id::new("diagram-viewer"))
            .order(Order::Foreground)
            .fixed_pos(viewport.min)
            .show(ctx, |ui| {
                ui.set_min_size(viewport.size());
                open = self.contents(ui, viewport, palette);
            });
        open
    }

    fn fit_zoom(&self, viewport: Rect) -> f32 {
        let available = viewport.size() - Vec2::splat(2.0 * MARGIN);
        (available.x / self.size.x)
            .min(available.y / self.size.y)
            .clamp(MIN_ZOOM, MAX_ZOOM)
    }

    /// Zooms to `new_zoom` keeping the diagram point under `anchor` fixed on screen.
    fn zoom_around(&mut self, viewport: Rect, new_zoom: f32, anchor: egui::Pos2) {
        let old_zoom = self.zoom.unwrap_or_else(|| self.fit_zoom(viewport));
        let new_zoom = new_zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        let image_center = viewport.center() + self.offset;
        let diagram_point = (anchor - image_center) / old_zoom;
        self.offset = anchor - viewport.center() - diagram_point * new_zoom;
        self.zoom = Some(new_zoom);
    }

    fn contents(&mut self, ui: &mut Ui, viewport: Rect, palette: &Palette) -> bool {
        let response = ui.interact(viewport, ui.id().with("canvas"), Sense::click_and_drag());
        let zoom = self.zoom.unwrap_or_else(|| self.fit_zoom(viewport));

        if response.hovered() {
            let (scroll, pinch) = ui.input(|i| (i.smooth_scroll_delta, i.zoom_delta()));
            let factor = pinch * (scroll.y * 0.0025).exp();
            if factor != 1.0
                && let Some(pointer) = response.hover_pos()
            {
                self.zoom_around(viewport, zoom * factor, pointer);
            }
        }
        if response.dragged() {
            self.offset += response.drag_delta();
        }
        if response.double_clicked()
            && let Some(pointer) = response.interact_pointer_pos()
        {
            if self.zoom.is_some_and(|z| (z - 1.0).abs() < 0.01) {
                self.zoom = None;
                self.offset = Vec2::ZERO;
            } else {
                self.zoom_around(viewport, 1.0, pointer);
            }
        }

        let mut open = !ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape));
        let center = viewport.center();
        ui.input_mut(|i| {
            if i.consume_key(egui::Modifiers::NONE, Key::Plus)
                || i.consume_key(egui::Modifiers::NONE, Key::Equals)
            {
                self.zoom_around(viewport, zoom * BUTTON_STEP, center);
            }
            if i.consume_key(egui::Modifiers::NONE, Key::Minus) {
                self.zoom_around(viewport, zoom / BUTTON_STEP, center);
            }
            if i.consume_key(egui::Modifiers::NONE, Key::Num0) {
                self.zoom = None;
                self.offset = Vec2::ZERO;
            }
            if i.consume_key(egui::Modifiers::NONE, Key::Num1) {
                self.zoom_around(viewport, 1.0, center);
            }
        });

        let zoom = self.zoom.unwrap_or_else(|| self.fit_zoom(viewport));
        if self.zoom.is_none() {
            self.offset = Vec2::ZERO;
        }

        let painter = ui.painter_at(viewport);
        painter.rect_filled(viewport, 0.0, palette.code_bg);
        painter.image(
            self.texture.id(),
            Rect::from_center_size(center + self.offset, self.size * zoom),
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            Color32::WHITE,
        );

        if response.dragged() {
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        } else if response.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::Grab);
        }

        // Controls, top-right.
        let controls = Rect::from_min_size(
            pos2(viewport.right() - 300.0, viewport.top() + 12.0),
            Vec2::new(288.0, 32.0),
        );
        let mut controls_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(controls)
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
        );
        egui::Frame::new()
            .fill(palette.inline_code_bg)
            .stroke(Stroke::new(1.0, palette.border))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(egui::Margin::symmetric(6, 2))
            .show(&mut controls_ui, |ui| {
                ui.horizontal(|ui| {
                    if ui
                        .button("Fit")
                        .on_hover_text("Fit to window (0)")
                        .clicked()
                    {
                        self.zoom = None;
                        self.offset = Vec2::ZERO;
                    }
                    if ui.button("−").on_hover_text("Zoom out (-)").clicked() {
                        self.zoom_around(viewport, zoom / BUTTON_STEP, center);
                    }
                    if ui
                        .add(egui::Button::new(format!("{:.0}%", zoom * 100.0)).frame(false))
                        .on_hover_text("Actual size (1)")
                        .clicked()
                    {
                        self.zoom_around(viewport, 1.0, center);
                    }
                    if ui.button("+").on_hover_text("Zoom in (+)").clicked() {
                        self.zoom_around(viewport, zoom * BUTTON_STEP, center);
                    }
                    ui.separator();
                    if ui.button("✕").on_hover_text("Close (Esc)").clicked() {
                        open = false;
                    }
                });
            });

        painter.text(
            pos2(viewport.center().x, viewport.bottom() - 14.0),
            Align2::CENTER_BOTTOM,
            "Scroll to zoom · drag to pan · double-click for actual size · Esc to close",
            FontId::proportional(12.0),
            palette.muted,
        );
        open
    }
}
