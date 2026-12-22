//! Ähnliche Fotos und Serienbilder (Version 0.8).
//!
//! Exakte Duplikate findet die normale Suche über den Inhalt. Hier geht es
//! um Bilder, die gleich AUSSEHEN, aber andere Dateien sind: per WhatsApp
//! verkleinerte Kopien, neu gespeicherte oder zugeschnittene Fassungen, und
//! Serienbilder (viele Aufnahmen innerhalb weniger Sekunden).
//!
//! Verfahren: Für jedes Bild ein 64-Bit-Fingerabdruck (dHash) aus einer
//! 9×8-Graustufen-Verkleinerung. Ähnliche Bilder unterscheiden sich in
//! wenigen Bits. Fingerabdrücke werden in der Datenbank gemerkt.
//! Vorschlag zum Behalten: das Original (größte Auflösung, mit
//! Kamera-Daten) bzw. bei Serien das schärfste Bild.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

use walkdir::WalkDir;

use crate::modell::{Datei, Ergebnis, Exemplar, Fehlschlag, Fortschritt, Gruppe, Phase};
use crate::scan::zeit_ns;

/// Höchstens so viele abweichende Bits gelten als "ähnlich".
pub const AEHNLICH_BITS: u32 = 6;
/// Serienbilder: höchstens so viele Sekunden Abstand (gleiche Kamera).
pub const SERIE_SEKUNDEN: i64 = 2;
/// Serienbilder dürfen sich stärker unterscheiden (Bewegung).
pub const SERIE_BITS: u32 = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Art {
    /// Gleiches Motiv, andere Datei (Kopie, verkleinert, neu gespeichert)
    Aehnlich,
    /// Serienbild: viele Aufnahmen innerhalb weniger Sekunden
    Serie,
}

#[derive(Debug, Clone)]
pub struct Bild {
    pub pfad: PathBuf,
    pub groesse: u64,
    pub geaendert: Option<SystemTime>,
    pub dhash: u64,
    pub schaerfe: f64,
    pub breite: u32,
    pub hoehe: u32,
    pub kamera: Option<String>,
    pub zeit: Option<chrono::NaiveDateTime>,
}

#[derive(Debug, Clone)]
pub struct AehnlicheGruppe {
    pub art: Art,
    pub bilder: Vec<Bild>,
    /// Index des vorgeschlagenen Bildes zum Behalten
    pub behalten: usize,
}

const ENDUNGEN: &[&str] = &["jpg", "jpeg", "jpe", "png", "webp", "bmp", "tif", "tiff"];

fn ist_bild(p: &Path) -> bool {
    p.extension().map(|e| e.to_string_lossy().to_lowercase()).is_some_and(|e| ENDUNGEN.contains(&e.as_str()))
}

/// dHash, Schärfe, Breite, Höhe eines Bildes.
pub fn fingerabdruck(pfad: &Path) -> Option<(u64, f64, u32, u32)> {
    let bild = if crate::heic::ist_heic(pfad) {
        crate::heic::oeffnen(pfad, u32::MAX).ok()?
    } else {
        let mut leser = image::ImageReader::open(pfad).ok()?.with_guessed_format().ok()?;
        let mut grenzen = image::Limits::default();
        grenzen.max_alloc = Some(1024 * 1024 * 1024);
        leser.limits(grenzen);
        leser.decode().ok()?
    };
    let (breite, hoehe) = (bild.width(), bild.height());
    let klein = bild.thumbnail(512, 512).to_luma8();
    // dHash: 9×8, jedes Pixel mit dem rechten Nachbarn vergleichen
    let d = image::imageops::resize(&klein, 9, 8, image::imageops::FilterType::Triangle);
    let mut h = 0u64;
    for y in 0..8 {
        for x in 0..8 {
            h <<= 1;
            if d.get_pixel(x, y)[0] < d.get_pixel(x + 1, y)[0] {
                h |= 1;
            }
        }
    }
    Some((h, schaerfe(&klein), breite, hoehe))
}

/// Schärfe: Varianz des Laplace-Filters (größer = schärfer).
fn schaerfe(g: &image::GrayImage) -> f64 {
    let (w, h) = g.dimensions();
    if w < 3 || h < 3 {
        return 0.0;
    }
    let mut werte = Vec::with_capacity(((w - 2) * (h - 2)) as usize);
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let p = |dx: i32, dy: i32| g.get_pixel((x as i32 + dx) as u32, (y as i32 + dy) as u32)[0] as f64;
            werte.push(p(-1, 0) + p(1, 0) + p(0, -1) + p(0, 1) - 4.0 * p(0, 0));
        }
    }
    let n = werte.len() as f64;
    let m = werte.iter().sum::<f64>() / n;
    werte.iter().map(|v| (v - m).powi(2)).sum::<f64>() / n
}

struct Vereinigung(Vec<usize>);
impl Vereinigung {
    fn finde(&mut self, i: usize) -> usize {
        let mut r = i;
        while self.0[r] != r {
            r = self.0[r];
        }
        let mut k = i;
        while self.0[k] != r {
            let n = self.0[k];
            self.0[k] = r;
            k = n;
        }
        r
    }
    fn vereinige(&mut self, a: usize, b: usize) {
        let (x, y) = (self.finde(a), self.finde(b));
        if x != y {
            self.0[x] = y;
        }
    }
}

fn seitenverhaeltnis_passt(a: &Bild, b: &Bild) -> bool {
    let r = |x: &Bild| (x.breite.max(1) as f64) / (x.hoehe.max(1) as f64);
    let (ra, rb) = (r(a), r(b));
    (ra / rb - 1.0).abs() < 0.06 || (ra * rb - 1.0).abs() < 0.06 // auch gedreht
}

/// Ähnliche Bilder und Serien zu Gruppen zusammenfassen.
pub fn gruppieren(bilder: Vec<Bild>) -> Vec<AehnlicheGruppe> {
    let n = bilder.len();
    let mut v = Vereinigung((0..n).collect());
    let mut serie = vec![false; n];
    // 1. Ähnlich: Kandidaten über 4 Bänder à 16 Bit (gleiches Band = Kandidat)
    for band in 0..4 {
        let mut eimer: HashMap<u16, Vec<usize>> = HashMap::new();
        for (i, b) in bilder.iter().enumerate() {
            eimer.entry((b.dhash >> (band * 16)) as u16).or_default().push(i);
        }
        for liste in eimer.values().filter(|l| l.len() > 1 && l.len() <= 300) {
            for (k, &i) in liste.iter().enumerate() {
                for &j in &liste[k + 1..] {
                    let (a, b) = (&bilder[i], &bilder[j]);
                    if (a.dhash ^ b.dhash).count_ones() <= AEHNLICH_BITS && seitenverhaeltnis_passt(a, b) {
                        v.vereinige(i, j);
                    }
                }
            }
        }
    }
    // 2. Serien: gleiche Kamera, wenige Sekunden Abstand, grob ähnlich
    let mut zeitlich: Vec<usize> = (0..n).filter(|&i| bilder[i].zeit.is_some() && bilder[i].kamera.is_some()).collect();
    zeitlich.sort_by_key(|&i| (bilder[i].kamera.clone(), bilder[i].zeit));
    for w in zeitlich.windows(2) {
        let (a, b) = (&bilder[w[0]], &bilder[w[1]]);
        let abstand = (b.zeit.unwrap() - a.zeit.unwrap()).num_seconds().abs();
        if a.kamera == b.kamera && abstand <= SERIE_SEKUNDEN && (a.dhash ^ b.dhash).count_ones() <= SERIE_BITS {
            v.vereinige(w[0], w[1]);
            serie[w[0]] = true;
            serie[w[1]] = true;
        }
    }
    let mut gruppen: HashMap<usize, Vec<usize>> = HashMap::new();
    for i in 0..n {
        let r = v.finde(i);
        gruppen.entry(r).or_default().push(i);
    }
    let mut bilder: Vec<Option<Bild>> = bilder.into_iter().map(Some).collect();
    let mut aus: Vec<AehnlicheGruppe> = gruppen
        .into_values()
        .filter(|g| g.len() > 1)
        .filter_map(|g| {
            let ist_serie = g.iter().all(|&i| serie[i]);
            let liste: Vec<Bild> = g.iter().filter_map(|&i| bilder[i].take()).collect();
            // nur exakte Kopien (gleiche Größe und Fingerabdruck)? -> zeigt die normale Suche
            if liste.iter().all(|b| b.groesse == liste[0].groesse && b.dhash == liste[0].dhash) {
                return None;
            }
            let behalten = if ist_serie {
                (0..liste.len()).max_by(|&a, &b| liste[a].schaerfe.total_cmp(&liste[b].schaerfe)).unwrap_or(0)
            } else {
                (0..liste.len())
                    .max_by_key(|&i| {
                        let b = &liste[i];
                        let kopie = crate::aktionen::sieht_nach_kopie_aus(&b.pfad);
                        (b.breite as u64 * b.hoehe as u64, b.kamera.is_some(), !kopie, b.groesse)
                    })
                    .unwrap_or(0)
            };
            Some(AehnlicheGruppe { art: if ist_serie { Art::Serie } else { Art::Aehnlich }, bilder: liste, behalten })
        })
        .collect();
    aus.sort_by_key(|g| std::cmp::Reverse(g.bilder.iter().map(|b| b.groesse).sum::<u64>()));
    aus
}

/// dHash, Schärfe, Breite, Höhe
type Merkmal = (u64, f64, u32, u32);

/// Bilder in den Ordnern sammeln, Fingerabdrücke berechnen (parallel, mit
/// Datenbank-Gedächtnis) und gruppieren.
pub fn suchen(
    quellen: &[PathBuf],
    ausschluss: &[PathBuf],
    datenbank: &Path,
    abbruch: &AtomicBool,
    melde: &mut dyn FnMut(Fortschritt),
) -> Result<Vec<AehnlicheGruppe>, Fehlschlag> {
    let db = datenbank::Datenbank::oeffnen(datenbank)?;
    let namen = plattform::standard_ausschluss_namen();
    let mut pfade: Vec<(PathBuf, u64, Option<SystemTime>)> = Vec::new();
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
            if !e.file_type().is_file() || !ist_bild(e.path()) {
                continue;
            }
            let Ok(m) = e.metadata() else { continue };
            if plattform::ist_cloud_platzhalter(&m) || m.len() == 0 {
                continue;
            }
            pfade.push((e.path().to_path_buf(), m.len(), m.modified().ok()));
        }
    }
    let gesamt = pfade.len() as u64;
    let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().as_bytes().to_vec()).unwrap_or_default();
    // bekannte Fingerabdrücke aus der Datenbank
    let mut fertig: Vec<Option<(u64, f64, u32, u32)>> = Vec::with_capacity(pfade.len());
    for (p, g, t) in &pfade {
        fertig.push(db.bildmerkmal(&name(p), *g, zeit_ns(*t).unwrap_or(0))?);
    }
    let fehlend: Vec<usize> = (0..pfade.len()).filter(|&i| fertig[i].is_none()).collect();
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2).clamp(1, 8);
    let mut letzte = Instant::now() - Duration::from_secs(1);
    let mut erledigt = gesamt - fehlend.len() as u64;
    for paket in fehlend.chunks(threads * 8) {
        if abbruch.load(Ordering::Relaxed) {
            return Err(Fehlschlag::Abgebrochen);
        }
        let teile: Vec<&[usize]> = paket.chunks(paket.len().div_ceil(threads).max(1)).collect();
        let ergebnisse: Vec<(usize, Option<Merkmal>)> = std::thread::scope(|s| {
            let griffe: Vec<_> = teile
                .iter()
                .map(|t| {
                    let pfade = &pfade;
                    s.spawn(move || t.iter().map(|&i| (i, fingerabdruck(&pfade[i].0))).collect::<Vec<_>>())
                })
                .collect();
            griffe.into_iter().flat_map(|g| g.join().unwrap_or_default()).collect()
        });
        db.anfangen()?;
        for (i, f) in ergebnisse {
            if let Some(f) = f {
                let (p, g, t) = &pfade[i];
                db.bildmerkmal_speichern(&name(p), *g, zeit_ns(*t).unwrap_or(0), f)?;
            }
            fertig[i] = f;
        }
        db.festschreiben()?;
        erledigt += paket.len() as u64;
        if letzte.elapsed() >= Duration::from_millis(100) {
            letzte = Instant::now();
            melde(Fortschritt {
                phase: Phase::Aehnlich,
                dateien_erledigt: erledigt,
                dateien_gesamt: gesamt,
                bytes_erledigt: 0,
                bytes_gesamt: 0,
                aktuell: paket.last().map(|&i| pfade[i].0.clone()),
            });
        }
    }
    let bilder: Vec<Bild> = pfade
        .into_iter()
        .zip(fertig)
        .filter_map(|((pfad, groesse, geaendert), f)| {
            let (dhash, schaerfe, breite, hoehe) = f?;
            let a = crate::metadaten::aufnahme(&pfad);
            Some(Bild {
                kamera: a.kamera.name(),
                zeit: a.zeit,
                pfad,
                groesse,
                geaendert,
                dhash,
                schaerfe,
                breite,
                hoehe,
            })
        })
        .collect();
    Ok(gruppieren(bilder))
}

/// Für die Quarantäne: Gruppen als Ergebnis (wie bei exakten Duplikaten)
/// und die Auswahl der zu behaltenden Bilder.
pub fn als_ergebnis(quellen: &[PathBuf], gruppen: &[AehnlicheGruppe]) -> Ergebnis {
    Ergebnis {
        quellen: quellen.to_vec(),
        gruppen: gruppen
            .iter()
            .map(|g| Gruppe {
                hash: String::new(),
                groesse: g.bilder.iter().map(|b| b.groesse).max().unwrap_or(0),
                exemplare: g
                    .bilder
                    .iter()
                    .map(|b| Exemplar {
                        datei: Datei { id: None, pfad: b.pfad.clone(), groesse: b.groesse, geaendert: b.geaendert },
                        hardlinks: Vec::new(),
                    })
                    .collect(),
            })
            .collect(),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bild(name: &str, dhash: u64, w: u32, kamera: Option<&str>, sek: Option<u32>) -> Bild {
        Bild {
            pfad: PathBuf::from(name),
            groesse: w as u64 * 10,
            geaendert: None,
            dhash,
            schaerfe: w as f64,
            breite: w,
            hoehe: w * 3 / 4,
            kamera: kamera.map(String::from),
            zeit: sek.map(|s| {
                chrono::NaiveDate::from_ymd_opt(2024, 5, 1).unwrap().and_hms_opt(12, 0, 0).unwrap()
                    + chrono::Duration::seconds(s as i64)
            }),
        }
    }

    #[test]
    fn aehnliche_und_serien() {
        let g = gruppieren(vec![
            bild("original.jpg", 0xF0F0_F0F0_F0F0_F0F0, 4000, Some("Canon"), None),
            bild("IMG-WA0001.jpg", 0xF0F0_F0F0_F0F0_F0F3, 1600, None, None), // 2 Bits anders
            bild("anderes.jpg", 0x0F0F_0F0F_0F0F_0F0F, 4000, Some("Canon"), None),
            bild("s1.jpg", 0x1234_5678_9ABC_DEF0, 3000, Some("Pixel"), Some(0)),
            bild("s2.jpg", 0x1234_5678_9ABC_DE0F, 3200, Some("Pixel"), Some(1)), // 8 Bits anders, 1 s
            bild("s3.jpg", 0x1234_5678_9ABC_D0FF, 3100, Some("Pixel"), Some(2)),
        ]);
        assert_eq!(g.len(), 2, "{g:#?}");
        let serie = g.iter().find(|x| x.art == Art::Serie).unwrap();
        assert_eq!(serie.bilder.len(), 3);
        assert_eq!(serie.bilder[serie.behalten].pfad, PathBuf::from("s2.jpg"), "schärfstes Bild");
        let a = g.iter().find(|x| x.art == Art::Aehnlich).unwrap();
        assert_eq!(a.bilder[a.behalten].pfad, PathBuf::from("original.jpg"), "größte Auflösung");
    }

    #[test]
    fn fingerabdruck_verkleinert_gleich() {
        let t = tempfile::tempdir().unwrap();
        let gross = image::RgbImage::from_fn(800, 600, |x, y| image::Rgb([(x / 4) as u8, (y / 3) as u8, 128]));
        gross.save(t.path().join("a.png")).unwrap();
        image::imageops::resize(&gross, 400, 300, image::imageops::FilterType::Triangle)
            .save(t.path().join("b.jpg"))
            .unwrap();
        let a = fingerabdruck(&t.path().join("a.png")).unwrap();
        let b = fingerabdruck(&t.path().join("b.jpg")).unwrap();
        assert!((a.0 ^ b.0).count_ones() <= AEHNLICH_BITS);
        assert_eq!((a.2, a.3), (800, 600));
    }
}
