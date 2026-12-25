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
use crate::quarantaene;
pub use crate::quarantaene::QUARANTAENE;
use crate::scan::{fehlertext, ns_zeit, zeit_ns};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaufArt {
    Quarantaene,
    Rueckgaengig,
    Sortieren,
    /// Themen-Sortierung mit KI (M6) [F24-F26]
    Themen,
}

impl LaufArt {
    pub fn text(self) -> &'static str {
        match self {
            LaufArt::Quarantaene => "quarantaene",
            LaufArt::Rueckgaengig => "rueckgaengig",
            LaufArt::Sortieren => "sortieren",
            LaufArt::Themen => "themen",
        }
    }
}

/// Wo die Quarantäne angelegt wird (Wunsch Auftraggeber 20.12.2026).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuarantaeneOrt {
    /// Standard: im durchsuchten Ordner, z. B. E:\Fotos\_Quarantaene\...
    Quellordner,
    /// Vom Nutzer gewählter Ordner.
    Eigener(PathBuf),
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
    /// true: nur kopieren, Original bleibt (Sortieren im Kopier-Modus) [F11].
    pub quelle_behalten: bool,
}

/// Ein Plan = der Trockenlauf [S1]: zeigt genau, was passieren wird.
#[derive(Debug, Clone)]
pub struct Plan {
    pub art: LaufArt,
    pub aktionen: Vec<GeplanteAktion>,
    /// Dateien, die NICHT bewegt werden, mit Grund.
    pub hinweise: Vec<Fehler>,
    /// Allgemeine Hinweise zum ganzen Plan (z. B. Cloud-Ordner, anderes Laufwerk).
    pub warnungen: Vec<String>,
    /// Neu anzulegende Zielordner (z. B. Quarantäne je Quellordner).
    pub zielordner: Vec<PathBuf>,
    /// Bei Rückgängig: der zurückzudrehende Lauf.
    pub bezug: Option<i64>,
    /// Nach dem Sortieren leere Ordner hierunter entfernen [F19].
    pub aufraeumen: Vec<PathBuf>,
    /// Vom Nutzer ausgeschlossene Ordner: dort nichts aufräumen (0.9.1).
    pub geschuetzt: Vec<PathBuf>,
    /// Setzt einen unterbrochenen Lauf fort [S9].
    pub fortsetzung_von: Option<i64>,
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

/// Sieht der Name nach einer Kopie aus? ("Kopie von …", "… - Kopie",
/// "Copy of …", "… (1)", "… (2)" usw.)
pub fn sieht_nach_kopie_aus(pfad: &Path) -> bool {
    let stamm = pfad.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
    if ["kopie von", "copy of", " - kopie", " - copy", "(kopie", "kopie (", "_kopie", "_copy"]
        .iter()
        .any(|m| stamm.contains(m))
        || stamm == "kopie"
        || stamm.starts_with("kopie ")
    {
        return true;
    }
    // endet auf "(Zahl)"
    if let Some(rest) = stamm.strip_suffix(')') {
        if let Some(pos) = rest.rfind('(') {
            let zahl = &rest[pos + 1..];
            return !zahl.is_empty() && zahl.chars().all(|c| c.is_ascii_digit());
        }
    }
    false
}

/// Standardregel [F9], in dieser Reihenfolge:
/// 1. eine Datei in einem bevorzugten Ordner (Einstellungen)
/// 2. die älteste Datei (Zeiten mit höchstens 2 s Abstand gelten als gleich alt)
/// 3. ein Name, der nicht nach Kopie aussieht ("Kopie von …", "(1)")
/// 4. der kürzere Pfad
/// 5. der alphabetisch erste Pfad (eindeutig und wiederholbar)
pub fn standard_behalten(g: &Gruppe, bevorzugt: &[PathBuf]) -> usize {
    let besser = |a: &Datei, b: &Datei| -> bool {
        let pa = bevorzugt.iter().any(|o| plattform::liegt_in(&a.pfad, o));
        let pb = bevorzugt.iter().any(|o| plattform::liegt_in(&b.pfad, o));
        if pa != pb {
            return pa;
        }
        if let (Some(x), Some(y)) = (zeit_ns(a.geaendert), zeit_ns(b.geaendert)) {
            if (x - y).abs() > 2_000_000_000 {
                return x < y;
            }
        }
        let (ka, kb) = (sieht_nach_kopie_aus(&a.pfad), sieht_nach_kopie_aus(&b.pfad));
        if ka != kb {
            return !ka;
        }
        let (la, lb) = (a.pfad.as_os_str().len(), b.pfad.as_os_str().len());
        if la != lb {
            return la < lb;
        }
        a.pfad < b.pfad
    };
    let mut beste = 0;
    for i in 1..g.exemplare.len() {
        if besser(&g.exemplare[i].datei, &g.exemplare[beste].datei) {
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

/// Ordner, unter dem die Quarantäne für eine Datei angelegt wird:
/// Standard ist der durchsuchte Quellordner, in dem die Datei liegt.
/// Wurde "/" durchsucht: im Benutzerordner (keine Root-Rechte nötig).
fn quarantaene_basis(e: &Ergebnis, datei: &Path, ort: &QuarantaeneOrt) -> Option<PathBuf> {
    match ort {
        QuarantaeneOrt::Eigener(p) => Some(p.clone()),
        QuarantaeneOrt::Quellordner => {
            let q = e
                .quellen
                .iter()
                .filter(|q| plattform::liegt_in(datei, q))
                .max_by_key(|q| q.components().count())
                .cloned()
                .or_else(|| datei.parent().map(Path::to_path_buf))?;
            if q == Path::new("/") {
                std::env::var_os("HOME").map(PathBuf::from)
            } else {
                Some(q)
            }
        }
    }
}

/// Eine Datei, die in die Quarantäne soll.
struct Wegzulegen<'a> {
    datei: &'a Datei,
    hardlinks: bool,
    hash: Option<&'a str>,
    /// Zu behaltendes Exemplar (bei Duplikaten)
    behalten: Option<std::rc::Rc<same_file::Handle>>,
}

/// Plan: nicht behaltene Duplikate in die Quarantäne (Standard: im
/// jeweiligen Quellordner; sonst im gewählten Ordner).
pub fn quarantaene_planen(e: &Ergebnis, auswahl: &[Auswahl], ort: &QuarantaeneOrt) -> Plan {
    let mut hinweise = Vec::new();
    let mut liste = Vec::new();
    for a in auswahl {
        let Some(g) = e.gruppen.get(a.gruppe) else { continue };
        let Some(behalten) = g.exemplare.get(a.behalten) else { continue };
        let Ok(handle) = same_file::Handle::from_path(&behalten.datei.pfad) else {
            hinweise.push(Fehler {
                pfad: behalten.datei.pfad.clone(),
                meldung: "Zu behaltende Datei nicht mehr vorhanden – Gruppe wird nicht bearbeitet".into(),
            });
            continue;
        };
        let handle = std::rc::Rc::new(handle);
        for (i, ex) in g.exemplare.iter().enumerate() {
            if i != a.behalten {
                liste.push(Wegzulegen {
                    datei: &ex.datei,
                    hardlinks: !ex.hardlinks.is_empty(),
                    hash: Some(&g.hash),
                    behalten: Some(handle.clone()),
                });
            }
        }
    }
    quarantaene_aus_liste(e, liste, ort, hinweise)
}

/// Plan: einzelne, vom Nutzer gewählte Dateien in die Quarantäne
/// (Vorschläge „Kann wahrscheinlich weg“, 0.9).
pub fn quarantaene_einzeln(quellen: &[PathBuf], dateien: &[Datei], ort: &QuarantaeneOrt) -> Plan {
    let e = Ergebnis { quellen: quellen.to_vec(), ..Default::default() };
    let liste = dateien.iter().map(|datei| Wegzulegen { datei, hardlinks: false, hash: None, behalten: None }).collect();
    quarantaene_aus_liste(&e, liste, ort, Vec::new())
}

fn quarantaene_aus_liste(
    e: &Ergebnis,
    liste: Vec<Wegzulegen>,
    ort: &QuarantaeneOrt,
    mut hinweise: Vec<Fehler>,
) -> Plan {
    let stempel = chrono::Local::now().format("%Y-%m-%d_%H%M").to_string();
    let mut aktionen = Vec::new();
    let mut warnungen = Vec::new();
    // Quarantäne-Ordner je Basis + laufende Nummer
    let mut ordner: Vec<(PathBuf, PathBuf, usize)> = Vec::new(); // (basis, ordner, nr)

    for w in liste {
        let d = w.datei;
        let hinweis = |m: &str| Fehler { pfad: d.pfad.clone(), meldung: m.into() };
        if w.hardlinks {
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
        if w.behalten.as_ref().is_some_and(|b| same_file::Handle::from_path(&d.pfad).is_ok_and(|h| h == **b)) {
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
        let Some(basis) = quarantaene_basis(e, &d.pfad, ort) else {
            hinweise.push(hinweis("Kein Ort für die Quarantäne gefunden"));
            continue;
        };
        let gleich = plattform::gleiches_laufwerk(&d.pfad, &basis).unwrap_or(false);
        // Länge am Ziel prüfen [S10] (Quarantäne-Namen sind kurz, der Ort evtl. tief)
        let (ziel_wurzel, ziel_fs) = if gleich {
            (info.wurzel.clone(), info.dateisystem.clone())
        } else {
            let mut p = basis.as_path();
            while !p.exists() {
                match p.parent() {
                    Some(x) => p = x,
                    None => break,
                }
            }
            fs::metadata(p)
                .ok()
                .and_then(|m| plattform::laufwerk_von(p, &m).ok())
                .map(|l| (l.wurzel, l.dateisystem))
                .unwrap_or_default()
        };
        let probe = basis.join(QUARANTAENE).join(&stempel).join(quarantaene_name(9999, &d.pfad));
        if let Some(grund) =
            plattform::pfad_zu_lang(&probe, &ziel_wurzel, plattform::windows_namensregeln(&ziel_fs))
        {
            hinweise.push(hinweis(&grund));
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
            hash: w.hash.map(str::to_string),
            gleiches_laufwerk: gleich,
            quelle_behalten: false,
        });
    }
    let zielordner: Vec<PathBuf> = ordner.into_iter().map(|(_, o, _)| o).collect();
    if aktionen.iter().any(|a| !a.gleiches_laufwerk) {
        let n = aktionen.iter().filter(|a| !a.gleiches_laufwerk).count();
        warnungen.push(format!(
            "{n} Dateien liegen auf einem anderen Laufwerk als die Quarantäne: Sie werden kopiert, geprüft und erst dann am Ursprungsort entfernt. Das dauert länger und braucht freien Platz."
        ));
        let bytes: u64 = aktionen.iter().filter(|a| !a.gleiches_laufwerk).map(|a| a.groesse).sum();
        if let Some(z) = zielordner.first() {
            if let Ok(frei) = plattform::freier_platz(z) {
                if frei < bytes {
                    warnungen.push(format!(
                        "Am Quarantäne-Ort sind nur {} frei, benötigt werden {}.",
                        crate::format::groesse(frei),
                        crate::format::groesse(bytes)
                    ));
                }
            }
        }
    }
    for z in &zielordner {
        if let Some(c) = plattform::cloud_ordner(z) {
            warnungen.push(format!(
                "Die Quarantäne {} liegt in einem {c}-Ordner – verschobene Dateien werden dort hochgeladen.",
                z.display()
            ));
        }
    }
    Plan {
        art: LaufArt::Quarantaene,
        aktionen,
        hinweise,
        warnungen,
        zielordner,
        bezug: None,
        aufraeumen: Vec::new(),
        geschuetzt: Vec::new(),
        fortsetzung_von: None,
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
    /// Angelegte Zielordner (Quarantäne bzw. Sortierziel).
    pub zielordner: Vec<PathBuf>,
    /// Nach dem Sortieren entfernte leere Ordner [F19].
    pub ordner_entfernt: u64,
    /// Ordner/Laufwerk war nicht mehr erreichbar -> Lauf angehalten [S9].
    pub laufwerk_getrennt: Option<PathBuf>,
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
fn einzeln(db: &Datenbank, id: i64, a: &GeplanteAktion, art: LaufArt) -> Result<PathBuf, String> {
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
    // 3. Quarantäne: zuerst ins Manifest auf der Platte (eigenes Journal)
    if art == LaufArt::Quarantaene {
        if let Err(e) = quarantaene::verschoben_eintragen(&ziel, &a.quelle, a.groesse, a.hash.as_deref()) {
            drop(platzhalter);
            platzhalter_entfernen(&ziel);
            return Err(format!("Manifest der Quarantäne kann nicht geschrieben werden: {}", fehlertext(&e)));
        }
    }
    // 4. Bewegen
    if a.gleiches_laufwerk && !a.quelle_behalten {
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
        if a.quelle_behalten {
            return Ok(ziel);
        }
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
    if let Some(alt) = plan.fortsetzung_von {
        db.lauf_status(alt, "fortgesetzt")?;
    }

    // Alle Aktionen als "geplant" ins Journal
    db.anfangen()?;
    let mut ids = Vec::with_capacity(plan.aktionen.len());
    for (nr, a) in plan.aktionen.iter().enumerate() {
        ids.push(db.aktion_anlegen(
            lauf,
            nr as i64 + 1,
            if a.quelle_behalten {
                "kopieren_behalten"
            } else if a.gleiches_laufwerk {
                "umbenennen"
            } else {
                "kopieren"
            },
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
        match einzeln(&db, *id, a, plan.art) {
            Ok(ziel) => {
                let datei_id = if a.quelle_behalten { None } else { a.datei_id };
                abschliessen(&db, *id, datei_id, &ziel, a.gleiches_laufwerk && !a.quelle_behalten)?;
                if plan.art == LaufArt::Rueckgaengig {
                    // im Journal der Quarantäne vermerken (falls die Datei von dort kam)
                    let _ = quarantaene::ereignis_eintragen(&a.quelle, "zurueckgeholt");
                }
                bericht.erfolgreich += 1;
                bericht.bytes += a.groesse;
            }
            Err(m) => {
                // Ist der Quell- oder Zielordner verschwunden? Dann wurde
                // vermutlich ein Laufwerk getrennt: anhalten statt für jede
                // weitere Datei einen Fehler zu erzeugen [S9].
                let quelle_weg = a.quelle.parent().is_some_and(|p| !p.exists());
                let ziel_weg = a.ziel.parent().and_then(|p| p.parent()).is_some_and(|p| !p.exists());
                if quelle_weg || ziel_weg {
                    let _ = db.aktion_zustand(*id, "geplant", None, None);
                    bericht.laufwerk_getrennt = Some(
                        if quelle_weg { a.quelle.parent() } else { a.ziel.parent() }.unwrap_or(&a.quelle).to_path_buf(),
                    );
                    abgebrochen = true;
                    bericht.nicht_ausgefuehrt = gesamt - i as u64;
                    break;
                }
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
            if o.join(quarantaene::MANIFEST).exists() {
                quarantaene::aufraeumen(o);
            } else {
                // Sortier-Ziel <Ziel>/<Kategorie>/<JJJJ>/<MM>: leer gewordene
                // Ordner bis höchstens 4 Ebenen nach oben entfernen.
                let mut d = Some(o);
                for _ in 0..4 {
                    match d {
                        Some(x) if fs::remove_dir(x).is_ok() => d = x.parent(),
                        _ => break,
                    }
                }
            }
        }
        if let (Some(b), true, false) = (plan.bezug, bericht.fehler.is_empty(), abgebrochen) {
            db.lauf_status(b, "rueckgaengig_gemacht")?;
        }
    }
    if matches!(plan.art, LaufArt::Sortieren | LaufArt::Themen) && !abgebrochen {
        for q in &plan.aufraeumen {
            bericht.ordner_entfernt += leere_ordner_entfernen(q, &plan.zielordner, &plan.geschuetzt);
        }
    }
    bericht.zielordner = plan.zielordner.clone();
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

/// Systemdateien, die einen Ordner nicht "belegen" [F19].
const SYSTEMDATEIEN: [&str; 3] = ["thumbs.db", "desktop.ini", ".ds_store"];

/// Leere Ordner unterhalb von `wurzel` entfernen (die Wurzel selbst bleibt).
/// Als leer gilt ein Ordner, der höchstens Systemdateien wie Thumbs.db
/// enthält. Ordner mit Verknüpfungen/Links bleiben stehen [F19].
/// System-, Programm-, versteckte und `geschuetzt`e Ordner werden nicht
/// betreten (0.9.1).
pub fn leere_ordner_entfernen(wurzel: &Path, ausnahmen: &[PathBuf], geschuetzt: &[PathBuf]) -> u64 {
    if plattform::quelle_gesperrt(wurzel) {
        return 0;
    }
    let schutz = plattform::Schutz::zum_verschieben(wurzel, geschuetzt);
    let mut n = 0;
    let mut ordner: Vec<PathBuf> = walkdir::WalkDir::new(wurzel)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| e.depth() == 0 || (e.file_type().is_dir() && schutz.ordner(e.path()).is_none()))
        .flatten()
        .filter(|e| e.depth() > 0)
        .map(|e| e.into_path())
        .collect();
    // Unterordner vor ihren Oberordnern
    ordner.reverse();
    for o in ordner {
        if ausnahmen.iter().any(|a| plattform::liegt_in(&o, a) || plattform::liegt_in(a, &o))
            || o.components().any(|c| c.as_os_str() == QUARANTAENE)
        {
            continue;
        }
        let Ok(rd) = fs::read_dir(&o) else { continue };
        let eintraege: Vec<_> = rd.flatten().collect();
        let nur_system = eintraege.iter().all(|e| {
            e.file_type().map(|t| t.is_file()).unwrap_or(false)
                && SYSTEMDATEIEN.contains(&e.file_name().to_string_lossy().to_lowercase().as_str())
        });
        if !nur_system {
            continue;
        }
        for e in &eintraege {
            let _ = fs::remove_file(e.path());
        }
        if fs::remove_dir(&o).is_ok() {
            n += 1;
        }
    }
    n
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
        let behalten = a.art == "kopieren_behalten";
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
            "kopiert" if behalten => {
                abschliessen(&db, a.id, None, &ziel, false)?;
                meldungen.push(format!("Abgeschlossen (Kopie war bereits geprüft): {}", ziel.display()));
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
    let kopien = liste.iter().filter(|a| a.art == "kopieren_behalten").count();
    if kopien > 0 {
        hinweise.push(Fehler {
            pfad: PathBuf::new(),
            meldung: format!(
                "{kopien} Dateien wurden nur kopiert (Originale sind unverändert). Kopien werden nicht automatisch entfernt – bei Bedarf per Duplikatsuche in die Quarantäne."
            ),
        });
    }
    for a in liste.into_iter().filter(|a| a.art != "kopieren_behalten") {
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
            quelle_behalten: false,
        });
    }
    Ok(Plan {
        art: LaufArt::Rueckgaengig,
        aktionen,
        hinweise,
        warnungen: Vec::new(),
        zielordner: Vec::new(),
        bezug: Some(lauf),
        aufraeumen: Vec::new(),
        geschuetzt: Vec::new(),
        fortsetzung_von: None,
    })
}

// ------------------------------------------- Unterbrochene Läufe [S9] --

/// Abgebrochene Läufe mit noch offenen Dateien: (Lauf, offen, Zeitpunkt)
pub fn offene_laeufe(datenbank: &Path) -> Result<Vec<(LaufEintrag, u64, String)>, Fehlschlag> {
    if !datenbank.exists() {
        return Ok(Vec::new());
    }
    let db = Datenbank::oeffnen(datenbank)?;
    Ok(db
        .offene_laeufe()?
        .into_iter()
        .map(|(l, n)| {
            let t = chrono::DateTime::from_timestamp(l.start, 0)
                .map(|t| t.with_timezone(&chrono::Local).format("%d.%m.%Y %H:%M").to_string())
                .unwrap_or_default();
            (l, n, t)
        })
        .collect())
}

/// Plan für die noch offenen Dateien eines unterbrochenen Laufs.
pub fn fortsetzen_planen(datenbank: &Path, lauf: i64) -> Result<Plan, Fehlschlag> {
    let db = Datenbank::oeffnen(datenbank)?;
    let art = match db.laeufe()?.into_iter().find(|l| l.id == lauf).map(|l| l.art).as_deref() {
        Some("quarantaene") => LaufArt::Quarantaene,
        Some("rueckgaengig") => LaufArt::Rueckgaengig,
        Some("themen") => LaufArt::Themen,
        _ => LaufArt::Sortieren,
    };
    let mut aktionen = Vec::new();
    let mut hinweise = Vec::new();
    for a in db.aktionen_von(lauf)?.into_iter().filter(|a| a.zustand == "geplant") {
        let quelle = plattform::bytes_zu_pfad(&a.quelle);
        match fs::symlink_metadata(&quelle) {
            Ok(m) if m.is_file() && m.len() == a.groesse => {}
            _ => {
                hinweise.push(Fehler { pfad: quelle, meldung: "Nicht mehr vorhanden oder verändert".into() });
                continue;
            }
        }
        aktionen.push(GeplanteAktion {
            quelle,
            ziel: plattform::bytes_zu_pfad(&a.ziel),
            datei_id: a.datei_id,
            groesse: a.groesse,
            mtime_ns: a.mtime_ns,
            hash: a.hash,
            gleiches_laufwerk: a.art == "umbenennen",
            quelle_behalten: a.art == "kopieren_behalten",
        });
    }
    Ok(Plan {
        art,
        aktionen,
        hinweise,
        warnungen: Vec::new(),
        zielordner: Vec::new(),
        bezug: None,
        aufraeumen: Vec::new(),
        geschuetzt: Vec::new(),
        fortsetzung_von: Some(lauf),
    })
}

/// Unterbrochenen Lauf nicht fortsetzen (Hinweis ausblenden).
pub fn lauf_verwerfen(datenbank: &Path, lauf: i64) -> Result<(), Fehlschlag> {
    Datenbank::oeffnen(datenbank)?.lauf_status(lauf, "verworfen")?;
    Ok(())
}

// --------------------------------------------------------------- Verlauf --

/// Sortier-Läufe, die (noch) rückgängig gemacht werden können [S4].
pub fn verlauf(datenbank: &Path) -> Result<Vec<(LaufEintrag, String)>, Fehlschlag> {
    if !datenbank.exists() {
        return Ok(Vec::new());
    }
    let db = Datenbank::oeffnen(datenbank)?;
    Ok(db
        .laeufe()?
        .into_iter()
        .filter(|l| (l.art == "sortieren" || l.art == "themen") && l.anzahl > 0 && l.status != "rueckgaengig_gemacht")
        .map(|l| {
            let t = chrono::DateTime::from_timestamp(l.start, 0)
                .map(|t| t.with_timezone(&chrono::Local).format("%d.%m.%Y %H:%M").to_string())
                .unwrap_or_default();
            (l, t)
        })
        .collect())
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
    fn kopien_erkennen() {
        for k in ["Kopie von IMG_1.jpg", "IMG_1 - Kopie.jpg", "Copy of a.pdf", "Foto (2).jpg", "Foto(1).png"] {
            assert!(sieht_nach_kopie_aus(Path::new(k)), "{k}");
        }
        for k in ["IMG_1.jpg", "Bericht (Entwurf).docx", "Kopierer-Anleitung.pdf"] {
            assert!(!sieht_nach_kopie_aus(Path::new(k)), "{k}");
        }
    }
}
