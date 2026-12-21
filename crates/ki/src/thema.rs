//! Themen der KI-Sortierung (Version 0.8: Alltags-Themen + eigene Themen).
//!
//! Eigene Fotos bleiben in Fotos\JJJJ\MM. Herausgefiltert werden die
//! "Störer" (Screenshots, Messenger-Bilder, Fotos von Dokumenten) und
//! Dokumente nach Alltagsthemen. Der Anwender wählt die Themen aus und kann
//! eigene hinzufügen (Name, Beschreibung, Stichwörter).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Kennung eines Themas (in der Datenbank gespeichert).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Thema(pub String);

impl Thema {
    pub fn neu(k: &str) -> Thema {
        Thema(k.to_string())
    }
    /// Keins der Themen / nicht sicher erkannt – bleibt liegen.
    pub fn unklar() -> Thema {
        Thema::neu("unklar")
    }
    /// Eigenes Foto ohne besonderes Thema – bleibt in Fotos\JJJJ\MM.
    pub fn foto() -> Thema {
        Thema::neu("foto")
    }
    pub fn kennung(&self) -> &str {
        &self.0
    }
    /// Wird nicht verschoben (unklar oder eigenes Foto ohne Thema).
    pub fn bleibt(&self) -> bool {
        self.0 == "unklar" || self.0 == "foto"
    }
    pub fn ist_unklar(&self) -> bool {
        self.0 == "unklar"
    }
}

/// Foto- oder Dokument-Thema.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Art {
    Foto,
    Dokument,
}

/// Beschreibung eines Themas.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThemaDef {
    pub kennung: String,
    /// Name, zugleich Ordnername
    pub name: String,
    pub art: Art,
    /// Erklärung für die Oberfläche
    #[serde(default)]
    pub erklaerung: String,
    /// Beschreibungen für das Bildmodell (nur eigene Foto-Themen)
    #[serde(default)]
    pub beschreibungen: Vec<String>,
    /// Stichwörter mit Gewicht (Dokumente; ganze Wörter, DE/EN)
    #[serde(default)]
    pub stichwoerter: Vec<(String, u32)>,
    #[serde(default)]
    pub eingebaut: bool,
    /// In der Auswahl voreingestellt
    #[serde(default)]
    pub vorgewaehlt: bool,
}

impl ThemaDef {
    pub fn thema(&self) -> Thema {
        Thema::neu(&self.kennung)
    }

    /// Zielordner unter dem Sortier-Ziel: Fotos\<Name> bzw. Dokumente\<Name>.
    pub fn ordner(&self, basis: &Path) -> PathBuf {
        let kat = match self.art {
            Art::Foto => "Fotos",
            Art::Dokument => "Dokumente",
        };
        basis.join(kat).join(kern::metadaten::ordnername(&self.name))
    }

    /// Fotos mit Monatsordner, Dokumente nur mit Jahr.
    pub fn mit_monat(&self) -> bool {
        self.art == Art::Foto
    }

    /// Eigenes Thema anlegen. `stichwoerter`: durch Komma getrennt.
    pub fn eigenes(name: &str, art: Art, beschreibung: &str, stichwoerter: &str) -> ThemaDef {
        let name = name.trim();
        let slug: String = crate::regeln::falten(name)
            .chars()
            .map(|c| if c.is_alphanumeric() { c } else { '-' })
            .collect::<String>()
            .trim_matches('-')
            .to_string();
        let mut beschreibungen = Vec::new();
        let b = if beschreibung.trim().is_empty() { name } else { beschreibung.trim() };
        if art == Art::Foto {
            beschreibungen = vec![b.to_string(), format!("ein Foto von {b}"), format!("a photo of {b}")];
        }
        let mut sw: Vec<(String, u32)> = stichwoerter
            .split([',', ';', '\n'])
            .map(|w| w.trim().to_lowercase())
            .filter(|w| !w.is_empty())
            .map(|w| (w, 3))
            .collect();
        if art == Art::Dokument && sw.is_empty() {
            sw.push((name.to_lowercase(), 3));
        }
        ThemaDef {
            kennung: format!("eigen:{slug}"),
            name: name.to_string(),
            art,
            erklaerung: beschreibung.trim().to_string(),
            beschreibungen,
            stichwoerter: sw,
            eingebaut: false,
            vorgewaehlt: true,
        }
    }
}

fn sw(liste: &[(&str, u32)]) -> Vec<(String, u32)> {
    liste.iter().map(|(w, g)| (w.to_string(), *g)).collect()
}

pub const SCREENSHOTS: &str = "screenshots";
pub const MESSENGER: &str = "messenger";
pub const DOKUMENTFOTOS: &str = "dokumentfotos";
pub const SELFIES: &str = "selfies";
pub const RECHNUNGEN: &str = "rechnungen";
pub const VERTRAEGE: &str = "vertraege";

/// Die vorgeschlagenen Themen.
pub fn eingebaute() -> Vec<ThemaDef> {
    let foto = |k: &str, n: &str, e: &str, vor: bool| ThemaDef {
        kennung: k.into(),
        name: n.into(),
        art: Art::Foto,
        erklaerung: e.into(),
        beschreibungen: vec![],
        stichwoerter: vec![],
        eingebaut: true,
        vorgewaehlt: vor,
    };
    let dok = |k: &str, n: &str, e: &str, s: &[(&str, u32)]| ThemaDef {
        kennung: k.into(),
        name: n.into(),
        art: Art::Dokument,
        erklaerung: e.into(),
        beschreibungen: vec![],
        stichwoerter: sw(s),
        eingebaut: true,
        vorgewaehlt: true,
    };
    vec![
        foto(SCREENSHOTS, "Screenshots", "Bildschirmfotos von PC und Handy, Memes", true),
        foto(MESSENGER, "Messenger-Bilder", "Empfangene Bilder aus WhatsApp, Signal, Telegram & Co.", true),
        foto(
            DOKUMENTFOTOS,
            "Dokument-Fotos",
            "Fotos und Scans von Dokumenten, die zu keinem Dokument-Thema passen",
            true,
        ),
        foto(SELFIES, "Selfies", "Fotos mit der Frontkamera", false),
        dok(RECHNUNGEN, "Rechnungen", "Rechnungen, Quittungen, Kassenbons – auch als Foto", crate::regeln::RECHNUNG),
        dok(VERTRAEGE, "Verträge", "Verträge und Vereinbarungen – auch als Foto", crate::regeln::VERTRAG),
        dok(
            "versicherung",
            "Versicherung",
            "Policen, Beitragsrechnungen, Schadensmeldungen",
            &[
                ("versicherung", 3),
                ("versicherungsnummer", 4),
                ("versicherungsschein", 4),
                ("versicherungsnehmer", 4),
                ("police", 3),
                ("policennummer", 4),
                ("schadensmeldung", 4),
                ("schadennummer", 4),
                ("haftpflicht", 3),
                ("hausrat", 3),
                ("kfz-versicherung", 4),
                ("krankenversicherung", 3),
                ("selbstbeteiligung", 3),
                ("insurance", 3),
                ("policy number", 4),
                ("insured", 3),
                ("policyholder", 4),
                ("claim number", 4),
                ("deductible", 3),
                ("premium", 1),
            ],
        ),
        dok(
            "bank",
            "Bank und Finanzen",
            "Kontoauszüge, Kreditkarte, Depot, Kredite",
            &[
                ("kontoauszug", 4),
                ("kontostand", 3),
                ("saldo", 3),
                ("alter saldo", 4),
                ("neuer saldo", 4),
                ("überweisung", 2),
                ("lastschrift", 2),
                ("gutschrift", 1),
                ("depot", 3),
                ("depotauszug", 4),
                ("wertpapier", 3),
                ("kreditkarte", 3),
                ("kreditkartenabrechnung", 4),
                ("darlehen", 3),
                ("tilgung", 3),
                ("zinsen", 2),
                ("bic", 1),
                ("bank statement", 4),
                ("account statement", 4),
                ("opening balance", 4),
                ("closing balance", 4),
                ("credit card statement", 4),
                ("interest rate", 3),
            ],
        ),
        dok(
            "behoerden",
            "Steuer und Behörden",
            "Finanzamt, Bescheide, Ämter",
            &[
                ("finanzamt", 4),
                ("steuerbescheid", 4),
                ("einkommensteuer", 4),
                ("einkommensteuerbescheid", 4),
                ("steuererklärung", 4),
                ("steuer-id", 4),
                ("steueridentifikationsnummer", 4),
                ("bescheid", 3),
                ("aktenzeichen", 3),
                ("rechtsbehelfsbelehrung", 4),
                ("behörde", 3),
                ("bürgeramt", 3),
                ("landratsamt", 3),
                ("stadtverwaltung", 3),
                ("familienkasse", 4),
                ("kindergeld", 4),
                ("jobcenter", 4),
                ("agentur für arbeit", 4),
                ("deutsche rentenversicherung", 4),
                ("widerspruch", 2),
                ("tax return", 4),
                ("tax assessment", 4),
                ("hmrc", 4),
                ("internal revenue service", 4),
            ],
        ),
        dok(
            "arbeit",
            "Arbeit und Gehalt",
            "Lohnabrechnungen, Zeugnisse, Bewerbungen",
            &[
                ("lohnabrechnung", 4),
                ("gehaltsabrechnung", 4),
                ("entgeltabrechnung", 4),
                ("verdienstabrechnung", 4),
                ("bruttolohn", 4),
                ("nettolohn", 4),
                ("auszahlungsbetrag", 3),
                ("lohnsteuer", 3),
                ("sozialversicherung", 2),
                ("personalnummer", 3),
                ("arbeitszeugnis", 4),
                ("lebenslauf", 4),
                ("bewerbung", 3),
                ("urlaubsantrag", 3),
                ("payslip", 4),
                ("pay slip", 4),
                ("gross pay", 4),
                ("net pay", 4),
                ("salary", 3),
                ("curriculum vitae", 4),
            ],
        ),
        dok(
            "gesundheit",
            "Gesundheit",
            "Arztbriefe, Befunde, Rezepte, Impfungen",
            &[
                ("arztbrief", 4),
                ("befund", 3),
                ("diagnose", 3),
                ("rezept", 3),
                ("patient", 3),
                ("patientin", 3),
                ("krankenhaus", 3),
                ("klinik", 2),
                ("praxis", 2),
                ("zahnarzt", 3),
                ("impfung", 3),
                ("impfpass", 4),
                ("krankmeldung", 4),
                ("arbeitsunfähigkeitsbescheinigung", 4),
                ("physiotherapie", 3),
                ("labor", 2),
                ("diagnosis", 3),
                ("prescription", 3),
                ("hospital", 3),
                ("vaccination", 3),
                ("medical report", 4),
            ],
        ),
    ]
}

/// Die gewählten Themen eines Laufs.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Katalog {
    pub themen: Vec<ThemaDef>,
}

impl Katalog {
    /// Alle vorgeschlagenen Themen mit Voreinstellung.
    pub fn standard() -> Katalog {
        Katalog { themen: eingebaute().into_iter().filter(|t| t.vorgewaehlt).collect() }
    }
    pub fn def(&self, t: &Thema) -> Option<&ThemaDef> {
        self.themen.iter().find(|d| d.kennung == t.0)
    }
    pub fn hat(&self, kennung: &str) -> bool {
        self.themen.iter().any(|d| d.kennung == kennung)
    }
    pub fn name(&self, t: &Thema) -> String {
        match t.kennung() {
            "unklar" => "Unklar".into(),
            "foto" => "Eigene Fotos".into(),
            k => self.def(t).map(|d| d.name.clone()).unwrap_or_else(|| k.to_string()),
        }
    }
    pub fn dokumente(&self) -> impl Iterator<Item = &ThemaDef> {
        self.themen.iter().filter(|d| d.art == Art::Dokument)
    }
    /// Eigene Foto-Themen (für das Bildmodell).
    pub fn eigene_fotothemen(&self) -> impl Iterator<Item = &ThemaDef> {
        self.themen.iter().filter(|d| d.art == Art::Foto && !d.beschreibungen.is_empty())
    }
    /// Kennung für gespeicherte Ergebnisse: ändern sich die Themen, werden
    /// unsichere Ergebnisse neu bewertet.
    pub fn signatur(&self) -> String {
        let mut h = blake3::Hasher::new();
        for d in &self.themen {
            h.update(d.kennung.as_bytes());
            for b in &d.beschreibungen {
                h.update(b.as_bytes());
            }
            for (w, g) in &d.stichwoerter {
                h.update(w.as_bytes());
                h.update(&g.to_le_bytes());
            }
        }
        h.finalize().to_hex()[..12].to_string()
    }
}

/// Ergebnis der Erkennung für eine Datei.
#[derive(Debug, Clone, PartialEq)]
pub struct Befund {
    pub thema: Thema,
    /// 0.0 … 1.0
    pub sicherheit: f32,
    /// 0 = Nutzer, 1 = Regeln, 2 = Bildmodell/Texterkennung
    pub stufe: u8,
    /// Kurze Begründung für die Vorschau.
    pub grund: String,
}

impl Befund {
    pub fn neu(thema: Thema, sicherheit: f32, stufe: u8, grund: impl Into<String>) -> Self {
        Befund { thema, sicherheit: sicherheit.clamp(0.0, 1.0), stufe, grund: grund.into() }
    }
    pub fn unklar(stufe: u8, grund: impl Into<String>) -> Self {
        Befund::neu(Thema::unklar(), 0.0, stufe, grund)
    }
    pub fn foto(sicherheit: f32, stufe: u8, grund: impl Into<String>) -> Self {
        Befund::neu(Thema::foto(), sicherheit, stufe, grund)
    }
}

/// Ab dieser Sicherheit wird ein Vorschlag übernommen; darunter bleibt die
/// Datei liegen bzw. kommt in die Rückfrage.
pub const SCHWELLE: f32 = 0.6;
