//! Leistungsmessung für N5.
//!
//! Aufruf:  messung <Arbeitsordner> [Anzahl Dateien, Standard 500000]
//! Legt (falls noch nicht vorhanden) <Arbeitsordner>/messdaten mit vielen
//! kleinen Dateien an (ca. 10 % Duplikate) und misst:
//!   a) erste Suche (Erfassen + Vergleichen)
//!   b) erneute Suche ohne Änderungen
//!   c) Sortier-Vorschau (nur Plan, es wird nichts verschoben)
//!   d) Rechentempo des Hash-Verfahrens (BLAKE3)
//! Hinweis: Wiederholte Läufe profitieren vom Zwischenspeicher des
//! Betriebssystems – echte Plattenwerte sind beim ersten Lesen langsamer.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Instant;

struct Zufall(u64);
impl Zufall {
    fn n(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

fn erzeugen(ziel: &Path, anzahl: usize) {
    let mut z = Zufall(0x1234_5678_9abc_def1);
    let mut vorige: Vec<Vec<u8>> = Vec::new();
    let t = Instant::now();
    for i in 0..anzahl {
        let ordner = ziel.join(format!("ordner_{:04}", i / 1000));
        if i % 1000 == 0 {
            std::fs::create_dir_all(&ordner).unwrap();
        }
        let inhalt = if i % 10 == 9 && !vorige.is_empty() {
            vorige[(z.n() as usize) % vorige.len()].clone() // Duplikat
        } else {
            let groesse = 512 + (z.n() % 3584) as usize;
            let v: Vec<u8> = (0..groesse).map(|_| z.n() as u8).collect();
            if vorige.len() < 1000 {
                vorige.push(v.clone());
            } else {
                let k = (z.n() as usize) % 1000;
                vorige[k] = v.clone();
            }
            v
        };
        std::fs::write(ordner.join(format!("datei_{i:07}.bin")), inhalt).unwrap();
    }
    println!("Messdaten erzeugt: {anzahl} Dateien in {:.1} s", t.elapsed().as_secs_f64());
}

fn spitzen_speicher() -> String {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines().find(|l| l.starts_with("VmHWM")).map(|l| l.split_whitespace().nth(1).unwrap_or("?").to_string())
        })
        .map(|kb| format!("{} MB", kb.parse::<u64>().unwrap_or(0) / 1024))
        .unwrap_or_else(|| "unbekannt".into())
}

fn main() {
    let mut args = std::env::args_os().skip(1);
    let Some(arbeit) = args.next().map(PathBuf::from) else {
        eprintln!("Aufruf: messung <Arbeitsordner> [Anzahl]");
        std::process::exit(2);
    };
    let anzahl: usize = args.next().and_then(|a| a.to_str().and_then(|s| s.parse().ok())).unwrap_or(500_000);
    let daten = arbeit.join("messdaten");
    if !daten.exists() {
        erzeugen(&daten, anzahl);
    }
    let db = arbeit.join("messung.db");
    let _ = std::fs::remove_file(&db);
    let opt = kern::ScanOptionen { quellen: vec![daten.clone()], datenbank: db.clone(), ..Default::default() };
    let abbruch = AtomicBool::new(false);

    let t = Instant::now();
    let e1 = kern::analysieren(&opt, &abbruch, &mut |_| {}).expect("Suche");
    let d1 = t.elapsed();
    println!(
        "a) Erste Suche:        {:>7.1} s – {} Dateien, {} Gruppen, {} gelesen",
        d1.as_secs_f64(),
        e1.dateien_gesamt,
        e1.gruppen.len(),
        kern::format::groesse(e1.bytes_gelesen)
    );
    println!("   Spitzen-Arbeitsspeicher bis hier: {}", spitzen_speicher());
    drop(e1);

    let t = Instant::now();
    let e2 = kern::analysieren(&opt, &abbruch, &mut |_| {}).expect("Suche");
    let d2 = t.elapsed();
    println!(
        "b) Erneute Suche:      {:>7.1} s – {} gelesen, {} übernommen",
        d2.as_secs_f64(),
        kern::format::groesse(e2.bytes_gelesen),
        e2.dateien_uebernommen
    );
    println!("   Spitzen-Arbeitsspeicher bis hier: {}", spitzen_speicher());
    drop(e2);

    let sopt = kern::sortieren::SortOptionen {
        quellen: vec![daten.clone()],
        ziel: kern::sortieren::Ziel::JeQuelle("Sortiert".into()),
        kopieren: false,
        aufnahmedatum: true,
        leere_ordner_entfernen: false,
        datenbank: db.clone(),
        ausschluss_ordner: vec![],
        musik_nach_interpret: true,
    };
    let t = Instant::now();
    let p = kern::sortieren::planen(&sopt, &abbruch, &mut |_| {}).expect("Plan");
    println!("c) Sortier-Vorschau:   {:>7.1} s – {} Dateien geplant", t.elapsed().as_secs_f64(), p.aktionen.len());
    println!("   Spitzen-Arbeitsspeicher bis hier: {}", spitzen_speicher());

    let puffer = vec![7u8; 64 * 1024 * 1024];
    let t = Instant::now();
    let mut h = blake3::Hasher::new();
    for _ in 0..32 {
        h.update(&puffer);
    }
    let _ = h.finalize();
    let mbs = 2048.0 / t.elapsed().as_secs_f64();
    println!("d) BLAKE3 (1 Kern):    {mbs:>7.0} MB/s");
    println!("   Datenbank: {}", kern::format::groesse(std::fs::metadata(&db).map(|m| m.len()).unwrap_or(0)));
}
