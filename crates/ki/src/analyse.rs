//! Ablauf der KI-Analyse und Plan der Themen-Sortierung [F24-F28].
//!
//! 1. Dateien sammeln (Fotos und Dokumente; HEIC/RAW übersprungen, E2).
//! 2. Gespeicherte Ergebnisse wiederverwenden [F26].
//! 3. Stufe 1: Regeln (Kamera-Daten, Namen, Stichwörter DE/EN).
//! 4. Stufe 2: Bildmodell für alle Bilder.
//! 5. Stufe 3: Sprachmodell nur für unsichere Fälle (falls gewählt).
//!
//! Es ist immer nur EIN Modell geladen. Jedes Ergebnis wird sofort
//! gespeichert – nach einem Abbruch geht es dort weiter.
//!
//! Danach entsteht ein Plan (Vorschau); verschoben wird erst nach
//! Bestätigung [F25]. Unklare Dateien bleiben, wo sie sind.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use kern::aktionen::{GeplanteAktion, LaufArt, Plan};
use kern::scan::zeit_ns;
use kern::{Fehler, Fehlschlag, Fortschritt, Phase};
use walkdir::WalkDir;

use crate::bild::{self, Bildmodell, Urteil};
use crate::modelle::{self, Modell};
use crate::regeln::{self, Art, Bildmerkmale, DokumentRegel};
use crate::sprache::Sprachmodell;
use crate::text;
use crate::thema::{Befund, Thema, ALLE, SCHWELLE};

#[derive(Debug, Clone)]
pub struct KiOptionen {
    /// Zu ordnende Ordner (meist das Sortier-Ziel, z. B. E:\Fotos\Sortiert).
    pub ordner: Vec<PathBuf>,
    pub datenbank: PathBuf,
    /// Modellordner (None: Standard).
    pub modellordner: Option<PathBuf>,
    /// Kennung des gewählten Sprachmodells; None = nur schnelle Erkennung.
    pub sprachmodell: Option<String>,
    pub ausschluss_ordner: Vec<PathBuf>,
    /// Fotos nach Aufnahmedatum einordnen (wie beim Sortieren).
    pub aufnahmedatum: bool,
}

/// Ergebnis für eine Datei.
#[derive(Debug, Clone)]
pub struct DateiBefund {
    pub pfad: PathBuf,
    pub basis: PathBuf,
    pub groesse: u64,
    pub mtime_ns: i64,
    pub befund: Befund,
}

#[derive(Debug, Clone, Default)]
pub struct KiErgebnis {
    pub dateien: Vec<DateiBefund>,
    pub hinweise: Vec<Fehler>,
    /// HEIC/RAW (E2)
    pub uebersprungen: u64,
    /// Aus der Datenbank übernommen [F26]
    pub wiederverwendet: u64,
    /// Hinweise zu Modellen (nicht gefunden, beschädigt …)
    pub warnungen: Vec<String>,
}

struct Kandidat {
    pfad: PathBuf,
    basis: PathBuf,
    art: Art,
    groesse: u64,
    mtime_ns: i64,
}

enum Offen {
    /// Bild: wartet auf Bildmodell
    Bild(Bildmerkmale),
    /// wartet auf Sprachmodell; Befund gilt, falls keins da ist
    Sprache { ersatz: Befund, text: Option<String> },
}

fn name_bytes(p: &Path) -> Vec<u8> {
    p.file_name().map(|n| n.to_string_lossy().as_bytes().to_vec()).unwrap_or_default()
}

/// Kennung für Entscheidungen des Nutzers in der Datenbank.
pub const NUTZER: &str = "nutzer";

/// Vom Nutzer in der Vorschau weggelassene Dateien merken: Sie werden
/// künftig nicht erneut vorgeschlagen [F26].
pub fn ablehnen(datenbank: &Path, pfade: &[PathBuf]) -> Result<(), Fehlschlag> {
    let db = datenbank::Datenbank::oeffnen(datenbank)?;
    for p in pfade {
        let Ok(meta) = std::fs::metadata(p) else { continue };
        db.ki_speichern(
            &name_bytes(p),
            meta.len(),
            zeit_ns(meta.modified().ok()).unwrap_or(0),
            &datenbank::KiEintrag {
                thema: Thema::Unklar.kennung().into(),
                sicherheit: 0.0,
                stufe: 0,
                modell: NUTZER.into(),
                grund: "vom Nutzer weggelassen".into(),
            },
        )?;
    }
    Ok(())
}

/// Zielordner der Themen unter `basis` – werden nicht erneut durchsucht.
pub fn themenordner(basis: &Path) -> Vec<PathBuf> {
    ALLE.iter().filter_map(|t| t.ordner(basis)).collect()
}

fn sammeln(
    opt: &KiOptionen,
    abbruch: &AtomicBool,
    melde: &mut dyn FnMut(Fortschritt),
    erg: &mut KiErgebnis,
) -> Result<Vec<Kandidat>, Fehlschlag> {
    let namen = plattform::standard_ausschluss_namen();
    let mut liste = Vec::new();
    let mut letzte = Instant::now() - Duration::from_secs(1);
    for basis in &opt.ordner {
        let basis = plattform::normalisieren(basis).unwrap_or_else(|_| basis.clone());
        let ausnahmen = themenordner(&basis);
        let mut it = WalkDir::new(&basis).follow_links(false).into_iter();
        while let Some(e) = it.next() {
            let Ok(e) = e else { continue };
            if abbruch.load(Ordering::Relaxed) {
                return Err(Fehlschlag::Abgebrochen);
            }
            if e.file_type().is_dir() {
                let name = e.file_name().to_string_lossy();
                if e.depth() > 0
                    && (ausnahmen.iter().any(|a| plattform::liegt_in(e.path(), a))
                        || opt.ausschluss_ordner.iter().any(|a| plattform::liegt_in(e.path(), a))
                        || namen.iter().any(|m| plattform::name_passt(&name, m)))
                {
                    it.skip_current_dir();
                }
                continue;
            }
            if !e.file_type().is_file() {
                continue;
            }
            let art = regeln::art(e.path());
            if art == Art::Sonstiges {
                continue;
            }
            if art == Art::BildUebersprungen {
                erg.uebersprungen += 1;
                continue;
            }
            let Ok(meta) = e.metadata() else { continue };
            if plattform::ist_cloud_platzhalter(&meta) || meta.len() == 0 {
                continue;
            }
            if letzte.elapsed() >= Duration::from_millis(100) {
                letzte = Instant::now();
                melde(Fortschritt {
                    phase: Phase::KiRegeln,
                    dateien_erledigt: 0,
                    dateien_gesamt: 0,
                    bytes_erledigt: 0,
                    bytes_gesamt: 0,
                    aktuell: Some(e.path().to_path_buf()),
                });
            }
            liste.push(Kandidat {
                pfad: e.path().to_path_buf(),
                basis: basis.clone(),
                art,
                groesse: meta.len(),
                mtime_ns: zeit_ns(meta.modified().ok()).unwrap_or(0),
            });
        }
    }
    Ok(liste)
}

/// Die gesamte Analyse.
pub fn analysieren(
    opt: &KiOptionen,
    abbruch: &AtomicBool,
    melde: &mut dyn FnMut(Fortschritt),
) -> Result<KiErgebnis, Fehlschlag> {
    let mut erg = KiErgebnis::default();
    let db = datenbank::Datenbank::oeffnen(&opt.datenbank)?;
    let cache = opt.datenbank.parent().map(|p| p.join("ki_cache"));

    // Modelle ermitteln
    let ordner = opt.modellordner.clone().or_else(modelle::ordner);
    let liste: Vec<Modell> = ordner.as_deref().map(modelle::auflisten).unwrap_or_default();
    let bildmodell = modelle::bildmodell(&liste).cloned();
    if bildmodell.is_none() {
        erg.warnungen.push(
            "Bildmodell nicht gefunden (Ordner „modelle“) – Fotos werden nur nach Kamera-Daten und Namen eingeordnet."
                .into(),
        );
    }
    let sprachmodell: Option<Modell> = match &opt.sprachmodell {
        None => None,
        Some(id) => match liste.iter().find(|m| &m.eintrag.id == id && m.vorhanden) {
            Some(m) => Some(m.clone()),
            None => {
                erg.warnungen.push(format!(
                    "Gewähltes Sprachmodell „{id}“ nicht gefunden – nur schnelle Erkennung. Unsichere Dateien bleiben liegen."
                ));
                None
            }
        },
    };
    let signatur = format!(
        "{}|{}",
        bildmodell.as_ref().map(|m| m.eintrag.id.as_str()).unwrap_or(""),
        sprachmodell.as_ref().map(|m| m.eintrag.id.as_str()).unwrap_or("")
    );

    let kandidaten = sammeln(opt, abbruch, melde, &mut erg)?;
    let gesamt = kandidaten.len() as u64;

    // Stufe 1 (und Wiederverwendung)
    let mut offen: Vec<(usize, Offen)> = Vec::new();
    let mut fertig: Vec<Option<Befund>> = vec![None; kandidaten.len()];
    let mut letzte = Instant::now() - Duration::from_secs(1);
    for (i, k) in kandidaten.iter().enumerate() {
        if abbruch.load(Ordering::Relaxed) {
            return Err(Fehlschlag::Abgebrochen);
        }
        if letzte.elapsed() >= Duration::from_millis(100) {
            letzte = Instant::now();
            melde(Fortschritt {
                phase: Phase::KiRegeln,
                dateien_erledigt: i as u64,
                dateien_gesamt: gesamt,
                bytes_erledigt: 0,
                bytes_gesamt: 0,
                aktuell: Some(k.pfad.clone()),
            });
        }
        if let Some(e) = db.ki_ergebnis(&name_bytes(&k.pfad), k.groesse, k.mtime_ns)? {
            let thema = Thema::aus_kennung(&e.thema).unwrap_or(Thema::Unklar);
            if thema != Thema::Unklar || e.modell == signatur || e.modell == NUTZER {
                erg.wiederverwendet += 1;
                fertig[i] =
                    Some(Befund::neu(thema, e.sicherheit as f32, e.stufe as u8, format!("{} (gespeichert)", e.grund)));
                continue;
            }
        }
        match k.art {
            Art::Bild => offen.push((i, Offen::Bild(regeln::bildmerkmale(&k.pfad)))),
            Art::Dokument => {
                let name = k.pfad.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                match text::lesen(&k.pfad) {
                    Some(t) if regeln::text_brauchbar(&t) => match regeln::dokument(&t, &name) {
                        DokumentRegel::Fertig(b) => fertig[i] = Some(b),
                        DokumentRegel::Unsicher(b) => offen.push((i, Offen::Sprache { ersatz: b, text: Some(t) })),
                    },
                    // kein brauchbarer Text (z. B. gescanntes PDF): bleibt liegen [F27]
                    _ => fertig[i] = Some(Befund::unklar(1, "kein lesbarer Text (z. B. eingescanntes PDF)")),
                }
            }
            _ => {}
        }
        if let Some(b) = &fertig[i] {
            speichern(&db, k, b, &signatur)?;
        }
    }

    // Stufe 2: Bildmodell
    let bilder: Vec<usize> =
        offen.iter().enumerate().filter(|(_, (_, o))| matches!(o, Offen::Bild(_))).map(|(j, _)| j).collect();
    let mut modell2: Option<Bildmodell> = None;
    if !bilder.is_empty() {
        if let Some(m) = &bildmodell {
            melde(Fortschritt {
                phase: Phase::KiBild,
                dateien_erledigt: 0,
                dateien_gesamt: bilder.len() as u64,
                bytes_erledigt: 0,
                bytes_gesamt: 0,
                aktuell: None,
            });
            match modelle::pruefen(m, Some(&db)).and_then(|_| {
                Bildmodell::laden(
                    &m.datei("gewichte").unwrap_or_default(),
                    &m.datei("tokenizer").unwrap_or_default(),
                    &m.datei("konfiguration").unwrap_or_default(),
                    cache.as_deref(),
                )
            }) {
                Ok(b) => modell2 = Some(b),
                Err(e) => erg.warnungen.push(format!("Bildmodell nicht nutzbar: {e}")),
            }
        }
    }
    const PAKET: usize = 8;
    for (n, paket) in bilder.chunks(PAKET).enumerate() {
        if abbruch.load(Ordering::Relaxed) {
            return Err(Fehlschlag::Abgebrochen);
        }
        let erstes = &kandidaten[offen[paket[0]].0];
        melde(Fortschritt {
            phase: Phase::KiBild,
            dateien_erledigt: (n * PAKET) as u64,
            dateien_gesamt: bilder.len() as u64,
            bytes_erledigt: 0,
            bytes_gesamt: 0,
            aktuell: Some(erstes.pfad.clone()),
        });
        // Bilder vorbereiten; nicht lesbare gesondert
        let mut daten = Vec::new();
        let mut zu: Vec<usize> = Vec::new();
        for &j in paket {
            let (i, _) = &offen[j];
            match &modell2 {
                Some(_) => match Bildmodell::vorbereiten(&kandidaten[*i].pfad) {
                    Ok(d) => {
                        daten.push(d);
                        zu.push(j);
                    }
                    Err(e) => {
                        erg.hinweise.push(Fehler { pfad: kandidaten[*i].pfad.clone(), meldung: e });
                        offen[j].1 = Offen::Sprache { ersatz: Befund::unklar(2, "Bild nicht lesbar"), text: None };
                    }
                },
                None => zu.push(j),
            }
        }
        let anteile = match &modell2 {
            Some(m) => match m.bewerten(&daten) {
                Ok(a) => a.into_iter().map(Some).collect(),
                Err(e) => {
                    erg.warnungen.push(e);
                    modell2 = None;
                    vec![None; zu.len()]
                }
            },
            None => vec![None; zu.len()],
        };
        for (j, a) in zu.into_iter().zip(anteile) {
            let (i, o) = &mut offen[j];
            let Offen::Bild(merkmale) = o else { continue };
            let urteil = match a {
                Some(a) => bild::zusammenfuehren(merkmale, &a),
                None => match regeln::bild_ohne_modell(merkmale) {
                    Some(b) => Urteil::Fertig(b),
                    None => Urteil::Sprachmodell(Befund::unklar(1, "ohne Bildmodell nicht erkennbar")),
                },
            };
            match urteil {
                Urteil::Fertig(b) => {
                    speichern(&db, &kandidaten[*i], &b, &signatur)?;
                    fertig[*i] = Some(b);
                    *o = Offen::Sprache { ersatz: Befund::unklar(0, ""), text: None };
                    // erledigt (siehe unten)
                }
                Urteil::Sprachmodell(ersatz) => *o = Offen::Sprache { ersatz, text: None },
            }
        }
    }
    drop(modell2); // nie zwei Modelle gleichzeitig im Speicher

    // Stufe 3: Sprachmodell
    let sprache: Vec<usize> =
        offen.iter().enumerate().filter(|(_, (i, _))| fertig[*i].is_none()).map(|(j, _)| j).collect();
    let mut modell3: Option<Sprachmodell> = None;
    if !sprache.is_empty() {
        if let Some(m) = &sprachmodell {
            melde(Fortschritt {
                phase: Phase::KiSprache,
                dateien_erledigt: 0,
                dateien_gesamt: sprache.len() as u64,
                bytes_erledigt: 0,
                bytes_gesamt: 0,
                aktuell: None,
            });
            match modelle::pruefen(m, Some(&db)).and_then(|_| {
                Sprachmodell::laden(&m.datei("modell").unwrap_or_default(), m.datei("projektor").as_deref())
            }) {
                Ok(s) => modell3 = Some(s),
                Err(e) => erg.warnungen.push(format!("Sprachmodell nicht nutzbar: {e}")),
            }
        }
    }
    let sig3 =
        if modell3.is_some() { signatur.clone() } else { format!("{}|", signatur.split('|').next().unwrap_or("")) };
    for (n, &j) in sprache.iter().enumerate() {
        if abbruch.load(Ordering::Relaxed) {
            return Err(Fehlschlag::Abgebrochen);
        }
        let (i, o) = &offen[j];
        let k = &kandidaten[*i];
        let Offen::Sprache { ersatz, text: t } = o else { continue };
        melde(Fortschritt {
            phase: Phase::KiSprache,
            dateien_erledigt: n as u64,
            dateien_gesamt: sprache.len() as u64,
            bytes_erledigt: 0,
            bytes_gesamt: 0,
            aktuell: Some(k.pfad.clone()),
        });
        let b = match &mut modell3 {
            Some(s) => {
                let r = match (k.art, t) {
                    (Art::Dokument, Some(t)) => {
                        let name = k.pfad.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                        s.text(&name, &text::auszug(t, 2500))
                    }
                    (Art::Bild, _) if s.kann_bilder() => s.bild(&k.pfad),
                    _ => Ok(ersatz.clone()),
                };
                match r {
                    Ok(b) => b,
                    Err(e) => {
                        erg.hinweise.push(Fehler { pfad: k.pfad.clone(), meldung: e });
                        ersatz.clone()
                    }
                }
            }
            None => ersatz.clone(),
        };
        speichern(&db, k, &b, &sig3)?;
        fertig[*i] = Some(b);
    }
    drop(modell3);

    melde(Fortschritt {
        phase: if sprachmodell.is_some() { Phase::KiSprache } else { Phase::KiBild },
        dateien_erledigt: gesamt,
        dateien_gesamt: gesamt,
        bytes_erledigt: 0,
        bytes_gesamt: 0,
        aktuell: None,
    });
    for (k, b) in kandidaten.into_iter().zip(fertig) {
        let befund = b.unwrap_or_else(|| Befund::unklar(1, "nicht geprüft"));
        erg.dateien.push(DateiBefund {
            pfad: k.pfad,
            basis: k.basis,
            groesse: k.groesse,
            mtime_ns: k.mtime_ns,
            befund,
        });
    }
    Ok(erg)
}

fn speichern(db: &datenbank::Datenbank, k: &Kandidat, b: &Befund, signatur: &str) -> Result<(), Fehlschlag> {
    db.ki_speichern(
        &name_bytes(&k.pfad),
        k.groesse,
        k.mtime_ns,
        &datenbank::KiEintrag {
            thema: b.thema.kennung().into(),
            sicherheit: b.sicherheit as f64,
            stufe: b.stufe as i64,
            modell: signatur.into(),
            grund: b.grund.clone(),
        },
    )?;
    Ok(())
}

/// Anzahl je Thema (für Vorschau und Bericht).
pub fn zaehlen(erg: &KiErgebnis) -> Vec<(Thema, u64)> {
    let mut v: Vec<(Thema, u64)> = [Thema::Screenshot, Thema::Foto, Thema::Rechnung, Thema::Vertrag, Thema::Unklar]
        .into_iter()
        .map(|t| (t, 0))
        .collect();
    for d in &erg.dateien {
        let t = if d.befund.sicherheit >= SCHWELLE { d.befund.thema } else { Thema::Unklar };
        if let Some(x) = v.iter_mut().find(|(a, _)| *a == t) {
            x.1 += 1;
        }
    }
    v
}

/// Plan der Themen-Sortierung (Trockenlauf) [F25].
pub fn planen(erg: &KiErgebnis, aufnahmedatum: bool) -> Plan {
    let mut aktionen = Vec::new();
    let mut hinweise = erg.hinweise.clone();
    let mut verplant: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut zielordner: Vec<PathBuf> = Vec::new();
    let mut basen: Vec<PathBuf> = Vec::new();
    for d in &erg.dateien {
        let b = &d.befund;
        if b.thema == Thema::Unklar || b.sicherheit < SCHWELLE {
            continue; // unklare Fälle bleiben, wo sie sind
        }
        let Some(themenordner) = b.thema.ordner(&d.basis) else { continue };
        let ist_bild = regeln::art(&d.pfad) == Art::Bild;
        let datum =
            (aufnahmedatum && ist_bild).then(|| kern::sortieren::aufnahmedatum(&d.pfad)).flatten().or_else(|| {
                use chrono::Datelike;
                let t = chrono::DateTime::from_timestamp_nanos(d.mtime_ns).with_timezone(&chrono::Local);
                (d.mtime_ns != 0).then(|| (t.year() as u16, t.month() as u8))
            });
        let unter = match datum {
            Some((j, m)) if b.thema.mit_monat() => PathBuf::from(format!("{j:04}")).join(format!("{m:02}")),
            Some((j, _)) => PathBuf::from(format!("{j:04}")),
            None => PathBuf::from("_Datum_unbekannt"),
        };
        let ordner = themenordner.join(unter);
        let name = d.pfad.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let schluessel = |p: &Path| p.to_string_lossy().to_lowercase();
        let mut ziel = ordner.join(&name);
        let mut n = 1;
        while verplant.contains(&schluessel(&ziel)) || ziel.exists() {
            n += 1;
            let stamm = Path::new(&name).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            ziel = ordner.join(match Path::new(&name).extension() {
                Some(x) => format!("{stamm} ({n}).{}", x.to_string_lossy()),
                None => format!("{stamm} ({n})"),
            });
        }
        if let Some(grund) = plattform::pfad_zu_lang(&ziel, &d.basis, cfg!(windows)) {
            hinweise.push(Fehler { pfad: d.pfad.clone(), meldung: grund });
            continue;
        }
        verplant.insert(schluessel(&ziel));
        if !zielordner.contains(&themenordner) {
            zielordner.push(themenordner.clone());
        }
        if !basen.contains(&d.basis) {
            basen.push(d.basis.clone());
        }
        aktionen.push(GeplanteAktion {
            quelle: d.pfad.clone(),
            ziel,
            datei_id: None,
            groesse: d.groesse,
            mtime_ns: Some(d.mtime_ns),
            hash: None,
            gleiches_laufwerk: true,
            quelle_behalten: false,
        });
    }
    let z = zaehlen(erg);
    let mut warnungen: Vec<String> = Vec::new();
    let teile: Vec<String> =
        z.iter().filter(|(t, _)| *t != Thema::Unklar).map(|(t, n)| format!("{}: {n}", t.name())).collect();
    warnungen.push(format!(
        "KI-Vorschläge – {}. Unklar (bleiben liegen): {}.",
        teile.join(", "),
        z.iter().find(|(t, _)| *t == Thema::Unklar).map(|x| x.1).unwrap_or(0)
    ));
    if erg.uebersprungen > 0 {
        warnungen.push(format!(
            "{} HEIC- und RAW-Fotos wurden von der KI übersprungen und bleiben liegen.",
            erg.uebersprungen
        ));
    }
    warnungen.extend(erg.warnungen.iter().cloned());
    zielordner.sort();
    Plan {
        art: LaufArt::Themen,
        aktionen,
        hinweise,
        warnungen,
        zielordner,
        bezug: None,
        aufraeumen: basen,
        fortsetzung_von: None,
    }
}

/// Analyse und Plan in einem Schritt.
pub fn themen_planen(
    opt: &KiOptionen,
    abbruch: &AtomicBool,
    melde: &mut dyn FnMut(Fortschritt),
) -> Result<(Plan, KiErgebnis), Fehlschlag> {
    let erg = analysieren(opt, abbruch, melde)?;
    let plan = planen(&erg, opt.aufnahmedatum);
    Ok((plan, erg))
}
