//! Metadaten aus Dateien (Version 0.8): Aufnahmezeit und -ort von Fotos und
//! Videos, Kamera, Erstellungsdatum von Dokumenten, Interpret/Album von Musik.
//!
//! Alles wird nur gelesen. Unplausible Kamerazeiten (z. B. 01.01.2000 nach
//! leerer Uhrbatterie) werden erkannt und nicht verwendet.

use std::fs;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

use chrono::{Datelike, NaiveDate, NaiveDateTime, Timelike};

/// Kamera-Angaben aus EXIF.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Kamera {
    pub hersteller: Option<String>,
    pub modell: Option<String>,
    pub objektiv: Option<String>,
}

impl Kamera {
    /// "Hersteller Modell" (für Vergleiche: eigene oder fremde Kamera).
    pub fn name(&self) -> Option<String> {
        match (&self.hersteller, &self.modell) {
            (Some(h), Some(m)) if m.starts_with(h.as_str()) => Some(m.clone()),
            (Some(h), Some(m)) => Some(format!("{h} {m}")),
            (h, m) => h.clone().or_else(|| m.clone()),
        }
    }
    /// Frontkamera (Selfie)?
    pub fn frontkamera(&self) -> bool {
        self.objektiv.as_deref().is_some_and(|o| {
            let o = o.to_lowercase();
            o.contains("front") || o.contains("selfie")
        })
    }
}

/// Was die Metadaten eines Fotos oder Videos hergeben.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Aufnahme {
    pub zeit: Option<NaiveDateTime>,
    /// Zeit vorhanden, aber unplausibel (z. B. 01.01.2000) – nicht verwendet
    pub zeit_unplausibel: Option<NaiveDateTime>,
    /// (Breite, Länge) in Grad
    pub ort: Option<(f64, f64)>,
    pub kamera: Kamera,
}

/// Ist diese Kamerazeit glaubwürdig? Erkennt typische Werte leerer
/// Uhrbatterien (1970, 1980, 01.01.2000 usw.) und Zeiten in der Zukunft.
pub fn zeit_plausibel(z: &NaiveDateTime) -> bool {
    if z.year() < 1990 {
        return false;
    }
    let werkszeit = z.month() == 1 && z.day() == 1 && z.hour() == 0 && [2000, 2001, 2002, 2010].contains(&z.year());
    if werkszeit {
        return false;
    }
    let morgen = chrono::Local::now().naive_local() + chrono::Duration::days(1);
    *z <= morgen
}

fn pruefen(z: Option<NaiveDateTime>, a: &mut Aufnahme) {
    match z {
        Some(z) if zeit_plausibel(&z) => a.zeit = Some(z),
        Some(z) => a.zeit_unplausibel = Some(z),
        None => {}
    }
}

/// Metadaten eines Fotos (EXIF, auch HEIC/RAW) oder Videos (MP4/MOV).
pub fn aufnahme(pfad: &Path) -> Aufnahme {
    let ext = pfad.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let mut a = Aufnahme::default();
    if ["mp4", "m4v", "mov", "3gp"].contains(&ext.as_str()) {
        if let Ok(f) = fs::File::open(pfad) {
            let (z, ort) = video(f).unwrap_or_default();
            pruefen(z, &mut a);
            a.ort = ort;
        }
        return a;
    }
    let Ok(f) = fs::File::open(pfad) else { return a };
    let Ok(exif) = exif::Reader::new().read_from_container(&mut BufReader::new(f)) else { return a };
    let text = |tag: exif::Tag| -> Option<String> {
        let f = exif.get_field(tag, exif::In::PRIMARY)?;
        let t = f.display_value().to_string().trim_matches(|c: char| c == '"' || c.is_whitespace()).to_string();
        (!t.is_empty()).then_some(t)
    };
    a.kamera = Kamera {
        hersteller: text(exif::Tag::Make),
        modell: text(exif::Tag::Model),
        objektiv: text(exif::Tag::LensModel),
    };
    let mut zeit = None;
    for tag in [exif::Tag::DateTimeOriginal, exif::Tag::DateTimeDigitized, exif::Tag::DateTime] {
        if let Some(feld) = exif.get_field(tag, exif::In::PRIMARY) {
            if let exif::Value::Ascii(ref v) = feld.value {
                if let Some(Ok(dt)) = v.first().map(|b| exif::DateTime::from_ascii(b)) {
                    zeit = NaiveDate::from_ymd_opt(dt.year as i32, dt.month as u32, dt.day as u32)
                        .and_then(|d| d.and_hms_opt(dt.hour as u32, dt.minute as u32, dt.second as u32));
                    if zeit.is_some() {
                        break;
                    }
                }
            }
        }
    }
    pruefen(zeit, &mut a);
    a.ort = gps(&exif);
    a
}

fn gps(exif: &exif::Exif) -> Option<(f64, f64)> {
    let grad = |tag: exif::Tag, ref_tag: exif::Tag, negativ: u8| -> Option<f64> {
        let f = exif.get_field(tag, exif::In::PRIMARY)?;
        let exif::Value::Rational(ref v) = f.value else { return None };
        if v.len() < 3 || v.iter().any(|r| r.denom == 0) {
            return None;
        }
        let mut g = v[0].to_f64() + v[1].to_f64() / 60.0 + v[2].to_f64() / 3600.0;
        if let Some(r) = exif.get_field(ref_tag, exif::In::PRIMARY) {
            if let exif::Value::Ascii(ref a) = r.value {
                if a.first().and_then(|s| s.first()) == Some(&negativ) {
                    g = -g;
                }
            }
        }
        Some(g)
    };
    let br = grad(exif::Tag::GPSLatitude, exif::Tag::GPSLatitudeRef, b'S')?;
    let la = grad(exif::Tag::GPSLongitude, exif::Tag::GPSLongitudeRef, b'W')?;
    // 0/0 = Kamera ohne Empfang
    ((br.abs() > 1e-6 || la.abs() > 1e-6) && br.abs() <= 90.0 && la.abs() <= 180.0).then_some((br, la))
}

// ------------------------------------------------------------- Videos --

/// Aufnahmezeit (mvhd) und Ort (©xyz) aus MP4/MOV.
/// Zeit und Ort aus einem Video (MP4/MOV).
type VideoDaten = (Option<NaiveDateTime>, Option<(f64, f64)>);

fn video<R: Read + Seek>(mut f: R) -> Option<VideoDaten> {
    let ende = f.seek(SeekFrom::End(0)).ok()?;
    let moov = finde_box(&mut f, 0, ende, b"moov")?;
    let mut zeit = None;
    let mut ort = None;
    if let Some((s, e)) = finde_box(&mut f, moov.0, moov.1, b"mvhd") {
        let mut kopf = [0u8; 12];
        f.seek(SeekFrom::Start(s)).ok()?;
        if e - s >= 12 && f.read_exact(&mut kopf).is_ok() {
            let sek = if kopf[0] == 1 {
                let mut b = [0u8; 8];
                f.seek(SeekFrom::Start(s + 4)).ok()?;
                f.read_exact(&mut b).ok()?;
                u64::from_be_bytes(b)
            } else {
                u32::from_be_bytes([kopf[4], kopf[5], kopf[6], kopf[7]]) as u64
            };
            // Sekunden seit 1904 (UTC) -> Ortszeit
            if sek > 2_082_844_800 {
                zeit = chrono::DateTime::from_timestamp((sek - 2_082_844_800) as i64, 0)
                    .map(|t| t.with_timezone(&chrono::Local).naive_local());
            }
        }
    }
    if let Some(udta) = finde_box(&mut f, moov.0, moov.1, b"udta") {
        if let Some((s, e)) = finde_box(&mut f, udta.0, udta.1, b"\xa9xyz") {
            let mut b = vec![0u8; ((e - s) as usize).min(64)];
            f.seek(SeekFrom::Start(s)).ok()?;
            if f.read_exact(&mut b).is_ok() {
                // 2 Byte Länge, 2 Byte Sprache, dann z. B. "+48.1371+011.5754/"
                ort = iso6709(&String::from_utf8_lossy(&b[4.min(b.len())..]));
            }
        }
    }
    Some((zeit, ort))
}

/// Sucht eine Box direkt unterhalb [start, ende). Liefert (Inhalt-Start, Ende).
fn finde_box<R: Read + Seek>(f: &mut R, mut pos: u64, ende: u64, typ: &[u8; 4]) -> Option<(u64, u64)> {
    while pos + 8 <= ende {
        f.seek(SeekFrom::Start(pos)).ok()?;
        let mut k = [0u8; 8];
        f.read_exact(&mut k).ok()?;
        let mut groesse = u32::from_be_bytes([k[0], k[1], k[2], k[3]]) as u64;
        let mut kopf = 8;
        if groesse == 1 {
            let mut b = [0u8; 8];
            f.read_exact(&mut b).ok()?;
            groesse = u64::from_be_bytes(b);
            kopf = 16;
        } else if groesse == 0 {
            groesse = ende - pos;
        }
        if groesse < kopf {
            return None;
        }
        if &k[4..8] == typ {
            return Some((pos + kopf, (pos + groesse).min(ende)));
        }
        pos += groesse;
    }
    None
}

/// "+48.1371+011.5754/" -> (48.1371, 11.5754)
pub fn iso6709(s: &str) -> Option<(f64, f64)> {
    let s = s.trim_matches(|c: char| c == '\0' || c.is_whitespace());
    let b = s.as_bytes();
    let teil = |von: usize| -> Option<(f64, usize)> {
        let mut i = von + 1;
        while i < b.len() && (b[i].is_ascii_digit() || b[i] == b'.') {
            i += 1;
        }
        Some((s.get(von..i)?.parse().ok()?, i))
    };
    if !matches!(b.first(), Some(b'+' | b'-')) {
        return None;
    }
    let (br, i) = teil(0)?;
    if !matches!(b.get(i), Some(b'+' | b'-')) {
        return None;
    }
    let (la, _) = teil(i)?;
    (br.abs() <= 90.0 && la.abs() <= 180.0).then_some((br, la))
}

// ----------------------------------------------------------- Dokumente --

/// Erstellungsdatum eines Dokuments (PDF: Info/CreationDate, DOCX/ODT:
/// Dokument-Eigenschaften). Unplausible Werte werden verworfen.
pub fn dokument_datum(pfad: &Path) -> Option<NaiveDateTime> {
    let ext = pfad.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let roh = match ext.as_str() {
        "pdf" => pdf_datum(pfad),
        "docx" | "xlsx" | "pptx" => zip_text(pfad, "docProps/core.xml").and_then(|x| xml_wert(&x, "dcterms:created")),
        "odt" | "ods" | "odp" => zip_text(pfad, "meta.xml").and_then(|x| xml_wert(&x, "meta:creation-date")),
        _ => None,
    }?;
    let z = iso_zeit(&roh)?;
    zeit_plausibel(&z).then_some(z)
}

fn pdf_datum(pfad: &Path) -> Option<String> {
    // Nur Anfang und Ende lesen: Info-Wörterbuch steht fast immer dort
    let mut f = fs::File::open(pfad).ok()?;
    let laenge = f.metadata().ok()?.len();
    let mut daten = Vec::new();
    f.by_ref().take(256 * 1024).read_to_end(&mut daten).ok()?;
    if laenge > 512 * 1024 {
        f.seek(SeekFrom::End(-(256 * 1024))).ok()?;
        f.read_to_end(&mut daten).ok()?;
    }
    let t = String::from_utf8_lossy(&daten);
    let i = t.find("/CreationDate")?;
    let rest = &t[i + 13..];
    let a = rest.find("(D:").or_else(|| rest.find('('))?;
    let rest = &rest[a..];
    let e = rest.find(')')?;
    let d: String = rest[..e].chars().filter(|c| c.is_ascii_digit()).take(14).collect();
    (d.len() >= 8).then(|| {
        format!(
            "{}-{}-{}T{}:{}:{}",
            &d[0..4],
            &d[4..6],
            &d[6..8],
            d.get(8..10).unwrap_or("00"),
            d.get(10..12).unwrap_or("00"),
            d.get(12..14).unwrap_or("00")
        )
    })
}

fn zip_text(pfad: &Path, eintrag: &str) -> Option<String> {
    let mut z = zip::ZipArchive::new(fs::File::open(pfad).ok()?).ok()?;
    let mut e = z.by_name(eintrag).ok()?;
    let mut s = String::new();
    e.by_ref().take(1024 * 1024).read_to_string(&mut s).ok()?;
    Some(s)
}

fn xml_wert(xml: &str, tag: &str) -> Option<String> {
    let a = xml.find(&format!("<{tag}"))?;
    let rest = &xml[a..];
    let b = rest.find('>')? + 1;
    let e = rest.find(&format!("</{tag}>"))?;
    Some(rest[b..e].trim().to_string())
}

/// "2023-05-12T10:20:30Z" oder "2023-05-12" -> NaiveDateTime
fn iso_zeit(s: &str) -> Option<NaiveDateTime> {
    let d: Vec<u32> = s
        .split(|c: char| !c.is_ascii_digit())
        .filter(|t| !t.is_empty())
        .take(6)
        .filter_map(|t| t.parse().ok())
        .collect();
    let datum = NaiveDate::from_ymd_opt(*d.first()? as i32, *d.get(1)?, *d.get(2)?)?;
    datum.and_hms_opt(*d.get(3).unwrap_or(&0), *d.get(4).unwrap_or(&0), *d.get(5).unwrap_or(&0))
}

// --------------------------------------------------------------- Musik --

/// Interpret und Album aus den Musik-Tags (MP3, FLAC, M4A, OGG …).
pub fn musik(pfad: &Path) -> Option<(String, Option<String>)> {
    use lofty::file::TaggedFileExt;
    use lofty::tag::Accessor;
    let datei = lofty::read_from_path(pfad).ok()?;
    let tag = datei.primary_tag().or_else(|| datei.first_tag())?;
    let interpret = tag
        .get_string(lofty::tag::ItemKey::AlbumArtist)
        .map(str::to_string)
        .or_else(|| tag.artist().map(|a| a.to_string()))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())?;
    let album = tag.album().map(|a| a.trim().to_string()).filter(|s| !s.is_empty());
    Some((interpret, album))
}

/// Text als Ordnername tauglich machen (alle Systeme): verbotene Zeichen
/// ersetzen, Punkte/Leerzeichen am Ende entfernen, Länge begrenzen.
pub fn ordnername(s: &str) -> String {
    let mut t: String =
        s.chars()
            .map(|c| {
                if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control() {
                    '_'
                } else {
                    c
                }
            })
            .collect();
    t = t.trim().trim_end_matches(['.', ' ']).to_string();
    if t.chars().count() > 80 {
        t = t.chars().take(80).collect::<String>().trim_end().to_string();
    }
    let gross = t.to_uppercase();
    let basis = gross.split('.').next().unwrap_or("");
    if t.is_empty()
        || ["CON", "PRN", "AUX", "NUL"].contains(&basis)
        || (basis.len() == 4 && (basis.starts_with("COM") || basis.starts_with("LPT")))
    {
        t = format!("_{t}");
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plausible_zeiten() {
        let z = |j, m, t, h| NaiveDate::from_ymd_opt(j, m, t).unwrap().and_hms_opt(h, 0, 0).unwrap();
        assert!(zeit_plausibel(&z(2023, 8, 12, 14)));
        assert!(!zeit_plausibel(&z(2000, 1, 1, 0)));
        assert!(!zeit_plausibel(&z(1970, 1, 1, 0)));
        assert!(!zeit_plausibel(&z(2099, 1, 1, 0)));
    }

    #[test]
    fn ortsangabe_video() {
        assert_eq!(iso6709("+48.1371+011.5754/"), Some((48.1371, 11.5754)));
        assert_eq!(iso6709("-33.8688+151.2093+012.000/"), Some((-33.8688, 151.2093)));
        assert_eq!(iso6709("abc"), None);
    }

    #[test]
    fn video_kopf_lesen() {
        // moov > mvhd (Version 0, Zeit) + udta > ©xyz
        let sek: u32 = 2_082_844_800 + 1_692_000_000; // August 2023
        let mut mvhd = vec![0u8; 4];
        mvhd.extend_from_slice(&sek.to_be_bytes());
        mvhd.extend_from_slice(&[0u8; 8]);
        let boxen = |typ: &[u8], inhalt: &[u8]| {
            let mut v = ((inhalt.len() + 8) as u32).to_be_bytes().to_vec();
            v.extend_from_slice(typ);
            v.extend_from_slice(inhalt);
            v
        };
        let mut xyz = vec![0, 18, 0x15, 0xc7];
        xyz.extend_from_slice(b"+41.9028+012.4964/");
        let udta = boxen(b"udta", &boxen(b"\xa9xyz", &xyz));
        let mut moov_inhalt = boxen(b"mvhd", &mvhd);
        moov_inhalt.extend(udta);
        let mut datei = boxen(b"ftyp", b"isom");
        datei.extend(boxen(b"moov", &moov_inhalt));
        let (z, ort) = video(std::io::Cursor::new(datei)).unwrap();
        assert_eq!(z.unwrap().year(), 2023);
        assert_eq!(ort, Some((41.9028, 12.4964)));
    }

    #[test]
    fn dokument_daten() {
        assert_eq!(iso_zeit("2023-05-12T10:20:30Z").unwrap().year(), 2023);
        assert_eq!(
            xml_wert(
                "<a><dcterms:created xsi:type=\"x\">2021-02-03T00:00:00Z</dcterms:created></a>",
                "dcterms:created"
            )
            .as_deref(),
            Some("2021-02-03T00:00:00Z")
        );
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("a.pdf");
        fs::write(&p, b"%PDF-1.4\n1 0 obj << /Producer (x) /CreationDate (D:20220315120000+01'00') >> endobj").unwrap();
        assert_eq!(dokument_datum(&p).unwrap().month(), 3);
    }

    #[test]
    fn ordnernamen() {
        assert_eq!(ordnername("AC/DC"), "AC_DC");
        assert_eq!(ordnername("Album: Teil 1."), "Album_ Teil 1");
        assert_eq!(ordnername("CON"), "_CON");
    }
}
