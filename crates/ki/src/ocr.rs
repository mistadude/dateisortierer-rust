//! Texterkennung (OCR) für Fotos und Scans von Dokumenten [F27, F35].
//!
//! Baustein: ocrs (reines Rust, Lizenz MIT/Apache 2.0) mit zwei kleinen
//! Modellen (Text finden, Text lesen; zusammen etwa 12 MB). Das Lese-Modell
//! kennt nur lateinische Buchstaben ohne Umlaute – die Stichwortsuche
//! gleicht das aus (ä = a usw., siehe regeln::falten).

use std::path::Path;

use ocrs::{ImageSource, OcrEngine, OcrEngineParams};

/// Längere Bildseite vor der Erkennung (schneller, für Dokumentseiten genug).
const MAX_PIXEL: u32 = 2000;

pub struct Texterkennung {
    engine: OcrEngine,
}

fn fehler(e: impl std::fmt::Display) -> String {
    format!("Texterkennung: {e}")
}

impl Texterkennung {
    pub fn laden(erkennung: &Path, lesen: &Path) -> Result<Self, String> {
        let erkennung = rten::Model::load_file(erkennung).map_err(fehler)?;
        let lesen = rten::Model::load_file(lesen).map_err(fehler)?;
        let engine = OcrEngine::new(OcrEngineParams {
            detection_model: Some(erkennung),
            recognition_model: Some(lesen),
            ..Default::default()
        })
        .map_err(fehler)?;
        Ok(Texterkennung { engine })
    }

    /// Text eines Bildes.
    pub fn bild(&self, bild: &image::DynamicImage) -> Result<String, String> {
        let bild = if bild.width() > MAX_PIXEL || bild.height() > MAX_PIXEL {
            bild.resize(MAX_PIXEL, MAX_PIXEL, image::imageops::FilterType::Triangle)
        } else {
            bild.clone()
        };
        let rgb = bild.to_rgb8();
        let quelle = ImageSource::from_bytes(rgb.as_raw(), rgb.dimensions()).map_err(fehler)?;
        let eingabe = self.engine.prepare_input(quelle).map_err(fehler)?;
        let woerter = self.engine.detect_words(&eingabe).map_err(fehler)?;
        let zeilen = self.engine.find_text_lines(&eingabe, &woerter);
        let texte = self.engine.recognize_text(&eingabe, &zeilen).map_err(fehler)?;
        Ok(texte.iter().flatten().map(|z| z.to_string()).filter(|z| z.trim().len() > 1).collect::<Vec<_>>().join("\n"))
    }

    /// Text einer Bilddatei.
    pub fn datei(&self, pfad: &Path) -> Result<String, String> {
        let bild = crate::bild::oeffnen(pfad)?;
        self.bild(&bild)
    }
}
