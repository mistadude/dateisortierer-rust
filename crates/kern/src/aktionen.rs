//! Dateien sicher bewegen: Plan -> Ausführung mit Journal -> Wiederherstellung
//! nach Absturz -> Rückgängig -> Quarantäne leeren (Architektur Abschnitt 6).
//!
//! Grundregeln:
//! - Erst planen, dann ausführen (L2). Der Plan IST der Trockenlauf [S1].
//! - Jede Aktion steht im Journal, BEVOR sie passiert [S3, S8].
//! - Nie überschreiben: Der Zielname wird mit "nur neu anlegen" reserviert
//!   (leere Platzhalterdatei), erst dann wird umbenannt (Architektur 6.3).
//! - Über Laufwerksgrenzen: kopieren -> prüfen -> erst dann Quelle löschen.
//! - Nie endgültig löschen, außer beim ausdrücklichen "Quarantäne leeren" [S2, S7].

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use datenbank::{AktionEintrag, Datenbank, LaufEintrag};

use crate::modell::*;
use crate::scan::{fehlertext, ns_zeit, zeit_ns};

/// Name des Quarantäne-Ordners an der Laufwerkswurzel [S2].
pub const QUARANTAENE: &str = "_Quarantaene";
const MANIFEST: &str = "manifest.jsonl";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaufArt {
    Quarantaene,
    Rueckgaengig,
}

impl LaufArt {
    pub fn text(self) -> &'static str {
        match self {
            LaufArt::Quarantaene => "quarantaene",
            LaufArt::Rueckgaengig => "rueckgaengig",
        }
    }
}

/// Eine geplante Dateibewegung.
#[derive(Debug, Clone)]
pub struct GeplanteAktion {
    pub quelle: PathBuf,
    pub ziel: PathBuf,
    pub datei_id: Option<i64>,
    pub groesse: u64,
    pub mtime_ns: Option<i64>,
    pub hash: Option<String>,
    /// true: Umbenennen auf demselben Laufwerk; false: kopieren + prüfen.
    pub gleiches_laufwerk: bool,
}

/// Ein Plan = der Trockenlauf [S1]: zeigt genau, was passieren wird.
#[derive(Debug, Clone)]
pub struct Plan {
    pub art: LaufArt,
    pub aktionen: Vec<GeplanteAktion>,
    /// Dateien, die NICHT bewegt werden, mit Grund.
    pub hinweise: Vec<Fehler>,
    /// Neu anzulegende Zielordner (z. B. Quarantäne je Laufwerk).
    pub zielordner: Vec<PathBuf>,
    /// Bei Rückgängig: der zurückzudrehende Lauf.
    pub bezug: Option<i64>,
}

impl Plan {
    pub fn bytes(&self) -> u64 {
        self.aktionen.iter().map(|a| a.groesse).sum()
    }
}

/// Welche Datei einer Duplikatgruppe behalten wird.
#[derive(Debug, Clone, Copy)]
pub struct Auswahl {
    pub gruppe: usize,
    pub behalten: usize,
}

/// Standardregel [F9]: die älteste Datei behalten (Zeiten mit höchstens
/// 2 Sekunden Abstand gelten als gleich alt); bei Gleichstand den
/// alphabetisch ersten Pfad.
pub fn standard_behalten(g: &Gruppe) -> usize {
    let mut beste = 0;
    for i in 1..g.exemplare.len() {
        let a = &g.exemplare[i].datei;
        let b = &g.exemplare[beste].datei;
        let (ta, tb) = (zeit_ns(a.geaendert), zeit_ns(b.geaendert));
        let aelter = match (ta, tb) {
            (Some(x), Some(y)) if (x - y).abs() > 2_000_000_000 => x < y,
            _ => a.pfad < b.pfad,
        };
        if aelter {
            beste = i;
        }
    }
    beste
}

/// Dateiname für die Quarantäne: "0001_Name.ext", sehr lange Namen gekürzt
/// (Pfadlänge, Architektur 6.4).
fn quarantaene_name(nr: usize, pfad: &Path) -> String {
    let name = pfad.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Datei".into());
    let name = if name.chars().count() > 120 {
        let ext = pfad.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
        let stamm: String = name.chars().take(100).collect();
        format!("{stamm}…{ext}")
    } else {
        name
    };
    format!("{nr:04}_{name}")
}

/// Ordner, unter dem auf einem Laufwerk die Quarantäne liegt.
/// Linux-Systemplatte ("/"): im Benutzerordner, damit keine Root-Rechte
/// nötig sind (Architektur 6.4).
fn quarantaene_basis(info: &plattform::LaufwerkInfo) -> Option<PathBuf> {
    if info.wurzel == Path::new("/") {
        std::env::var_os("HOME").map(PathBuf::from)
    } else {
        Some(info.wurzel.clone())
    }
}

/// Plan: nicht behaltene Duplikate in die Quarantäne ihres Laufwerks.
/// `basis_vorgabe` ersetzt die Laufwerkswurzel (für Tests/Einstellungen).
pub fn quarantaene_planen(e: &Ergebnis, auswahl: &[Auswahl], basis_vorgabe: Option<&Path>) -> Plan {
    let stempel = chrono::Local::now().format("%Y-%m-%d_%H%M").to_string();
    let mut aktionen = Vec::new();
    let mut hinweise = Vec::new();
    // Quarantäne-Ordner je Basis + laufende Nummer
    let mut ordner: Vec<(PathBuf, PathBuf, usize)> = Vec::new(); // (basis, ordner, nr)

    for a in auswahl {
        let Some(g) = e.gruppen.get(a.gruppe) else { continue };
        let Some(behalten) = g.exemplare.get(a.behalten) else { continue };
        let behalten_handle = same_file::Handle::from_path(&behalten.datei.pfad).ok();
        if behalten_handle.is_none() {
            hinweise.push(Fehler {
                pfad: behalten.datei.pfad.clone(),
                meldung: "Zu behaltende Datei nicht mehr vorhanden – Gruppe wird nicht bearbeitet".into(),
            });
            continue;
        }
        for (i, ex) in g.exemplare.iter().enumerate() {
            if i == a.behalten {
                continue;
            }
            let d = &ex.datei;
            let hinweis = |m: &str| Fehler { pfad: d.pfad.clone(), meldung: m.into() };
            if !ex.hardlinks.is_empty() {
                hinweise.push(hinweis("Hat Hardlinks – Verschieben würde keinen Platz frei machen"));
                continue;
            }
            let meta = match fs::symlink_metadata(&d.pfad) {
                Ok(m) if m.is_file() => m,
                Ok(_) => {
                    hinweise.push(hinweis("Ist keine normale Datei mehr"));
                    continue;
                }
                Err(err) => {
                    hinweises_push(&mut hinweise, &d.pfad, &err);
                    continue;
                }
            };
            if meta.len() != d.groesse || zeit_ns(meta.modified().ok()) != zeit_ns(d.geaendert) {
                hinweise.push(hinweis("Seit der Suche verändert – bitte erneut suchen"));
                continue;
            }
            if same_file::Handle::from_path(&d.pfad).ok() == behalten_handle {
                hinweise.push(hinweis("Ist dieselbe Datei wie die zu behaltende (Hardlink)"));
                continue;
            }
            let info = match plattform::laufwerk_von(&d.pfad, &meta) {
                Ok(i) => i,
                Err(err) => {
                    hinweise.push(hinweis(&format!("Laufwerk nicht erkannt: {err}")));
                    continue;
                }
            };
            if info.nur_lesbar {
                hinweise.push(hinweis(
                    "Laufwerk ist nur lesbar eingebunden (unter Linux z. B. nach Windows-Schnellstart) – keine Änderung möglich",
                ));
                continue;
            }
            let Some(basis) = basis_vorgabe.map(Path::to_path_buf).or_else(|| quarantaene_basis(&info)) else {
                hinweise.push(hinweis("Kein Ort für die Quarantäne gefunden"));
                continue;
            };
            let gleich = plattform::gleiches_laufwerk(&d.pfad, &basis).unwrap_or(false);
            if !gleich && basis_vorgabe.is_none() {
                hinweise.push(hinweis("Quarantäne läge auf einem anderen Laufwerk – übersprungen"));
                continue;
            }
            let pos = match ordner.iter().position(|(b, _, _)| *b == basis) {
                Some(p) => p,
                None => {
                    let mut q = basis.join(QUARANTAENE).join(&stempel);
                    let mut n = 2;
                    while q.exists() {
                        q = basis.join(QUARANTAENE).join(format!("{stempel}_{n}"));
                        n += 1;
                    }
                    ordner.push((basis.clone(), q, 0));
                    ordner.len() - 1
                }
            };
            ordner[pos].2 += 1;
            let ziel = ordner[pos].1.join(quarantaene_name(ordner[pos].2, &d.pfad));
            aktionen.push(GeplanteAktion {
                quelle: d.pfad.clone(),
                ziel,
                datei_id: d.id,
                groesse: d.groesse,
                mtime_ns: zeit_ns(d.geaendert),
                hash: Some(g.hash.clone()),
                gleiches_laufwerk: gleich,
            });
        }
    }
    Plan {
        art: LaufArt::Quarantaene,
        aktionen,
        hinweise,
        zielordner: ordner.into_iter().map(|(_, o, _)| o).collect(),
        bezug: None,
    }
}

fn hinweises_push(h: &mut Vec<Fehler>, p: &Path, e: &io::Error) {
    h.push(Fehler { pfad: p.to_path_buf(), meldung: fehlertext(e) });
}

// ------------------------------------------------------------ Ausführung --

/// Ergebnis einer Ausführung.
#[derive(Debug, Clone, Default)]
pub struct LaufBericht {
    pub lauf_id: i64,
    pub erfolgreich: u64,
    pub bytes: u64,
    pub fehler: Vec<Fehler>,
    /// Wegen Abbruch nicht mehr ausgeführt.
    pub nicht_ausgefuehrt: u64,
    pub dauer: Duration,
}

/// Neuen Namen bilden, falls der Zielname belegt ist: "Name (2).ext" [F13].
fn nummeriert(ziel: &Path, n: u32) -> PathBuf {
    if n <= 1 {
        return ziel.to_path_buf();
    }
    let stamm = ziel.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let name = match ziel.extension() {
        Some(e) => format!("{stamm} ({n}).{}", e.to_string_lossy()),
        None => format!("{stamm} ({n})"),
    };
    ziel.with_file_name(name)
}

/// Kopiert `quelle` in die bereits reservierte Datei `ziel`, schreibt auf
/// die Platte und prüft die Kopie durch erneutes Lesen (BLAKE3).
fn kopieren_und_pruefen(quelle: &Path, mut ziel_datei: File, ziel: &Path) -> io::Result<()> {
    let mut q = File::open(quelle)?;
    let mut h_quelle = blake3::Hasher::new();
    let mut puffer = vec![0u8; 1024 * 1024];
    loop {
        let n = q.read(&mut puffer)?;
        if n == 0 {
            break;
        }
        h_quelle.update(&puffer[..n]);
        ziel_datei.write_all(&puffer[..n])?;
    }
    ziel_datei.sync_all()?;
    if let Ok(t) = q.metadata().and_then(|m| m.modified()) {
        let _ = ziel_datei.set_modified(t);
    }
    drop(ziel_datei);
    let mut z = File::open(ziel)?;
    let mut h_ziel = blake3::Hasher::new();
    loop {
        let n = z.read(&mut puffer)?;
        if n == 0 {
            break;
        }
        h_ziel.update(&puffer[..n]);
    }
    if h_quelle.finalize() != h_ziel.finalize() {
        return Err(io::Error::other("Kopie stimmt nicht mit dem Original überein"));
    }
    Ok(())
}

/// Eine Zeile im Manifest der Quarantäne (Ursprungsort jeder Datei) [S2].
fn manifest_schreiben(ziel: &Path, quelle: &Path, groesse: u64, hash: Option<&str>) {
    let Some(ordner) = ziel.parent() else { return };
    let zeile = format!(
        "{{\"datei\":{},\"ursprung\":{},\"groesse\":{},\"hash\":{},\"zeit\":{}}}\n",
        json_text(&ziel.file_name().unwrap_or_default().to_string_lossy()),
        json_text(&quelle.display().to_string()),
        groesse,
        hash.map(json_text).unwrap_or_else(|| "null".into()),
        json_text(&chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string()),
    );
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(ordner.join(MANIFEST)) {
        let _ = f.write_all(zeile.as_bytes());
        let _ = f.sync_all();
    }
}

fn json_text(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// Nach erfolgreicher Bewegung: Journal abschließen und Datei-Eintrag
/// in DERSELBEN Transaktion nachführen (Architektur 6.2).
fn abschliessen(
    db: &Datenbank,
    id: i64,
    datei_id: Option<i64>,
    ziel: &Path,
    gleiches_laufwerk: bool,
) -> Result<(), Fehlschlag> {
    db.anfangen()?;
    let r = (|| -> datenbank::rusqlite::Result<()> {
        db.aktion_zustand(id, "abgeschlossen", Some(&plattform::pfad_zu_bytes(ziel)), None)?;
        if let Some(did) = datei_id {
            match db.datei_laufwerk(did)? {
                Some((_, wurzel)) if gleiches_laufwerk => {
                    let wurzel = plattform::bytes_zu_pfad(&wurzel);
                    match ziel.strip_prefix(&wurzel) {
                        Ok(rel) => db.datei_umbenannt(did, &plattform::pfad_zu_bytes(rel))?,
                        Err(_) => db.datei_entfernen(did)?,
                    }
                }
                Some(_) => db.datei_entfernen(did)?,
                None => {}
            }
        }
        Ok(())
    })();
    match r {
        Ok(()) => Ok(db.festschreiben()?),
        Err(e) => {
            let _ = db.verbindung.execute_batch("ROLLBACK");
            Err(e.into())
        }
    }
}

/// Führt eine einzelne Aktion aus. Fehler betreffen nur diese Datei [S6].
fn einzeln(db: &Datenbank, id: i64, a: &GeplanteAktion) -> Result<PathBuf, String> {
    // 1. Quelle unverändert?
    let meta = fs::symlink_metadata(&a.quelle).map_err(|e| fehlertext(&e))?;
    if !meta.is_file() || meta.len() != a.groesse {
        return Err("Datei wurde seit der Planung verändert".into());
    }
    if a.mtime_ns.is_some() && zeit_ns(meta.modified().ok()) != a.mtime_ns {
        return Err("Datei wurde seit der Planung verändert".into());
    }
    if let Some(p) = a.ziel.parent() {
        fs::create_dir_all(p).map_err(|e| format!("Zielordner kann nicht angelegt werden: {}", fehlertext(&e)))?;
    }
    // 2. Zielnamen reservieren – Journal zuerst, dann Platzhalter "nur neu anlegen"
    let mut n = 1;
    let (ziel, platzhalter) = loop {
        let kandidat = nummeriert(&a.ziel, n);
        db.aktion_zustand(id, "reserviert", Some(&plattform::pfad_zu_bytes(&kandidat)), None)
            .map_err(|e| e.to_string())?;
        match OpenOptions::new().write(true).create_new(true).open(&kandidat) {
            Ok(f) => break (kandidat, f),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && n < 999 => n += 1,
            Err(e) => {
                let _ = db.aktion_zustand(id, "fehler", None, Some(&fehlertext(&e)));
                return Err(format!("Ziel kann nicht angelegt werden: {}", fehlertext(&e)));
            }
        }
    };
    // 3. Bewegen
    if a.gleiches_laufwerk {
        drop(platzhalter);
        // ersetzt nur den eigenen, leeren Platzhalter
        if let Err(e) = fs::rename(&a.quelle, &ziel) {
            platzhalter_entfernen(&ziel);
            return Err(format!("Verschieben fehlgeschlagen: {}", fehlertext(&e)));
        }
    } else {
        if let Err(e) = kopieren_und_pruefen(&a.quelle, platzhalter, &ziel) {
            let _ = fs::remove_file(&ziel); // eigene, unvollständige Kopie
            return Err(format!("Kopieren fehlgeschlagen: {}", fehlertext(&e)));
        }
        db.aktion_zustand(id, "kopiert", None, None).map_err(|e| e.to_string())?;
        if let Err(e) = fs::remove_file(&a.quelle) {
            return Err(format!("Kopie ist fertig, Original konnte nicht entfernt werden: {}", fehlertext(&e)));
        }
    }
    Ok(ziel)
}

/// Leeren Platzhalter entfernen – nur wenn er wirklich leer ist.
fn platzhalter_entfernen(p: &Path) {
    if fs::symlink_metadata(p).map(|m| m.is_file() && m.len() == 0).unwrap_or(false) {
        let _ = fs::remove_file(p);
    }
}

/// Führt einen Plan aus. Abbruch wirkt nur zwischen zwei Dateien,
/// nie mitten in einer Aktion.
pub fn ausfuehren(
    plan: &Plan,
    datenbank: &Path,
    abbruch: &AtomicBool,
    melde: &mut dyn FnMut(Fortschritt),
) -> Result<LaufBericht, Fehlschlag> {
    let start = Instant::now();
    let db = Datenbank::oeffnen(datenbank)?;
    // Journal-Schreibvorgänge sofort und vollständig auf die Platte [Architektur 4].
    db.verbindung.pragma_update(None, "synchronous", "FULL")?;
    let lauf = db.lauf_beginnen(plan.art.text(), plan.bezug)?;

    // Alle Aktionen als "geplant" ins Journal
    db.anfangen()?;
    let mut ids = Vec::with_capacity(plan.aktionen.len());
    for (nr, a) in plan.aktionen.iter().enumerate() {
        ids.push(db.aktion_anlegen(
            lauf,
            nr as i64 + 1,
            if a.gleiches_laufwerk { "umbenennen" } else { "kopieren" },
            &plattform::pfad_zu_bytes(&a.quelle),
            &plattform::pfad_zu_bytes(&a.ziel),
            a.datei_id,
            a.groesse,
            a.mtime_ns,
            a.hash.as_deref(),
        )?);
    }
    db.festschreiben()?;

    let mut bericht = LaufBericht { lauf_id: lauf, ..Default::default() };
    let gesamt = plan.aktionen.len() as u64;
    let bytes_gesamt = plan.bytes();
    let mut letzte = Instant::now() - Duration::from_secs(1);
    let mut abgebrochen = false;
    for (i, (a, id)) in plan.aktionen.iter().zip(&ids).enumerate() {
        if abbruch.load(Ordering::Relaxed) {
            abgebrochen = true;
            bericht.nicht_ausgefuehrt = gesamt - i as u64;
            break;
        }
        if letzte.elapsed() >= Duration::from_millis(100) || a.groesse >= 1024 * 1024 {
            letzte = Instant::now();
            melde(Fortschritt {
                phase: Phase::Verschieben,
                dateien_erledigt: i as u64,
                dateien_gesamt: gesamt,
                bytes_erledigt: bericht.bytes,
                bytes_gesamt,
                aktuell: Some(a.quelle.clone()),
            });
        }
        match einzeln(&db, *id, a) {
            Ok(ziel) => {
                abschliessen(&db, *id, a.datei_id, &ziel, a.gleiches_laufwerk)?;
                if plan.art == LaufArt::Quarantaene {
                    manifest_schreiben(&ziel, &a.quelle, a.groesse, a.hash.as_deref());
                }
                bericht.erfolgreich += 1;
                bericht.bytes += a.groesse;
            }
            Err(m) => {
                let _ = db.aktion_zustand(*id, "fehler", None, Some(&m));
                bericht.fehler.push(Fehler { pfad: a.quelle.clone(), meldung: m });
            }
        }
    }

    if plan.art == LaufArt::Rueckgaengig {
        // leere Quarantäne-Ordner aufräumen
        let mut ordner: Vec<&Path> = plan.aktionen.iter().filter_map(|a| a.quelle.parent()).collect();
        ordner.sort();
        ordner.dedup();
        for o in ordner {
            ordner_aufraeumen(o);
        }
        if let (Some(b), true, false) = (plan.bezug, bericht.fehler.is_empty(), abgebrochen) {
            db.lauf_status(b, "rueckgaengig_gemacht")?;
        }
    }
    let status = if abgebrochen {
        "abgebrochen"
    } else if bericht.fehler.is_empty() {
        "fertig"
    } else {
        "mit_fehlern"
    };
    db.lauf_status(lauf, status)?;
    bericht.dauer = start.elapsed();
    if abgebrochen {
        // Fortschritt melden, Ergebnis trotzdem zurückgeben
        melde(Fortschritt {
            phase: Phase::Verschieben,
            dateien_erledigt: gesamt - bericht.nicht_ausgefuehrt,
            dateien_gesamt: gesamt,
            bytes_erledigt: bericht.bytes,
            bytes_gesamt,
            aktuell: None,
        });
    }
    Ok(bericht)
}

/// Quarantäne-Ordner entfernen, wenn nur noch das Manifest darin liegt;
/// danach auch den leeren "_Quarantaene"-Ordner.
fn ordner_aufraeumen(o: &Path) {
    let Ok(inhalt) = fs::read_dir(o) else { return };
    let namen: Vec<_> = inhalt.flatten().map(|e| e.file_name()).collect();
    if namen.iter().all(|n| n == MANIFEST) {
        let _ = fs::remove_file(o.join(MANIFEST));
        let _ = fs::remove_dir(o);
        if let Some(p) = o.parent() {
            if p.file_name().is_some_and(|n| n == QUARANTAENE) {
                let _ = fs::remove_dir(p); // nur wenn leer
            }
        }
    }
}

// ------------------------------------------------ Wiederherstellung [S8] --

/// Beim Programmstart: Aktionen, die bei einem Absturz/Stromausfall mitten
/// in der Ausführung waren, sauber zu Ende bringen oder zurückrollen.
/// Liefert verständliche Meldungen über das, was getan wurde.
pub fn nach_absturz_aufraeumen(datenbank: &Path) -> Result<Vec<String>, Fehlschlag> {
    if !datenbank.exists() {
        return Ok(Vec::new());
    }
    let db = Datenbank::oeffnen(datenbank)?;
    db.verbindung.pragma_update(None, "synchronous", "FULL")?;
    let mut meldungen = Vec::new();
    for a in db.offene_aktionen()? {
        let quelle = plattform::bytes_zu_pfad(&a.quelle);
        let ziel = plattform::bytes_zu_pfad(&a.ziel);
        let q_da = fs::symlink_metadata(&quelle).is_ok();
        let z_meta = fs::symlink_metadata(&ziel).ok();
        let gleich = a.art == "umbenennen";
        match a.zustand.as_str() {
            "reserviert" if q_da => {
                // Bewegung nicht erfolgt (oder Kopie unvollständig): eigenen
                // Platzhalter bzw. eigene Teilkopie entfernen.
                if gleich {
                    platzhalter_entfernen(&ziel);
                } else if z_meta.is_some() {
                    let _ = fs::remove_file(&ziel);
                }
                db.aktion_zustand(a.id, "zurueckgerollt", None, Some("Nach Absturz zurückgerollt"))?;
                meldungen.push(format!("Zurückgerollt (Datei unverändert am Ursprungsort): {}", quelle.display()));
            }
            "reserviert" if gleich && z_meta.as_ref().is_some_and(|m| m.len() == a.groesse) => {
                abschliessen(&db, a.id, a.datei_id, &ziel, true)?;
                meldungen.push(format!("Abgeschlossen: {} -> {}", quelle.display(), ziel.display()));
            }
            "kopiert" => {
                if q_da {
                    if let Err(e) = fs::remove_file(&quelle) {
                        meldungen.push(format!(
                            "Original konnte nicht entfernt werden ({}): {}",
                            fehlertext(&e),
                            quelle.display()
                        ));
                        continue;
                    }
                }
                abschliessen(&db, a.id, a.datei_id, &ziel, false)?;
                meldungen.push(format!("Abgeschlossen (Kopie war bereits geprüft): {}", ziel.display()));
            }
            _ => {
                meldungen.push(format!(
                    "Weder Original noch Ziel gefunden – Laufwerk getrennt? Wird beim nächsten Start erneut geprüft: {}",
                    quelle.display()
                ));
            }
        }
    }
    for lauf in db.laufende_laeufe()? {
        db.lauf_status(lauf, "abgebrochen")?;
    }
    Ok(meldungen)
}

// ------------------------------------------------------- Rückgängig [S4] --

/// Plan, um einen Lauf zurückzudrehen: jede abgeschlossene Bewegung in
/// umgekehrter Reihenfolge an den Ursprungsort zurück.
pub fn rueckgaengig_planen(datenbank: &Path, lauf: i64) -> Result<Plan, Fehlschlag> {
    let db = Datenbank::oeffnen(datenbank)?;
    let mut aktionen = Vec::new();
    let mut hinweise = Vec::new();
    let mut liste: Vec<AktionEintrag> =
        db.aktionen_von(lauf)?.into_iter().filter(|a| a.zustand == "abgeschlossen").collect();
    liste.reverse();
    for a in liste {
        let jetzt = plattform::bytes_zu_pfad(&a.ziel);
        let ursprung = plattform::bytes_zu_pfad(&a.quelle);
        match fs::symlink_metadata(&jetzt) {
            Ok(m) if m.is_file() && m.len() == a.groesse => {}
            Ok(_) => {
                hinweise
                    .push(Fehler {
                        pfad: jetzt, meldung: "Wurde inzwischen verändert – nicht zurückgeholt".into()
                    });
                continue;
            }
            Err(e) => {
                hinweise.push(Fehler { pfad: jetzt, meldung: fehlertext(&e) });
                continue;
            }
        }
        if fs::symlink_metadata(&ursprung).is_ok() {
            hinweise.push(Fehler {
                pfad: ursprung,
                meldung: "Am Ursprungsort liegt inzwischen eine andere Datei – bleibt in der Quarantäne".into(),
            });
            continue;
        }
        let gleich = plattform::gleiches_laufwerk(&jetzt, &ursprung).unwrap_or(false);
        let mtime = fs::metadata(&jetzt).ok().and_then(|m| m.modified().ok());
        aktionen.push(GeplanteAktion {
            quelle: jetzt,
            ziel: ursprung,
            datei_id: a.datei_id,
            groesse: a.groesse,
            mtime_ns: zeit_ns(mtime),
            hash: a.hash,
            gleiches_laufwerk: gleich,
        });
    }
    Ok(Plan { art: LaufArt::Rueckgaengig, aktionen, hinweise, zielordner: Vec::new(), bezug: Some(lauf) })
}

// ------------------------------------------------- Quarantäne verwalten --

/// Ein Quarantäne-Lauf mit seinen Ordnern.
#[derive(Debug, Clone)]
pub struct QuarantaeneLauf {
    pub lauf: LaufEintrag,
    pub ordner: Vec<PathBuf>,
    /// Zeitpunkt des Laufs (Ortszeit)
    pub zeitpunkt: String,
}

/// Alle Quarantäne-Läufe, deren Dateien noch in der Quarantäne liegen.
pub fn quarantaene_laeufe(datenbank: &Path) -> Result<Vec<QuarantaeneLauf>, Fehlschlag> {
    if !datenbank.exists() {
        return Ok(Vec::new());
    }
    let db = Datenbank::oeffnen(datenbank)?;
    let mut v = Vec::new();
    for l in db.laeufe()? {
        if l.art != "quarantaene" || l.anzahl == 0 || matches!(l.status.as_str(), "rueckgaengig_gemacht" | "geleert") {
            continue;
        }
        let mut ordner: Vec<PathBuf> = db
            .aktionen_von(l.id)?
            .iter()
            .filter(|a| a.zustand == "abgeschlossen")
            .filter_map(|a| plattform::bytes_zu_pfad(&a.ziel).parent().map(Path::to_path_buf))
            .collect();
        ordner.sort();
        ordner.dedup();
        let zeitpunkt = chrono::DateTime::from_timestamp(l.start, 0)
            .map(|t| t.with_timezone(&chrono::Local).format("%d.%m.%Y %H:%M").to_string())
            .unwrap_or_default();
        v.push(QuarantaeneLauf { lauf: l, ordner, zeitpunkt });
    }
    Ok(v)
}

/// "Quarantäne leeren" [S7]: Dateien eines Quarantäne-Laufs ENDGÜLTIG
/// löschen. Nur nach ausdrücklicher Bestätigung in der Oberfläche aufrufen.
/// Gelöscht wird nur, was im Journal steht UND in einem Quarantäne-Ordner liegt.
pub fn quarantaene_leeren(datenbank: &Path, lauf: i64) -> Result<LaufBericht, Fehlschlag> {
    let start = Instant::now();
    let db = Datenbank::oeffnen(datenbank)?;
    let mut bericht = LaufBericht { lauf_id: lauf, ..Default::default() };
    let mut ordner = Vec::new();
    for a in db.aktionen_von(lauf)?.into_iter().filter(|a| a.zustand == "abgeschlossen") {
        let p = plattform::bytes_zu_pfad(&a.ziel);
        let in_quarantaene = p.components().any(|c| c.as_os_str() == QUARANTAENE);
        if !in_quarantaene {
            bericht
                .fehler
                .push(Fehler {
                    pfad: p, meldung: "Liegt nicht in einem Quarantäne-Ordner – nicht gelöscht".into()
                });
            continue;
        }
        match fs::symlink_metadata(&p) {
            Ok(m) if m.is_file() => match fs::remove_file(&p) {
                Ok(()) => {
                    bericht.erfolgreich += 1;
                    bericht.bytes += m.len();
                }
                Err(e) => bericht.fehler.push(Fehler { pfad: p.clone(), meldung: fehlertext(&e) }),
            },
            Ok(_) => bericht
                .fehler
                .push(Fehler { pfad: p.clone(), meldung: "Keine normale Datei – nicht gelöscht".into() }),
            Err(_) => {} // bereits weg (z. B. von Hand gelöscht)
        }
        if let Some(o) = p.parent() {
            ordner.push(o.to_path_buf());
        }
    }
    ordner.sort();
    ordner.dedup();
    for o in &ordner {
        ordner_aufraeumen(o);
    }
    db.lauf_status(lauf, if bericht.fehler.is_empty() { "geleert" } else { "mit_fehlern" })?;
    bericht.dauer = start.elapsed();
    Ok(bericht)
}

/// Zeitpunkt aus der Datenbank (für Anzeigen).
pub fn zeit_text(ns: Option<i64>) -> String {
    crate::format::zeitpunkt(ns_zeit(ns))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nummerierte_namen() {
        assert_eq!(nummeriert(Path::new("/a/Rechnung.pdf"), 1), Path::new("/a/Rechnung.pdf"));
        assert_eq!(nummeriert(Path::new("/a/Rechnung.pdf"), 2), Path::new("/a/Rechnung (2).pdf"));
        assert_eq!(nummeriert(Path::new("/a/LIESMICH"), 3), Path::new("/a/LIESMICH (3)"));
    }

    #[test]
    fn lange_namen_werden_gekuerzt() {
        let lang = "x".repeat(300) + ".jpg";
        let n = quarantaene_name(7, Path::new(&lang));
        assert!(n.starts_with("0007_"));
        assert!(n.ends_with(".jpg"));
        assert!(n.chars().count() < 120);
    }

    #[test]
    fn json_escapes() {
        assert_eq!(json_text("a\"b\\c"), "\"a\\\"b\\\\c\"");
    }
}
