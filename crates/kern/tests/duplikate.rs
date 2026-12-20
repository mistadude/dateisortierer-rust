//! Integrationstests: erzeugen echte Testordner und prüfen die Duplikaterkennung.

use std::fs;
use std::path::Path;
use std::sync::atomic::AtomicBool;

use kern::{analysieren, ScanOptionen};

fn schreibe(p: &Path, inhalt: &[u8]) {
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, inhalt).unwrap();
}

/// Jeder Test bekommt eine eigene Datenbank außerhalb des durchsuchten Ordners.
fn db_pfad() -> std::path::PathBuf {
    let t = tempfile::tempdir().unwrap();
    let p = t.path().join("test.db");
    std::mem::forget(t); // Ordner bis Testende behalten
    p
}

fn lauf(opt: &ScanOptionen) -> kern::Ergebnis {
    let mut opt = opt.clone();
    if opt.datenbank.as_os_str().is_empty() {
        opt.datenbank = db_pfad();
    }
    let abbruch = AtomicBool::new(false);
    analysieren(&opt, &abbruch, &mut |_| {}).expect("nicht abgebrochen")
}

#[test]
fn findet_duplikate_unabhaengig_vom_namen() {
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    schreibe(&r.join("a/Foto.jpg"), b"gleicher Inhalt");
    schreibe(&r.join("b/Kopie von Foto.jpg"), b"gleicher Inhalt");
    schreibe(&r.join("c/Übersicht März.txt"), b"gleicher Inhalt");
    schreibe(&r.join("a/anders.jpg"), b"anderer Inhalt!");

    let e = lauf(&ScanOptionen { quellen: vec![r.to_path_buf()], ..Default::default() });
    assert_eq!(e.dateien_gesamt, 4);
    assert_eq!(e.gruppen.len(), 1);
    assert_eq!(e.gruppen[0].exemplare.len(), 3);
    assert_eq!(e.platzgewinn_gesamt(), 2 * 15);
}

#[test]
fn gleicher_name_anderer_inhalt_ist_kein_duplikat() {
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    schreibe(&r.join("x/Rechnung.pdf"), b"Rechnung Januar");
    schreibe(&r.join("y/Rechnung.pdf"), b"Rechnung Februar");
    let e = lauf(&ScanOptionen { quellen: vec![r.to_path_buf()], ..Default::default() });
    assert!(e.gruppen.is_empty());
}

#[test]
fn grosse_dateien_mit_gleichem_anfang_und_ende_werden_voll_verglichen() {
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    let mut a = vec![7u8; 400 * 1024];
    let mut b = a.clone();
    b[200 * 1024] = 8; // Unterschied nur in der Mitte
    schreibe(&r.join("a.bin"), &a);
    schreibe(&r.join("b.bin"), &b);
    a[0] = 7;
    schreibe(&r.join("c.bin"), &a); // echtes Duplikat von a.bin
    let e = lauf(&ScanOptionen { quellen: vec![r.to_path_buf()], ..Default::default() });
    assert_eq!(e.gruppen.len(), 1);
    let pfade: Vec<String> = e.gruppen[0]
        .exemplare
        .iter()
        .map(|x| x.datei.pfad.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(pfade, vec!["a.bin", "c.bin"]);
}

#[test]
fn leere_dateien_werden_standardmaessig_ignoriert() {
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    schreibe(&r.join("leer1.txt"), b"");
    schreibe(&r.join("leer2.txt"), b"");
    let e = lauf(&ScanOptionen { quellen: vec![r.to_path_buf()], ..Default::default() });
    assert!(e.gruppen.is_empty());
    assert_eq!(e.uebersprungen.leere_dateien, 2);

    let e =
        lauf(&ScanOptionen { quellen: vec![r.to_path_buf()], leere_dateien_einbeziehen: true, ..Default::default() });
    assert_eq!(e.gruppen.len(), 1);
}

#[test]
fn ineinander_liegende_quellen_zaehlen_nicht_doppelt() {
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    schreibe(&r.join("a/b/datei.txt"), b"x");
    let e = lauf(&ScanOptionen { quellen: vec![r.to_path_buf(), r.join("a/b"), r.join("a")], ..Default::default() });
    assert_eq!(e.dateien_gesamt, 1);
    assert_eq!(e.quellen.len(), 1);
}

#[test]
fn hardlinks_sind_keine_duplikate() {
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    schreibe(&r.join("original.txt"), b"Hardlink-Inhalt");
    if fs::hard_link(r.join("original.txt"), r.join("link.txt")).is_err() {
        return; // Dateisystem ohne Hardlinks – Test nicht anwendbar
    }
    let e = lauf(&ScanOptionen { quellen: vec![r.to_path_buf()], ..Default::default() });
    assert!(e.gruppen.is_empty(), "Hardlinks dürfen keine Duplikatgruppe bilden");
    assert_eq!(e.hardlink_gruppen.len(), 1);

    // Hardlink + echte Kopie: Gruppe mit 2 Exemplaren, eines davon mit Hardlink
    schreibe(&r.join("kopie.txt"), b"Hardlink-Inhalt");
    let e = lauf(&ScanOptionen { quellen: vec![r.to_path_buf()], ..Default::default() });
    assert_eq!(e.gruppen.len(), 1);
    assert_eq!(e.gruppen[0].exemplare.len(), 2);
    assert_eq!(e.platzgewinn_gesamt(), 15);
}

#[cfg(unix)]
#[test]
fn symbolische_links_werden_nicht_verfolgt() {
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    schreibe(&r.join("ziel/datei.txt"), b"abc");
    std::os::unix::fs::symlink(r.join("ziel"), r.join("schleife")).unwrap();
    std::os::unix::fs::symlink(r, r.join("ziel/zurueck")).unwrap();
    let e = lauf(&ScanOptionen { quellen: vec![r.to_path_buf()], ..Default::default() });
    assert_eq!(e.dateien_gesamt, 1);
    assert_eq!(e.uebersprungen.verknuepfungen, 2);
}

#[test]
fn papierkorb_und_quarantaene_werden_uebersprungen() {
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    schreibe(&r.join("$RECYCLE.BIN/x.txt"), b"gleich");
    schreibe(&r.join("_Quarantaene/x.txt"), b"gleich");
    schreibe(&r.join("normal/x.txt"), b"gleich");
    let e = lauf(&ScanOptionen { quellen: vec![r.to_path_buf()], ..Default::default() });
    assert_eq!(e.dateien_gesamt, 1);
    assert_eq!(e.uebersprungen.ausgeschlossene_ordner, 2);
}

#[test]
fn bericht_enthaelt_umlaute() {
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    schreibe(&r.join("Übersicht.txt"), "ä".as_bytes());
    schreibe(&r.join("Kopie Übersicht.txt"), "ä".as_bytes());
    let e = lauf(&ScanOptionen { quellen: vec![r.to_path_buf()], ..Default::default() });
    let csv = kern::bericht::csv(&e);
    assert!(csv.contains("Übersicht.txt"));
    let html = kern::bericht::html(&e);
    assert!(html.contains("Übersicht.txt"));
}

#[test]
fn abbruch_wird_beachtet() {
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    for i in 0..1000 {
        schreibe(&r.join(format!("d/{i}.txt")), b"x");
    }
    let db = db_pfad();
    let abbruch = AtomicBool::new(true);
    let res = analysieren(
        &ScanOptionen { quellen: vec![r.to_path_buf()], datenbank: db.clone(), ..Default::default() },
        &abbruch,
        &mut |_| {},
    );
    assert_eq!(res.unwrap_err(), kern::Fehlschlag::Abgebrochen);
    let d = datenbank::Datenbank::oeffnen(&db).unwrap();
    assert_eq!(d.letzter_scan().unwrap().unwrap().status, "abgebrochen");
}

// ------------------------------------------------------------- M2 ---

fn zwei_paare(r: &Path) {
    schreibe(&r.join("a/gross1.bin"), &vec![1u8; 300_000]);
    schreibe(&r.join("b/gross1.bin"), &vec![1u8; 300_000]);
    schreibe(&r.join("a/klein.txt"), b"kleiner Inhalt");
    schreibe(&r.join("b/klein kopie.txt"), b"kleiner Inhalt");
}

#[test]
fn zweiter_lauf_nutzt_gespeicherte_ergebnisse() {
    let t = tempfile::tempdir().unwrap();
    zwei_paare(t.path());
    let opt = ScanOptionen { quellen: vec![t.path().to_path_buf()], datenbank: db_pfad(), ..Default::default() };
    let e1 = lauf(&opt);
    assert_eq!(e1.gruppen.len(), 2);
    assert!(e1.bytes_gelesen > 600_000);
    assert_eq!(e1.dateien_uebernommen, 0);

    let e2 = lauf(&opt);
    assert_eq!(e2.gruppen.len(), 2);
    assert_eq!(e2.bytes_gelesen, 0, "nichts darf neu gelesen werden");
    assert!(e2.dateien_uebernommen >= 4);
    assert!(!e2.laufwerke.is_empty());
}

#[test]
fn geaenderte_und_geloeschte_dateien_werden_erkannt() {
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    zwei_paare(r);
    let opt = ScanOptionen { quellen: vec![r.to_path_buf()], datenbank: db_pfad(), ..Default::default() };
    assert_eq!(lauf(&opt).gruppen.len(), 2);

    // gleiche Größe, anderer Inhalt, neue Änderungszeit
    std::thread::sleep(std::time::Duration::from_millis(20));
    let mut v = vec![1u8; 300_000];
    v[150_000] = 9;
    fs::write(r.join("b/gross1.bin"), &v).unwrap();
    fs::remove_file(r.join("b/klein kopie.txt")).unwrap();

    let e = lauf(&opt);
    assert!(e.gruppen.is_empty(), "geänderte und gelöschte Dateien dürfen keine Gruppe mehr bilden");
    assert!(e.bytes_gelesen > 0);
}

#[test]
fn tiefenpruefung_liest_alles_neu() {
    let t = tempfile::tempdir().unwrap();
    zwei_paare(t.path());
    let mut opt = ScanOptionen { quellen: vec![t.path().to_path_buf()], datenbank: db_pfad(), ..Default::default() };
    lauf(&opt);
    opt.tiefenpruefung = true;
    let e = lauf(&opt);
    assert_eq!(e.gruppen.len(), 2);
    assert!(e.bytes_gelesen > 600_000);
    assert_eq!(e.dateien_uebernommen, 0);
}

#[test]
fn neue_kopie_wird_mit_gespeichertem_original_verglichen() {
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    schreibe(&r.join("original.bin"), &vec![5u8; 200_000]);
    schreibe(&r.join("anders.bin"), &vec![6u8; 200_000]);
    let opt = ScanOptionen { quellen: vec![r.to_path_buf()], datenbank: db_pfad(), ..Default::default() };
    assert!(lauf(&opt).gruppen.is_empty());
    schreibe(&r.join("neu/kopie.bin"), &vec![5u8; 200_000]);
    let e = lauf(&opt);
    assert_eq!(e.gruppen.len(), 1);
    assert_eq!(e.gruppen[0].exemplare.len(), 2);
}

#[test]
fn abgebrochener_lauf_wird_fortgesetzt() {
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    for i in 0..6u8 {
        let inhalt = vec![i; 20 * 1024 * 1024];
        schreibe(&r.join(format!("a/{i}.bin")), &inhalt);
        schreibe(&r.join(format!("b/{i}.bin")), &inhalt);
    }
    let opt = ScanOptionen { quellen: vec![r.to_path_buf()], datenbank: db_pfad(), ..Default::default() };
    let abbruch = AtomicBool::new(false);
    let r1 = analysieren(&opt, &abbruch, &mut |f| {
        if f.phase == kern::Phase::VollHash && f.dateien_erledigt >= 2 {
            abbruch.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    });
    if r1.is_ok() {
        eprintln!("Rechner zu schnell, Abbruch kam zu spät – Test nicht aussagekräftig");
        return;
    }
    assert_eq!(r1.unwrap_err(), kern::Fehlschlag::Abgebrochen);
    let e = lauf(&opt);
    assert_eq!(e.gruppen.len(), 6);
    assert!(e.dateien_uebernommen >= 2, "bereits geprüfte Dateien müssen übernommen werden");
    assert!(e.bytes_gelesen < 12 * 20 * 1024 * 1024, "es darf nicht alles neu gelesen werden");
}

#[test]
fn abgebrochene_tiefenpruefung_wird_ohne_neubeginn_fortgesetzt() {
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    for i in 0..6u8 {
        let inhalt = vec![i + 10; 20 * 1024 * 1024];
        schreibe(&r.join(format!("a/{i}.bin")), &inhalt);
        schreibe(&r.join(format!("b/{i}.bin")), &inhalt);
    }
    let mut opt = ScanOptionen { quellen: vec![r.to_path_buf()], datenbank: db_pfad(), ..Default::default() };
    lauf(&opt); // erster vollständiger Durchlauf

    // Tiefenprüfung, nach 4 Dateien abgebrochen
    opt.tiefenpruefung = true;
    let abbruch = AtomicBool::new(false);
    let r1 = analysieren(&opt, &abbruch, &mut |f| {
        if f.phase == kern::Phase::VollHash && f.dateien_erledigt >= 4 {
            abbruch.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    });
    assert_eq!(r1.unwrap_err(), kern::Fehlschlag::Abgebrochen);

    // Fortsetzen (ohne Tiefenprüfung): Anzeige startet nicht bei 0
    opt.tiefenpruefung = false;
    let abbruch = AtomicBool::new(false);
    let mut erste_anzeige: Option<(u64, u64)> = None;
    let e = analysieren(&opt, &abbruch, &mut |f| {
        if f.phase == kern::Phase::VollHash && erste_anzeige.is_none() {
            erste_anzeige = Some((f.bytes_erledigt, f.bytes_gesamt));
        }
    })
    .unwrap();
    assert_eq!(e.gruppen.len(), 6);
    let (erl, ges) = erste_anzeige.expect("Fortschritt im Vollvergleich");
    assert!(erl >= 4 * 20 * 1024 * 1024, "Anzeige muss beim Stand des Abbruchs beginnen ({erl} von {ges})");
    assert!(e.bytes_gelesen <= 8 * 20 * 1024 * 1024, "bereits geprüfte Dateien dürfen nicht erneut gelesen werden");
}
