//! Protokolldatei und Absturzbericht (Version 0.8).
//!
//! Das Programm läuft unter Windows ohne Konsolenfenster – Fehler und
//! Abstürze wären sonst unsichtbar. Alles Wichtige wird deshalb in
//! `protokoll.txt` im Datenordner geschrieben (höchstens etwa 2 MB, danach
//! wird die alte Datei zu `protokoll.alt.txt`). Ein Absturz hinterlässt
//! zusätzlich `absturz.txt`; beim nächsten Start weist das Programm darauf hin.

use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

const MAX_GROESSE: u64 = 2 * 1024 * 1024;

static SPERRE: Mutex<()> = Mutex::new(());

/// Pfad der Protokolldatei.
pub fn datei() -> Option<PathBuf> {
    crate::datenordner().map(|d| d.join("protokoll.txt"))
}

/// Pfad des Absturzberichts (nur vorhanden nach einem Absturz).
pub fn absturz_datei() -> Option<PathBuf> {
    crate::datenordner().map(|d| d.join("absturz.txt"))
}

fn zeit() -> String {
    // ohne zusätzliche Abhängigkeit: Sekunden seit 1970 in UTC lesbar machen
    let s = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let (tage, rest) = (s / 86_400, s % 86_400);
    let (h, m, sek) = (rest / 3600, rest % 3600 / 60, rest % 60);
    // Kalenderdatum aus Tagen seit 1970 (Algorithmus von H. Hinnant)
    let z = tage as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let tag = doy - (153 * mp + 2) / 5 + 1;
    let monat = if mp < 10 { mp + 3 } else { mp - 9 };
    let jahr = yoe + era * 400 + i64::from(monat <= 2);
    format!("{jahr:04}-{monat:02}-{tag:02} {h:02}:{m:02}:{sek:02} UTC")
}

/// Eine Zeile ins Protokoll schreiben. Fehler beim Schreiben werden
/// ignoriert – das Protokoll darf nie selbst zum Problem werden.
pub fn schreiben(art: &str, text: &str) {
    let Some(p) = datei() else { return };
    let _g = SPERRE.lock();
    if let Some(o) = p.parent() {
        let _ = std::fs::create_dir_all(o);
    }
    if std::fs::metadata(&p).map(|m| m.len() > MAX_GROESSE).unwrap_or(false) {
        let _ = std::fs::rename(&p, p.with_file_name("protokoll.alt.txt"));
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&p) {
        let _ = writeln!(f, "{} [{art}] {}", zeit(), text.replace('\n', "\n    "));
    }
}

pub fn info(text: &str) {
    schreiben("INFO", text);
}

pub fn fehler(text: &str) {
    schreiben("FEHLER", text);
}

/// Absturzbericht anmelden: schreibt bei einem Absturz (panic) Ursache und
/// Ort ins Protokoll und legt `absturz.txt` an.
pub fn absturz_melden(version: &str) {
    let version = version.to_string();
    let vorher = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let ort = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_default();
        let grund = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "unbekannt".into());
        let faden = std::thread::current().name().unwrap_or("ohne Namen").to_string();
        let bericht = format!(
            "Version {version}, {} {}\nThread: {faden}\nOrt: {ort}\nGrund: {grund}\n\n{}",
            std::env::consts::OS,
            std::env::consts::ARCH,
            std::backtrace::Backtrace::force_capture()
        );
        fehler(&format!("ABSTURZ: {bericht}"));
        if let Some(p) = absturz_datei() {
            let _ = std::fs::write(p, format!("{}\n{bericht}", zeit()));
        }
        vorher(info);
    }));
}

/// Datei oder Ordner mit dem Standardprogramm des Systems öffnen.
pub fn oeffnen(pfad: &std::path::Path) -> std::io::Result<()> {
    #[cfg(windows)]
    let mut cmd = std::process::Command::new("explorer");
    #[cfg(not(windows))]
    let mut cmd = std::process::Command::new("xdg-open");
    cmd.arg(pfad)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    cmd.spawn().map(|_| ())
}

#[cfg(test)]
mod tests {
    #[test]
    fn zeit_ist_lesbar() {
        let z = super::zeit();
        assert_eq!(z.len(), 23, "{z}");
        assert!(z.starts_with("20"));
    }
}
