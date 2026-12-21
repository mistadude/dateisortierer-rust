//! Standort-Prüfung (Datenschutz, Version 0.8).
//!
//! Zeigt, welche Fotos und Videos den genauen Aufnahmeort enthalten, und
//! erstellt auf Wunsch Kopien von JPEG-Fotos ohne Standort zum Weitergeben.
//! Die Originale bleiben unverändert.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use walkdir::WalkDir;

use crate::modell::{Fehlschlag, Fortschritt, Phase};

#[derive(Debug, Clone, PartialEq)]
pub struct StandortDatei {
    pub pfad: PathBuf,
    /// (Breite, Länge)
    pub ort: (f64, f64),
    pub zeit: Option<chrono::NaiveDateTime>,
}

const ENDUNGEN: &[&str] =
    &["jpg", "jpeg", "jpe", "heic", "heif", "tif", "tiff", "dng", "png", "webp", "mp4", "mov", "m4v", "3gp"];

/// Fotos und Videos mit Ortsangabe suchen.
pub fn suchen(
    quellen: &[PathBuf],
    ausschluss: &[PathBuf],
    abbruch: &AtomicBool,
    melde: &mut dyn FnMut(Fortschritt),
) -> Result<Vec<StandortDatei>, Fehlschlag> {
    let namen = plattform::standard_ausschluss_namen();
    let mut aus = Vec::new();
    let mut n = 0u64;
    let mut letzte = Instant::now() - Duration::from_secs(1);
    for q in quellen {
        let mut it = WalkDir::new(q).follow_links(false).into_iter();
        while let Some(e) = it.next() {
            let Ok(e) = e else { continue };
            if abbruch.load(Ordering::Relaxed) {
                return Err(Fehlschlag::Abgebrochen);
            }
            if e.file_type().is_dir() {
                let name = e.file_name().to_string_lossy();
                if e.depth() > 0
                    && (ausschluss.iter().any(|a| plattform::liegt_in(e.path(), a))
                        || namen.iter().any(|m| plattform::name_passt(&name, m)))
                {
                    it.skip_current_dir();
                }
                continue;
            }
            let ext = e.path().extension().map(|x| x.to_string_lossy().to_lowercase()).unwrap_or_default();
            if !e.file_type().is_file() || !ENDUNGEN.contains(&ext.as_str()) {
                continue;
            }
            n += 1;
            if letzte.elapsed() >= Duration::from_millis(100) {
                letzte = Instant::now();
                melde(Fortschritt {
                    phase: Phase::Standort,
                    dateien_erledigt: n,
                    dateien_gesamt: 0,
                    bytes_erledigt: 0,
                    bytes_gesamt: 0,
                    aktuell: Some(e.path().to_path_buf()),
                });
            }
            let a = crate::metadaten::aufnahme(e.path());
            if let Some(ort) = a.ort {
                aus.push(StandortDatei { pfad: e.path().to_path_buf(), ort, zeit: a.zeit.or(a.zeit_unplausibel) });
            }
        }
    }
    Ok(aus)
}

/// Kann eine Kopie ohne Standort erstellt werden? (nur JPEG)
pub fn kopie_moeglich(pfad: &Path) -> bool {
    pfad.extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .is_some_and(|e| ["jpg", "jpeg", "jpe"].contains(&e.as_str()))
}

/// Kopie eines JPEG-Fotos ohne Standort (GPS) und ohne XMP-Daten in
/// `ordner` anlegen: "<Name> (ohne Standort).jpg". Bildinhalt und übrige
/// Angaben (Datum, Kamera, Drehung) bleiben erhalten. Liefert den Pfad.
pub fn kopie_ohne_standort(quelle: &Path, ordner: &Path) -> Result<PathBuf, String> {
    if !kopie_moeglich(quelle) {
        return Err("nur für JPEG-Fotos möglich".into());
    }
    let daten = std::fs::read(quelle).map_err(|e| e.to_string())?;
    let neu = jpeg_ohne_standort(&daten)?;
    std::fs::create_dir_all(ordner).map_err(|e| e.to_string())?;
    let stamm = quelle.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let mut n = 1;
    loop {
        let name =
            if n == 1 { format!("{stamm} (ohne Standort).jpg") } else { format!("{stamm} (ohne Standort {n}).jpg") };
        let ziel = ordner.join(name);
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&ziel) {
            Ok(mut f) => {
                f.write_all(&neu).map_err(|e| e.to_string())?;
                return Ok(ziel);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => n += 1,
            Err(e) => return Err(e.to_string()),
        }
    }
}

/// JPEG-Daten ohne GPS-Angaben und ohne XMP.
pub fn jpeg_ohne_standort(daten: &[u8]) -> Result<Vec<u8>, String> {
    if daten.len() < 4 || daten[0] != 0xFF || daten[1] != 0xD8 {
        return Err("keine JPEG-Datei".into());
    }
    // neues EXIF ohne GPS
    let neues_exif: Option<Vec<u8>> = match exif::Reader::new().read_from_container(&mut std::io::Cursor::new(daten)) {
        Ok(exif) => {
            let mut w = exif::experimental::Writer::new();
            let felder: Vec<&exif::Field> = exif
                .fields()
                .filter(|f| f.ifd_num == exif::In::PRIMARY)
                .filter(|f| f.tag.context() != exif::Context::Gps)
                .filter(|f| {
                    ![exif::Tag::GPSInfoIFDPointer, exif::Tag::ExifIFDPointer, exif::Tag::InteropIFDPointer]
                        .contains(&f.tag)
                })
                .filter(|f| f.tag != exif::Tag::MakerNote)
                .collect();
            for f in &felder {
                w.push_field(f);
            }
            let mut tiff = std::io::Cursor::new(Vec::new());
            w.write(&mut tiff, exif.little_endian()).map_err(|e| format!("EXIF schreiben: {e}"))?;
            Some(tiff.into_inner())
        }
        Err(_) => None,
    };
    let mut aus = vec![0xFF, 0xD8];
    if let Some(t) = &neues_exif {
        let laenge = t.len() + 8;
        if laenge > 0xFFFF {
            return Err("EXIF-Daten zu groß".into());
        }
        aus.extend_from_slice(&[0xFF, 0xE1]);
        aus.extend_from_slice(&(laenge as u16).to_be_bytes());
        aus.extend_from_slice(b"Exif\0\0");
        aus.extend_from_slice(t);
    }
    let mut i = 2;
    while i + 4 <= daten.len() {
        if daten[i] != 0xFF {
            return Err("JPEG-Aufbau nicht erkannt".into());
        }
        let marker = daten[i + 1];
        if marker == 0xDA {
            // Bilddaten bis zum Ende unverändert übernehmen
            aus.extend_from_slice(&daten[i..]);
            return Ok(aus);
        }
        if marker == 0xD8 || (0xD0..=0xD7).contains(&marker) || marker == 0x01 || marker == 0xFF {
            aus.extend_from_slice(&daten[i..i + 2]);
            i += 2;
            continue;
        }
        let laenge = u16::from_be_bytes([daten[i + 2], daten[i + 3]]) as usize;
        let ende = (i + 2 + laenge).min(daten.len());
        let inhalt = &daten[i + 4..ende];
        // APP1 (EXIF oder XMP) weglassen – EXIF wurde oben neu geschrieben
        let weglassen =
            marker == 0xE1 && (inhalt.starts_with(b"Exif\0") || inhalt.starts_with(b"http://ns.adobe.com/"));
        if !weglassen {
            aus.extend_from_slice(&daten[i..ende]);
        }
        i = ende;
    }
    Ok(aus)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jpeg_mit_gps() -> Vec<u8> {
        use exif::experimental::Writer;
        use exif::{Field, In, Rational, Tag, Value};
        let felder = [
            Field { tag: Tag::Make, ifd_num: In::PRIMARY, value: Value::Ascii(vec![b"Canon".to_vec()]) },
            Field {
                tag: Tag::DateTimeOriginal,
                ifd_num: In::PRIMARY,
                value: Value::Ascii(vec![b"2023:08:12 10:00:00".to_vec()]),
            },
            Field { tag: Tag::GPSLatitudeRef, ifd_num: In::PRIMARY, value: Value::Ascii(vec![b"N".to_vec()]) },
            Field {
                tag: Tag::GPSLatitude,
                ifd_num: In::PRIMARY,
                value: Value::Rational(vec![Rational::from((41, 1)), Rational::from((54, 1)), Rational::from((10, 1))]),
            },
            Field { tag: Tag::GPSLongitudeRef, ifd_num: In::PRIMARY, value: Value::Ascii(vec![b"E".to_vec()]) },
            Field {
                tag: Tag::GPSLongitude,
                ifd_num: In::PRIMARY,
                value: Value::Rational(vec![Rational::from((12, 1)), Rational::from((29, 1)), Rational::from((50, 1))]),
            },
        ];
        let mut w = Writer::new();
        for f in &felder {
            w.push_field(f);
        }
        let mut tiff = std::io::Cursor::new(Vec::new());
        w.write(&mut tiff, false).unwrap();
        let tiff = tiff.into_inner();
        // echtes kleines JPEG erzeugen und EXIF davor setzen
        let mut bild = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_pixel(16, 16, image::Rgb([200, 100, 50]))
            .write_to(&mut bild, image::ImageFormat::Jpeg)
            .unwrap();
        let bild = bild.into_inner();
        let mut jpg = vec![0xFF, 0xD8, 0xFF, 0xE1];
        jpg.extend_from_slice(&((tiff.len() + 8) as u16).to_be_bytes());
        jpg.extend_from_slice(b"Exif\0\0");
        jpg.extend_from_slice(&tiff);
        jpg.extend_from_slice(&bild[2..]);
        jpg
    }

    #[test]
    fn standort_entfernen() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("rom.jpg");
        std::fs::write(&p, jpeg_mit_gps()).unwrap();
        let a = crate::metadaten::aufnahme(&p);
        let (br, la) = a.ort.unwrap();
        assert!((br - 41.9028).abs() < 0.001 && (la - 12.4972).abs() < 0.001);

        let gefunden = suchen(&[t.path().to_path_buf()], &[], &AtomicBool::new(false), &mut |_| {}).unwrap();
        assert_eq!(gefunden.len(), 1);

        let k = kopie_ohne_standort(&p, &t.path().join("ohne")).unwrap();
        assert!(k.ends_with("rom (ohne Standort).jpg"));
        let b = crate::metadaten::aufnahme(&k);
        assert_eq!(b.ort, None, "Standort entfernt");
        assert!(b.zeit.is_some(), "Aufnahmezeit bleibt");
        assert_eq!(b.kamera.hersteller.as_deref(), Some("Canon"));
        assert!(image::open(&k).is_ok(), "Bild bleibt lesbar");
        assert_eq!(std::fs::read(&p).unwrap(), jpeg_mit_gps(), "Original unverändert");
    }
}
