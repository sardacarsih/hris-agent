#![windows_subsystem = "windows"]
mod config;
mod db;
mod engine;
mod http;
mod metrics;
mod model;
mod realtime;
mod scheduler;
mod service;
mod state;
#[cfg(test)]
mod tests;
mod ui;

fn main() -> eframe::Result<()> {
    if std::env::args().nth(1).as_deref() == Some("--service") {
        // Started by the Service Control Manager; there is no window or console.
        let _ = service::run();
        return Ok(());
    }
    let mut viewport = eframe::egui::ViewportBuilder::default()
        .with_inner_size([1140., 740.])
        .with_min_inner_size([965., 640.]);
    if let Ok(icon) = eframe::icon_data::from_png_bytes(include_bytes!("../power.png")) {
        viewport = viewport.with_icon(icon)
    }
    eframe::run_native(
        "HRIS Trigger",
        eframe::NativeOptions {
            viewport,
            ..Default::default()
        },
        Box::new(|cc| Ok(Box::new(ui::App::new(&cc.egui_ctx)))),
    )
}
