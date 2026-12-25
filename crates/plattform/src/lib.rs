//! Betriebssystem-Besonderheiten an EINER Stelle (Architektur L5, Abschnitt 7).
//!
//! Stand M1: Datenordner des Programms, Standard-Ausschlüsse,
//! Erkennung von Cloud-Platzhaltern (Windows), Pfadvergleiche.
//! Laufwerkskennung, Datei-IDs usw. folgen in späteren Meilensteinen.

use std::fs::Metadata;
use std::path::{Path, PathBuf};

pub mod laufwerk;
pub mod protokoll;
pub mod wach;
pub use laufwerk::{geraet, laufwerk_von, LaufwerkInfo};

/// Ordner, in dem die Programmdatei liegt (für den Datenbank-Modus
/// "im Programmordner").
pub fn programmordner() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let exe = dunce::canonicalize(&exe).unwrap_or(exe);
    exe.parent().map(Path::to_path_buf)
}

/// Arbeitsspeicher des Rechners in Bytes: (gesamt, verfügbar) – für die
/// Modell-Empfehlung [F30].
pub fn arbeitsspeicher() -> Option<(u64, u64)> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        // SAFETY: Struktur mit gesetzter Länge, Zeiger gültig.
        let mut m: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
        m.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        if unsafe { GlobalMemoryStatusEx(&mut m) } == 0 {
            return None;
        }
        Some((m.ullTotalPhys, m.ullAvailPhys))
    }
    #[cfg(not(windows))]
    {
        let t = std::fs::read_to_string("/proc/meminfo").ok()?;
        let wert = |name: &str| -> Option<u64> {
            let z = t.lines().find(|z| z.starts_with(name))?;
            z.split_whitespace().nth(1)?.parse::<u64>().ok().map(|kb| kb * 1024)
        };
        Some((wert("MemTotal:")?, wert("MemAvailable:").unwrap_or(0)))
    }
}

/// Kann der Prozessor das Sprachmodell ausführen? Die eingebaute
/// KI-Bibliothek ist für AVX2/FMA übersetzt (Prozessoren ab etwa 2013) [N16].
pub fn prozessor_ki_tauglich() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        std::arch::is_x86_feature_detected!("avx2")
            && std::arch::is_x86_feature_detected!("fma")
            && std::arch::is_x86_feature_detected!("f16c")
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        true
    }
}

/// Freier Speicherplatz (für den Nutzer verfügbar) auf dem Laufwerk von `pfad` [S5].
/// `pfad` darf noch nicht existieren – dann zählt der nächste vorhandene Ordner.
pub fn freier_platz(pfad: &Path) -> std::io::Result<u64> {
    let mut p = pfad;
    while !p.exists() {
        p = p.parent().ok_or_else(|| std::io::Error::other("kein vorhandener Ordner"))?;
    }
    #[cfg(unix)]
    {
        let s = rustix::fs::statvfs(p).map_err(std::io::Error::from)?;
        Ok(s.f_bavail.saturating_mul(s.f_frsize))
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let w: Vec<u16> = p.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        let mut frei: u64 = 0;
        // SAFETY: gültiger, nullterminierter Pfad; Ausgabezeiger gültig oder null.
        let ok = unsafe {
            windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
                w.as_ptr(),
                &mut frei,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(frei)
    }
}

/// Liegt `pfad` in einem Cloud-synchronisierten Ordner? [N18a]
/// Erkennung über bekannte Speicherorte – bei frei gewählten Pfaden kann
/// die Warnung ausbleiben (bekannte Einschränkung).
pub fn cloud_ordner(pfad: &Path) -> Option<&'static str> {
    for var in ["OneDrive", "OneDriveConsumer", "OneDriveCommercial"] {
        if let Some(o) = std::env::var_os(var) {
            if !o.is_empty() && liegt_in(pfad, Path::new(&o)) {
                return Some("OneDrive");
            }
        }
    }
    for c in pfad.components() {
        let n = c.as_os_str().to_string_lossy().to_lowercase();
        if n.starts_with("onedrive") {
            return Some("OneDrive");
        }
        if n == "dropbox" {
            return Some("Dropbox");
        }
        if n == "google drive" || n == "googledrive" || n == "my drive" || n == "meine ablage" {
            return Some("Google Drive");
        }
    }
    None
}

/// Wurzeln aller angeschlossenen Laufwerke (zum Finden von Quarantäne-Ordnern).
pub fn laufwerkswurzeln() -> Vec<PathBuf> {
    let mut v = Vec::new();
    #[cfg(windows)]
    {
        for b in b'C'..=b'Z' {
            let p = PathBuf::from(format!("{}:\\", b as char));
            if p.exists() {
                v.push(p);
            }
        }
    }
    #[cfg(not(windows))]
    {
        let user = std::env::var("USER").unwrap_or_default();
        for basis in [format!("/media/{user}"), format!("/run/media/{user}"), "/mnt".to_string(), "/media".to_string()]
        {
            if let Ok(rd) = std::fs::read_dir(&basis) {
                for e in rd.flatten() {
                    if e.path().is_dir() {
                        v.push(e.path());
                    }
                }
            }
        }
        if let Some(h) = std::env::var_os("HOME") {
            v.push(PathBuf::from(h));
        }
    }
    v.sort();
    v.dedup();
    v
}

/// Müssen auf diesem Dateisystem die Windows-Namensregeln gelten? [N15b]
/// Unter Windows immer; unter Linux bei NTFS/FAT/exFAT.
pub fn windows_namensregeln(dateisystem: &str) -> bool {
    if cfg!(windows) {
        return true;
    }
    let fs = dateisystem.to_lowercase();
    ["ntfs", "ntfs3", "fuseblk", "vfat", "exfat", "msdos", "fat32"].contains(&fs.as_str())
}

/// Prüft einen Dateinamen auf die Windows-Namensregeln [N15b].
/// Liefert eine Begründung, wenn der Name dort nicht erlaubt ist.
pub fn windows_name_fehler(name: &str) -> Option<String> {
    if let Some(c) = name.chars().find(|c| r#"\/:*?"<>|"#.contains(*c) || (*c as u32) < 32) {
        return Some(format!("Zeichen „{c}“ ist unter Windows nicht erlaubt"));
    }
    if name.ends_with('.') || name.ends_with(' ') {
        return Some("Name endet mit Punkt oder Leerzeichen".into());
    }
    let stamm = name.split('.').next().unwrap_or("").to_uppercase();
    let reserviert = ["CON", "PRN", "AUX", "NUL"].contains(&stamm.as_str())
        || ((stamm.starts_with("COM") || stamm.starts_with("LPT"))
            && stamm.len() == 4
            && stamm.as_bytes()[3].is_ascii_digit()
            && stamm.as_bytes()[3] != b'0');
    if reserviert {
        return Some(format!("„{stamm}“ ist unter Windows ein reservierter Name"));
    }
    None
}

/// Merkt sich, auf welchem Laufwerk ein Ordner liegt, um später zu
/// erkennen, ob das Laufwerk getrennt wurde [S9].
#[derive(Debug, Clone)]
pub struct Anker {
    pub pfad: PathBuf,
    geraet: u64,
}

impl Anker {
    pub fn neu(pfad: &Path) -> Option<Anker> {
        let m = std::fs::metadata(pfad).ok()?;
        Some(Anker { pfad: pfad.to_path_buf(), geraet: geraet(&m) })
    }

    /// Ist der Ordner noch da – und zwar auf demselben Laufwerk?
    /// (Unter Linux bleibt ein Einhängepunkt nach dem Abziehen oft als
    /// leerer Ordner stehen; dann ändert sich die Gerätenummer.)
    pub fn noch_da(&self) -> bool {
        match std::fs::metadata(&self.pfad) {
            Ok(m) => cfg!(windows) || geraet(&m) == self.geraet,
            Err(_) => false,
        }
    }
}

/// Grenzen für Pfade und Namen prüfen [S10]. `wurzel` ist die Wurzel des
/// Ziel-Laufwerks. Liefert eine Begründung, wenn der Pfad zu lang ist.
pub fn pfad_zu_lang(ziel: &Path, wurzel: &Path, windows_regeln: bool) -> Option<String> {
    if let Some(n) = ziel.file_name() {
        if n.to_string_lossy().len() > 255 {
            return Some("Dateiname ist länger als 255 Zeichen".into());
        }
    }
    if windows_regeln {
        // Windows-Grenze 260 Zeichen inkl. "X:\" und Endzeichen
        let rel = ziel.strip_prefix(wurzel).unwrap_or(ziel);
        let laenge = rel.as_os_str().to_string_lossy().chars().count() + 3;
        if laenge > 259 {
            return Some(format!(
                "Zielpfad wäre {laenge} Zeichen lang – Windows-Programme kommen mit mehr als 259 Zeichen oft nicht zurecht"
            ));
        }
    }
    None
}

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
    // Abweichender Ort (Tests, Fortgeschrittene)
    if let Some(p) = std::env::var_os("DATEISORTIERER_DATEN") {
        return Some(PathBuf::from(p));
    }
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

/// Ordnernamen von Windows und seinen Programmen. Sie werden in jeder Tiefe
/// übersprungen – auch auf anderen Laufwerken, z. B. auf der Platte eines
/// alten Computers (0.9.1) [F2].
const SYSTEM_NAMEN: [&str; 9] = [
    "AppData",
    "Program Files",
    "Program Files (x86)",
    "ProgramData",
    "Windows.old",
    "$Win*",
    "$SysReset",
    "MSOCache",
    "WindowsApps",
];

/// Warum ein Ordner übersprungen wird.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sperre {
    /// Vom Nutzer ausgeschlossen
    Nutzer,
    /// Papierkorb, Quarantäne und Ähnliches
    Papierkorb,
    /// System, installierte Programme oder deren Daten
    System,
    /// Versteckt (Name beginnt mit einem Punkt)
    Versteckt,
}

/// Gemeinsame Regeln, welche Ordner und Dateien unterhalb einer Quelle
/// unangetastet bleiben (0.9.1). Alle Funktionen, die Ordner durchgehen,
/// benutzen dieselben Regeln.
pub struct Schutz {
    system: Vec<PathBuf>,
    nutzer: Vec<PathBuf>,
    namen: Vec<String>,
    heim: Option<PathBuf>,
    versteckte: bool,
    programm: Option<PathBuf>,
}

fn normal(p: PathBuf) -> PathBuf {
    normalisieren(&p).unwrap_or(p)
}

/// Persönlicher Ordner des Nutzers.
fn heimordner() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)
}

impl Schutz {
    /// Regeln zum Suchen und Lesen. Liegt die Quelle selbst in einem
    /// Systemordner, wurde er bewusst gewählt und zählt hier nicht.
    pub fn neu(quelle: &Path, nutzer: &[PathBuf]) -> Schutz {
        let daten = datenordner().map(normal);
        let mut system: Vec<PathBuf> = standard_ausschluss_ordner()
            .into_iter()
            .map(normal)
            .filter(|a| daten.as_ref() == Some(a) || !liegt_in(quelle, a))
            .collect();
        // Das eigene Programm samt Modellen
        let programm = std::env::current_exe().ok().map(normal);
        if let Some(o) = programm.as_ref().and_then(|p| p.parent()) {
            system.push(o.join("modelle"));
            if o.file_name().is_some_and(|n| namen_gleich(&n.to_string_lossy(), "Dateisortierer")) {
                system.push(o.to_path_buf());
            }
        }
        Schutz {
            system,
            nutzer: nutzer.iter().cloned().map(normal).collect(),
            namen: standard_ausschluss_namen(),
            heim: heimordner().map(normal),
            versteckte: false,
            programm,
        }
    }

    /// Regeln zum Verschieben: zusätzlich bleiben alle versteckten Ordner
    /// und Dateien (z. B. „.git“, „.config“) unangetastet.
    pub fn zum_verschieben(quelle: &Path, nutzer: &[PathBuf]) -> Schutz {
        Schutz { versteckte: true, ..Schutz::neu(quelle, nutzer) }
    }

    /// Muss dieser Unterordner übersprungen werden? (nicht für die Quelle selbst)
    pub fn ordner(&self, pfad: &Path) -> Option<Sperre> {
        let name = pfad.file_name().map(|n| n.to_string_lossy()).unwrap_or_default();
        if self.namen.iter().any(|m| name_passt(&name, m)) {
            return Some(Sperre::Papierkorb);
        }
        if self.nutzer.iter().any(|a| liegt_in(pfad, a)) {
            return Some(Sperre::Nutzer);
        }
        if self.system.iter().any(|a| liegt_in(pfad, a))
            || SYSTEM_NAMEN.iter().any(|m| name_passt(&name, m))
            || (namen_gleich(&name, "Windows") && pfad.join("System32").is_dir())
            || std::fs::symlink_metadata(pfad).is_ok_and(|m| ist_systemdatei(&m))
        {
            return Some(Sperre::System);
        }
        if name.starts_with('.') && (self.versteckte || self.heim.as_deref() == pfad.parent()) {
            return Some(Sperre::Versteckt);
        }
        None
    }

    /// Darf diese Datei nicht verschoben werden? (System, versteckt, das
    /// laufende Programm selbst)
    pub fn datei(&self, pfad: &Path, meta: &Metadata) -> bool {
        let name = pfad.file_name().map(|n| n.to_string_lossy()).unwrap_or_default();
        (self.versteckte && name.starts_with('.'))
            || ist_systemdatei(meta)
            || self.programm.as_deref().is_some_and(|p| p == pfad)
    }
}

/// Windows kennzeichnet eigene Dateien und Ordner als „versteckt“ UND
/// „System“ (pagefile.sys, desktop.ini, Recovery …).
#[allow(unused_variables)]
pub fn ist_systemdatei(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const VERSTECKT_UND_SYSTEM: u32 = 0x2 | 0x4;
        meta.file_attributes() & VERSTECKT_UND_SYSTEM == VERSTECKT_UND_SYSTEM
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Liegt der gewählte Ordner selbst im System oder bei den installierten
/// Programmen? Dort wird nie sortiert, auch nicht auf ausdrücklichen Wunsch.
pub fn quelle_gesperrt(quelle: &Path) -> bool {
    // Unter /run liegen bei manchen Linux-Systemen die USB-Platten
    let run = Path::new("/run");
    standard_ausschluss_ordner()
        .into_iter()
        .map(normal)
        .any(|a| a != run && liegt_in(quelle, &a))
        || quelle.components().any(|c| {
            let n = c.as_os_str().to_string_lossy();
            namen_gleich(&n, "Program Files") || namen_gleich(&n, "Program Files (x86)")
        })
        || quelle.ancestors().any(|p| {
            p.file_name().is_some_and(|n| namen_gleich(&n.to_string_lossy(), "Windows")) && p.join("System32").is_dir()
        })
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
    fn windows_namen() {
        assert!(windows_name_fehler("Urlaub: Teil 1.jpg").is_some());
        assert!(windows_name_fehler("CON.txt").is_some());
        assert!(windows_name_fehler("com1").is_some());
        assert!(windows_name_fehler("Übersicht März.txt").is_none());
        assert!(windows_name_fehler("COM10.txt").is_none());
        assert!(windows_name_fehler("console.txt").is_none());
    }

    #[test]
    fn pfadlaenge() {
        let w = Path::new("/media/usb");
        assert!(pfad_zu_lang(&w.join("kurz.txt"), w, true).is_none());
        let lang = w.join("a".repeat(150)).join("b".repeat(150));
        assert!(pfad_zu_lang(&lang, w, true).is_some());
        assert!(pfad_zu_lang(&lang, w, false).is_none());
        assert!(pfad_zu_lang(&w.join("x".repeat(300)), w, false).is_some());
    }

    #[test]
    fn anker() {
        let t = std::env::temp_dir().join(format!("anker_test_{}", std::process::id()));
        std::fs::create_dir_all(&t).unwrap();
        let a = Anker::neu(&t).unwrap();
        assert!(a.noch_da());
        std::fs::remove_dir(&t).unwrap();
        assert!(!a.noch_da());
    }

    #[test]
    fn platz_und_cloud() {
        assert!(freier_platz(&std::env::temp_dir().join("gibt/es/nicht")).unwrap() > 0);
        assert_eq!(cloud_ordner(Path::new("/home/x/Dropbox/Fotos")), Some("Dropbox"));
        assert_eq!(cloud_ordner(Path::new("/home/x/Fotos")), None);
    }

    #[test]
    fn liegt_in_ordner() {
        assert!(liegt_in(Path::new("/a/b/c"), Path::new("/a/b")));
        assert!(!liegt_in(Path::new("/a/bc"), Path::new("/a/b")));
    }
}
