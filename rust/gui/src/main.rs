//! Point d'entrée de la GUI MkvToolNix.

use mkvtoolnix_gui::MkvToolNixApp;

fn main() -> eframe::Result<()> {
    // Forcer le backend OpenGL (glow) pour compatibilité Windows.
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([800.0, 600.0])
            .with_min_inner_size([640.0, 480.0]),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };

    eframe::run_native(
        "MkvToolNix GUI",
        options,
        Box::new(|cc| Ok(Box::new(MkvToolNixApp::new(cc)))),
    )
}
