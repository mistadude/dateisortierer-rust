//! Ordner durchlaufen und Dateien in der Datenbank erfassen
//! [F1, F2, F4, F5, F15, F20, N4, N11, N18b].
//!
//! Gelesen werden nur Metadaten (Größe, Änderungszeit), keine Inhalte.
//! Unveränderte Dateien behalten ihre Hashes aus früheren Durchläufen.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use datenbank::{DateiEintrag, Datenbank};
use plattform::LaufwerkInfo;
use walkdir::WalkDir;

use crate::modell::*;

/// Zwischenstand nach dem Erfassen.
pub struct Erfasst {
    pub quellen: Vec<PathBuf>,
    pub dateien_gesamt: u64,
    pub bytes_gesamt: u64,
    pub uebersprungen: Uebersprungen,
    pub fehler: Vec<Fehler>,
    /// Laufwerks-id in der Datenbank -> Laufwerk (mit aktueller Wurzel).
    pub laufwerke: HashMap<i64, LaufwerkInfo>,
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

/// Änderungszeit als Nanosekunden seit 1970 (für die Datenbank).
pub fn zeit_ns(t: Option<SystemTime>) -> Option<i64> {
    let t = t?;
    Some(match t.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_nanos().min(i64::MAX as u128) as i64,
        Err(e) => -(e.duration().as_nanos().min(i64::MAX as u128) as i64),
    })
}

pub fn ns_zeit(ns: Option<i64>) -> Option<SystemTime> {
    let ns = ns?;
    Some(if ns >= 0 {
        UNIX_EPOCH + Duration::from_nanos(ns as u64)
    } else {
        UNIX_EPOCH - Duration::from_nanos(ns.unsigned_abs())
    })
}

/// Ist die Datei seit dem letzten Durchlauf unverändert? [F5]
/// Auf FAT32/exFAT gelten Abweichungen bis 2 s oder genau 1 h
/// (Sommer-/Winterzeit) als unverändert.
pub fn unveraendert(alt: &DateiEintrag, groesse: u64, mtime_ns: Option<i64>, fat: bool) -> bool {
    if alt.groesse != groesse {
        return false;
    }
    match (alt.mtime_ns, mtime_ns) {
        (Some(a), Some(b)) => {
            let diff = (a as i128 - b as i128).unsigned_abs();
            const S: u128 = 1_000_000_000;
            diff == 0 || (fat && (diff <= 2 * S || diff.abs_diff(3600 * S) <= 2 * S))
        }
        (None, None) => true,
        _ => false,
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
    norm.sort_by_key(|p| p.components().count());
    let mut ergebnis: Vec<PathBuf> = Vec::new();
    for p in norm {
        if !ergebnis.iter().any(|q| plattform::liegt_in(&p, q)) {
            ergebnis.push(p);
        }
    }
    ergebnis
}

/// Merkt sich Laufwerke während eines Durchlaufs.
struct Laufwerke<'a> {
    db: &'a Datenbank,
    scan: i64,
    nach_geraet: HashMap<u64, i64>,
    infos: HashMap<i64, LaufwerkInfo>,
}

impl Laufwerke<'_> {
    fn fuer(&mut self, pfad: &Path, meta: &std::fs::Metadata) -> std::io::Result<i64> {
        let geraet = plattform::geraet(meta);
        if cfg!(unix) {
            if let Some(id) = self.nach_geraet.get(&geraet) {
                return Ok(*id);
            }
        }
        let info = plattform::laufwerk_von(pfad, meta)?;
        let id = self
            .db
            .laufwerk_merken(
                &info.kennung,
                &plattform::pfad_zu_bytes(&info.wurzel),
                &info.dateisystem,
                &info.bezeichnung,
                self.scan,
            )
            .map_err(std::io::Error::other)?;
        if cfg!(unix) {
            self.nach_geraet.insert(geraet, id);
        }
        self.infos.insert(id, info);
        Ok(id)
    }
}

/// Erfasst alle Dateien der Quellen in der Datenbank.
pub fn erfassen(
    opt: &ScanOptionen,
    db: &Datenbank,
    scan: i64,
    abbruch: &AtomicBool,
    melde: &mut dyn FnMut(Fortschritt),
) -> Result<Erfasst, Fehlschlag> {
    let mut fehler = Vec::new();
    let quellen = quellen_bereinigen(&opt.quellen, &mut fehler);

    let mut ausschluss: Vec<PathBuf> = plattform::standard_ausschluss_ordner();
    ausschluss.extend(opt.ausschluss_ordner.iter().cloned());
    let ausschluss: Vec<PathBuf> = ausschluss.into_iter().map(|p| plattform::normalisieren(&p).unwrap_or(p)).collect();
    let datenordner = plattform::datenordner().map(|p| plattform::normalisieren(&p).unwrap_or(p));
    let namen = plattform::standard_ausschluss_namen();

    let mut lw = Laufwerke { db, scan, nach_geraet: HashMap::new(), infos: HashMap::new() };
    let mut ueb = Uebersprungen::default();
    let mut anzahl: u64 = 0;
    let mut bytes: u64 = 0;
    let mut letzte_meldung = Instant::now() - Duration::from_secs(1);
    let mut letzter_commit = Instant::now();
    let mut seit_commit: u32 = 0;
    // Für das spätere Aufräumen: (Laufwerk, relativer Quellpfad)
    let mut quell_praefixe: Vec<(i64, Vec<u8>)> = Vec::new();

    db.anfangen()?;
    let ergebnis = (|| -> Result<(), Fehlschlag> {
        for quelle in &quellen {
            let qmeta = match std::fs::metadata(quelle) {
                Ok(m) => m,
                Err(e) => {
                    fehler.push(Fehler { pfad: quelle.clone(), meldung: fehlertext(&e) });
                    continue;
                }
            };
            // Zum Erkennen eines getrennten Laufwerks [S9]
            let anker = plattform::Anker::neu(quelle);
            let getrennt = || anker.as_ref().is_some_and(|a| !a.noch_da());
            let qlw = match lw.fuer(quelle, &qmeta) {
                Ok(id) => id,
                Err(e) => {
                    fehler.push(Fehler { pfad: quelle.clone(), meldung: format!("Laufwerk nicht erkannt: {e}") });
                    continue;
                }
            };
            // Nur wenn der Quellpfad sicher unter der Laufwerkswurzel liegt,
            // werden später verschwundene Einträge darunter aufgeräumt.
            if let Ok(qrel) = quelle.strip_prefix(&lw.infos[&qlw].wurzel) {
                quell_praefixe.push((qlw, plattform::pfad_zu_bytes(qrel)));
            }

            let aktive: Vec<&PathBuf> = ausschluss
                .iter()
                .filter(|a| {
                    let ist_daten = datenordner.as_ref().is_some_and(|d| d == *a);
                    ist_daten || !plattform::liegt_in(quelle, a)
                })
                .collect();
            let ist_ausgeschlossen = |p: &Path, name: &str| -> bool {
                aktive.iter().any(|a| plattform::liegt_in(p, a)) || namen.iter().any(|m| plattform::name_passt(name, m))
            };

            // Windows: ein Laufwerk je Quelle (eingehängte Ordner anderer
            // Laufwerke werden nicht betreten). Linux: Laufwerk je Datei.
            let mut it = WalkDir::new(quelle).follow_links(false).same_file_system(cfg!(windows)).into_iter();
            loop {
                let eintrag = match it.next() {
                    None => break,
                    Some(Ok(e)) => e,
                    Some(Err(e)) => {
                        if getrennt() {
                            return Err(Fehlschlag::LaufwerkGetrennt(quelle.clone()));
                        }
                        let pfad = e.path().map(Path::to_path_buf).unwrap_or_else(|| quelle.clone());
                        let meldung =
                            e.io_error().map(fehlertext).unwrap_or_else(|| "Ordner konnte nicht gelesen werden".into());
                        fehler.push(Fehler { pfad, meldung });
                        continue;
                    }
                };
                if anzahl.is_multiple_of(256) && abbruch.load(Ordering::Relaxed) {
                    return Err(Fehlschlag::Abgebrochen);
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
                        if getrennt() {
                            return Err(Fehlschlag::LaufwerkGetrennt(quelle.clone()));
                        }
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
                let pfad = eintrag.path();
                let lid = if cfg!(windows) {
                    qlw
                } else {
                    match lw.fuer(pfad, &meta) {
                        Ok(id) => id,
                        Err(e) => {
                            fehler.push(Fehler {
                                pfad: pfad.to_path_buf(),
                                meldung: format!("Laufwerk nicht erkannt: {e}"),
                            });
                            continue;
                        }
                    }
                };
                let Ok(rel) = pfad.strip_prefix(&lw.infos[&lid].wurzel) else {
                    fehler.push(Fehler {
                        pfad: pfad.to_path_buf(),
                        meldung: "Pfad liegt nicht unter der Laufwerkswurzel".into(),
                    });
                    continue;
                };
                let rel = plattform::pfad_zu_bytes(rel);
                let mtime = zeit_ns(meta.modified().ok());
                let fat = lw.infos[&lid].fat_artig();
                match db.datei_suchen(lid, &rel)? {
                    Some(alt) if !opt.tiefenpruefung && unveraendert(&alt, meta.len(), mtime, fat) => {
                        db.datei_gesehen(alt.id, scan)?
                    }
                    Some(alt) => db.datei_geaendert(alt.id, meta.len(), mtime, scan)?,
                    None => db.datei_neu(lid, &rel, meta.len(), mtime, scan)?,
                }
                seit_commit += 1;
                if seit_commit >= 5000 || letzter_commit.elapsed() >= Duration::from_secs(2) {
                    db.festschreiben()?;
                    db.anfangen()?;
                    seit_commit = 0;
                    letzter_commit = Instant::now();
                }
                if letzte_meldung.elapsed() >= Duration::from_millis(100) {
                    letzte_meldung = Instant::now();
                    melde(Fortschritt {
                        phase: Phase::Erfassen,
                        dateien_erledigt: anzahl,
                        dateien_gesamt: 0,
                        bytes_erledigt: bytes,
                        bytes_gesamt: 0,
                        aktuell: Some(pfad.to_path_buf()),
                    });
                }
            }
        }
        Ok(())
    })();
    // Bisherigen Stand immer festschreiben – auch bei Abbruch [F4].
    let commit = db.festschreiben();
    ergebnis?;
    commit?;

    // Verschwundene Dateien unter den Quellen aus der Datenbank entfernen.
    let trenner = plattform::trenner_bytes();
    for (lid, praefix) in &quell_praefixe {
        db.verschwundene_entfernen(*lid, praefix, &trenner, scan)?;
    }
    if opt.tiefenpruefung {
        db.hashes_verwerfen(scan)?;
    }

    Ok(Erfasst {
        quellen,
        dateien_gesamt: anzahl,
        bytes_gesamt: bytes,
        uebersprungen: ueb,
        fehler,
        laufwerke: lw.infos,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(groesse: u64, ns: i64) -> DateiEintrag {
        DateiEintrag { id: 1, groesse, mtime_ns: Some(ns) }
    }
    const S: i64 = 1_000_000_000;

    #[test]
    fn toleranz_nur_auf_fat() {
        assert!(unveraendert(&e(10, 100 * S), 10, Some(100 * S), false));
        assert!(!unveraendert(&e(10, 100 * S), 10, Some(101 * S), false));
        assert!(unveraendert(&e(10, 100 * S), 10, Some(102 * S), true));
        assert!(unveraendert(&e(10, 100 * S), 10, Some(3700 * S), true)); // +1 h
        assert!(!unveraendert(&e(10, 100 * S), 10, Some(200 * S), true));
        assert!(!unveraendert(&e(10, 100 * S), 11, Some(100 * S), true)); // Größe
    }

    #[test]
    fn zeit_hin_und_zurueck() {
        let t = SystemTime::now();
        assert_eq!(ns_zeit(zeit_ns(Some(t))), Some(t));
    }
}
