//! Ordner durchlaufen und Dateien erfassen [F1, F2, F15, N4, N18b].

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use walkdir::WalkDir;

use crate::modell::*;

/// Zwischenstand nach dem Erfassen.
pub struct Erfasst {
    pub quellen: Vec<PathBuf>,
    pub dateien: Vec<Datei>,
    pub dateien_gesamt: u64,
    pub bytes_gesamt: u64,
    pub uebersprungen: Uebersprungen,
    pub fehler: Vec<Fehler>,
}

/// Verständliche deutsche Fehlermeldung.
pub fn fehlertext(e: &std::io::Error) -> String {
    use std::io::ErrorKind::*;
    match e.kind() {
        PermissionDenied => "Keine Berechtigung zum Lesen".into(),
        NotFound => "Nicht (mehr) vorhanden".into(),
        _ => format!("Lesefehler: {e}"),
    }
}

/// Quellen normalisieren: absolut machen, doppelte und ineinander
/// liegende Ordner entfernen (sonst würden Dateien doppelt gezählt).
pub fn quellen_bereinigen(quellen: &[PathBuf], fehler: &mut Vec<Fehler>) -> Vec<PathBuf> {
    let mut norm: Vec<PathBuf> = Vec::new();
    for q in quellen {
        match plattform::normalisieren(q) {
            Ok(p) if p.is_dir() => norm.push(p),
            Ok(p) => fehler.push(Fehler { pfad: p, meldung: "Ist kein Ordner".into() }),
            Err(e) => fehler.push(Fehler { pfad: q.clone(), meldung: fehlertext(&e) }),
        }
    }
    // kürzeste zuerst, dann alle entfernen, die in einem bereits gewählten liegen
    norm.sort_by_key(|p| p.components().count());
    let mut ergebnis: Vec<PathBuf> = Vec::new();
    for p in norm {
        if !ergebnis.iter().any(|q| plattform::liegt_in(&p, q)) {
            ergebnis.push(p);
        }
    }
    ergebnis
}

/// Erfasst alle Dateien der Quellen. Liest dabei nur Metadaten, keine Inhalte.
pub fn erfassen(
    opt: &ScanOptionen,
    abbruch: &AtomicBool,
    melde: &mut dyn FnMut(Fortschritt),
) -> Result<Erfasst, Abgebrochen> {
    let mut fehler = Vec::new();
    let quellen = quellen_bereinigen(&opt.quellen, &mut fehler);

    // Ausschlussordner sammeln und normalisieren (wenn möglich)
    let mut ausschluss: Vec<PathBuf> = plattform::standard_ausschluss_ordner();
    ausschluss.extend(opt.ausschluss_ordner.iter().cloned());
    let ausschluss: Vec<PathBuf> = ausschluss
        .into_iter()
        .map(|p| plattform::normalisieren(&p).unwrap_or(p))
        .collect();
    let datenordner = plattform::datenordner().map(|p| plattform::normalisieren(&p).unwrap_or(p));
    let namen = plattform::standard_ausschluss_namen();

    let mut dateien = Vec::new();
    let mut ueb = Uebersprungen::default();
    let mut anzahl: u64 = 0;
    let mut bytes: u64 = 0;
    let mut letzte_meldung = Instant::now() - Duration::from_secs(1);

    for quelle in &quellen {
        // Ein Standard-Ausschluss gilt nicht, wenn der Nutzer bewusst einen
        // Ordner DARIN gewählt hat – außer dem eigenen Datenordner [F15].
        let aktive: Vec<&PathBuf> = ausschluss
            .iter()
            .filter(|a| {
                let ist_daten = datenordner.as_ref().is_some_and(|d| d == *a);
                ist_daten || !plattform::liegt_in(quelle, a)
            })
            .collect();

        let ist_ausgeschlossen = |p: &Path, name: &str| -> bool {
            aktive.iter().any(|a| plattform::liegt_in(p, a))
                || namen.iter().any(|m| plattform::name_passt(name, m))
        };

        let mut it = WalkDir::new(quelle).follow_links(false).into_iter();
        loop {
            let eintrag = match it.next() {
                None => break,
                Some(Ok(e)) => e,
                Some(Err(e)) => {
                    let pfad = e.path().map(Path::to_path_buf).unwrap_or_else(|| quelle.clone());
                    let meldung = e
                        .io_error()
                        .map(fehlertext)
                        .unwrap_or_else(|| "Ordner konnte nicht gelesen werden".into());
                    fehler.push(Fehler { pfad, meldung });
                    continue;
                }
            };
            if anzahl.is_multiple_of(256) && abbruch.load(Ordering::Relaxed) {
                return Err(Abgebrochen);
            }
            let ft = eintrag.file_type();
            if ft.is_symlink() {
                ueb.verknuepfungen += 1;
                continue;
            }
            if ft.is_dir() {
                if eintrag.depth() > 0 {
                    let name = eintrag.file_name().to_string_lossy();
                    if ist_ausgeschlossen(eintrag.path(), &name) {
                        ueb.ausgeschlossene_ordner += 1;
                        it.skip_current_dir();
                    }
                }
                continue;
            }
            if !ft.is_file() {
                ueb.sonstige += 1;
                continue;
            }
            let meta = match eintrag.metadata() {
                Ok(m) => m,
                Err(e) => {
                    let meldung = e.io_error().map(fehlertext).unwrap_or_else(|| e.to_string());
                    fehler.push(Fehler { pfad: eintrag.path().to_path_buf(), meldung });
                    continue;
                }
            };
            anzahl += 1;
            bytes += meta.len();
            if plattform::ist_cloud_platzhalter(&meta) {
                ueb.cloud_platzhalter += 1;
                continue;
            }
            if meta.len() == 0 && !opt.leere_dateien_einbeziehen {
                ueb.leere_dateien += 1;
                continue;
            }
            dateien.push(Datei {
                pfad: eintrag.into_path(),
                groesse: meta.len(),
                geaendert: meta.modified().ok(),
            });
            if letzte_meldung.elapsed() >= Duration::from_millis(100) {
                letzte_meldung = Instant::now();
                melde(Fortschritt {
                    phase: Phase::Erfassen,
                    dateien_erledigt: anzahl,
                    dateien_gesamt: 0,
                    bytes_erledigt: bytes,
                    bytes_gesamt: 0,
                    aktuell: dateien.last().map(|d: &Datei| d.pfad.clone()),
                });
            }
        }
    }
    Ok(Erfasst { quellen, dateien, dateien_gesamt: anzahl, bytes_gesamt: bytes, uebersprungen: ueb, fehler })
}
