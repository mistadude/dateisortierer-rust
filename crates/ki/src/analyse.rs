//! Ablauf der KI-Analyse und Plan der Themen-Sortierung [F24-F28, F34, F35].
//!
//! 1. Dateien sammeln (Fotos und Dokumente; RAW übersprungen, E2).
//! 2. Gespeicherte Ergebnisse und Entscheidungen wiederverwenden [F26].
//! 3. Regeln: Kamera-Daten, Namen (Screenshot, Messenger), Stichwörter
//!    DE/EN im Dokumenttext je gewähltem Dokument-Thema.
//! 4. Bildmodell für alle Bilder (Art des Bildes, eigene Foto-Themen,
//!    Bildmerkmale) – Bilder werden parallel vorbereitet.
//! 5. Texterkennung für Dokument-Fotos und eingescannte PDFs.
//! 6. Gelernte Beispiele des Nutzers auf ähnliche Bilder übertragen.
//! 7. Reisen und Ereignisse aus Aufnahmezeit und -ort vorschlagen.
//! 8. Was unklar bleibt, kommt in die Rückfrage – oder bleibt liegen.
//!
//! Jedes Ergebnis wird sofort gespeichert. Danach entsteht ein Plan
//! (Vorschau); verschoben wird erst nach Bestätigung [F25].

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use kern::aktionen::{GeplanteAktion, LaufArt, Plan};
use kern::scan::zeit_ns;
use kern::{Fehler, Fehlschlag, Fortschritt, Phase};
use plattform::Sperre;
use walkdir::WalkDir;

use crate::bild::{self, Bildmodell, Urteil};
use crate::ereignisse::{self, Ereignis};
use crate::modelle::{self, Modell};
use crate::ocr::Texterkennung;
use crate::regeln::{self, Art, Bildmerkmale, DokumentRegel};
use crate::text;
use crate::thema::{self, Befund, Katalog, Thema, DOKUMENTFOTOS, SCHWELLE};

/// Ab dieser Ähnlichkeit gilt eine Zuordnung des Nutzers auch für ein
/// anderes Bild (Bildmerkmale, −1 … 1). Wird mit dem Testsatz abgestimmt.
pub const AEHNLICH: f32 = 0.85;
/// Ab dieser Ähnlichkeit kommen Bilder in der Rückfrage in eine Gruppe.
pub const GRUPPE: f32 = 0.80;
/// Höchstzahl Dateien je Gruppe in der Rückfrage.
pub const GRUPPE_MAX: usize = 60;
/// Ordner für Reisen und Ereignisse (unter Fotos).
pub const EREIGNIS_ORDNER: &str = "Reisen und Ereignisse";

/// Aufnahmezeit und -ort einer Datei
type ZeitOrt = (Option<chrono::NaiveDateTime>, Option<(f64, f64)>);

/// Kennung für Entscheidungen des Nutzers in der Datenbank.
pub const NUTZER: &str = "nutzer";
/// Kennung für Ergebnisse, die aus Beispielen des Nutzers übertragen wurden.
pub const BEISPIEL: &str = "beispiel";

#[derive(Debug, Clone)]
pub struct KiOptionen {
    /// Zu ordnende Ordner (meist das Sortier-Ziel, z. B. E:\Fotos\Sortiert).
    pub ordner: Vec<PathBuf>,
    pub datenbank: PathBuf,
    /// Modellordner (None: Standard).
    pub modellordner: Option<PathBuf>,
    pub ausschluss_ordner: Vec<PathBuf>,
    /// Fotos nach Aufnahmedatum einordnen (wie beim Sortieren).
    pub aufnahmedatum: bool,
    /// Gewählte Themen.
    pub katalog: Katalog,
    /// Reisen und Ereignisse vorschlagen.
    pub ereignisse: bool,
}

/// Ergebnis für eine Datei.
#[derive(Debug, Clone)]
pub struct DateiBefund {
    pub pfad: PathBuf,
    pub basis: PathBuf,
    pub groesse: u64,
    pub mtime_ns: i64,
    pub befund: Befund,
    /// Bildmerkmale (normiert) – nur für offene Dateien gespeichert
    /// (Gruppen und Übertragung, F34), sonst None (Speicher sparen).
    pub merkmal: Option<Vec<f32>>,
    /// In der Rückfrage anbieten?
    pub fragen: bool,
}

impl DateiBefund {
    pub fn ist_bild(&self) -> bool {
        regeln::art(&self.pfad) == Art::Bild
    }
}

/// Vorschlag einer Reise / eines Ereignisses mit der Antwort des Nutzers.
#[derive(Debug, Clone, PartialEq)]
pub struct EreignisVorschlag {
    pub ereignis: Ereignis,
    /// Bestätigt mit diesem Namen (None = nicht zusammenfassen)
    pub angenommen: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct KiErgebnis {
    pub dateien: Vec<DateiBefund>,
    pub hinweise: Vec<Fehler>,
    /// RAW/AVIF (E2)
    pub uebersprungen: u64,
    /// Aus der Datenbank übernommen [F26]
    pub wiederverwendet: u64,
    /// Durch gelernte Beispiele eingeordnet
    pub uebertragen: u64,
    /// Hinweise zu Modellen (nicht gefunden, beschädigt …)
    pub warnungen: Vec<String>,
    /// Die Themen dieses Laufs
    pub katalog: Katalog,
    /// Vorschläge für Reisen und Ereignisse
    pub ereignisse: Vec<EreignisVorschlag>,
}

struct Kandidat {
    pfad: PathBuf,
    basis: PathBuf,
    art: Art,
    groesse: u64,
    mtime_ns: i64,
}

pub(crate) fn name_bytes(p: &Path) -> Vec<u8> {
    p.file_name().map(|n| n.to_string_lossy().as_bytes().to_vec()).unwrap_or_default()
}

/// Bereits sortierte Themen- und Ereignisordner unter `basis` – werden nicht
/// erneut durchsucht (alle vorgeschlagenen, die gewählten eigenen und die
/// "Eigene Fotos" aus Version 0.6/0.7).
pub fn themenordner(basis: &Path, kat: &Katalog) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = thema::eingebaute().iter().chain(kat.themen.iter()).map(|d| d.ordner(basis)).collect();
    v.push(basis.join("Fotos").join(EREIGNIS_ORDNER));
    v.push(basis.join("Fotos").join("Eigene Fotos"));
    v
}

fn sammeln(
    opt: &KiOptionen,
    abbruch: &AtomicBool,
    melde: &mut dyn FnMut(Fortschritt),
    erg: &mut KiErgebnis,
) -> Result<Vec<Kandidat>, Fehlschlag> {
    let mut liste = Vec::new();
    let mut gesperrt = 0u64;
    let mut letzte = Instant::now() - Duration::from_secs(1);
    for basis in &opt.ordner {
        let basis = plattform::normalisieren(basis).unwrap_or_else(|_| basis.clone());
        let ausnahmen = themenordner(&basis, &opt.katalog);
        if plattform::quelle_gesperrt(&basis) {
            gesperrt += 1;
            continue;
        }
        let schutz = plattform::Schutz::zum_verschieben(&basis, &opt.ausschluss_ordner);
        let mut it = WalkDir::new(&basis).follow_links(false).into_iter();
        while let Some(e) = it.next() {
            let Ok(e) = e else { continue };
            if abbruch.load(Ordering::Relaxed) {
                return Err(Fehlschlag::Abgebrochen);
            }
            if e.file_type().is_dir() {
                if e.depth() > 0 {
                    if ausnahmen.iter().any(|a| plattform::liegt_in(e.path(), a)) {
                        it.skip_current_dir();
                    } else if let Some(s) = schutz.ordner(e.path()) {
                        gesperrt += u64::from(matches!(s, Sperre::System | Sperre::Versteckt));
                        it.skip_current_dir();
                    }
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
            if plattform::ist_cloud_platzhalter(&meta) || meta.len() == 0 || schutz.datei(e.path(), &meta) {
                continue;
            }
            if letzte.elapsed() >= Duration::from_millis(100) {
                letzte = Instant::now();
                melden(melde, Phase::KiRegeln, 0, 0, Some(e.path()));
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
    erg.warnungen.extend(gesperrt_hinweis(gesperrt));
    Ok(liste)
}

/// Hinweis auf übersprungene System-, Programm- und versteckte Ordner.
pub(crate) fn gesperrt_hinweis(n: u64) -> Option<String> {
    match n {
        0 => None,
        1 => Some("1 System-, Programm- oder versteckter Ordner bleibt unangetastet.".into()),
        n => Some(format!("{n} System-, Programm- oder versteckte Ordner bleiben unangetastet.")),
    }
}

pub(crate) fn melden(melde: &mut dyn FnMut(Fortschritt), phase: Phase, erledigt: usize, gesamt: usize, pfad: Option<&Path>) {
    melde(Fortschritt {
        phase,
        dateien_erledigt: erledigt as u64,
        dateien_gesamt: gesamt as u64,
        bytes_erledigt: 0,
        bytes_gesamt: 0,
        aktuell: pfad.map(Path::to_path_buf),
    });
}

/// Was nach einer Stufe noch zu tun ist.
enum Offen {
    /// Bild: wartet auf das Bildmodell
    Bild(Box<Bildmerkmale>),
    /// Dokument-Foto oder Scan-PDF: wartet auf die Texterkennung
    Text { ersatz: Befund },
}

/// Bilder parallel vorbereiten (öffnen, verkleinern) – das ist der
/// langsamste Schritt der Bildanalyse.
pub(crate) fn vorbereiten_parallel(pfade: &[&Path]) -> Vec<Result<(Vec<f32>, bild::Bildwerte), String>> {
    let n = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2).clamp(1, 8);
    let teile: Vec<&[&Path]> = pfade.chunks(pfade.len().div_ceil(n).max(1)).collect();
    std::thread::scope(|s| {
        let griffe: Vec<_> = teile
            .iter()
            .map(|t| s.spawn(move || t.iter().map(|p| bild::vorbereiten(p)).collect::<Vec<_>>()))
            .collect();
        griffe.into_iter().flat_map(|g| g.join().unwrap_or_default()).collect()
    })
}

/// Die gesamte Analyse.
pub fn analysieren(
    opt: &KiOptionen,
    abbruch: &AtomicBool,
    melde: &mut dyn FnMut(Fortschritt),
) -> Result<KiErgebnis, Fehlschlag> {
    let kat = &opt.katalog;
    let mut erg = KiErgebnis { katalog: kat.clone(), ..Default::default() };
    let db = datenbank::Datenbank::oeffnen(&opt.datenbank)?;
    let cache = opt.datenbank.parent().map(|p| p.join("ki_cache"));
    let abgebrochen = || abbruch.load(Ordering::Relaxed);
    let signatur = kat.signatur();

    // Modelle ermitteln
    let ordner = opt.modellordner.clone().or_else(modelle::ordner);
    let liste: Vec<Modell> = ordner.as_deref().map(modelle::auflisten).unwrap_or_default();
    let bildmodell = modelle::bildmodell(&liste).cloned();
    let ocrmodell = modelle::texterkennung(&liste).cloned();
    if bildmodell.is_none() {
        erg.warnungen.push(
            "Bildmodell nicht gefunden (Ordner „modelle“) – Fotos werden nur nach Kamera-Daten und Namen eingeordnet."
                .into(),
        );
    }
    if ocrmodell.is_none() {
        erg.warnungen.push(
            "Texterkennung nicht gefunden (Ordner „modelle“) – Fotos und Scans von Dokumenten bleiben unklar.".into(),
        );
    }

    let kandidaten = sammeln(opt, abbruch, melde, &mut erg)?;
    let n = kandidaten.len();
    let mut befunde: Vec<Option<Befund>> = vec![None; n];
    let mut merkmale: Vec<Option<Vec<f32>>> = vec![None; n];
    let mut zeiten: Vec<ZeitOrt> = vec![(None, None); n];
    let mut fragen: Vec<bool> = vec![false; n];
    let mut vom_nutzer: Vec<bool> = vec![false; n];
    let mut offen: Vec<(usize, Offen)> = Vec::new();

    // Regeln (und Wiederverwendung)
    let mut letzte = Instant::now() - Duration::from_secs(1);
    for (i, k) in kandidaten.iter().enumerate() {
        if abgebrochen() {
            return Err(Fehlschlag::Abgebrochen);
        }
        if letzte.elapsed() >= Duration::from_millis(100) {
            letzte = Instant::now();
            melden(melde, Phase::KiRegeln, i, n, Some(&k.pfad));
        }
        if let Some(e) = db.ki_ergebnis(&name_bytes(&k.pfad), k.groesse, k.mtime_ns)? {
            let thema = Thema::neu(&e.thema);
            let gueltig = thema.bleibt() || kat.hat(thema.kennung());
            // Entscheidungen des Nutzers bleiben; sonst nur Ergebnisse mit
            // denselben Themen, und unklare werden neu geprüft.
            let nutzer = e.modell == NUTZER || e.modell == BEISPIEL;
            if gueltig && (nutzer || (e.modell == signatur && !thema.ist_unklar())) {
                erg.wiederverwendet += 1;
                vom_nutzer[i] = e.modell == NUTZER;
                if opt.ereignisse && k.art == Art::Bild {
                    let a = kern::metadaten::aufnahme(&k.pfad);
                    zeiten[i] = (a.zeit, a.ort);
                }
                befunde[i] =
                    Some(Befund::neu(thema, e.sicherheit as f32, e.stufe as u8, format!("{} (gespeichert)", e.grund)));
                continue;
            }
        }
        match k.art {
            Art::Bild => {
                let m = regeln::bildmerkmale(&k.pfad);
                zeiten[i] = (m.aufnahme.zeit, m.aufnahme.ort);
                offen.push((i, Offen::Bild(Box::new(m))));
            }
            Art::Dokument => {
                let name = k.pfad.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                match text::lesen(&k.pfad) {
                    Some(t) if regeln::text_brauchbar(&t) => match regeln::dokument(&t, &name, kat) {
                        DokumentRegel::Fertig(b) => befunde[i] = Some(b),
                        DokumentRegel::Unsicher(b) => {
                            befunde[i] = Some(b);
                            fragen[i] = true;
                        }
                    },
                    // kein Text: eingescanntes PDF -> Texterkennung [F27]
                    _ if regeln::ist_pdf(&k.pfad) => offen.push((
                        i,
                        Offen::Text { ersatz: Befund::unklar(1, "kein lesbarer Text (eingescanntes PDF?)") },
                    )),
                    _ => befunde[i] = Some(Befund::unklar(1, "kein lesbarer Text")),
                }
            }
            _ => {}
        }
        if let Some(b) = &befunde[i] {
            speichern(&db, k, b, &signatur)?;
        }
    }

    // Bildmodell
    let bilder: Vec<usize> = (0..offen.len()).filter(|&j| matches!(offen[j].1, Offen::Bild(_))).collect();
    let mut modell2: Option<Bildmodell> = None;
    if !bilder.is_empty() {
        if let Some(m) = &bildmodell {
            melden(melde, Phase::KiBild, 0, bilder.len(), None);
            let eigene: Vec<Vec<String>> = kat.eigene_fotothemen().map(|d| d.beschreibungen.clone()).collect();
            match modelle::pruefen(m, Some(&db)).and_then(|_| {
                Bildmodell::laden(
                    &m.datei("gewichte").unwrap_or_default(),
                    &m.datei("tokenizer").unwrap_or_default(),
                    &m.datei("konfiguration").unwrap_or_default(),
                    cache.as_deref(),
                    &eigene,
                )
            }) {
                Ok(b) => modell2 = Some(b),
                Err(e) => erg.warnungen.push(format!("Bildmodell nicht nutzbar: {e}")),
            }
        }
    }
    let paket = 2 * std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(4, 8);
    for (nr, teil) in bilder.chunks(paket).enumerate() {
        if abgebrochen() {
            return Err(Fehlschlag::Abgebrochen);
        }
        melden(melde, Phase::KiBild, nr * paket, bilder.len(), Some(&kandidaten[offen[teil[0]].0].pfad));
        let mut daten = Vec::new();
        let mut zu: Vec<usize> = Vec::new();
        let mut kennwerte: Vec<bild::Bildwerte> = Vec::new();
        if modell2.is_some() {
            let pfade: Vec<&Path> = teil.iter().map(|&j| kandidaten[offen[j].0].pfad.as_path()).collect();
            for (&j, r) in teil.iter().zip(vorbereiten_parallel(&pfade)) {
                let i = offen[j].0;
                match r {
                    Ok((d, w)) => {
                        kennwerte.push(w);
                        daten.push(d);
                        zu.push(j);
                    }
                    Err(e) => {
                        erg.hinweise.push(Fehler { pfad: kandidaten[i].pfad.clone(), meldung: e });
                        befunde[i] = Some(Befund::unklar(2, "Bild nicht lesbar"));
                    }
                }
            }
        } else {
            zu.extend_from_slice(teil);
        }
        let werte: Vec<Option<(bild::Anteile, Vec<f32>)>> = match &modell2 {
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
        for (nr, (j, w)) in zu.into_iter().zip(werte).enumerate() {
            let i = offen[j].0;
            if let (Some((_, merkmal)), Some(kw)) = (&w, kennwerte.get(nr)) {
                let k = &kandidaten[i];
                db.ki_merkmal_speichern(&name_bytes(&k.pfad), k.groesse, k.mtime_ns, merkmal, *kw)?;
            }
            let Offen::Bild(m) = &offen[j].1 else { continue };
            let urteil = match w {
                Some((a, merkmal)) => {
                    merkmale[i] = Some(merkmal);
                    bild::zusammenfuehren(m, &a, kat)
                }
                None => match regeln::bild_ohne_modell(m, kat) {
                    Some(b) => Urteil::Fertig(b),
                    None => Urteil::Offen(Befund::unklar(1, "ohne Bildmodell nicht erkennbar")),
                },
            };
            match urteil {
                Urteil::Fertig(b) => befunde[i] = Some(b),
                Urteil::Dokument(ersatz) => offen[j].1 = Offen::Text { ersatz },
                Urteil::Offen(b) => {
                    befunde[i] = Some(b);
                    fragen[i] = true;
                }
            }
            if let Some(b) = &befunde[i] {
                speichern(&db, &kandidaten[i], b, &signatur)?;
            }
        }
    }
    drop(modell2); // Speicher freigeben, bevor das nächste Modell geladen wird

    // Texterkennung für Dokument-Fotos und eingescannte PDFs
    let texte: Vec<usize> = (0..offen.len()).filter(|&j| matches!(offen[j].1, Offen::Text { .. })).collect();
    let mut ocr: Option<Texterkennung> = None;
    if !texte.is_empty() {
        if let Some(m) = &ocrmodell {
            melden(melde, Phase::KiText, 0, texte.len(), None);
            match modelle::pruefen(m, Some(&db)).and_then(|_| {
                Texterkennung::laden(&m.datei("erkennung").unwrap_or_default(), &m.datei("lesen").unwrap_or_default())
            }) {
                Ok(t) => ocr = Some(t),
                Err(e) => erg.warnungen.push(format!("Texterkennung nicht nutzbar: {e}")),
            }
        }
    }
    for (nr, &j) in texte.iter().enumerate() {
        if abgebrochen() {
            return Err(Fehlschlag::Abgebrochen);
        }
        let i = offen[j].0;
        let k = &kandidaten[i];
        let Offen::Text { ersatz } = &offen[j].1 else { continue };
        melden(melde, Phase::KiText, nr, texte.len(), Some(&k.pfad));
        let gelesen: Option<Result<String, String>> = ocr.as_ref().map(|o| {
            if regeln::ist_pdf(&k.pfad) {
                match text::pdf_seitenbild(&k.pfad) {
                    Some(b) => o.bild(&b),
                    None => Ok(String::new()),
                }
            } else {
                o.datei(&k.pfad)
            }
        });
        let name = k.pfad.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let b = match gelesen {
            Some(Ok(t)) if regeln::text_brauchbar(&t) => match regeln::dokument(&t, &name, kat) {
                DokumentRegel::Fertig(b) if !b.thema.ist_unklar() => {
                    Befund { stufe: 2, grund: format!("Texterkennung: {}", b.grund), ..b }
                }
                DokumentRegel::Fertig(b) if regeln::art(&k.pfad) == Art::Bild && kat.hat(DOKUMENTFOTOS) => {
                    // Text gelesen, aber kein Dokument-Thema: Dokument-Foto
                    Befund::neu(Thema::neu(DOKUMENTFOTOS), 0.8, 2, format!("Texterkennung: {}", b.grund))
                }
                DokumentRegel::Fertig(b) | DokumentRegel::Unsicher(b) => {
                    fragen[i] = true;
                    Befund { stufe: 2, grund: format!("Texterkennung: {}", b.grund), ..b }
                }
            },
            Some(Err(e)) => {
                erg.hinweise.push(Fehler { pfad: k.pfad.clone(), meldung: e });
                fragen[i] = ersatz.thema.ist_unklar();
                ersatz.clone()
            }
            _ => {
                fragen[i] = ersatz.thema.ist_unklar();
                ersatz.clone()
            }
        };
        speichern(&db, k, &b, &signatur)?;
        befunde[i] = Some(b);
    }
    drop(ocr);

    // Gelernte Beispiele übertragen [F34]
    let beispiele: Vec<(Vec<f32>, String)> =
        db.ki_beispiele()?.into_iter().filter(|(_, t)| Thema::neu(t).bleibt() || kat.hat(t)).collect();
    if !beispiele.is_empty() {
        for i in 0..n {
            let Some(m) = &merkmale[i] else { continue };
            // nur unsichere und eigene Fotos ohne Thema (dort lernt die KI eigene Themen)
            let b = befunde[i].as_ref();
            if !(fragen[i] || b.is_some_and(|b| b.thema == Thema::foto())) {
                continue;
            }
            if let Some((thema, a)) = bestes_beispiel(m, &beispiele) {
                let b = uebertragen_befund(&thema, a, kat);
                speichern(&db, &kandidaten[i], &b, BEISPIEL)?;
                befunde[i] = Some(b);
                fragen[i] = false;
                erg.uebertragen += 1;
            }
        }
    }

    melden(melde, Phase::KiText, n, n, None);
    let mut fuer_ereignisse = Vec::new();
    for (i, k) in kandidaten.into_iter().enumerate() {
        let befund = befunde[i].take().unwrap_or_else(|| Befund::unklar(1, "nicht geprüft"));
        let frage = fragen[i] && !vom_nutzer[i] && (befund.thema.bleibt() || befund.sicherheit < SCHWELLE);
        // Ereignisse: eigene Fotos (auch mit eigenem Thema / Selfies), keine Störer
        let stoerer = [thema::SCREENSHOTS, thema::MESSENGER, DOKUMENTFOTOS].contains(&befund.thema.kennung())
            || kat.def(&befund.thema).is_some_and(|d| d.art == thema::Art::Dokument);
        if let (Some(z), false, true) = (zeiten[i].0, stoerer, k.art == Art::Bild) {
            fuer_ereignisse.push(ereignisse::Aufnahme { index: i, zeit: z, ort: zeiten[i].1 });
        }
        erg.dateien.push(DateiBefund {
            pfad: k.pfad,
            basis: k.basis,
            groesse: k.groesse,
            mtime_ns: k.mtime_ns,
            befund,
            merkmal: if frage { merkmale[i].take() } else { None },
            fragen: frage,
        });
    }
    if opt.ereignisse {
        erg.ereignisse = ereignisse::erkennen(&fuer_ereignisse)
            .into_iter()
            .map(|e| EreignisVorschlag { ereignis: e, angenommen: None })
            .collect();
        if let Some(m) = &bildmodell {
            if let Err(e) = crate::vorschlaege::anlaesse_benennen(&mut erg, m, &db) {
                erg.warnungen.push(format!("Ereignisse konnten nicht nach Inhalt benannt werden: {e}"));
            }
        }
    }
    Ok(erg)
}

/// Ähnlichstes Beispiel ab der Schwelle: (Thema, Ähnlichkeit).
fn bestes_beispiel(m: &[f32], beispiele: &[(Vec<f32>, String)]) -> Option<(Thema, f32)> {
    beispiele
        .iter()
        .filter(|(b, _)| b.len() == m.len())
        .map(|(b, t)| (Thema::neu(t), bild::aehnlichkeit(m, b)))
        .filter(|(_, a)| *a >= AEHNLICH)
        .max_by(|x, y| x.1.total_cmp(&y.1))
}

fn uebertragen_befund(thema: &Thema, aehnlichkeit: f32, kat: &Katalog) -> Befund {
    let pz = (aehnlichkeit * 100.0).round() as u32;
    if thema.bleibt() {
        Befund::neu(
            thema.clone(),
            0.0,
            2,
            format!("ähnlich wie ein Bild, das du als „bleibt liegen“ markiert hast ({pz} %)"),
        )
    } else {
        Befund::neu(
            thema.clone(),
            aehnlichkeit.max(SCHWELLE),
            2,
            format!("ähnlich wie ein von dir als „{}“ zugeordnetes Bild ({pz} %)", kat.name(thema)),
        )
    }
}

fn speichern(db: &datenbank::Datenbank, k: &Kandidat, b: &Befund, modell: &str) -> Result<(), Fehlschlag> {
    speichern_roh(db, &k.pfad, k.groesse, k.mtime_ns, b, modell)
}

fn speichern_roh(
    db: &datenbank::Datenbank,
    pfad: &Path,
    groesse: u64,
    mtime_ns: i64,
    b: &Befund,
    modell: &str,
) -> Result<(), Fehlschlag> {
    db.ki_speichern(
        &name_bytes(pfad),
        groesse,
        mtime_ns,
        &datenbank::KiEintrag {
            thema: b.thema.kennung().into(),
            sicherheit: b.sicherheit as f64,
            stufe: b.stufe as i64,
            modell: modell.into(),
            grund: b.grund.clone(),
        },
    )?;
    Ok(())
}

// ------------------------------------------------------------ Rückfrage --

/// Vom Nutzer in der Vorschau weggelassene Dateien merken: Sie werden
/// künftig nicht erneut vorgeschlagen [F26].
pub fn ablehnen(datenbank: &Path, pfade: &[PathBuf]) -> Result<(), Fehlschlag> {
    let db = datenbank::Datenbank::oeffnen(datenbank)?;
    for p in pfade {
        let Ok(meta) = std::fs::metadata(p) else { continue };
        let b = Befund::unklar(0, "vom Nutzer weggelassen");
        speichern_roh(&db, p, meta.len(), zeit_ns(meta.modified().ok()).unwrap_or(0), &b, NUTZER)?;
    }
    Ok(())
}

/// Art einer Gruppe in der Rückfrage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GruppenArt {
    /// Ähnliche Bilder
    Aehnlich,
    /// Bilder ohne ähnliche Partner
    Einzeln,
    /// Dokumente (ohne Vorschaubild)
    Dokumente,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Gruppe {
    pub art: GruppenArt,
    /// Indizes in `KiErgebnis::dateien`
    pub dateien: Vec<usize>,
}

/// Offene Dateien in Gruppen für die Rückfrage: größte Gruppen ähnlicher
/// Bilder zuerst, dann einzelne Bilder, dann Dokumente [F34].
pub fn gruppieren(erg: &KiErgebnis, ausgenommen: &HashSet<usize>) -> Vec<Gruppe> {
    let offen = |i: &usize| erg.dateien[*i].fragen && !ausgenommen.contains(i);
    let alle: Vec<usize> = (0..erg.dateien.len()).filter(offen).collect();
    // Bilder mit Merkmal: einfache Leitbild-Gruppierung
    let mut gruppen: Vec<(Vec<f32>, Vec<usize>)> = Vec::new();
    let mut ohne_merkmal = Vec::new();
    let mut dokumente = Vec::new();
    for &i in &alle {
        let d = &erg.dateien[i];
        if !d.ist_bild() {
            dokumente.push(i);
            continue;
        }
        let Some(m) = &d.merkmal else {
            ohne_merkmal.push(i);
            continue;
        };
        match gruppen
            .iter_mut()
            .filter(|(_, g)| g.len() < GRUPPE_MAX)
            .map(|(l, g)| (bild::aehnlichkeit(m, l), g))
            .filter(|(a, _)| *a >= GRUPPE)
            .max_by(|x, y| x.0.total_cmp(&y.0))
        {
            Some((_, g)) => g.push(i),
            None => gruppen.push((m.clone(), vec![i])),
        }
    }
    gruppen.sort_by_key(|(_, g)| std::cmp::Reverse(g.len()));
    let mut aus: Vec<Gruppe> = Vec::new();
    let mut einzeln: Vec<usize> = ohne_merkmal;
    for (_, g) in gruppen {
        if g.len() >= 2 {
            aus.push(Gruppe { art: GruppenArt::Aehnlich, dateien: g });
        } else {
            einzeln.extend(g);
        }
    }
    for teil in einzeln.chunks(GRUPPE_MAX) {
        aus.push(Gruppe { art: GruppenArt::Einzeln, dateien: teil.to_vec() });
    }
    for teil in dokumente.chunks(GRUPPE_MAX) {
        aus.push(Gruppe { art: GruppenArt::Dokumente, dateien: teil.to_vec() });
    }
    aus
}

/// Antwort des Nutzers in der Rückfrage: die gewählten Dateien gehören zu
/// `thema` (unklar/foto = bleibt liegen). Wird gespeichert und als Beispiel
/// gemerkt; ähnliche offene Bilder werden mit eingeordnet.
/// Liefert die Anzahl übertragener Dateien.
pub fn zuordnen(datenbank: &Path, erg: &mut KiErgebnis, auswahl: &[usize], thema: Thema) -> Result<usize, Fehlschlag> {
    let db = datenbank::Datenbank::oeffnen(datenbank)?;
    let mut neue_beispiele: Vec<Vec<f32>> = Vec::new();
    for &i in auswahl {
        let Some(d) = erg.dateien.get_mut(i) else { continue };
        d.befund = if thema.bleibt() {
            Befund::neu(thema.clone(), 0.0, 0, "von dir: bleibt liegen")
        } else {
            Befund::neu(thema.clone(), 1.0, 0, "von dir zugeordnet")
        };
        d.fragen = false;
        speichern_roh(&db, &d.pfad, d.groesse, d.mtime_ns, &d.befund, NUTZER)?;
        if let Some(m) = d.merkmal.take() {
            db.ki_beispiel_speichern(&m, thema.kennung())?;
            neue_beispiele.push(m);
        }
    }
    // auf ähnliche offene Bilder übertragen
    let beispiele: Vec<(Vec<f32>, String)> =
        neue_beispiele.into_iter().map(|m| (m, thema.kennung().to_string())).collect();
    let kat = erg.katalog.clone();
    let mut n = 0;
    for d in erg.dateien.iter_mut().filter(|d| d.fragen) {
        let Some(m) = &d.merkmal else { continue };
        if let Some((t, a)) = bestes_beispiel(m, &beispiele) {
            d.befund = uebertragen_befund(&t, a, &kat);
            d.fragen = false;
            d.merkmal = None;
            speichern_roh(&db, &d.pfad, d.groesse, d.mtime_ns, &d.befund, BEISPIEL)?;
            n += 1;
        }
    }
    erg.uebertragen += n as u64;
    Ok(n)
}

/// Anzahl je Thema (für Vorschau und Bericht); eigene Fotos und unklar am Ende.
pub fn zaehlen(erg: &KiErgebnis) -> Vec<(Thema, u64)> {
    let mut v: Vec<(Thema, u64)> = erg.katalog.themen.iter().map(|d| (d.thema(), 0)).collect();
    v.push((Thema::foto(), 0));
    v.push((Thema::unklar(), 0));
    for d in &erg.dateien {
        let t = if d.befund.sicherheit >= SCHWELLE || d.befund.thema == Thema::foto() {
            d.befund.thema.clone()
        } else {
            Thema::unklar()
        };
        if let Some(x) = v.iter_mut().find(|(a, _)| *a == t) {
            x.1 += 1;
        } else if let Some(x) = v.iter_mut().find(|(a, _)| a.ist_unklar()) {
            x.1 += 1;
        }
    }
    v
}

/// Plan der Themen-Sortierung (Trockenlauf) [F25].
pub fn planen(erg: &KiErgebnis, aufnahmedatum: bool) -> Plan {
    use chrono::Datelike;
    let kat = &erg.katalog;
    let mut aktionen = Vec::new();
    let mut hinweise = erg.hinweise.clone();
    let mut verplant: HashSet<String> = HashSet::new();
    let mut zielordner: Vec<PathBuf> = Vec::new();
    let mut basen: Vec<PathBuf> = Vec::new();
    // bestätigte Reisen/Ereignisse: Datei -> (Ereignis, Name)
    let mut in_ereignis: std::collections::HashMap<usize, (&Ereignis, &str)> = Default::default();
    for v in &erg.ereignisse {
        if let Some(name) = &v.angenommen {
            for &i in &v.ereignis.dateien {
                in_ereignis.insert(i, (&v.ereignis, name.as_str()));
            }
        }
    }
    let mut ereignis_anzahl = 0;
    for (i, d) in erg.dateien.iter().enumerate() {
        let b = &d.befund;
        let ordner = if let Some((e, name)) = in_ereignis.get(&i) {
            // Reisen und Ereignisse: Fotos\Reisen und Ereignisse\JJJJ\JJJJ-MM-TT Name
            ereignis_anzahl += 1;
            let wurzel = d.basis.join("Fotos").join(EREIGNIS_ORDNER);
            if !zielordner.contains(&wurzel) {
                zielordner.push(wurzel.clone());
            }
            wurzel.join(format!("{:04}", e.von.year())).join(e.ordnername(name))
        } else {
            if b.thema.bleibt() || b.sicherheit < SCHWELLE {
                continue; // unklare Fälle und eigene Fotos bleiben, wo sie sind
            }
            let Some(def) = kat.def(&b.thema) else { continue };
            let themenordner = def.ordner(&d.basis);
            let ist_bild = regeln::art(&d.pfad) == Art::Bild;
            let datum = aufnahmedatum
                .then(|| {
                    if ist_bild {
                        kern::sortieren::aufnahmedatum(&d.pfad)
                    } else {
                        kern::metadaten::dokument_datum(&d.pfad).map(|z| (z.year() as u16, z.month() as u8))
                    }
                })
                .flatten()
                .or_else(|| {
                    let t = chrono::DateTime::from_timestamp_nanos(d.mtime_ns).with_timezone(&chrono::Local);
                    (d.mtime_ns != 0).then(|| (t.year() as u16, t.month() as u8))
                });
            let unter = match datum {
                Some((j, m)) if def.mit_monat() => PathBuf::from(format!("{j:04}")).join(format!("{m:02}")),
                Some((j, _)) => PathBuf::from(format!("{j:04}")),
                None => PathBuf::from("_Datum_unbekannt"),
            };
            if !zielordner.contains(&themenordner) {
                zielordner.push(themenordner.clone());
            }
            themenordner.join(unter)
        };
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
        z.iter().filter(|(t, n)| !t.bleibt() && *n > 0).map(|(t, n)| format!("{}: {n}", kat.name(t))).collect();
    let anzahl = |t: Thema| z.iter().find(|(a, _)| *a == t).map(|x| x.1).unwrap_or(0);
    warnungen.push(format!(
        "KI-Vorschläge – {}. Eigene Fotos (bleiben): {}. Unklar (bleiben liegen): {}.",
        if teile.is_empty() { "keine".to_string() } else { teile.join(", ") },
        anzahl(Thema::foto()),
        anzahl(Thema::unklar())
    ));
    if ereignis_anzahl > 0 {
        let n = erg.ereignisse.iter().filter(|e| e.angenommen.is_some()).count();
        warnungen.push(format!("Reisen und Ereignisse: {n} Ordner mit {ereignis_anzahl} Fotos."));
    }
    if erg.uebersprungen > 0 {
        warnungen.push(format!(
            "{} RAW-Fotos wurden von der KI übersprungen und bleiben liegen.",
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
        geschuetzt: Vec::new(),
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
