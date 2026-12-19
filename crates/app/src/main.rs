//! Dateisortierer – Programmstart.
//!
//! Ohne Argumente startet die grafische Oberfläche (N8).
//! Die Kommandozeile (N7) folgt später als Nebenfunktion.

// Unter Windows kein schwarzes Konsolenfenster beim Doppelklick.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod oberflaeche;

fn main() -> eframe::Result<()> {
    let optionen = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("Dateisortierer")
            .with_inner_size([1100.0, 720.0])
            .with_min_inner_size([700.0, 450.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Dateisortierer",
        optionen,
        Box::new(|cc| Ok(Box::new(oberflaeche::App::new(cc)))),
    )
}
