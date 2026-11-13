mod app;
mod doc;
mod fonts;
mod highlight;
mod mermaid;
mod render;
mod tree;
mod viewer;

use std::path::PathBuf;

fn main() -> eframe::Result {
    highlight::warm_up();
    let initial = std::env::args_os().nth(1).map(PathBuf::from);

    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/folio.png"))
        .expect("bundled icon is a valid PNG");
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_icon(icon)
            .with_title("Folio")
            .with_app_id("folio")
            .with_inner_size([1280.0, 860.0])
            .with_min_inner_size([520.0, 360.0])
            .with_drag_and_drop(true),
        ..Default::default()
    };

    eframe::run_native(
        "Folio",
        options,
        Box::new(move |cc| Ok(Box::new(app::FolioApp::new(cc, initial)))),
    )
}
