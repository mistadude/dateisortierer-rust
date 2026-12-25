//! KI-Vorschläge (Version 0.9): Themen aus Fotos und Dokumenten, „Kann
//! wahrscheinlich weg“, Wichtiges zum Aufheben, Suche in Fotos nach Inhalt
//! und Anlassnamen für Ereignisse.
//!
//! Alles sind Vorschläge: Der Nutzer sieht vorher alle betroffenen Dateien,
//! wählt ab, und verschoben wird erst nach der Vorschau und Bestätigung.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use kern::aktionen::{GeplanteAktion, LaufArt, Plan, QuarantaeneOrt};
use kern::scan::zeit_ns;
use kern::{Datei, Fehler, Fehlschlag, Fortschritt, Phase};
use plattform::Sperre;
use walkdir::WalkDir;

use crate::analyse::{melden, name_bytes, themenordner, vorbereiten_parallel, KiErgebnis};
use crate::bild::{self, Bildmodell, Bildwerte, TextMerkmale};
use crate::ereignisse::EreignisArt;
use crate::modelle::{self, Modell};
use crate::ocr::Texterkennung;
use crate::regeln::{self, Art};
use crate::sprache::{self, Sprachmodell};
use crate::text;
use crate::thema::Katalog;

/// Ab so vielen Dateien wird ein Thema vorgeschlagen.
pub const FOTO_THEMA_MIN: usize = 5;
pub const DOKUMENT_THEMA_MIN: usize = 3;
/// Höchstzahl Dokumente, die das Sprachmodell je Lauf liest (Dauer).
pub const SPRACHE_MAX: usize = 200;
/// Unter diesem Wert gilt ein Foto als verwackelt (Laplace-Streuung).
const UNSCHARF: f32 = 25.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VorschlagArt {
    FotoThema,
    DokumentThema,
    KannWeg,
    Wichtig,
    Suche,
}

#[derive(Debug, Clone, PartialEq)]
pub struct VorschlagDatei {
    pub pfad: PathBuf,
    pub basis: PathBuf,
    pub groesse: u64,
    pub mtime_ns: i64,
    /// Warum die Datei hier steht
    pub grund: String,
    pub gewaehlt: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Vorschlag {
    pub art: VorschlagArt,
    pub titel: String,
    pub erklaerung: String,
    /// Name des Zielordners (änderbar; bei „Kann weg“ ohne Bedeutung)
    pub ordner: String,
    pub dateien: Vec<VorschlagDatei>,
}

impl Vorschlag {
    pub fn gewaehlt(&self) -> usize {
        self.dateien.iter().filter(|d| d.gewaehlt).count()
    }
}

#[derive(Debug, Clone, Default)]
pub struct Vorschlaege {
    pub liste: Vec<Vorschlag>,
    pub warnungen: Vec<String>,
    pub hinweise: Vec<Fehler>,
    pub fotos: usize,
    pub dokumente: usize,
}

#[derive(Debug, Clone, Default)]
pub struct VorschlagOptionen {
    pub ordner: Vec<PathBuf>,
    pub datenbank: PathBuf,
    pub modellordner: Option<PathBuf>,
    pub ausschluss_ordner: Vec<PathBuf>,
    /// Gewähltes Sprachmodell (GGUF) und mmproj-Datei
    pub sprachmodell: Option<(PathBuf, Option<PathBuf>)>,
}

/// Motive für Foto-Themen: (Ordnername, Satz, englische Beschreibungen).
pub const MOTIVE: &[(&str, &str, &[&str])] = &[
    ("Hund", "zeigen einen Hund", &["a photo of a dog"]),
    ("Katze", "zeigen eine Katze", &["a photo of a cat"]),
    ("Pferd", "zeigen ein Pferd", &["a photo of a horse"]),
    ("Blumen und Garten", "zeigen Blumen oder Garten", &["a photo of flowers", "a photo of a garden"]),
    ("Essen", "zeigen Essen", &["a photo of food on a plate"]),
    ("Auto", "zeigen ein Auto", &["a photo of a car"]),
    ("Motorrad", "zeigen ein Motorrad", &["a photo of a motorcycle"]),
    ("Fahrrad", "zeigen ein Fahrrad", &["a photo of a bicycle"]),
    ("Strand und Meer", "zeigen Strand oder Meer", &["a photo of a beach", "a photo of the sea"]),
    ("Berge", "zeigen Berge", &["a photo of mountains"]),
    ("Schnee", "zeigen Schnee", &["a photo of a snowy landscape"]),
    ("Sonnenuntergang", "zeigen einen Sonnenuntergang", &["a photo of a sunset"]),
    ("Gebäude", "zeigen Gebäude", &["a photo of a building", "a photo of architecture"]),
    ("Baustelle", "zeigen eine Baustelle oder Renovierung", &["a photo of a construction site", "a photo of home renovation"]),
    ("Konzert", "sind von Konzerten", &["a photo of a concert with a stage"]),
    ("Sport", "zeigen Sport", &["a photo of people doing sports"]),
];

/// Vergleichsbilder, die zu keinem Motiv gehören.
const NEUTRAL: &[&str] = &[
    "a photo of a person",
    "a photo of a group of people",
    "a photo of an object",
    "a photo of a room",
    "a photo of a street",
    "a photo of a landscape",
    "a screenshot",
    "a photo of a document",
    "a drawing",
];

/// Anlässe für Ereignisse: (Name, englische Beschreibungen).
pub const ANLAESSE: &[(&str, &[&str])] = &[
    ("Geburtstag", &["a photo of a birthday party", "a photo of a birthday cake with candles"]),
    ("Hochzeit", &["a photo of a wedding", "a photo of a bride and groom"]),
    ("Weihnachten", &["a photo of a christmas tree", "a photo of christmas celebration"]),
    ("Silvester", &["a photo of fireworks"]),
    ("Konzert", &["a photo of a concert with a stage"]),
    ("Zoobesuch", &["a photo of animals in a zoo"]),
    ("Strandtag", &["a photo of a day at the beach"]),
    ("Bergtour", &["a photo of hiking in the mountains"]),
    ("Schneetag", &["a photo of playing in the snow"]),
    ("Grillfest", &["a photo of a barbecue party"]),
    ("Sportfest", &["a photo of a sports competition"]),
];

const GRUSS: &[&str] = &[
    "a greeting card image with text saying good morning",
    "a greeting image with flowers, hearts and large text",
    "a funny meme with large text",
];

/// Stichwörter für Dokument-Themen (ohne Sprachmodell).
const DOKUMENT_THEMEN: &[(&str, &[&str])] = &[
    ("Auto", &["kfz", "fahrzeug", "werkstatt", "hauptuntersuchung", "tüv", "reifen", "kennzeichen", "vehicle"]),
    ("Wohnung", &["mietvertrag", "miete", "nebenkosten", "vermieter", "hausverwaltung", "tenant", "rent"]),
    ("Versicherung", &["versicherung", "police", "versicherungsschein", "insurance"]),
    ("Gesundheit", &["arzt", "praxis", "befund", "rezept", "krankenkasse", "patient", "medical"]),
    ("Steuer", &["finanzamt", "steuerbescheid", "lohnsteuer", "steuererklärung", "tax return"]),
    ("Arbeit", &["arbeitsvertrag", "gehaltsabrechnung", "entgeltabrechnung", "arbeitgeber", "payslip", "salary"]),
    ("Schule", &["zeugnis", "schule", "klasse", "unterricht", "elternabend", "school"]),
    ("Bank", &["kontoauszug", "sparkasse", "volksbank", "darlehen", "bank statement"]),
    ("Energie", &["stadtwerke", "stromrechnung", "gasrechnung", "abschlag", "kilowattstunde"]),
    ("Telefon und Internet", &["mobilfunk", "telekom", "vodafone", "internetanschluss", "rufnummer"]),
    ("Haustier", &["tierarzt", "tierklinik", "hundesteuer", "veterinary"]),
    ("Reise", &["buchungsbestätigung", "flug", "hotel", "boarding", "itinerary", "booking confirmation"]),
];

const WICHTIG: &[&str] = &[
    "garantie", "gewährleistung", "warranty", "guarantee", "kassenbon", "kaufbeleg", "quittung", "receipt",
    "kündigungsfrist", "widerrufsfrist", "gültig bis", "expires",
];

struct Datensatz {
    pfad: PathBuf,
    basis: PathBuf,
    groesse: u64,
    mtime_ns: i64,
    art: Art,
}

impl Datensatz {
    fn vorschlag(&self, grund: impl Into<String>, gewaehlt: bool) -> VorschlagDatei {
        VorschlagDatei {
            pfad: self.pfad.clone(),
            basis: self.basis.clone(),
            groesse: self.groesse,
            mtime_ns: self.mtime_ns,
            grund: grund.into(),
            gewaehlt,
        }
    }
}

fn sammeln(
    opt: &VorschlagOptionen,
    mit_themenordnern: bool,
    abbruch: &AtomicBool,
    melde: &mut dyn FnMut(Fortschritt),
    warnungen: &mut Vec<String>,
) -> Result<Vec<Datensatz>, Fehlschlag> {
    let mut gesperrt = 0u64;
    let kat = Katalog::standard();
    let mut liste = Vec::new();
    let mut letzte = Instant::now() - Duration::from_secs(1);
    for basis in &opt.ordner {
        let basis = plattform::normalisieren(basis).unwrap_or_else(|_| basis.clone());
        let ausnahmen = if mit_themenordnern { Vec::new() } else { themenordner(&basis, &kat) };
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
            if !matches!(art, Art::Bild | Art::Dokument) {
                continue;
            }
            let Ok(meta) = e.metadata() else { continue };
            if plattform::ist_cloud_platzhalter(&meta) || meta.len() == 0 || schutz.datei(e.path(), &meta) {
                continue;
            }
            if letzte.elapsed() >= Duration::from_millis(100) {
                letzte = Instant::now();
                melden(melde, Phase::KiRegeln, liste.len(), 0, Some(e.path()));
            }
            liste.push(Datensatz {
                pfad: e.path().to_path_buf(),
                basis: basis.clone(),
                art,
                groesse: meta.len(),
                mtime_ns: zeit_ns(meta.modified().ok()).unwrap_or(0),
            });
        }
    }
    warnungen.extend(crate::analyse::gesperrt_hinweis(gesperrt));
    Ok(liste)
}

fn modellliste(ordner: &Option<PathBuf>) -> Vec<Modell> {
    ordner.clone().or_else(modelle::ordner).as_deref().map(modelle::auflisten).unwrap_or_default()
}

fn text_merkmale(m: &Modell, texte: &[String]) -> Result<TextMerkmale, String> {
    Bildmodell::text_merkmale(
        &m.datei("gewichte").unwrap_or_default(),
        &m.datei("tokenizer").unwrap_or_default(),
        &m.datei("konfiguration").unwrap_or_default(),
        texte,
    )
}

fn bildmodell_laden(m: &Modell, db: &datenbank::Datenbank) -> Result<Bildmodell, String> {
    modelle::pruefen(m, Some(db))?;
    Bildmodell::laden(
        &m.datei("gewichte").unwrap_or_default(),
        &m.datei("tokenizer").unwrap_or_default(),
        &m.datei("konfiguration").unwrap_or_default(),
        None,
        &[],
    )
}

type Merkmal = Option<(Vec<f32>, Bildwerte)>;

/// Merkmale aller Bilder – aus der Datenbank, sonst neu berechnet.
fn merkmale(
    bilder: &[(&Path, u64, i64)],
    modell: &Modell,
    db: &datenbank::Datenbank,
    abbruch: &AtomicBool,
    melde: &mut dyn FnMut(Fortschritt),
    hinweise: &mut Vec<Fehler>,
) -> Result<Vec<Merkmal>, Fehlschlag> {
    let mut aus: Vec<Merkmal> = Vec::with_capacity(bilder.len());
    for (p, g, t) in bilder {
        aus.push(db.ki_merkmal(&name_bytes(p), *g, *t)?);
    }
    let offen: Vec<usize> = (0..bilder.len()).filter(|&i| aus[i].is_none()).collect();
    if offen.is_empty() {
        return Ok(aus);
    }
    melden(melde, Phase::KiBild, 0, offen.len(), None);
    let fehlschlag = |hinweise: &mut Vec<Fehler>, e: String| hinweise.push(Fehler { pfad: modell.ordner.clone(), meldung: e });
    let m = match bildmodell_laden(modell, db) {
        Ok(m) => m,
        Err(e) => {
            fehlschlag(hinweise, e);
            return Ok(aus);
        }
    };
    for (nr, teil) in offen.chunks(8).enumerate() {
        if abbruch.load(Ordering::Relaxed) {
            return Err(Fehlschlag::Abgebrochen);
        }
        melden(melde, Phase::KiBild, nr * 8, offen.len(), Some(bilder[teil[0]].0));
        let pfade: Vec<&Path> = teil.iter().map(|&i| bilder[i].0).collect();
        let (mut daten, mut zu) = (Vec::new(), Vec::new());
        for (&i, r) in teil.iter().zip(vorbereiten_parallel(&pfade)) {
            match r {
                Ok((d, w)) => {
                    daten.push(d);
                    zu.push((i, w));
                }
                Err(meldung) => hinweise.push(Fehler { pfad: bilder[i].0.to_path_buf(), meldung }),
            }
        }
        let werte = match m.bewerten(&daten) {
            Ok(w) => w,
            Err(e) => {
                fehlschlag(hinweise, e);
                return Ok(aus);
            }
        };
        for ((i, w), (_, merkmal)) in zu.into_iter().zip(werte) {
            let (p, g, t) = bilder[i];
            db.ki_merkmal_speichern(&name_bytes(p), g, t, &merkmal, w)?;
            aus[i] = Some((merkmal, w));
        }
    }
    Ok(aus)
}

/// Beschreibungen mehrerer Begriffe als Liste, dazu je Beschreibung der Index.
fn auflisten_texte(gruppen: &[&[&str]], neutral: &[&str]) -> (Vec<String>, Vec<Option<usize>>) {
    let mut texte = Vec::new();
    let mut zu = Vec::new();
    for (i, g) in gruppen.iter().enumerate() {
        for t in *g {
            texte.push(t.to_string());
            zu.push(Some(i));
        }
    }
    for t in neutral {
        texte.push(t.to_string());
        zu.push(None);
    }
    (texte, zu)
}

/// Stärkster Begriff (ohne die neutralen) mit seinem Anteil.
fn bester(anteile: &[f32], zu: &[Option<usize>], anzahl: usize) -> Option<(usize, f32)> {
    let mut summe = vec![0.0f32; anzahl];
    for (a, z) in anteile.iter().zip(zu) {
        if let Some(i) = z {
            summe[*i] += a;
        }
    }
    summe.into_iter().enumerate().max_by(|a, b| a.1.total_cmp(&b.1))
}

fn alt_als_ein_jahr(mtime_ns: i64) -> bool {
    mtime_ns != 0 && chrono::Utc::now().timestamp_nanos_opt().is_some_and(|j| j - mtime_ns > 365 * 86_400 * 1_000_000_000)
}

/// Warum ein Foto wahrscheinlich weg kann (sonst None).
pub fn wegwerf_grund(werte: Bildwerte, kamera: bool) -> Option<&'static str> {
    let [schaerfe, helligkeit, streuung] = werte;
    if helligkeit < 25.0 && streuung < 30.0 {
        Some("fast schwarz (vermutlich aus Versehen aufgenommen)")
    } else if streuung < 8.0 {
        Some("nur eine Fläche, kein Motiv")
    } else if kamera && schaerfe < UNSCHARF {
        Some("verwackelt oder unscharf")
    } else {
        None
    }
}

fn dokument_text(d: &Datensatz, ocr: Option<&Texterkennung>) -> Option<String> {
    let t = match d.art {
        Art::Dokument => text::lesen(&d.pfad),
        _ => ocr.and_then(|o| o.datei(&d.pfad).ok()),
    }?;
    regeln::text_brauchbar(&t).then_some(t)
}

/// Thema eines Dokuments nach Stichwörtern.
pub fn thema_nach_stichwort(t: &str, name: &str) -> Option<&'static str> {
    let alles = regeln::falten(&format!("{name}\n{t}"));
    DOKUMENT_THEMEN
        .iter()
        .map(|(thema, w)| (*thema, w.iter().filter(|w| regeln::enthaelt_wort(&alles, &regeln::falten(w))).count()))
        .filter(|(_, n)| *n > 0)
        .max_by_key(|(_, n)| *n)
        .map(|(thema, _)| thema)
}

/// Antwort des Sprachmodells zu einem Ordnernamen machen.
pub fn thema_aus_antwort(antwort: &str) -> Option<String> {
    let s = sprache::saeubern(antwort);
    let s = s.split([',', '.', ';', ':', '(', '/']).next().unwrap_or("").trim();
    let woerter = s.split_whitespace().count();
    if s.chars().count() < 3 || s.chars().count() > 30 || woerter > 3 {
        return None;
    }
    let klein = s.to_lowercase();
    if ["unbekannt", "sonstiges", "dokument", "text", "unklar"].contains(&klein.as_str()) {
        return None;
    }
    Some(kern::metadaten::ordnername(s))
}

fn frage_thema(m: &mut Sprachmodell, t: &str) -> Option<String> {
    let namen: Vec<&str> = DOKUMENT_THEMEN.iter().map(|x| x.0).collect();
    let system = "Du ordnest private Dokumente. Antworte nur mit einem kurzen deutschen Ordnernamen (ein oder zwei Wörter), sonst nichts.";
    let nutzer = format!(
        "In welchen Themenordner gehört dieses Dokument? Wenn möglich einer von: {}.\n\nDokument:\n{}",
        namen.join(", "),
        text::auszug(t, 1500)
    );
    m.antworten(system, &nutzer, None, 10).ok().and_then(|a| thema_aus_antwort(&a))
}

fn frage_wichtig(m: &mut Sprachmodell, t: &str) -> Option<bool> {
    let system = "Du hilfst beim Aufräumen. Antworte nur mit JA oder NEIN.";
    let nutzer = format!(
        "Sollte man dieses Dokument aufheben, weil es für Garantie, Rückgabe oder eine Frist wichtig ist?\n\nDokument:\n{}",
        text::auszug(t, 1500)
    );
    let a = sprache::saeubern(&m.antworten(system, &nutzer, None, 3).ok()?).to_uppercase();
    a.starts_with("JA").then_some(true).or_else(|| a.starts_with("NEIN").then_some(false))
}

/// Liegt die Datei schon im Zielordner des Vorschlags?
fn schon_dort(d: &Datensatz, bereich: &str, ordner: &str) -> bool {
    plattform::liegt_in(&d.pfad, &d.basis.join(bereich).join(ordner))
}

/// Alle Vorschläge für die Ordner berechnen.
pub fn vorschlagen(
    opt: &VorschlagOptionen,
    abbruch: &AtomicBool,
    melde: &mut dyn FnMut(Fortschritt),
) -> Result<Vorschlaege, Fehlschlag> {
    let mut erg = Vorschlaege::default();
    let db = datenbank::Datenbank::oeffnen(&opt.datenbank)?;
    let liste = modellliste(&opt.modellordner);
    let dateien = sammeln(opt, false, abbruch, melde, &mut erg.warnungen)?;
    let bilder: Vec<&Datensatz> = dateien.iter().filter(|d| d.art == Art::Bild).collect();
    erg.fotos = bilder.len();
    erg.dokumente = dateien.len() - bilder.len();

    // ---- Fotos: Motive, Kann-weg, Belege
    let mut motive: Vec<Vec<VorschlagDatei>> = vec![Vec::new(); MOTIVE.len()];
    let mut weg: Vec<VorschlagDatei> = Vec::new();
    let mut belege: Vec<&Datensatz> = Vec::new();
    match modelle::bildmodell(&liste) {
        None => erg.warnungen.push(
            "Bildmodell nicht gefunden (Ordner „modelle“) – Vorschläge aus dem Bildinhalt sind nicht möglich.".into(),
        ),
        Some(m) => {
            let eingabe: Vec<(&Path, u64, i64)> =
                bilder.iter().map(|d| (d.pfad.as_path(), d.groesse, d.mtime_ns)).collect();
            let werte = merkmale(&eingabe, m, &db, abbruch, melde, &mut erg.hinweise)?;
            let gruppen: Vec<&[&str]> = MOTIVE.iter().map(|x| x.2).collect();
            let (mut texte, zu) = auflisten_texte(&gruppen, NEUTRAL);
            let motiv_ende = texte.len();
            texte.extend(GRUSS.iter().map(|s| s.to_string()));
            texte.extend(["a photo of a receipt", "a photo of an invoice"].map(String::from));
            let tm = match text_merkmale(m, &texte) {
                Ok(t) => t,
                Err(e) => {
                    erg.warnungen.push(e);
                    TextMerkmale { merkmale: vec![Vec::new(); texte.len()], skala: 0.0, versatz: 0.0 }
                }
            };
            let nur = |von: usize, bis: usize| TextMerkmale { merkmale: tm.merkmale[von..bis].to_vec(), ..tm.clone() };
            let motiv_tm = nur(0, motiv_ende);
            // Grußbilder und Belege gegen die neutralen Beschreibungen
            let neutral_von = motiv_ende - NEUTRAL.len();
            let gruss_tm = nur(neutral_von, motiv_ende + GRUSS.len());
            let mut beleg_texte = tm.merkmale[neutral_von..motiv_ende - 2].to_vec();
            beleg_texte.extend_from_slice(&tm.merkmale[motiv_ende + GRUSS.len()..]);
            let beleg_tm = TextMerkmale { merkmale: beleg_texte, ..tm.clone() };
            for (d, w) in bilder.iter().zip(&werte) {
                let Some((merkmal, kennwerte)) = w else { continue };
                let kamera = regeln::kamera(&d.pfad).is_some();
                let beleg: f32 = beleg_tm.anteile(merkmal).iter().rev().take(2).sum();
                if beleg >= 0.6 {
                    belege.push(d);
                    continue;
                }
                let gruss: f32 = gruss_tm.anteile(merkmal).iter().skip(NEUTRAL.len()).sum();
                let name = d.pfad.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
                let alter_screenshot = !kamera
                    && alt_als_ein_jahr(d.mtime_ns)
                    && ["screenshot", "bildschirmfoto"].iter().any(|s| name.contains(s));
                let grund = wegwerf_grund(*kennwerte, kamera)
                    .or_else(|| alter_screenshot.then_some("Screenshot, älter als ein Jahr"))
                    .or_else(|| (!kamera && gruss >= 0.6).then_some("Grußbild oder Spaßbild ohne Kamera-Daten"));
                if let Some(g) = grund {
                    weg.push(d.vorschlag(g, false));
                    continue;
                }
                if let Some((i, p)) = bester(&motiv_tm.anteile(merkmal), &zu, MOTIVE.len()) {
                    if p >= 0.5 && !schon_dort(d, "Fotos", MOTIVE[i].0) {
                        motive[i].push(d.vorschlag(format!("{} %", (p * 100.0).round()), true));
                    }
                }
            }
        }
    }
    for ((ordner, satz, _), dateien) in MOTIVE.iter().zip(motive) {
        if dateien.len() >= FOTO_THEMA_MIN {
            erg.liste.push(Vorschlag {
                art: VorschlagArt::FotoThema,
                titel: format!("{} Fotos {satz}", dateien.len()),
                erklaerung: format!("Vorschlag: in den Ordner Fotos › {ordner} einsortieren."),
                ordner: ordner.to_string(),
                dateien,
            });
        }
    }
    erg.liste.sort_by_key(|v| std::cmp::Reverse(v.dateien.len()));

    // ---- Dokumente und Belege: Themen, Wichtiges
    let mut sprach = None;
    if let Some((modell, projektor)) = &opt.sprachmodell {
        melden(melde, Phase::KiText, 0, 0, Some(modell));
        match Sprachmodell::laden(modell, projektor.as_deref()) {
            Ok(m) => sprach = Some(m),
            Err(e) => erg.warnungen.push(format!("Sprachmodell nicht nutzbar: {e}")),
        }
    }
    let mut ocr = None;
    if !belege.is_empty() {
        if let Some(m) = modelle::texterkennung(&liste) {
            match Texterkennung::laden(&m.datei("erkennung").unwrap_or_default(), &m.datei("lesen").unwrap_or_default())
            {
                Ok(t) => ocr = Some(t),
                Err(e) => erg.warnungen.push(format!("Texterkennung nicht nutzbar: {e}")),
            }
        }
    }
    let texte: Vec<&Datensatz> =
        dateien.iter().filter(|d| d.art == Art::Dokument).chain(belege.iter().copied()).collect();
    let mut themen: BTreeMap<String, Vec<VorschlagDatei>> = BTreeMap::new();
    let mut wichtig = Vec::new();
    let mut gefragt = 0;
    for (nr, d) in texte.iter().enumerate() {
        if abbruch.load(Ordering::Relaxed) {
            return Err(Fehlschlag::Abgebrochen);
        }
        melden(melde, Phase::KiText, nr, texte.len(), Some(&d.pfad));
        let Some(t) = dokument_text(d, ocr.as_ref()) else { continue };
        let name = d.pfad.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let stichwort = thema_nach_stichwort(&t, &name);
        let alles = regeln::falten(&format!("{name}\n{t}"));
        let treffer = WICHTIG.iter().find(|w| regeln::enthaelt_wort(&alles, &regeln::falten(w)));
        let mut thema = None;
        let mut frage = None;
        if let Some(m) = sprach.as_mut() {
            if gefragt < SPRACHE_MAX {
                gefragt += 1;
                thema = frage_thema(m, &t);
                if treffer.is_some() {
                    frage = frage_wichtig(m, &t);
                }
            }
        }
        if let Some(w) = treffer {
            if frage != Some(false) && !schon_dort(d, "Dokumente", "Wichtig") {
                wichtig.push(d.vorschlag(format!("enthält „{w}“"), frage == Some(true) || d.art == Art::Bild));
                continue;
            }
        }
        if d.art == Art::Dokument {
            if let Some(th) = thema.or_else(|| stichwort.map(str::to_string)) {
                if !schon_dort(d, "Dokumente", &th) {
                    let grund = text::auszug(&t, 80);
                    themen.entry(th).or_default().push(d.vorschlag(grund, true));
                }
            }
        }
    }
    if gefragt >= SPRACHE_MAX {
        erg.warnungen.push(format!(
            "Das Sprachmodell hat die ersten {SPRACHE_MAX} Dokumente gelesen, der Rest wurde nur nach Stichwörtern geprüft."
        ));
    }
    let mut themen: Vec<_> = themen.into_iter().filter(|(_, d)| d.len() >= DOKUMENT_THEMA_MIN).collect();
    themen.sort_by_key(|(_, d)| std::cmp::Reverse(d.len()));
    for (thema, dateien) in themen {
        erg.liste.push(Vorschlag {
            art: VorschlagArt::DokumentThema,
            titel: format!("{} Dokumente zum Thema {thema}", dateien.len()),
            erklaerung: format!("Vorschlag: in den Ordner Dokumente › {thema} einsortieren."),
            ordner: thema,
            dateien,
        });
    }
    if !wichtig.is_empty() {
        erg.liste.push(Vorschlag {
            art: VorschlagArt::Wichtig,
            titel: if wichtig.len() == 1 {
                "1 Beleg oder Dokument zum Aufheben?".into()
            } else {
                format!("{} Belege oder Dokumente zum Aufheben?", wichtig.len())
            },
            erklaerung: "Zum Beispiel für Garantie oder Fristen. Vorschlag: in den Ordner Dokumente › Wichtig legen."
                .into(),
            ordner: "Wichtig".into(),
            dateien: wichtig,
        });
    }
    if !weg.is_empty() {
        erg.liste.push(Vorschlag {
            art: VorschlagArt::KannWeg,
            titel: if weg.len() == 1 {
                "1 Bild kann wahrscheinlich weg".into()
            } else {
                format!("{} Bilder können wahrscheinlich weg", weg.len())
            },
            erklaerung: "Nichts ist vorausgewählt. Angehakte Bilder kommen nur in die Quarantäne – du kannst sie zurückholen."
                .into(),
            ordner: String::new(),
            dateien: weg,
        });
    }
    Ok(erg)
}

/// In Fotos nach Inhalt suchen („Hund am Strand“), beste Treffer zuerst.
pub fn suchen(
    opt: &VorschlagOptionen,
    frage: &str,
    abbruch: &AtomicBool,
    melde: &mut dyn FnMut(Fortschritt),
) -> Result<Vorschlaege, Fehlschlag> {
    let frage = frage.trim();
    let mut erg = Vorschlaege::default();
    let db = datenbank::Datenbank::oeffnen(&opt.datenbank)?;
    let liste = modellliste(&opt.modellordner);
    let Some(m) = modelle::bildmodell(&liste) else {
        erg.warnungen.push("Bildmodell nicht gefunden (Ordner „modelle“) – die Suche ist nicht möglich.".into());
        return Ok(erg);
    };
    let dateien = sammeln(opt, true, abbruch, melde, &mut erg.warnungen)?;
    let bilder: Vec<&Datensatz> = dateien.iter().filter(|d| d.art == Art::Bild).collect();
    erg.fotos = bilder.len();
    let eingabe: Vec<(&Path, u64, i64)> = bilder.iter().map(|d| (d.pfad.as_path(), d.groesse, d.mtime_ns)).collect();
    let werte = merkmale(&eingabe, m, &db, abbruch, melde, &mut erg.hinweise)?;
    let mut texte = vec![frage.to_string(), format!("ein Foto von {frage}")];
    texte.extend(NEUTRAL.iter().map(|s| s.to_string()));
    let tm = match text_merkmale(m, &texte) {
        Ok(t) => t,
        Err(e) => {
            erg.warnungen.push(e);
            return Ok(erg);
        }
    };
    let mut treffer: Vec<(f32, &&Datensatz)> = bilder
        .iter()
        .zip(&werte)
        .filter_map(|(d, w)| w.as_ref().map(|(x, _)| (tm.anteile(x).iter().take(2).sum::<f32>(), d)))
        .collect();
    treffer.sort_by(|a, b| b.0.total_cmp(&a.0));
    let sicher = treffer.iter().take_while(|t| t.0 >= 0.5).count().min(500);
    let anzahl = if sicher > 0 { sicher } else { treffer.len().min(24) };
    let dateien: Vec<VorschlagDatei> = treffer
        .into_iter()
        .take(anzahl)
        .map(|(p, d)| d.vorschlag(format!("Übereinstimmung {} %", (p * 100.0).round()), sicher > 0))
        .collect();
    if !dateien.is_empty() {
        let ordner = kern::metadaten::ordnername(frage);
        erg.liste.push(Vorschlag {
            art: VorschlagArt::Suche,
            titel: if sicher > 0 {
                format!("{sicher} Fotos zu „{frage}“")
            } else {
                format!("Nichts Eindeutiges zu „{frage}“ – die {anzahl} ähnlichsten Fotos")
            },
            erklaerung: "Du kannst die angehakten Fotos in einem eigenen Ordner unter Fotos sammeln.".into(),
            ordner,
            dateien,
        });
    }
    Ok(erg)
}

/// Plan: gewählte Dateien eines Themen-Vorschlags verschieben
/// (`Fotos|Dokumente\Name\JJJJ`).
pub fn plan_verschieben(v: &Vorschlag, aufnahmedatum: bool) -> Plan {
    use chrono::Datelike;
    let bereich = match v.art {
        VorschlagArt::DokumentThema | VorschlagArt::Wichtig => "Dokumente",
        _ => "Fotos",
    };
    let ordner = kern::metadaten::ordnername(&v.ordner);
    let mut aktionen = Vec::new();
    let mut hinweise = Vec::new();
    let mut verplant: HashSet<String> = HashSet::new();
    let (mut zielordner, mut basen): (Vec<PathBuf>, Vec<PathBuf>) = (Vec::new(), Vec::new());
    for d in v.dateien.iter().filter(|d| d.gewaehlt) {
        let wurzel = d.basis.join(bereich).join(&ordner);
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
            Some((j, _)) => wurzel.join(format!("{j:04}")),
            None => wurzel.join("_Datum_unbekannt"),
        };
        let name = d.pfad.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let schluessel = |p: &Path| p.to_string_lossy().to_lowercase();
        let mut ziel = unter.join(&name);
        if ziel == d.pfad {
            continue;
        }
        let mut n = 1;
        while verplant.contains(&schluessel(&ziel)) || ziel.exists() {
            n += 1;
            let stamm = Path::new(&name).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            ziel = unter.join(match Path::new(&name).extension() {
                Some(x) => format!("{stamm} ({n}).{}", x.to_string_lossy()),
                None => format!("{stamm} ({n})"),
            });
        }
        if let Some(meldung) = plattform::pfad_zu_lang(&ziel, &d.basis, cfg!(windows)) {
            hinweise.push(Fehler { pfad: d.pfad.clone(), meldung });
            continue;
        }
        verplant.insert(schluessel(&ziel));
        if !zielordner.contains(&wurzel) {
            zielordner.push(wurzel);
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
    Plan {
        art: LaufArt::Themen,
        aktionen,
        hinweise,
        warnungen: vec![format!("KI-Vorschlag: {bereich} › {ordner}")],
        zielordner,
        bezug: None,
        aufraeumen: basen,
        geschuetzt: Vec::new(),
        fortsetzung_von: None,
    }
}

/// Plan: gewählte Dateien von „Kann weg“ in die Quarantäne.
pub fn plan_quarantaene(v: &Vorschlag, quellen: &[PathBuf], ort: &QuarantaeneOrt) -> Plan {
    let dateien: Vec<Datei> = v
        .dateien
        .iter()
        .filter(|d| d.gewaehlt)
        .map(|d| Datei {
            id: None,
            pfad: d.pfad.clone(),
            groesse: d.groesse,
            geaendert: std::fs::metadata(&d.pfad).and_then(|m| m.modified()).ok(),
        })
        .collect();
    kern::aktionen::quarantaene_einzeln(quellen, &dateien, ort)
}

/// Aus „Ereignis in Augsburg“ und dem Anlass „Geburtstag“ den neuen Namen.
pub fn ereignisname(alt: &str, anlass: &str) -> String {
    match alt.strip_prefix("Ereignis") {
        Some(rest) => format!("{anlass}{rest}"),
        None => alt.to_string(),
    }
}

/// Ereignisse nach dem Inhalt der Fotos benennen. Nur wenn ein großer Teil
/// der Fotos zum selben Anlass passt; sonst bleibt „Ereignis“.
pub(crate) fn anlaesse_benennen(
    erg: &mut KiErgebnis,
    modell: &Modell,
    db: &datenbank::Datenbank,
) -> Result<(), String> {
    if !erg.ereignisse.iter().any(|e| e.ereignis.art == EreignisArt::Ereignis) {
        return Ok(());
    }
    let gruppen: Vec<&[&str]> = ANLAESSE.iter().map(|x| x.1).collect();
    let (texte, zu) = auflisten_texte(&gruppen, NEUTRAL);
    let tm = text_merkmale(modell, &texte)?;
    for v in erg.ereignisse.iter_mut().filter(|e| e.ereignis.art == EreignisArt::Ereignis) {
        // Stichprobe: höchstens 40 Fotos, gleichmäßig verteilt
        let schritt = v.ereignis.dateien.len().div_ceil(40).max(1);
        let probe: Vec<&crate::analyse::DateiBefund> =
            v.ereignis.dateien.iter().step_by(schritt).map(|&i| &erg.dateien[i]).collect();
        let eingabe: Vec<(&Path, u64, i64)> =
            probe.iter().map(|d| (d.pfad.as_path(), d.groesse, d.mtime_ns)).collect();
        let werte = merkmale(&eingabe, modell, db, &AtomicBool::new(false), &mut |_| {}, &mut Vec::new())
            .map_err(|e| format!("{e:?}"))?;
        let mut stimmen = vec![0usize; ANLAESSE.len()];
        for (merkmal, _) in werte.iter().flatten() {
            if let Some((i, p)) = bester(&tm.anteile(merkmal), &zu, ANLAESSE.len()) {
                if p >= 0.5 {
                    stimmen[i] += 1;
                }
            }
        }
        if let Some((i, &n)) = stimmen.iter().enumerate().max_by_key(|x| x.1) {
            // mindestens ein Drittel der Fotos zeigt den Anlass
            if n >= 3 && n * 3 >= probe.len() {
                v.ereignis.name = ereignisname(&v.ereignis.name, ANLAESSE[i].0);
            }
        }
    }
    Ok(())
}

/// Ob das Bild-Vorbereiten auch für diese Datei geht (Tests).
pub fn bildwerte_von(pfad: &Path) -> Option<Bildwerte> {
    bild::vorbereiten(pfad).ok().map(|v| v.1)
}
