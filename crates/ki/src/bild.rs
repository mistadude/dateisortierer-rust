//! Stufe 2: Bildmodell SigLIP 2 (Apache 2.0) über Candle, nur Prozessor [F28].
//!
//! Vergleicht ein Bild mit festen Beschreibungen („a screenshot of …“,
//! „a photo of a person“, „a photo of an invoice“ …). SigLIP 2 ist
//! mehrsprachig trainiert; die Beschreibungen sind englisch, erkannt werden
//! Bilder unabhängig von der Sprache der Texte darin.
//!
//! Die Text-Seite des Modells wird nur einmal gebraucht: Die Merkmale der
//! Beschreibungen werden zwischengespeichert, danach wird nur noch der
//! Bild-Teil geladen (etwa 400 MB statt 1,5 GB Arbeitsspeicher).

use std::path::{Path, PathBuf};

use candle_core::{DType, Device, Tensor, D};
use candle_nn::{Module, VarBuilder};
use candle_transformers::models::siglip;

use crate::thema::{Befund, Thema};

/// Gruppen von Beschreibungen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gruppe {
    Bildschirm,
    Foto,
    Rechnung,
    Vertrag,
    Dokument,
    /// Grafiken ohne Thema (Zeichnung, Logo, Muster …) – bleiben unklar
    Sonstiges,
}

pub const BESCHREIBUNGEN: &[(Gruppe, &str)] = &[
    (Gruppe::Bildschirm, "a screenshot of a computer screen"),
    (Gruppe::Bildschirm, "a screenshot of a smartphone app"),
    (Gruppe::Bildschirm, "a screenshot of a website"),
    (Gruppe::Bildschirm, "a screenshot of a chat conversation"),
    (Gruppe::Bildschirm, "a meme with text"),
    (Gruppe::Bildschirm, "a screenshot of a video game"),
    (Gruppe::Foto, "a photo of a person"),
    (Gruppe::Foto, "a photo of a group of people"),
    (Gruppe::Foto, "a selfie"),
    (Gruppe::Foto, "a photo of a child"),
    (Gruppe::Foto, "a photo of a landscape"),
    (Gruppe::Foto, "a photo of a city"),
    (Gruppe::Foto, "a photo of a beach"),
    (Gruppe::Foto, "a photo of an animal"),
    (Gruppe::Foto, "a photo of food"),
    (Gruppe::Foto, "a photo of an object"),
    (Gruppe::Foto, "a photo of a building"),
    (Gruppe::Foto, "a photo of a car"),
    (Gruppe::Foto, "a photo of a room"),
    (Gruppe::Rechnung, "a photo of an invoice"),
    (Gruppe::Rechnung, "a photo of a receipt"),
    (Gruppe::Rechnung, "a scanned invoice"),
    (Gruppe::Vertrag, "a photo of a contract"),
    (Gruppe::Vertrag, "a scanned contract document"),
    (Gruppe::Dokument, "a scanned document page with text"),
    (Gruppe::Dokument, "a photo of a printed letter"),
    (Gruppe::Sonstiges, "an abstract pattern"),
    (Gruppe::Sonstiges, "a drawing"),
    (Gruppe::Sonstiges, "a logo"),
    (Gruppe::Sonstiges, "an icon"),
    (Gruppe::Sonstiges, "a diagram"),
    (Gruppe::Sonstiges, "a cartoon illustration"),
];

const GROESSE: u32 = 224;

/// Anteile (Summe der Wahrscheinlichkeiten) je Gruppe.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Anteile {
    pub bildschirm: f32,
    pub foto: f32,
    pub rechnung: f32,
    pub vertrag: f32,
    pub dokument: f32,
    pub sonstiges: f32,
}

impl Anteile {
    /// Alle dokumentartigen Gruppen zusammen.
    pub fn dokumentartig(&self) -> f32 {
        self.rechnung + self.vertrag + self.dokument
    }
}

pub struct Bildmodell {
    vision: siglip::VisionModel,
    /// normierte Text-Merkmale [n, d]
    texte: Tensor,
    skala: f32,
    versatz: f32,
    geraet: Device,
}

fn fehler(e: impl std::fmt::Display) -> String {
    format!("Bildmodell: {e}")
}

impl Bildmodell {
    /// Lädt das Modell. `cache`: Ordner für die Text-Merkmale.
    pub fn laden(
        gewichte: &Path,
        tokenizer: &Path,
        konfiguration: &Path,
        cache: Option<&Path>,
    ) -> Result<Self, String> {
        let geraet = Device::Cpu;
        let cfg: siglip::Config =
            serde_json::from_str(&std::fs::read_to_string(konfiguration).map_err(fehler)?).map_err(fehler)?;
        // SAFETY: die Datei wird während der Nutzung nicht verändert (eigener Modellordner).
        let vb = unsafe { VarBuilder::from_mmaped_safetensors(&[gewichte], DType::F32, &geraet) }.map_err(fehler)?;
        let skala = vb.get(&[1], "logit_scale").and_then(|t| t.exp()?.to_vec1::<f32>()).map_err(fehler)?[0];
        let versatz = vb.get(&[1], "logit_bias").and_then(|t| t.to_vec1::<f32>()).map_err(fehler)?[0];

        let cache_datei: Option<PathBuf> = cache.map(|c| {
            let meta = std::fs::metadata(gewichte).ok();
            let mut h = blake3::Hasher::new();
            for (_, b) in BESCHREIBUNGEN {
                h.update(b.as_bytes());
                h.update(b"\n");
            }
            h.update(&meta.as_ref().map(|m| m.len()).unwrap_or(0).to_le_bytes());
            h.update(format!("{:?}", meta.and_then(|m| m.modified().ok())).as_bytes());
            c.join(format!("siglip_texte_{}.bin", &h.finalize().to_hex()[..16]))
        });
        let n = BESCHREIBUNGEN.len();
        let gespeichert = cache_datei.as_ref().and_then(|p| std::fs::read(p).ok()).and_then(|b| {
            if b.is_empty() || b.len() % (4 * n) != 0 {
                return None;
            }
            let v: Vec<f32> = b.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
            let d = v.len() / n;
            Tensor::from_vec(v, (n, d), &geraet).ok()
        });
        let texte = match gespeichert {
            Some(t) => t,
            None => {
                let t = Self::texte_berechnen(&cfg, &vb, tokenizer, &geraet)?;
                if let Some(p) = &cache_datei {
                    if let Ok(v) = t.flatten_all().and_then(|x| x.to_vec1::<f32>()) {
                        let b: Vec<u8> = v.iter().flat_map(|x| x.to_le_bytes()).collect();
                        if let Some(o) = p.parent() {
                            let _ = std::fs::create_dir_all(o);
                        }
                        let _ = std::fs::write(p, b);
                    }
                }
                t
            }
        };
        let vision = siglip::VisionModel::new(&cfg.vision_config, true, vb.pp("vision_model")).map_err(fehler)?;
        Ok(Bildmodell { vision, texte, skala, versatz, geraet })
    }

    fn texte_berechnen(
        cfg: &siglip::Config,
        vb: &VarBuilder,
        tokenizer: &Path,
        geraet: &Device,
    ) -> Result<Tensor, String> {
        let tok = tokenizers::Tokenizer::from_file(tokenizer).map_err(fehler)?;
        let laenge = cfg.text_config.max_position_embeddings;
        let pad = tok.token_to_id("<pad>").unwrap_or(cfg.text_config.pad_token_id);
        let mut ids: Vec<u32> = Vec::with_capacity(BESCHREIBUNGEN.len() * laenge);
        for (_, b) in BESCHREIBUNGEN {
            // SigLIP 2 wurde mit klein geschriebenen Texten trainiert
            let enc = tok.encode(b.to_lowercase(), true).map_err(fehler)?;
            let mut v: Vec<u32> = enc.get_ids().to_vec();
            v.truncate(laenge);
            v.resize(laenge, pad);
            ids.extend(v);
        }
        let ids = Tensor::from_vec(ids, (BESCHREIBUNGEN.len(), laenge), geraet).map_err(fehler)?;
        let modell = siglip::TextModel::new(&cfg.text_config, vb.pp("text_model")).map_err(fehler)?;
        let t = modell.forward(&ids).map_err(fehler)?;
        normieren(&t).map_err(fehler)
    }

    /// Bild für das Modell vorbereiten: 224×224, Werte −1 … 1.
    pub fn vorbereiten(pfad: &Path) -> Result<Vec<f32>, String> {
        let bild = oeffnen_klein(pfad, 4 * GROESSE)?;
        let rgb = bild.resize_exact(GROESSE, GROESSE, image::imageops::FilterType::Triangle).to_rgb8();
        let n = (GROESSE * GROESSE) as usize;
        let mut v = vec![0f32; 3 * n];
        for (i, p) in rgb.pixels().enumerate() {
            for k in 0..3 {
                v[k * n + i] = p[k] as f32 / 127.5 - 1.0;
            }
        }
        Ok(v)
    }

    /// Anteile je Gruppe und Bildmerkmale (normiert, für Ähnlichkeit) für
    /// mehrere vorbereitete Bilder.
    pub fn bewerten(&self, bilder: &[Vec<f32>]) -> Result<Vec<(Anteile, Vec<f32>)>, String> {
        if bilder.is_empty() {
            return Ok(Vec::new());
        }
        let g = GROESSE as usize;
        let daten: Vec<f32> = bilder.iter().flatten().copied().collect();
        let x = Tensor::from_vec(daten, (bilder.len(), 3, g, g), &self.geraet).map_err(fehler)?;
        let merkmale = normieren(&self.vision.forward(&x).map_err(fehler)?).map_err(fehler)?;
        let logits = merkmale
            .matmul(&self.texte.t().map_err(fehler)?)
            .and_then(|l| (l * self.skala as f64)? + self.versatz as f64)
            .map_err(fehler)?;
        let p = candle_nn::ops::softmax(&logits, D::Minus1).and_then(|p| p.to_vec2::<f32>()).map_err(fehler)?;
        let m = merkmale.to_vec2::<f32>().map_err(fehler)?;
        Ok(p.into_iter()
            .zip(m)
            .map(|(zeile, merkmal)| {
                let mut a = Anteile::default();
                for ((gruppe, _), w) in BESCHREIBUNGEN.iter().zip(zeile) {
                    match gruppe {
                        Gruppe::Bildschirm => a.bildschirm += w,
                        Gruppe::Foto => a.foto += w,
                        Gruppe::Rechnung => a.rechnung += w,
                        Gruppe::Vertrag => a.vertrag += w,
                        Gruppe::Dokument => a.dokument += w,
                        Gruppe::Sonstiges => a.sonstiges += w,
                    }
                }
                (a, merkmal)
            })
            .collect())
    }
}

/// Bild öffnen (Format am Inhalt erkennen, Drehung aus EXIF anwenden).
pub fn oeffnen(pfad: &Path) -> Result<image::DynamicImage, String> {
    oeffnen_klein(pfad, u32::MAX)
}

/// Wie `oeffnen`, aber höchstens `max` Pixel an der längeren Seite.
pub fn oeffnen_klein(pfad: &Path, max: u32) -> Result<image::DynamicImage, String> {
    use image::ImageDecoder;
    let mut leser = image::ImageReader::open(pfad).map_err(fehler)?.with_guessed_format().map_err(fehler)?;
    let mut grenzen = image::Limits::default();
    grenzen.max_alloc = Some(1024 * 1024 * 1024);
    leser.limits(grenzen);
    let mut decoder = leser.into_decoder().map_err(|e| format!("Bild nicht lesbar: {e}"))?;
    let drehung = decoder.orientation().ok();
    let mut bild = image::DynamicImage::from_decoder(decoder).map_err(|e| format!("Bild nicht lesbar: {e}"))?;
    if bild.width() > max || bild.height() > max {
        bild = bild.thumbnail(max, max);
    }
    if let Some(d) = drehung {
        bild.apply_orientation(d);
    }
    Ok(bild)
}

/// Vorschaubild für die Rückfrage: (Breite, Höhe, RGBA-Bytes).
pub fn vorschaubild(pfad: &Path, groesse: u32) -> Option<(u32, u32, Vec<u8>)> {
    let b = oeffnen_klein(pfad, groesse.max(1) * 3).ok()?.thumbnail(groesse, groesse).to_rgba8();
    Some((b.width(), b.height(), b.into_raw()))
}

/// Ähnlichkeit zweier normierter Bildmerkmale (−1 … 1).
pub fn aehnlichkeit(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

fn normieren(t: &Tensor) -> candle_core::Result<Tensor> {
    let n = t.sqr()?.sum_keepdim(D::Minus1)?.sqrt()?;
    t.broadcast_div(&n)
}

/// Was nach dem Bildmodell feststeht.
#[derive(Debug, Clone, PartialEq)]
pub enum Urteil {
    Fertig(Befund),
    /// Dokumentartig: Texterkennung soll entscheiden (sonst gilt der Befund).
    Dokument(Befund),
    /// Unsicher: bleibt liegen bzw. kommt in die Rückfrage [F34].
    Offen(Befund),
}

/// Regeln (Stufe 1) und Bildmodell (Stufe 2) zusammenführen.
pub fn zusammenfuehren(m: &crate::regeln::Bildmerkmale, a: &Anteile) -> Urteil {
    let pz = |x: f32| (x * 100.0).round() as u32;
    let dok = a.dokumentartig();
    if dok >= 0.5 {
        // Inhalt geht vor: Foto einer Rechnung -> Rechnungen
        let anteil_r = a.rechnung / dok;
        let anteil_v = a.vertrag / dok;
        let ersatz = if dok >= 0.75 && anteil_r >= 0.7 {
            Befund::neu(
                Thema::Rechnung,
                dok * anteil_r,
                2,
                format!("sieht aus wie eine Rechnung ({} %)", pz(dok * anteil_r)),
            )
        } else if dok >= 0.75 && anteil_v >= 0.7 {
            Befund::neu(
                Thema::Vertrag,
                dok * anteil_v,
                2,
                format!("sieht aus wie ein Vertrag ({} %)", pz(dok * anteil_v)),
            )
        } else {
            Befund::unklar(2, format!("Dokument, Art unklar ({} %)", pz(dok)))
        };
        return Urteil::Dokument(ersatz);
    }
    if a.sonstiges >= 0.6 && !m.name_screenshot && m.kamera.is_none() {
        // Grafik, Zeichnung, Logo, Muster: keins der Themen
        return Urteil::Offen(Befund::unklar(2, format!("Grafik/Zeichnung ({} %)", pz(a.sonstiges))));
    }
    if m.name_screenshot && a.bildschirm >= 0.2 {
        return Urteil::Fertig(Befund::neu(
            Thema::Screenshot,
            0.95_f32.max(a.bildschirm),
            2,
            "Dateiname und Bildinhalt: Screenshot",
        ));
    }
    if let Some(k) = &m.kamera {
        if a.foto >= a.bildschirm {
            return Urteil::Fertig(Befund::neu(
                Thema::Foto,
                0.9_f32.max(a.foto),
                2,
                format!("Kamera-Daten ({k}) und Bildinhalt: Foto"),
            ));
        }
        // Kamera, aber Bildschirm-Inhalt: abfotografierter Bildschirm?
        return Urteil::Offen(Befund::unklar(2, format!("Kamera-Foto mit Bildschirm-Inhalt ({} %)", pz(a.bildschirm))));
    }
    if a.bildschirm >= 0.75 || (m.bildschirmmass && a.bildschirm >= 0.5) {
        return Urteil::Fertig(Befund::neu(
            Thema::Screenshot,
            a.bildschirm.max(if m.bildschirmmass { 0.8 } else { 0.0 }),
            2,
            format!("Bildinhalt: Screenshot/Meme ({} %)", pz(a.bildschirm)),
        ));
    }
    if a.foto >= 0.75 && !m.bildschirmmass {
        return Urteil::Fertig(Befund::neu(Thema::Foto, a.foto, 2, format!("Bildinhalt: Foto ({} %)", pz(a.foto))));
    }
    let ersatz = if m.name_screenshot {
        Befund::neu(Thema::Screenshot, 0.7, 2, "Dateiname deutet auf Screenshot hin")
    } else {
        Befund::unklar(2, format!("unsicher (Screenshot {} %, Foto {} %)", pz(a.bildschirm), pz(a.foto)))
    };
    Urteil::Offen(ersatz)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::regeln::Bildmerkmale;

    fn a(b: f32, f: f32, r: f32, v: f32, d: f32) -> Anteile {
        Anteile { bildschirm: b, foto: f, rechnung: r, vertrag: v, dokument: d, sonstiges: 0.0 }
    }

    #[test]
    fn regeln_und_bildmodell() {
        let kamera = Bildmerkmale { kamera: Some("Canon".into()), ..Default::default() };
        let leer = Bildmerkmale::default();
        // Kamera-Foto einer Rechnung: Inhalt geht vor
        assert!(matches!(zusammenfuehren(&kamera, &a(0.0, 0.1, 0.85, 0.0, 0.05)),
            Urteil::Dokument(b) if b.thema == Thema::Rechnung));
        assert!(matches!(zusammenfuehren(&kamera, &a(0.1, 0.9, 0.0, 0.0, 0.0)),
            Urteil::Fertig(b) if b.thema == Thema::Foto));
        assert!(matches!(zusammenfuehren(&leer, &a(0.9, 0.1, 0.0, 0.0, 0.0)),
            Urteil::Fertig(b) if b.thema == Thema::Screenshot));
        assert!(matches!(zusammenfuehren(&leer, &a(0.5, 0.5, 0.0, 0.0, 0.0)),
            Urteil::Offen(b) if b.thema == Thema::Unklar));
    }
}
