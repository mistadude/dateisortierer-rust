//! Testdaten-Generator.
//!
//! Aufruf:  testdaten <Zielordner>
//! Legt im Zielordner einen Unterordner "Dateisortierer-Testdaten" an.
//! Bestehende Dateien werden NIE überschrieben: existiert der Ordner schon,
//! bricht das Programm ab.

use std::fs;
use std::path::{Path, PathBuf};

/// Einfacher, reproduzierbarer Zufallsgenerator (kein externes Paket nötig).
struct Zufall(u64);
impl Zufall {
    fn naechste(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn bytes(&mut self, n: usize) -> Vec<u8> {
        (0..n).map(|_| (self.naechste() & 0xff) as u8).collect()
    }
}

fn schreibe(wurzel: &Path, rel: &str, inhalt: &[u8]) {
    let p = wurzel.join(rel);
    fs::create_dir_all(p.parent().unwrap()).expect("Ordner anlegen");
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&p)
        .and_then(|mut f| std::io::Write::write_all(&mut f, inhalt))
        .unwrap_or_else(|e| panic!("{}: {e}", p.display()));
}

fn main() {
    let ziel: PathBuf = match std::env::args_os().nth(1) {
        Some(p) => PathBuf::from(p),
        None => {
            eprintln!("Aufruf: testdaten <Zielordner>");
            std::process::exit(2);
        }
    };
    let w = ziel.join("Dateisortierer-Testdaten");
    if w.exists() {
        eprintln!("{} existiert bereits – bitte zuerst löschen oder anderen Zielordner wählen.", w.display());
        std::process::exit(1);
    }
    let mut z = Zufall(0x5eed_1234_abcd_0001);

    // 1. Fotos mit Kopien in Backup-Ordnern (erwartet: Duplikatgruppen)
    for i in 1..=20 {
        let inhalt = z.bytes(150_000 + i * 1000);
        schreibe(&w, &format!("Fotos/2024/Urlaub/IMG_{i:04}.jpg"), &inhalt);
        if i % 2 == 0 {
            schreibe(&w, &format!("Backup alt/Handy/IMG_{i:04}.jpg"), &inhalt);
        }
        if i % 5 == 0 {
            schreibe(&w, &format!("Backup alt/Handy/Kopie von IMG_{i:04}.jpg"), &inhalt);
        }
    }

    // 2. Umlaute und Sonderzeichen in Namen (erwartet: 1 Gruppe mit 3 Exemplaren)
    let text = "Übersicht der Ausgaben für März – Größe: ½ ".repeat(200).into_bytes();
    schreibe(&w, "Dokumente/Übersicht März.txt", &text);
    schreibe(&w, "Dokumente/Ältere Dateien/Übersicht März (1).txt", &text);
    schreibe(&w, "Downloads/übersicht_märz.txt", &text);

    // 3. Gleicher Name, anderer Inhalt (erwartet: KEINE Duplikate)
    schreibe(&w, "Dokumente/Rechnungen/Rechnung.pdf", &z.bytes(30_000));
    schreibe(&w, "Downloads/Rechnung.pdf", &z.bytes(30_000));

    // 4. Große Dateien: gleicher Anfang und gleiches Ende, Unterschied in der
    //    Mitte (erwartet: nur a + c sind Duplikate, b nicht)
    let gross = z.bytes(3 * 1024 * 1024);
    let mut anders = gross.clone();
    anders[1_500_000] ^= 0xff;
    schreibe(&w, "Videos/film_a.mp4", &gross);
    schreibe(&w, "Videos/film_b.mp4", &anders);
    schreibe(&w, "Backup alt/Videos/film_c.mp4", &gross);

    // 5. Leere Dateien (erwartet: übersprungen, keine Gruppe)
    schreibe(&w, "Leer/leer1.txt", b"");
    schreibe(&w, "Leer/leer2.txt", b"");

    // 6. Sehr tief verschachtelter Pfad
    let tief: String = (1..=12).map(|i| format!("Unterordner Ebene {i}/")).collect();
    let musik = z.bytes(80_000);
    schreibe(&w, &format!("{tief}Lied.mp3"), &musik);
    schreibe(&w, "Musik/Lied.mp3", &musik);

    // 7. Papierkorb-Ordner (erwartet: wird übersprungen)
    schreibe(&w, "$RECYCLE.BIN/geloescht.jpg", &z.bytes(10_000));

    // 8. Hardlink (erwartet: KEIN Duplikat, sondern unter "Hardlinks")
    let hl = z.bytes(50_000);
    schreibe(&w, "Hardlink/original.dat", &hl);
    let hardlink_ok = fs::hard_link(w.join("Hardlink/original.dat"), w.join("Hardlink/zweiter_name.dat")).is_ok();

    // 9. Symbolischer Link auf einen Ordner (erwartet: nicht verfolgt)
    #[cfg(unix)]
    let symlink_ok = std::os::unix::fs::symlink(w.join("Fotos"), w.join("Verknüpfung zu Fotos")).is_ok();
    #[cfg(not(unix))]
    let symlink_ok = false;

    println!("Testdaten angelegt in: {}", w.display());
    println!();
    println!("Erwartetes Ergebnis beim Durchsuchen dieses Ordners:");
    println!("  - Duplikatgruppen: 15");
    println!("      * 12 Fotos mit Kopien in 'Backup alt/Handy' (teils als 'Kopie von ...')");
    println!("      * 'Übersicht März' in 3 Exemplaren");
    println!("      * film_a.mp4 + film_c.mp4 (film_b.mp4 ist KEIN Duplikat)");
    println!("      * Lied.mp3 tief verschachtelt + Musik/Lied.mp3");
    println!("  - Rechnung.pdf (2x, unterschiedlicher Inhalt): KEIN Duplikat");
    println!("  - Leere Dateien: 2 übersprungen");
    println!("  - Papierkorb-Ordner: übersprungen");
    if hardlink_ok {
        println!("  - Hardlink: 1 Hardlink-Gruppe, kein Duplikat");
    } else {
        println!("  - Hardlink: konnte auf diesem Laufwerk nicht angelegt werden (z. B. FAT32/exFAT)");
    }
    if symlink_ok {
        println!("  - Symbolischer Link 'Verknüpfung zu Fotos': nicht verfolgt");
    }
}
