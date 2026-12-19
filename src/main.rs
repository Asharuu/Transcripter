#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui;

use transcripter::core::startup_manager::{
    create_shortcut, register_app_user_model_id_registry, set_process_app_user_model_id,
};
use transcripter::ui::app::TranscripterApp;
use transcripter::ui::theme::load_egui_icon;

fn main() -> eframe::Result<()> {
    set_process_app_user_model_id();

    let args: Vec<String> = std::env::args().collect();

    // CLI support matching original Launcher.cs `--install-shortcuts`
    if args.iter().any(|a| a == "--install-shortcuts") {
        let _ = register_app_user_model_id_registry();
        let _ = create_shortcut(false);
        let _ = create_shortcut(true);
        return Ok(());
    }

    let start_minimized = args
        .iter()
        .any(|a| a == "--startup" || a == "--minimized");

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Transcripter — Real-time Desktop Transcription")
        .with_inner_size([1120.0, 720.0])
        .with_min_inner_size([840.0, 540.0]);

    if let Some(icon) = load_egui_icon() {
        viewport = viewport.with_icon(std::sync::Arc::new(icon));
    }

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        "Transcripter",
        options,
        Box::new(move |cc| Ok(Box::new(TranscripterApp::new(cc, start_minimized)))),
    )
}
