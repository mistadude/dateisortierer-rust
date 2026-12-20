//! Wo liegt die Datenbank? (Wunsch Auftraggeber 20.12.2026)
//!
//! - System (Standard): im Datenordner des Benutzers
//!   (Windows %APPDATA%\Dateisortierer, Linux ~/.local/share/dateisortierer)
//! - Programmordner: neben der Programmdatei, z. B. für den Betrieb vom
//!   USB-Stick an mehreren Computern.
//!
//! Erkennung ohne weitere Einstellungsdatei: Liegt neben der Programmdatei
//! eine Datenbank, wird diese verwendet.

use std::fs;
use std::path::{Path, PathBuf};

pub const DATEINAME: &str = "dateisortierer.db";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DbOrt {
    System,
    Programmordner,
}

pub fn pfad_fuer(ort: DbOrt) -> Option<PathBuf> {
    match ort {
        DbOrt::System => plattform::datenordner().map(|d| d.join(DATEINAME)),
        DbOrt::Programmordner => plattform::programmordner().map(|d| d.join(DATEINAME)),
    }
}

/// Aktuell verwendeter Ort und Pfad der Datenbank.
pub fn aktuell() -> Option<(DbOrt, PathBuf)> {
    if let Some(p) = pfad_fuer(DbOrt::Programmordner) {
        if p.exists() {
            return Some((DbOrt::Programmordner, p));
        }
    }
    pfad_fuer(DbOrt::System).map(|p| (DbOrt::System, p))
}

fn nebendateien(p: &Path) -> [PathBuf; 2] {
    let s = p.as_os_str().to_owned();
    let mut wal = s.clone();
    wal.push("-wal");
    let mut shm = s;
    shm.push("-shm");
    [PathBuf::from(wal), PathBuf::from(shm)]
}

/// Datenbank an einen anderen Ort umziehen.
/// `mitnehmen`: bisherige Daten (Suchergebnisse, Journal) mitnehmen.
/// Ohne Mitnehmen wird die alte Datei nicht gelöscht, sondern umbenannt.
pub fn umziehen(von: &Path, ziel_ort: DbOrt, mitnehmen: bool) -> Result<PathBuf, String> {
    let ziel = pfad_fuer(ziel_ort).ok_or("Zielordner nicht gefunden")?;
    if ziel == von {
        return Ok(ziel);
    }
    let ordner = ziel.parent().ok_or("Zielordner nicht gefunden")?;
    fs::create_dir_all(ordner).map_err(|e| format!("Ordner kann nicht angelegt werden: {e}"))?;
    // Schreibrecht prüfen (z. B. schreibgeschützter USB-Stick)
    let probe = ordner.join(".dateisortierer_schreibtest");
    fs::write(&probe, b"x").map_err(|e| format!("In {} kann nicht geschrieben werden: {e}", ordner.display()))?;
    let _ = fs::remove_file(&probe);
    if ziel.exists() {
        return Err(format!("Am Zielort liegt bereits eine Datenbank: {}", ziel.display()));
    }

    if mitnehmen && von.exists() {
        {
            let db = datenbank::Datenbank::oeffnen(von).map_err(|e| e.to_string())?;
            db.zusammenfuehren().map_err(|e| e.to_string())?;
        }
        fs::copy(von, &ziel).map_err(|e| format!("Kopieren fehlgeschlagen: {e}"))?;
        // Kopie prüfen: muss sich öffnen lassen
        datenbank::Datenbank::oeffnen(&ziel).map_err(|e| {
            let _ = fs::remove_file(&ziel);
            format!("Kopie der Datenbank ist fehlerhaft: {e}")
        })?;
        let _ = fs::remove_file(von);
        for n in nebendateien(von) {
            let _ = fs::remove_file(n);
        }
    } else {
        datenbank::Datenbank::oeffnen(&ziel).map_err(|e| e.to_string())?;
        if von.exists() && ziel_ort == DbOrt::System {
            // Die Datenbank im Programmordner würde sonst weiter erkannt.
            let alt =
                von.with_file_name(format!("dateisortierer_alt_{}.db", chrono::Local::now().format("%Y-%m-%d_%H%M%S")));
            fs::rename(von, &alt).map_err(|e| format!("Alte Datenbank kann nicht umbenannt werden: {e}"))?;
            for n in nebendateien(von) {
                let _ = fs::remove_file(n);
            }
        }
    }
    Ok(ziel)
}
