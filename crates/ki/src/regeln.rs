//! Stufe 1: schnelle Erkennung ohne Modell [F28].
//!
//! - Fotos: Kamera-Daten (EXIF), Dateiname („Screenshot“, „Bildschirmfoto“),
//!   typische Bildschirmmaße.
//! - Dokumente: Stichwörter auf Deutsch UND Englisch im Text und im Namen.

use std::fs;
use std::io::BufReader;
use std::path::Path;

use crate::thema::{Befund, Thema};

/// Welche Art Datei die KI betrachtet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Art {
    /// JPEG, PNG, WebP, BMP, GIF, TIFF
    Bild,
    /// HEIC und RAW werden übersprungen (Entscheidung E2)
    BildUebersprungen,
    /// PDF, DOCX, ODT, TXT, MD
    Dokument,
    /// Alles andere: bleibt unberührt
    Sonstiges,
}

pub fn art(pfad: &Path) -> Art {
    let ext = pfad.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "jpg" | "jpeg" | "jpe" | "png" | "webp" | "bmp" | "gif" | "tif" | "tiff" => Art::Bild,
        "heic" | "heif" | "avif" | "raw" | "cr2" | "cr3" | "nef" | "arw" | "dng" | "orf" | "rw2" | "raf" | "srw"
        | "pef" => Art::BildUebersprungen,
        "pdf" | "docx" | "odt" | "txt" | "md" => Art::Dokument,
        _ => Art::Sonstiges,
    }
}

pub fn ist_pdf(pfad: &Path) -> bool {
    pfad.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
}

/// Merkmale eines Bildes aus Name und Metadaten.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Bildmerkmale {
    /// Name deutet auf einen Screenshot hin.
    pub name_screenshot: bool,
    /// Kamera-Hersteller in den EXIF-Daten.
    pub kamera: Option<String>,
    /// Breite und Höhe passen zu einem Bildschirm (und keine Kamera).
    pub bildschirmmass: bool,
    pub breite: u32,
    pub hoehe: u32,
}

const SCREENSHOT_NAMEN: &[&str] = &[
    "screenshot",
    "screen shot",
    "screen_shot",
    "bildschirmfoto",
    "bildschirmaufnahme",
    "bildschirmkopie",
    "screencapture",
    "screen capture",
    "bildschirmausschnitt",
];

/// Übliche Bildschirmauflösungen (Monitore, Notebooks, Telefone).
const BILDSCHIRME: &[(u32, u32)] = &[
    (1024, 768),
    (1280, 720),
    (1280, 800),
    (1280, 1024),
    (1360, 768),
    (1366, 768),
    (1440, 900),
    (1536, 864),
    (1600, 900),
    (1680, 1050),
    (1920, 1080),
    (1920, 1200),
    (2048, 1152),
    (2560, 1080),
    (2560, 1440),
    (2560, 1600),
    (2880, 1800),
    (3024, 1964),
    (3440, 1440),
    (3456, 2234),
    (3840, 2160),
    (750, 1334),
    (828, 1792),
    (1080, 1920),
    (1080, 2220),
    (1080, 2340),
    (1080, 2400),
    (1125, 2436),
    (1170, 2532),
    (1179, 2556),
    (1242, 2688),
    (1284, 2778),
    (1290, 2796),
    (1440, 2560),
    (1440, 3040),
    (1440, 3200),
];

pub fn bildmerkmale(pfad: &Path) -> Bildmerkmale {
    let name = pfad.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    let name_screenshot = SCREENSHOT_NAMEN.iter().any(|m| name.contains(m))
        // Windows-Snipping-Tool, Android "Screenshot_2023…" ist oben enthalten
        || name.starts_with("snip") || name.starts_with("scr_");
    let kamera = kamera(pfad);
    let (breite, hoehe) = image::image_dimensions(pfad).unwrap_or((0, 0));
    let bildschirmmass =
        kamera.is_none() && BILDSCHIRME.iter().any(|&(w, h)| (breite, hoehe) == (w, h) || (breite, hoehe) == (h, w));
    Bildmerkmale { name_screenshot, kamera, bildschirmmass, breite, hoehe }
}

/// Kamera-Hersteller oder -Modell aus EXIF.
pub fn kamera(pfad: &Path) -> Option<String> {
    let f = fs::File::open(pfad).ok()?;
    let exif = exif::Reader::new().read_from_container(&mut BufReader::new(f)).ok()?;
    for tag in [exif::Tag::Make, exif::Tag::Model] {
        if let Some(feld) = exif.get_field(tag, exif::In::PRIMARY) {
            let t = feld.display_value().to_string().trim_matches(|c: char| c == '"' || c.is_whitespace()).to_string();
            if !t.is_empty() {
                return Some(t);
            }
        }
    }
    None
}

/// Befund nur aus den Regeln (wenn kein Bildmodell vorhanden ist).
/// `None`: ohne Modell nicht entscheidbar.
pub fn bild_ohne_modell(m: &Bildmerkmale) -> Option<Befund> {
    if m.name_screenshot {
        return Some(Befund::neu(Thema::Screenshot, 0.9, 1, "Dateiname deutet auf einen Screenshot hin"));
    }
    if let Some(k) = &m.kamera {
        return Some(Befund::neu(Thema::Foto, 0.8, 1, format!("Kamera-Daten vorhanden ({k})")));
    }
    if m.bildschirmmass {
        return Some(Befund::neu(
            Thema::Screenshot,
            0.7,
            1,
            format!("Bildschirmgröße {}×{}, keine Kamera-Daten", m.breite, m.hoehe),
        ));
    }
    None
}

// ------------------------------------------------------------ Dokumente --

/// Stichwörter mit Gewicht. Gesucht wird nach ganzen Wörtern (ohne
/// Groß-/Kleinschreibung); Deutsch und Englisch.
const RECHNUNG: &[(&str, u32)] = &[
    ("rechnungsnummer", 4),
    ("rechnungs-nr", 4),
    ("rechnung nr", 4),
    ("rechnungsdatum", 4),
    ("rechnungsbetrag", 4),
    ("invoice number", 4),
    ("invoice no", 4),
    ("invoice date", 4),
    ("amount due", 4),
    ("total due", 4),
    ("balance due", 4),
    ("zahlbar bis", 3),
    ("ust-idnr", 3),
    ("ust-id", 3),
    ("steuernummer", 2),
    ("rechnung", 3),
    ("invoice", 3),
    ("quittung", 3),
    ("receipt", 3),
    ("kassenbon", 3),
    ("kassenbeleg", 3),
    ("bill to", 3),
    ("billing address", 2),
    ("payment due", 3),
    ("mwst", 2),
    ("umsatzsteuer", 2),
    ("mehrwertsteuer", 2),
    ("vat", 2),
    ("sales tax", 2),
    ("gesamtbetrag", 2),
    ("nettobetrag", 2),
    ("bruttobetrag", 2),
    ("zwischensumme", 2),
    ("subtotal", 2),
    ("summe", 1),
    ("total", 1),
    ("betrag", 1),
    ("bankverbindung", 1),
    ("iban", 1),
];

const VERTRAG: &[(&str, u32)] = &[
    ("vertragspartner", 4),
    ("vertragsparteien", 4),
    ("vertragsbeginn", 4),
    ("vertragslaufzeit", 4),
    ("vertragsgegenstand", 4),
    ("kündigungsfrist", 4),
    ("mietvertrag", 4),
    ("arbeitsvertrag", 4),
    ("kaufvertrag", 4),
    ("dienstvertrag", 4),
    ("darlehensvertrag", 4),
    ("versicherungsvertrag", 4),
    ("hereinafter", 4),
    ("governing law", 4),
    ("in witness whereof", 4),
    ("the parties", 3),
    ("this agreement", 4),
    ("terms and conditions", 2),
    ("vertrag", 3),
    ("vereinbarung", 3),
    ("agreement", 3),
    ("contract", 3),
    ("kündigung", 2),
    ("laufzeit", 2),
    ("termination", 2),
    ("effective date", 3),
    ("whereas", 3),
    ("unterschrift", 2),
    ("signature", 2),
    ("ort, datum", 2),
    ("vermieter", 2),
    ("mieter", 2),
    ("arbeitgeber", 2),
    ("arbeitnehmer", 2),
    ("landlord", 2),
    ("tenant", 2),
    ("employer", 2),
    ("employee", 1),
    ("§", 1),
];

/// Kommt `wort` als ganzes Wort (bzw. Wortgruppe) in `text` vor?
/// `text` muss bereits klein geschrieben sein.
pub fn enthaelt_wort(text: &str, wort: &str) -> bool {
    let rand = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric());
    let mut start = 0;
    while let Some(i) = text[start..].find(wort) {
        let a = start + i;
        let e = a + wort.len();
        if rand(text[..a].chars().next_back()) && rand(text[e..].chars().next()) {
            return true;
        }
        start = a + wort.chars().next().map(|c| c.len_utf8()).unwrap_or(1);
    }
    false
}

/// Klein schreiben und Umlaute vereinfachen (ä -> a, ß -> ss): Die
/// Texterkennung liefert keine Umlaute, Dateinamen manchmal auch nicht.
pub fn falten(s: &str) -> String {
    s.to_lowercase().replace('ä', "a").replace('ö', "o").replace('ü', "u").replace('ß', "ss")
}

/// Punkte für Rechnung und Vertrag (Text + Dateiname).
pub fn punkte(text: &str, name: &str) -> (u32, u32) {
    let t = falten(text);
    let n = falten(name).replace(['_', '-', '.'], " ");
    let zaehle = |liste: &[(&str, u32)]| -> u32 {
        liste.iter().filter(|(w, _)| enthaelt_wort(&t, &falten(w))).map(|(_, g)| g).sum()
    };
    let mut r = zaehle(RECHNUNG);
    let mut v = zaehle(VERTRAG);
    // Dateiname: starkes Zeichen
    if ["rechnung", "invoice", "quittung", "receipt", "kassenbon"].iter().any(|w| n.contains(w)) {
        r += 4;
    }
    if ["vertrag", "contract", "agreement", "vereinbarung"].iter().any(|w| n.contains(w)) {
        v += 4;
    }
    (r, v)
}

/// Ist der ausgelesene Text brauchbar? (sonst: gescanntes PDF ohne Text) [F27]
pub fn text_brauchbar(text: &str) -> bool {
    text.chars().filter(|c| c.is_alphabetic()).count() >= 40
}

/// Ergebnis der Stichwort-Prüfung eines Dokuments.
#[derive(Debug, Clone, PartialEq)]
pub enum DokumentRegel {
    Fertig(Befund),
    /// Sowohl Rechnung als auch Vertrag denkbar – das Sprachmodell soll entscheiden.
    Unsicher(Befund),
}

pub fn dokument(text: &str, name: &str) -> DokumentRegel {
    let (r, v) = punkte(text, name);
    let sicherheit = |a: u32, b: u32| (0.55 + 0.04 * (a - b) as f32).min(0.95);
    if r >= 6 && r >= 2 * v {
        return DokumentRegel::Fertig(Befund::neu(
            Thema::Rechnung,
            sicherheit(r, v),
            1,
            format!("Stichwörter für Rechnung ({r} Punkte, Vertrag {v})"),
        ));
    }
    if v >= 6 && v >= 2 * r {
        return DokumentRegel::Fertig(Befund::neu(
            Thema::Vertrag,
            sicherheit(v, r),
            1,
            format!("Stichwörter für Vertrag ({v} Punkte, Rechnung {r})"),
        ));
    }
    if r + v >= 4 {
        return DokumentRegel::Unsicher(Befund::unklar(
            1,
            format!("nicht eindeutig (Rechnung {r}, Vertrag {v} Punkte)"),
        ));
    }
    DokumentRegel::Fertig(Befund::unklar(1, "weder Rechnung noch Vertrag erkannt"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wortgrenzen() {
        assert!(enthaelt_wort("total vat 19%", "vat"));
        assert!(!enthaelt_wort("private daten", "vat"));
        assert!(enthaelt_wort("rechnung nr. 4711", "rechnung nr"));
        assert!(!enthaelt_wort("berechnung der fläche", "rechnung"));
        assert!(enthaelt_wort("§ 5 kündigung", "§"));
        assert!(enthaelt_wort("ä rechnung", "rechnung"));
        // Texterkennung ohne Umlaute
        assert_eq!(punkte("Kundigungsfrist", "").1, punkte("Kündigungsfrist", "").1);
    }

    #[test]
    fn rechnung_deutsch_und_englisch() {
        let de = "Musterfirma GmbH\nRechnung\nRechnungsnummer: 2024-001\nRechnungsdatum: 03.02.2024\n\
                  Nettobetrag 100,00 EUR\nMwSt 19% 19,00 EUR\nGesamtbetrag 119,00 EUR\nZahlbar bis 17.02.2024";
        assert!(matches!(dokument(de, "scan.pdf"), DokumentRegel::Fertig(b) if b.thema == Thema::Rechnung));
        let en = "ACME Ltd\nINVOICE\nInvoice number: 1234\nBill to: John Doe\nSubtotal $100\nVAT 20%\nAmount due: $120";
        assert!(matches!(dokument(en, "doc.pdf"), DokumentRegel::Fertig(b) if b.thema == Thema::Rechnung));
    }

    #[test]
    fn vertrag_deutsch_und_englisch() {
        let de = "Mietvertrag\nzwischen Vermieter Herrn A und Mieter Frau B (Vertragsparteien)\n\
                  § 1 Mietsache\n§ 2 Vertragsbeginn und Laufzeit\n§ 3 Kündigungsfrist\nOrt, Datum, Unterschrift";
        assert!(matches!(dokument(de, "x.pdf"), DokumentRegel::Fertig(b) if b.thema == Thema::Vertrag));
        let en = "SERVICE AGREEMENT\nThis Agreement is made between ACME (hereinafter \"Provider\") and Client.\n\
                  WHEREAS ... Termination ... Governing law ... IN WITNESS WHEREOF the parties have signed.";
        assert!(matches!(dokument(en, "x.pdf"), DokumentRegel::Fertig(b) if b.thema == Thema::Vertrag));
    }

    #[test]
    fn sonstige_dokumente_bleiben() {
        let t = "Bedienungsanleitung für die Kaffeemaschine. Bitte lesen Sie diese Anleitung sorgfältig.";
        assert!(matches!(dokument(t, "anleitung.pdf"), DokumentRegel::Fertig(b) if b.thema == Thema::Unklar));
        assert!(!text_brauchbar("  \n 12 3 "));
    }

    #[test]
    fn arten() {
        assert_eq!(art(Path::new("a.JPG")), Art::Bild);
        assert_eq!(art(Path::new("a.heic")), Art::BildUebersprungen);
        assert_eq!(art(Path::new("a.pdf")), Art::Dokument);
        assert_eq!(art(Path::new("a.mp4")), Art::Sonstiges);
    }
}
