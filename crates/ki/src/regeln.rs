//! Stufe 1: schnelle Erkennung ohne Modell [F28].
//!
//! - Fotos: Kamera-Daten (EXIF), Dateiname („Screenshot“, „Bildschirmfoto“),
//!   typische Bildschirmmaße.
//! - Dokumente: Stichwörter auf Deutsch UND Englisch im Text und im Namen.

use std::fs;
use std::io::BufReader;
use std::path::Path;

use crate::thema::{Befund, Katalog, Thema, SCREENSHOTS};

/// Welche Art Datei die KI betrachtet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Art {
    /// JPEG, PNG, WebP, BMP, GIF, TIFF
    Bild,
    /// AVIF und RAW werden übersprungen (Entscheidung E2; HEIC seit 0.9 gelesen)
    BildUebersprungen,
    /// PDF, DOCX, ODT, TXT, MD
    Dokument,
    /// Alles andere: bleibt unberührt
    Sonstiges,
}

pub fn art(pfad: &Path) -> Art {
    let ext = pfad.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "jpg" | "jpeg" | "jpe" | "png" | "webp" | "bmp" | "gif" | "tif" | "tiff" | "heic" | "heif" => Art::Bild,
        "avif" | "raw" | "cr2" | "cr3" | "nef" | "arw" | "dng" | "orf" | "rw2" | "raf" | "srw"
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
    /// Dateiname/Ordner deuten auf einen Messenger hin (WhatsApp & Co.)
    pub messenger: bool,
    /// Aufnahmezeit, -ort und Kamera (0.8)
    pub aufnahme: kern::metadaten::Aufnahme,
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
    let aufnahme = kern::metadaten::aufnahme(pfad);
    let kamera = aufnahme.kamera.name();
    let (breite, hoehe) = image::image_dimensions(pfad).unwrap_or((0, 0));
    let bildschirmmass =
        kamera.is_none() && BILDSCHIRME.iter().any(|&(w, h)| (breite, hoehe) == (w, h) || (breite, hoehe) == (h, w));
    let messenger = kamera.is_none() && messenger_name(pfad);
    Bildmerkmale { name_screenshot, kamera, bildschirmmass, breite, hoehe, messenger, aufnahme }
}

/// Name oder Ordner typisch für Messenger-Bilder (ohne Kamera-Daten, weil
/// WhatsApp & Co. diese entfernen).
pub fn messenger_name(pfad: &Path) -> bool {
    let name = pfad.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    let ordner = pfad.parent().map(|p| p.to_string_lossy().to_lowercase()).unwrap_or_default();
    let b = name.as_bytes();
    // IMG-20240101-WA0001.jpg (Android), PHOTO-2024-01-01-12-00-00.jpg (iOS-Export)
    let wa =
        name.starts_with("img-") && b.len() > 16 && b[4..12].iter().all(u8::is_ascii_digit) && &name[12..16] == "-wa0";
    let ios = name.starts_with("photo-") && b.len() > 16 && b[6..10].iter().all(u8::is_ascii_digit) && b[10] == b'-';
    wa || ios
        || name.starts_with("whatsapp image")
        || name.starts_with("signal-")
        || (name.starts_with("photo_") && name.contains('@'))
        || ["whatsapp", "telegram", "signal", "messenger", "threema"].iter().any(|m| ordner.contains(m))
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
pub fn bild_ohne_modell(m: &Bildmerkmale, kat: &Katalog) -> Option<Befund> {
    let screen = kat.hat(SCREENSHOTS);
    if m.name_screenshot && screen {
        return Some(Befund::neu(Thema::neu(SCREENSHOTS), 0.9, 1, "Dateiname deutet auf einen Screenshot hin"));
    }
    if m.messenger && kat.hat(crate::thema::MESSENGER) {
        return Some(Befund::neu(
            Thema::neu(crate::thema::MESSENGER),
            0.85,
            1,
            "Messenger-Bild (Name, keine Kamera-Daten)",
        ));
    }
    if m.aufnahme.kamera.frontkamera() && kat.hat(crate::thema::SELFIES) {
        return Some(Befund::neu(Thema::neu(crate::thema::SELFIES), 0.9, 1, "Frontkamera"));
    }
    if let Some(k) = &m.kamera {
        return Some(Befund::foto(0.8, 1, format!("eigenes Foto (Kamera {k})")));
    }
    if m.bildschirmmass && screen {
        return Some(Befund::neu(
            Thema::neu(SCREENSHOTS),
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
pub(crate) const RECHNUNG: &[(&str, u32)] = &[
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

pub(crate) const VERTRAG: &[(&str, u32)] = &[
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

/// Punkte je Dokument-Thema (Text + Dateiname), absteigend sortiert.
pub fn punkte(text: &str, name: &str, kat: &Katalog) -> Vec<(Thema, u32)> {
    let t = falten(text);
    let n = falten(name).replace(['_', '-', '.'], " ");
    let mut v: Vec<(Thema, u32)> = kat
        .dokumente()
        .map(|d| {
            let mut p: u32 = d.stichwoerter.iter().filter(|(w, _)| enthaelt_wort(&t, &falten(w))).map(|(_, g)| g).sum();
            // Dateiname: Themenname oder starke Stichwörter
            let im_namen = n.contains(&falten(&d.name))
                || d.stichwoerter.iter().any(|(w, g)| *g >= 3 && w.len() >= 5 && n.contains(&falten(w)));
            if im_namen {
                p += 4;
            }
            (d.thema(), p)
        })
        .collect();
    v.sort_by_key(|e| std::cmp::Reverse(e.1));
    v
}

/// Ist der ausgelesene Text brauchbar? (sonst: gescanntes PDF ohne Text) [F27]
pub fn text_brauchbar(text: &str) -> bool {
    text.chars().filter(|c| c.is_alphabetic()).count() >= 40
}

/// Ergebnis der Stichwort-Prüfung eines Dokuments.
#[derive(Debug, Clone, PartialEq)]
pub enum DokumentRegel {
    Fertig(Befund),
    /// Mehrere Themen denkbar – Rückfrage beim Nutzer.
    Unsicher(Befund),
}

pub fn dokument(text: &str, name: &str, kat: &Katalog) -> DokumentRegel {
    let p = punkte(text, name, kat);
    let (bester, a) = p.first().cloned().unwrap_or((Thema::unklar(), 0));
    let b = p.get(1).map(|x| x.1).unwrap_or(0);
    let zweiter = p.get(1).map(|x| kat.name(&x.0)).unwrap_or_default();
    if a >= 6 && 2 * a >= 3 * b {
        let sicherheit = (0.55 + 0.04 * (a - b) as f32).min(0.95);
        return DokumentRegel::Fertig(Befund::neu(
            bester.clone(),
            sicherheit,
            1,
            format!(
                "Stichwörter für {} ({a} Punkte{})",
                kat.name(&bester),
                if b > 0 { format!(", {zweiter} {b}") } else { String::new() }
            ),
        ));
    }
    if a >= 4 {
        return DokumentRegel::Unsicher(Befund::unklar(
            1,
            format!("nicht eindeutig ({} {a}, {zweiter} {b} Punkte)", kat.name(&bester)),
        ));
    }
    DokumentRegel::Fertig(Befund::unklar(1, "keinem Dokument-Thema zuzuordnen"))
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
        let k = Katalog::standard();
        let v = |t: &str| punkte(t, "", &k).iter().find(|x| x.0.kennung() == "vertraege").unwrap().1;
        assert_eq!(v("Kundigungsfrist"), v("Kündigungsfrist"));
    }

    #[test]
    fn rechnung_deutsch_und_englisch() {
        let de = "Musterfirma GmbH\nRechnung\nRechnungsnummer: 2024-001\nRechnungsdatum: 03.02.2024\n\
                  Nettobetrag 100,00 EUR\nMwSt 19% 19,00 EUR\nGesamtbetrag 119,00 EUR\nZahlbar bis 17.02.2024";
        assert!(
            matches!(dokument(de, "scan.pdf", &Katalog::standard()), DokumentRegel::Fertig(b) if b.thema.kennung() == "rechnungen")
        );
        let en = "ACME Ltd\nINVOICE\nInvoice number: 1234\nBill to: John Doe\nSubtotal $100\nVAT 20%\nAmount due: $120";
        assert!(
            matches!(dokument(en, "doc.pdf", &Katalog::standard()), DokumentRegel::Fertig(b) if b.thema.kennung() == "rechnungen")
        );
    }

    #[test]
    fn vertrag_deutsch_und_englisch() {
        let de = "Mietvertrag\nzwischen Vermieter Herrn A und Mieter Frau B (Vertragsparteien)\n\
                  § 1 Mietsache\n§ 2 Vertragsbeginn und Laufzeit\n§ 3 Kündigungsfrist\nOrt, Datum, Unterschrift";
        assert!(
            matches!(dokument(de, "x.pdf", &Katalog::standard()), DokumentRegel::Fertig(b) if b.thema.kennung() == "vertraege")
        );
        let en = "SERVICE AGREEMENT\nThis Agreement is made between ACME (hereinafter \"Provider\") and Client.\n\
                  WHEREAS ... Termination ... Governing law ... IN WITNESS WHEREOF the parties have signed.";
        assert!(
            matches!(dokument(en, "x.pdf", &Katalog::standard()), DokumentRegel::Fertig(b) if b.thema.kennung() == "vertraege")
        );
    }

    #[test]
    fn sonstige_dokumente_bleiben() {
        let t = "Bedienungsanleitung für die Kaffeemaschine. Bitte lesen Sie diese Anleitung sorgfältig.";
        assert!(
            matches!(dokument(t, "anleitung.pdf", &Katalog::standard()), DokumentRegel::Fertig(b) if b.thema.ist_unklar())
        );
        assert!(!text_brauchbar("  \n 12 3 "));
    }

    #[test]
    fn alltags_dokumente() {
        let k = Katalog::standard();
        let thema = |t: &str| match dokument(t, "x.pdf", &k) {
            DokumentRegel::Fertig(b) | DokumentRegel::Unsicher(b) => b.thema.kennung().to_string(),
        };
        assert_eq!(
            thema("Kontoauszug Nr. 3/2024\nAlter Saldo 1.000 EUR\nNeuer Saldo 900 EUR\nLastschrift Strom"),
            "bank"
        );
        assert_eq!(
            thema("Finanzamt München\nEinkommensteuerbescheid 2023\nSteuer-ID 123\nRechtsbehelfsbelehrung"),
            "behoerden"
        );
        assert_eq!(thema("Gehaltsabrechnung März\nBruttolohn 3.000\nNettolohn 2.000\nPersonalnummer 77"), "arbeit");
        assert_eq!(thema("Arztbrief\nPatient: Max\nDiagnose: ...\nBefund unauffällig"), "gesundheit");
        assert_eq!(
            thema("Versicherungsschein\nVersicherungsnummer 12\nVersicherungsnehmer Max\nHaftpflicht"),
            "versicherung"
        );
    }

    #[test]
    fn messenger_namen() {
        assert!(messenger_name(Path::new("/x/IMG-20240101-WA0001.jpg")));
        assert!(messenger_name(Path::new("/x/WhatsApp Images/foto.jpg")));
        assert!(!messenger_name(Path::new("/x/IMG_20240101_120000.jpg")));
    }

    #[test]
    fn arten() {
        assert_eq!(art(Path::new("a.JPG")), Art::Bild);
        assert_eq!(art(Path::new("a.heic")), Art::Bild);
        assert_eq!(art(Path::new("a.pdf")), Art::Dokument);
        assert_eq!(art(Path::new("a.mp4")), Art::Sonstiges);
    }
}
