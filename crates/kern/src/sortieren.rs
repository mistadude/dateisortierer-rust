//! Sortieren nach Dateityp und Datum [F11-F14, F19, F21, F22, S5, S10, N15, N18].
//!
//! Zielstruktur: <Ziel>\<Kategorie>\<JJJJ>\<MM>\<Name>
//! Datum: Aufnahmedatum aus den Metadaten (EXIF; auch HEIC/RAW), sonst das
//! Änderungsdatum. Das Erstellungsdatum wird bewusst nicht verwendet [F11].
//!
//! Erzeugt nur einen PLAN (Trockenlauf). Ausgeführt wird er mit
//! `aktionen::ausfuehren` – mit Journal, ohne Überschreiben.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use walkdir::WalkDir;

use crate::aktionen::{GeplanteAktion, LaufArt, Plan};
use crate::modell::*;
use crate::scan::{fehlertext, zeit_ns};

/// Vorgeschlagener Name des Zielordners im Quellordner.
pub const STANDARD_ZIELNAME: &str = "Sortiert";

/// Wohin sortiert wird [F11, F22].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ziel {
    /// Je Quellordner ein eigener Zielordner darin, z. B. E:\Fotos\Sortiert
    /// (gleiches Laufwerk, schnell).
    JeQuelle(String),
    /// Ein gemeinsamer Zielordner für alle Quellen.
    Gemeinsam(PathBuf),
}

#[derive(Debug, Clone)]
pub struct SortOptionen {
    pub quellen: Vec<PathBuf>,
    pub ziel: Ziel,
    /// Kopieren statt Verschieben (Originale bleiben) [F11].
    pub kopieren: bool,
    /// Fotos nach Aufnahmedatum (EXIF) [F14].
    pub aufnahmedatum: bool,
    /// Danach leere Quellordner entfernen [F19].
    pub leere_ordner_entfernen: bool,
    /// Datenbank (um gespeicherte Prüfergebnisse mitzunehmen).
    pub datenbank: PathBuf,
    /// Vom Nutzer ausgeschlossene Ordner [F2].
    pub ausschluss_ordner: Vec<PathBuf>,
    /// Musik nach Interpret und Album (aus den Tags) statt nach Datum (0.8).
    pub musik_nach_interpret: bool,
}

/// Kategorie einer Datei anhand der Endung [F11].
pub fn kategorie(pfad: &Path) -> &'static str {
    let ext = pfad.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    const FOTOS: &[&str] = &[
        "jpg", "jpeg", "jpe", "png", "gif", "bmp", "tif", "tiff", "heic", "heif", "webp", "avif", "raw", "cr2", "cr3",
        "nef", "arw", "dng", "orf", "rw2", "raf", "srw", "pef",
    ];
    const VIDEOS: &[&str] =
        &["mp4", "m4v", "mov", "avi", "mkv", "wmv", "mpg", "mpeg", "3gp", "mts", "m2ts", "webm", "flv", "vob"];
    const MUSIK: &[&str] =
        &["mp3", "flac", "wav", "aac", "m4a", "ogg", "oga", "wma", "opus", "aiff", "aif", "mid", "midi"];
    const DOKUMENTE: &[&str] = &[
        "pdf", "doc", "docx", "odt", "rtf", "txt", "md", "xls", "xlsx", "ods", "csv", "ppt", "pptx", "odp", "epub",
        "pages", "numbers", "key", "xps", "html", "htm",
    ];
    const ARCHIVE: &[&str] = &["zip", "rar", "7z", "tar", "gz", "tgz", "bz2", "xz", "iso", "cab"];
    let e = ext.as_str();
    if FOTOS.contains(&e) {
        "Fotos"
    } else if VIDEOS.contains(&e) {
        "Videos"
    } else if MUSIK.contains(&e) {
        "Musik"
    } else if DOKUMENTE.contains(&e) {
        "Dokumente"
    } else if ARCHIVE.contains(&e) {
        "Archive"
    } else {
        "Sonstiges"
    }
}

/// Aufnahmedatum (Jahr, Monat) aus EXIF – auch für HEIC und RAW [F14] –
/// bzw. aus den Video-Metadaten (0.8). Unplausible Kamerazeiten zählen nicht.
pub fn aufnahmedatum(pfad: &Path) -> Option<(u16, u8)> {
    use chrono::Datelike;
    crate::metadaten::aufnahme(pfad).zeit.map(|z| (z.year() as u16, z.month() as u8))
}

/// Datum aus den Dateiinformationen: Fotos/Videos Aufnahme, Dokumente
/// Erstellung. Zweiter Wert: unplausible Kamerazeit gefunden (Hinweis).
fn datum_aus_metadaten(pfad: &Path) -> (Option<(u16, u8)>, Option<String>) {
    use chrono::Datelike;
    match kategorie(pfad) {
        "Fotos" | "Videos" => {
            let a = crate::metadaten::aufnahme(pfad);
            let hinweis = a.zeit_unplausibel.map(|z| {
                format!(
                    "Kamerazeit offenbar falsch ({}) – Änderungsdatum der Datei verwendet",
                    z.format("%d.%m.%Y %H:%M")
                )
            });
            (a.zeit.map(|z| (z.year() as u16, z.month() as u8)), hinweis)
        }
        "Dokumente" => (crate::metadaten::dokument_datum(pfad).map(|z| (z.year() as u16, z.month() as u8)), None),
        _ => (None, None),
    }
}

/// Inhalt zweier Dateien gleich? (für "bereits vorhanden" [F13])
fn gleicher_inhalt(a: &Path, b: &Path) -> bool {
    let h = |p: &Path| -> Option<blake3::Hash> {
        let mut f = fs::File::open(p).ok()?;
        let mut hasher = blake3::Hasher::new();
        std::io::copy(&mut f, &mut hasher).ok()?;
        Some(hasher.finalize())
    };
    matches!((h(a), h(b)), (Some(x), Some(y)) if x == y)
}

/// Erstellt den Sortier-Plan (Trockenlauf).
pub fn planen(
    opt: &SortOptionen,
    abbruch: &AtomicBool,
    melde: &mut dyn FnMut(Fortschritt),
) -> Result<Plan, Fehlschlag> {
    let mut hinweise: Vec<Fehler> = Vec::new();
    let mut warnungen: Vec<String> = Vec::new();
    let quellen = crate::scan::quellen_bereinigen(&opt.quellen, &mut hinweise);
    let db = datenbank::Datenbank::oeffnen(&opt.datenbank).ok();

    let zielwurzeln: Vec<PathBuf> = quellen
        .iter()
        .map(|q| match &opt.ziel {
            Ziel::JeQuelle(name) => q.join(name),
            Ziel::Gemeinsam(p) => plattform::normalisieren(p).unwrap_or_else(|_| p.clone()),
        })
        .collect();
    let ausschluss: Vec<PathBuf> =
        opt.ausschluss_ordner.iter().map(|p| plattform::normalisieren(p).unwrap_or_else(|_| p.clone())).collect();
    let mut aktionen: Vec<GeplanteAktion> = Vec::new();
    // bereits verplante Zielnamen (je nach Dateisystem ohne Groß-/Kleinschreibung) [N15c]
    let mut verplant: HashSet<String> = HashSet::new();
    let mut anzahl: u64 = 0;
    let mut letzte = Instant::now() - Duration::from_secs(1);
    // Platzbedarf je Zielwurzel (nur bei Kopieren / anderem Laufwerk)
    let mut bedarf: HashMap<PathBuf, u64> = HashMap::new();

    for (quelle, zielwurzel) in quellen.iter().zip(&zielwurzeln) {
        // Nie im System oder bei installierten Programmen sortieren (0.9.1) [F2]
        if plattform::quelle_gesperrt(quelle) {
            hinweise.push(Fehler {
                pfad: quelle.clone(),
                meldung: "System- oder Programmordner – hier wird nichts sortiert".into(),
            });
            continue;
        }
        let schutz = plattform::Schutz::zum_verschieben(quelle, &ausschluss);
        let mut geschuetzte_dateien = 0u64;
        let qmeta = match fs::metadata(quelle) {
            Ok(m) => m,
            Err(e) => {
                hinweise.push(Fehler { pfad: quelle.clone(), meldung: fehlertext(&e) });
                continue;
            }
        };
        let q_lw = plattform::laufwerk_von(quelle, &qmeta).ok();
        if q_lw.as_ref().is_some_and(|l| l.nur_lesbar) && !opt.kopieren {
            hinweise.push(Fehler {
                pfad: quelle.clone(),
                meldung:
                    "Laufwerk ist nur lesbar eingebunden (z. B. nach Windows-Schnellstart) – keine Änderung möglich"
                        .into(),
            });
            continue;
        }
        let gleich = plattform::gleiches_laufwerk(quelle, zielwurzel).unwrap_or(false);
        let ziel_fs = {
            let mut p = zielwurzel.as_path();
            while !p.exists() {
                match p.parent() {
                    Some(x) => p = x,
                    None => break,
                }
            }
            fs::metadata(p).ok().and_then(|m| plattform::laufwerk_von(p, &m).ok()).map(|l| (l.dateisystem, l.wurzel))
        }
        .unwrap_or_default();
        let (ziel_fs, ziel_wurzel) = ziel_fs;
        let windows_regeln = plattform::windows_namensregeln(&ziel_fs);
        let fat32 = ["vfat", "fat32", "msdos", "fat"].contains(&ziel_fs.to_lowercase().as_str());
        let q_lw_id = match (&db, &q_lw) {
            (Some(d), Some(l)) => d.laufwerk_id(&l.kennung).ok().flatten(),
            _ => None,
        };
        let schluessel = |p: &Path| -> String {
            let s = p.to_string_lossy().into_owned();
            if windows_regeln {
                s.to_lowercase()
            } else {
                s
            }
        };

        let mut it = WalkDir::new(quelle).follow_links(false).into_iter();
        loop {
            let e = match it.next() {
                None => break,
                Some(Ok(e)) => e,
                Some(Err(err)) => {
                    if let Some(p) = err.path() {
                        hinweise.push(Fehler {
                            pfad: p.to_path_buf(),
                            meldung: "Ordner konnte nicht gelesen werden".into(),
                        });
                    }
                    continue;
                }
            };
            if anzahl.is_multiple_of(128) && abbruch.load(Ordering::Relaxed) {
                return Err(Fehlschlag::Abgebrochen);
            }
            let ft = e.file_type();
            if ft.is_dir() {
                if e.depth() > 0 {
                    // Zielordner selbst, andere Zielordner, Quarantäne, System [F15, F2]
                    if zielwurzeln.iter().any(|z| plattform::liegt_in(e.path(), z)) {
                        it.skip_current_dir();
                    } else if let Some(sperre) = schutz.ordner(e.path()) {
                        let grund = match sperre {
                            plattform::Sperre::System => Some("System- oder Programmordner – bleibt unangetastet"),
                            plattform::Sperre::Versteckt => Some("Versteckter Ordner – bleibt unangetastet"),
                            _ => None,
                        };
                        if let Some(g) = grund {
                            hinweise.push(Fehler { pfad: e.path().to_path_buf(), meldung: g.into() });
                        }
                        it.skip_current_dir();
                    }
                }
                continue;
            }
            if !ft.is_file() {
                continue;
            }
            let Ok(meta) = e.metadata() else { continue };
            if schutz.datei(e.path(), &meta) {
                geschuetzte_dateien += 1;
                continue;
            }
            anzahl += 1;
            if letzte.elapsed() >= Duration::from_millis(100) {
                letzte = Instant::now();
                melde(Fortschritt {
                    phase: Phase::Planen,
                    dateien_erledigt: anzahl,
                    dateien_gesamt: 0,
                    bytes_erledigt: 0,
                    bytes_gesamt: 0,
                    aktuell: Some(e.path().to_path_buf()),
                });
            }
            let pfad = e.path();
            let hinweis = |m: String| Fehler { pfad: pfad.to_path_buf(), meldung: m };
            if plattform::ist_cloud_platzhalter(&meta) {
                hinweise.push(hinweis("Cloud-Datei „nur online verfügbar“ – nicht verschoben".into()));
                continue;
            }
            let name = e.file_name().to_string_lossy().into_owned();
            if windows_regeln {
                if let Some(grund) = plattform::windows_name_fehler(&name) {
                    hinweise.push(hinweis(format!("Name am Ziel nicht erlaubt: {grund}")));
                    continue;
                }
            }
            if fat32 && meta.len() >= 4 * 1024 * 1024 * 1024 {
                hinweise.push(hinweis("Zu groß für das Ziel-Dateisystem FAT32 (höchstens 4 GB je Datei)".into()));
                continue;
            }
            // Musik nach Interpret/Album (Tags), sonst nach Datum (0.8)
            let musik = (opt.musik_nach_interpret && kategorie(pfad) == "Musik")
                .then(|| crate::metadaten::musik(pfad))
                .flatten();
            // Datum: aus den Dateiinformationen, sonst Änderungsdatum [F11, F14]
            let (meta_datum, falsche_zeit) = if opt.aufnahmedatum { datum_aus_metadaten(pfad) } else { (None, None) };
            if let Some(h) = falsche_zeit {
                hinweise.push(hinweis(h));
            }
            let (jahr, monat) = match meta_datum {
                Some(d) => d,
                None => match meta.modified() {
                    Ok(t) => {
                        let dt: chrono::DateTime<chrono::Local> = t.into();
                        use chrono::Datelike;
                        (dt.year() as u16, dt.month() as u8)
                    }
                    Err(_) => (0, 0),
                },
            };
            let unterordner = if let Some((interpret, album)) = &musik {
                let o = PathBuf::from(crate::metadaten::ordnername(interpret));
                match album {
                    Some(a) => o.join(crate::metadaten::ordnername(a)),
                    None => o,
                }
            } else if jahr == 0 {
                PathBuf::from("_Datum_unbekannt")
            } else {
                PathBuf::from(format!("{jahr:04}")).join(format!("{monat:02}"))
            };
            let zielordner = zielwurzel.join(kategorie(pfad)).join(unterordner);
            let mut ziel = zielordner.join(&name);
            if ziel == pfad {
                continue; // liegt schon richtig
            }
            // Konflikte [F13]: gleicher Name + gleicher Inhalt -> "bereits vorhanden";
            // gleicher Name + anderer Inhalt -> nummerieren.
            if let Ok(zm) = fs::metadata(&ziel) {
                if zm.len() == meta.len() && gleicher_inhalt(pfad, &ziel) {
                    hinweise.push(hinweis(format!(
                        "Bereits am Ziel vorhanden (gleicher Inhalt): {} – Duplikat, nicht verschoben",
                        ziel.display()
                    )));
                    continue;
                }
            }
            let mut n = 1;
            while verplant.contains(&schluessel(&ziel)) || ziel.exists() {
                n += 1;
                let stamm = Path::new(&name).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                let neu = match Path::new(&name).extension() {
                    Some(x) => format!("{stamm} ({n}).{}", x.to_string_lossy()),
                    None => format!("{stamm} ({n})"),
                };
                ziel = zielordner.join(neu);
            }
            if let Some(grund) = plattform::pfad_zu_lang(&ziel, &ziel_wurzel, windows_regeln) {
                hinweise.push(hinweis(grund));
                continue;
            }
            verplant.insert(schluessel(&ziel));
            // Datenbank-Eintrag mitnehmen (Hashes bleiben erhalten, 6.2)
            let datei_id = match (&db, q_lw_id, &q_lw) {
                (Some(d), Some(lid), Some(l)) => pfad
                    .strip_prefix(&l.wurzel)
                    .ok()
                    .and_then(|rel| d.datei_suchen(lid, &plattform::pfad_zu_bytes(rel)).ok().flatten())
                    .map(|x| x.id),
                _ => None,
            };
            if opt.kopieren || !gleich {
                *bedarf.entry(zielwurzel.clone()).or_default() += meta.len();
            }
            aktionen.push(GeplanteAktion {
                quelle: pfad.to_path_buf(),
                ziel,
                datei_id,
                groesse: meta.len(),
                mtime_ns: zeit_ns(meta.modified().ok()),
                hash: None,
                gleiches_laufwerk: gleich,
                quelle_behalten: opt.kopieren,
            });
        }
        if geschuetzte_dateien > 0 {
            hinweise.push(Fehler {
                pfad: quelle.clone(),
                meldung: format!("Versteckte und Systemdateien bleiben unangetastet: {geschuetzte_dateien}"),
            });
        }
        if !gleich {
            warnungen.push(format!(
                "Ziel {} liegt auf einem anderen Laufwerk als {}: Dateien werden kopiert und geprüft – das dauert länger.",
                zielwurzel.display(),
                quelle.display()
            ));
        }
    }

    // Freier Platz [S5]: reicht er nicht, wird für dieses Ziel nichts geplant.
    for (z, bytes) in &bedarf {
        if let Ok(frei) = plattform::freier_platz(z) {
            if frei < *bytes {
                warnungen.push(format!(
                    "Nicht genug Platz in {}: frei {}, benötigt {}. Dateien für dieses Ziel werden nicht bewegt.",
                    z.display(),
                    crate::format::groesse(frei),
                    crate::format::groesse(*bytes)
                ));
                aktionen.retain(|a| !(a.ziel.starts_with(z) && (a.quelle_behalten || !a.gleiches_laufwerk)));
            }
        }
    }
    let mut zw = zielwurzeln.clone();
    zw.sort();
    zw.dedup();
    for z in &zw {
        if let Some(c) = plattform::cloud_ordner(z) {
            warnungen.push(format!(
                "Das Ziel {} liegt in einem {c}-Ordner – sortierte Dateien werden dort hochgeladen.",
                z.display()
            ));
        }
    }
    if opt.kopieren {
        warnungen.push("Kopier-Modus: Die Originale bleiben unverändert, es wird zusätzlicher Platz belegt.".into());
    }
    Ok(Plan {
        art: LaufArt::Sortieren,
        aktionen,
        hinweise,
        warnungen,
        zielordner: zw,
        bezug: None,
        geschuetzt: ausschluss,
        aufraeumen: if opt.leere_ordner_entfernen && !opt.kopieren { quellen } else { Vec::new() },
        fortsetzung_von: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn kategorien() {
        assert_eq!(kategorie(Path::new("a/IMG_1.JPG")), "Fotos");
        assert_eq!(kategorie(Path::new("a/x.HEIC")), "Fotos");
        assert_eq!(kategorie(Path::new("film.mov")), "Videos");
        assert_eq!(kategorie(Path::new("lied.flac")), "Musik");
        assert_eq!(kategorie(Path::new("Rechnung.pdf")), "Dokumente");
        assert_eq!(kategorie(Path::new("backup.7z")), "Archive");
        assert_eq!(kategorie(Path::new("LIESMICH")), "Sonstiges");
    }
}
