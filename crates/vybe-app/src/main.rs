//! vybe3d: a modern rebuild of Bryce 3D. Currently a scene builder: Bryce's primitives, the CD's
//! models and terrain maps (or your own OBJ/DXF/TIFF files), placed under any of Bryce's skies in
//! a live GPU viewport.

mod app;
mod appearance;
mod cli;
mod disc;
mod document;
mod export;
mod gpu;
mod library;
mod progress;
mod recovery;
mod render;
mod renderer;
mod settings;
mod task;
mod textures;
mod thumbs;
mod ui;
mod viewport;

use eframe::egui;

fn main() -> eframe::Result {
    if let Some(code) = cli::run() {
        std::process::exit(code);
    }
    let settings = settings::settings_path()
        .map(|p| settings::Settings::load(&p))
        .unwrap_or_default();
    let mut options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("vybe3d")
            .with_inner_size([1500.0, 900.0])
            .with_min_inner_size([900.0, 560.0])
            .with_drag_and_drop(true),
        renderer: eframe::Renderer::Wgpu,
        ..Default::default()
    };
    if let Some(card) = settings.viewport_gpu.clone() {
        gpu::prefer(&mut options, card);
    }
    eframe::run_native(
        "vybe3d",
        options,
        Box::new(|cc| Ok(Box::new(app::App::new(cc, settings)))),
    )
}
