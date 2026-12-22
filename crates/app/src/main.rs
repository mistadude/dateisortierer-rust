//! Dateisortierer – Programmstart.
//!
//! Ohne Argumente startet die grafische Oberfläche (N8).
//! Intern startet sich das Programm selbst als Hilfsprozess, um PDF-Text
//! geschützt und mit Zeitlimit zu lesen (KI, F27).

// Unter Windows kein schwarzes Konsolenfenster beim Doppelklick.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod oberflaeche;

fn main() -> eframe::Result<()> {
    let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    if args.len() == 3 && args[1] == ki::text::PDF_ARGUMENT {
        std::process::exit(ki::text::hilfsprozess(std::path::Path::new(&args[2])));
    }
    if args.len() == 3 && args[1] == ki::text::PDF_BILD_ARGUMENT {
        std::process::exit(ki::text::hilfsprozess_bild(std::path::Path::new(&args[2])));
    }
    if args.len() == 4 && args[1] == kern::heic::ARGUMENT {
        let max = args[3].to_str().and_then(|s| s.parse().ok()).unwrap_or(u32::MAX);
        std::process::exit(kern::heic::hilfsprozess(std::path::Path::new(&args[2]), max));
    }
    if let Some(code) = ki::sprache::hilfsprozess_argumente(&args) {
        std::process::exit(code);
    }
    if let Ok(exe) = std::env::current_exe() {
        ki::text::hilfsprogramm_setzen(exe.clone());
        ki::sprache::hilfsprogramm_setzen(exe.clone());
        kern::heic::hilfsprogramm_setzen(exe);
    }
    // Abstürze ins Protokoll schreiben (0.8)
    plattform::protokoll::absturz_melden(env!("CARGO_PKG_VERSION"));
    plattform::protokoll::info(&format!(
        "Start: Version {}, {} {}",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH
    ));
    let optionen = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("Dateisortierer")
            .with_inner_size([1100.0, 720.0])
            .with_min_inner_size([700.0, 450.0]),
        ..Default::default()
    };
    eframe::run_native("Dateisortierer", optionen, Box::new(|cc| Ok(Box::new(oberflaeche::App::new(cc)))))
}
