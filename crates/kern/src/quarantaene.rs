//! Quarantäne mit eigenem Journal auf der Festplatte (M4).
//!
//! Jeder Quarantäne-Ordner enthält eine Datei `manifest.jsonl`. Sie ist für
//! Zurückholen und Löschen maßgeblich – unabhängig von der Datenbank des
//! jeweiligen Computers. So lässt sich eine Quarantäne auf einer externen
//! Festplatte an jedem Computer zurückholen, auch wenn die Datenbank fehlt.
//!
//! Aufbau: eine JSON-Zeile je Ereignis
//!   {"art":"verschoben","datei":"0001_Foto.jpg","ursprung":"E:\\Fotos\\Foto.jpg",
//!    "ursprung_rel":"Foto.jpg","groesse":123,"hash":"...","zeit":"..."}
//!   {"art":"zurueckgeholt","datei":"0001_Foto.jpg","zeit":"..."}
//!   {"art":"geloescht","datei":"0001_Foto.jpg","zeit":"..."}
//! `ursprung_rel` ist relativ zu dem Ordner, in dem `_Quarantaene` liegt –
//! damit klappt das Zurückholen auch, wenn die Platte an einem anderen
//! Computer einen anderen Laufwerksbuchstaben hat.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::aktionen::{GeplanteAktion, LaufArt, LaufBericht, Plan};
use crate::modell::Fehler;
use crate::scan::fehlertext;

/// Name des Quarantäne-Ordners [S2].
pub const QUARANTAENE: &str = "_Quarantaene";
pub const MANIFEST: &str = "manifest.jsonl";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Eintrag {
    #[serde(default = "verschoben")]
    art: String,
    datei: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    ursprung: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ursprung_rel: Option<String>,
    #[serde(default, skip_serializing_if = "is_null")]
    groesse: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hash: Option<String>,
    #[serde(default)]
    zeit: String,
}

fn verschoben() -> String {
    "verschoben".into()
}

fn is_null(n: &u64) -> bool {
    *n == 0
}

/// Ordner, in dem `_Quarantaene` liegt (Bezug für `ursprung_rel`).
fn basis_von(quarantaene_ordner: &Path) -> Option<&Path> {
    quarantaene_ordner.parent()?.parent()
}

fn anhaengen(ordner: &Path, e: &Eintrag) -> std::io::Result<()> {
    let mut zeile = serde_json::to_string(e).map_err(std::io::Error::other)?;
    zeile.push('\n');
    let mut f = OpenOptions::new().create(true).append(true).open(ordner.join(MANIFEST))?;
    f.write_all(zeile.as_bytes())?;
    f.sync_all()
}

fn jetzt() -> String {
    chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

/// Vor dem Verschieben eintragen (Manifest zuerst, Architektur 6.2).
pub fn verschoben_eintragen(ziel: &Path, quelle: &Path, groesse: u64, hash: Option<&str>) -> std::io::Result<()> {
    let ordner = ziel.parent().ok_or_else(|| std::io::Error::other("kein Ordner"))?;
    let ursprung_rel = basis_von(ordner)
        .and_then(|b| quelle.strip_prefix(b).ok())
        .map(|r| r.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/"));
    anhaengen(
        ordner,
        &Eintrag {
            art: verschoben(),
            datei: ziel.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            ursprung: quelle.display().to_string(),
            ursprung_rel,
            groesse,
            hash: hash.map(str::to_string),
            zeit: jetzt(),
        },
    )
}

/// Ereignis "zurueckgeholt" oder "geloescht" eintragen.
pub fn ereignis_eintragen(datei: &Path, art: &str) -> std::io::Result<()> {
    let ordner = datei.parent().ok_or_else(|| std::io::Error::other("kein Ordner"))?;
    if !ordner.join(MANIFEST).exists() {
        return Ok(());
    }
    anhaengen(
        ordner,
        &Eintrag {
            art: art.into(),
            datei: datei.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            ursprung: String::new(),
            ursprung_rel: None,
            groesse: 0,
            hash: None,
            zeit: jetzt(),
        },
    )
}

/// Eine Datei, die gerade in der Quarantäne liegt.
#[derive(Debug, Clone)]
pub struct QDatei {
    pub datei: PathBuf,
    /// Wohin sie zurückgeholt würde (auf diesem Computer).
    pub ursprung: PathBuf,
    pub groesse: u64,
    pub hash: Option<String>,
}

/// Ein Quarantäne-Ordner, gelesen aus seinem Manifest.
#[derive(Debug, Clone)]
pub struct QuarantaeneOrdner {
    pub pfad: PathBuf,
    pub dateien: Vec<QDatei>,
    pub bytes: u64,
    /// Zeitpunkt aus dem Ordnernamen bzw. dem ersten Eintrag
    pub zeitpunkt: String,
}

/// Manifest lesen. Gezählt wird nur, was laut Manifest noch in der
/// Quarantäne liegt UND tatsächlich mit passender Größe vorhanden ist.
pub fn lesen(ordner: &Path) -> std::io::Result<QuarantaeneOrdner> {
    let text = fs::read_to_string(ordner.join(MANIFEST))?;
    let basis = basis_von(ordner).map(Path::to_path_buf);
    let mut stand: BTreeMap<String, Option<Eintrag>> = BTreeMap::new();
    let mut zeitpunkt = String::new();
    for zeile in text.lines().filter(|z| !z.trim().is_empty()) {
        let Ok(e) = serde_json::from_str::<Eintrag>(zeile) else { continue };
        if zeitpunkt.is_empty() {
            zeitpunkt = chrono::NaiveDateTime::parse_from_str(&e.zeit, "%Y-%m-%d %H:%M:%S")
                .map(|t| t.format("%d.%m.%Y %H:%M").to_string())
                .unwrap_or_else(|_| e.zeit.clone());
        }
        match e.art.as_str() {
            "verschoben" => {
                stand.insert(e.datei.clone(), Some(e));
            }
            _ => {
                stand.insert(e.datei.clone(), None);
            }
        }
    }
    let mut dateien = Vec::new();
    for (name, e) in stand {
        let Some(e) = e else { continue };
        let pfad = ordner.join(&name);
        match fs::symlink_metadata(&pfad) {
            Ok(m) if m.is_file() && m.len() == e.groesse => {}
            _ => continue, // fehlt, leerer Platzhalter oder verändert
        }
        let ursprung = match (&e.ursprung_rel, &basis) {
            (Some(rel), Some(b)) => rel.split('/').fold(b.clone(), |p, teil| p.join(teil)),
            _ => PathBuf::from(&e.ursprung),
        };
        dateien.push(QDatei { datei: pfad, ursprung, groesse: e.groesse, hash: e.hash });
    }
    let bytes = dateien.iter().map(|d| d.groesse).sum();
    Ok(QuarantaeneOrdner { pfad: ordner.to_path_buf(), dateien, bytes, zeitpunkt })
}

/// Quarantäne-Ordner suchen: in `orte` selbst (falls es ein
/// `_Quarantaene`-Ordner ist) und in `<ort>/_Quarantaene/*`.
pub fn finden(orte: &[PathBuf]) -> Vec<QuarantaeneOrdner> {
    let mut kandidaten: Vec<PathBuf> = Vec::new();
    for ort in orte {
        let q = if ort.file_name().is_some_and(|n| n == QUARANTAENE) { ort.clone() } else { ort.join(QUARANTAENE) };
        if let Ok(rd) = fs::read_dir(&q) {
            for e in rd.flatten() {
                let p = e.path();
                if p.join(MANIFEST).is_file() {
                    kandidaten.push(plattform::normalisieren(&p).unwrap_or(p));
                }
            }
        }
        if ort.join(MANIFEST).is_file() {
            kandidaten.push(plattform::normalisieren(ort).unwrap_or(ort.clone()));
        }
    }
    kandidaten.sort();
    kandidaten.dedup();
    let mut v: Vec<QuarantaeneOrdner> =
        kandidaten.iter().filter_map(|k| lesen(k).ok()).filter(|q| !q.dateien.is_empty()).collect();
    v.sort_by(|a, b| b.pfad.file_name().cmp(&a.pfad.file_name()));
    v
}

/// Plan zum Zurückholen aller Dateien eines Quarantäne-Ordners.
pub fn rueckholen_planen(q: &QuarantaeneOrdner) -> Plan {
    let mut aktionen = Vec::new();
    let mut hinweise = Vec::new();
    for d in &q.dateien {
        if fs::symlink_metadata(&d.ursprung).is_ok() {
            hinweise.push(Fehler {
                pfad: d.ursprung.clone(),
                meldung: "Am Ursprungsort liegt inzwischen eine andere Datei – bleibt in der Quarantäne".into(),
            });
            continue;
        }
        let mtime = fs::metadata(&d.datei).ok().and_then(|m| m.modified().ok());
        aktionen.push(GeplanteAktion {
            quelle: d.datei.clone(),
            ziel: d.ursprung.clone(),
            datei_id: None,
            groesse: d.groesse,
            mtime_ns: crate::scan::zeit_ns(mtime),
            hash: d.hash.clone(),
            gleiches_laufwerk: plattform::gleiches_laufwerk(&d.datei, &d.ursprung).unwrap_or(false),
            quelle_behalten: false,
        });
    }
    Plan {
        art: LaufArt::Rueckgaengig,
        aktionen,
        hinweise,
        warnungen: Vec::new(),
        zielordner: Vec::new(),
        bezug: None,
        aufraeumen: Vec::new(),
        geschuetzt: Vec::new(),
        fortsetzung_von: None,
    }
}

/// Quarantäne-Ordner entfernen, wenn darin nur noch das Manifest liegt und
/// nichts mehr als "in der Quarantäne" vermerkt ist; danach auch den leeren
/// `_Quarantaene`-Ordner.
pub fn aufraeumen(ordner: &Path) {
    let Ok(inhalt) = fs::read_dir(ordner) else { return };
    let namen: Vec<_> = inhalt.flatten().map(|e| e.file_name()).collect();
    if !namen.iter().all(|n| n == MANIFEST) {
        return;
    }
    if lesen(ordner).map(|q| !q.dateien.is_empty()).unwrap_or(false) {
        return;
    }
    let _ = fs::remove_file(ordner.join(MANIFEST));
    let _ = fs::remove_dir(ordner);
    if let Some(p) = ordner.parent() {
        if p.file_name().is_some_and(|n| n == QUARANTAENE) {
            let _ = fs::remove_dir(p); // nur wenn leer
        }
    }
}

/// "Quarantäne leeren" [S7]: alle Dateien dieses Quarantäne-Ordners
/// ENDGÜLTIG löschen. Nur nach ausdrücklicher Bestätigung aufrufen.
/// Gelöscht wird nur, was laut Manifest in der Quarantäne liegt.
pub fn leeren(q: &QuarantaeneOrdner) -> LaufBericht {
    let start = std::time::Instant::now();
    let mut b = LaufBericht::default();
    for d in &q.dateien {
        if !d.datei.components().any(|c| c.as_os_str() == QUARANTAENE) {
            b.fehler.push(Fehler { pfad: d.datei.clone(), meldung: "Liegt nicht in einem Quarantäne-Ordner".into() });
            continue;
        }
        match fs::remove_file(&d.datei) {
            Ok(()) => {
                let _ = ereignis_eintragen(&d.datei, "geloescht");
                b.erfolgreich += 1;
                b.bytes += d.groesse;
            }
            Err(e) => b.fehler.push(Fehler { pfad: d.datei.clone(), meldung: fehlertext(&e) }),
        }
    }
    aufraeumen(&q.pfad);
    b.dauer = start.elapsed();
    b
}
