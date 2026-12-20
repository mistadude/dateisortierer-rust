//! Betriebssystem-Besonderheiten an EINER Stelle (Architektur L5, Abschnitt 7).
//!
//! Stand M1: Datenordner des Programms, Standard-Ausschlüsse,
//! Erkennung von Cloud-Platzhaltern (Windows), Pfadvergleiche.
//! Laufwerkskennung, Datei-IDs usw. folgen in späteren Meilensteinen.

use std::fs::Metadata;
use std::path::{Path, PathBuf};

pub mod laufwerk;
pub use laufwerk::{geraet, laufwerk_von, LaufwerkInfo};

/// Liegen zwei Pfade auf demselben Laufwerk (Umbenennen statt Kopieren)?
/// `b` darf noch nicht existieren – dann zählt der nächste vorhandene Ordner darüber.
pub fn gleiches_laufwerk(a: &Path, b: &Path) -> std::io::Result<bool> {
    let ma = std::fs::metadata(a)?;
    let mut basis = b;
    let mb = loop {
        match std::fs::metadata(basis) {
            Ok(m) => break m,
            Err(_) => match basis.parent() {
                Some(p) => basis = p,
                None => return Ok(false),
            },
        }
    };
    #[cfg(unix)]
    {
        Ok(geraet(&ma) == geraet(&mb))
    }
    #[cfg(windows)]
    {
        Ok(laufwerk_von(a, &ma)?.kennung == laufwerk_von(basis, &mb)?.kennung)
    }
}

/// Pfad verlustfrei als Bytes speichern (für die Datenbank).
/// Linux: Rohbytes; Windows: UTF-16 (Little Endian).
pub fn pfad_zu_bytes(p: &Path) -> Vec<u8> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        p.as_os_str().as_bytes().to_vec()
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        p.as_os_str().encode_wide().flat_map(|c| c.to_le_bytes()).collect()
    }
}

/// Gegenstück zu `pfad_zu_bytes`.
pub fn bytes_zu_pfad(b: &[u8]) -> PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        PathBuf::from(std::ffi::OsStr::from_bytes(b))
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStringExt;
        let w: Vec<u16> = b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        PathBuf::from(std::ffi::OsString::from_wide(&w))
    }
}

/// Pfadtrenner als Bytes in der Kodierung von `pfad_zu_bytes`.
pub fn trenner_bytes() -> Vec<u8> {
    pfad_zu_bytes(Path::new(std::path::MAIN_SEPARATOR_STR))
}

/// Ordner, in dem das Programm seine eigenen Daten ablegt
/// (Datenbank ab M2, Einstellungen). Wird immer vom Scan ausgeschlossen [F15].
pub fn datenordner() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        std::env::var_os("APPDATA").map(|p| PathBuf::from(p).join("Dateisortierer"))
    }
    #[cfg(not(windows))]
    {
        if let Some(x) = std::env::var_os("XDG_DATA_HOME") {
            return Some(PathBuf::from(x).join("dateisortierer"));
        }
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share/dateisortierer"))
    }
}

/// Absolute Ordner, die standardmäßig nie durchsucht werden [F2].
pub fn standard_ausschluss_ordner() -> Vec<PathBuf> {
    let mut v = Vec::new();
    #[cfg(windows)]
    {
        for var in ["SystemRoot", "ProgramFiles", "ProgramFiles(x86)", "ProgramData"] {
            if let Some(p) = std::env::var_os(var) {
                v.push(PathBuf::from(p));
            }
        }
    }
    #[cfg(not(windows))]
    {
        for p in [
            "/proc",
            "/sys",
            "/dev",
            "/run",
            "/snap",
            "/boot",
            "/usr",
            "/bin",
            "/sbin",
            "/lib",
            "/lib64",
            "/etc",
            "/var/lib",
            "/var/cache",
        ] {
            v.push(PathBuf::from(p));
        }
    }
    if let Some(d) = datenordner() {
        v.push(d);
    }
    v
}

/// Ordnernamen, die in jeder Tiefe übersprungen werden (Papierkorb, Systemordner) [F2].
pub fn standard_ausschluss_namen() -> Vec<String> {
    vec![
        "$RECYCLE.BIN".into(),
        "System Volume Information".into(),
        "lost+found".into(),
        ".Trash".into(),
        ".Trash-*".into(),     // z. B. .Trash-1000 unter Linux auf USB-Platten
        "_Quarantaene".into(), // eigene Quarantäne [F15]
    ]
}

/// Prüft einen Ordnernamen gegen ein einfaches Muster (nur '*' am Ende unterstützt).
pub fn name_passt(name: &str, muster: &str) -> bool {
    if let Some(prefix) = muster.strip_suffix('*') {
        name_gleich_prefix(name, prefix)
    } else {
        namen_gleich(name, muster)
    }
}

fn name_gleich_prefix(name: &str, prefix: &str) -> bool {
    if cfg!(windows) {
        name.to_lowercase().starts_with(&prefix.to_lowercase())
    } else {
        name.starts_with(prefix)
    }
}

/// Dateinamen vergleichen: unter Windows ohne Groß-/Kleinschreibung.
pub fn namen_gleich(a: &str, b: &str) -> bool {
    if cfg!(windows) {
        a.to_lowercase() == b.to_lowercase()
    } else {
        a == b
    }
}

/// Liegt `pfad` in `ordner` (oder ist gleich)? Komponentenweise,
/// unter Windows ohne Groß-/Kleinschreibung.
pub fn liegt_in(pfad: &Path, ordner: &Path) -> bool {
    if cfg!(windows) {
        let p: Vec<String> = pfad.components().map(|c| c.as_os_str().to_string_lossy().to_lowercase()).collect();
        let o: Vec<String> = ordner.components().map(|c| c.as_os_str().to_string_lossy().to_lowercase()).collect();
        p.len() >= o.len() && p[..o.len()] == o[..]
    } else {
        pfad.starts_with(ordner)
    }
}

/// Pfad normalisieren (absolut, ohne ".."), unter Windows möglichst ohne \\?\-Präfix.
pub fn normalisieren(pfad: &Path) -> std::io::Result<PathBuf> {
    dunce::canonicalize(pfad)
}

/// Ist die Datei ein Cloud-Platzhalter ("nur online verfügbar")? [N18b]
/// Solche Dateien dürfen nicht gelesen werden, sonst startet ein Download.
#[allow(unused_variables)]
pub fn ist_cloud_platzhalter(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_OFFLINE: u32 = 0x0000_1000;
        const FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x0004_0000;
        const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;
        let a = meta.file_attributes();
        a & (FILE_ATTRIBUTE_OFFLINE | FILE_ATTRIBUTE_RECALL_ON_OPEN | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS) != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn muster() {
        assert!(name_passt(".Trash-1000", ".Trash-*"));
        assert!(name_passt("$RECYCLE.BIN", "$RECYCLE.BIN"));
        assert!(!name_passt("Fotos", ".Trash-*"));
    }

    #[test]
    fn pfad_bytes_rueckwaerts() {
        let p = Path::new("Übersicht März/Datei ½.txt");
        assert_eq!(bytes_zu_pfad(&pfad_zu_bytes(p)), p);
    }

    #[test]
    fn liegt_in_ordner() {
        assert!(liegt_in(Path::new("/a/b/c"), Path::new("/a/b")));
        assert!(!liegt_in(Path::new("/a/bc"), Path::new("/a/b")));
    }
}
