//! Integrationstests: erzeugen echte Testordner und prüfen die Duplikaterkennung.

use std::fs;
use std::path::Path;
use std::sync::atomic::AtomicBool;

use kern::{analysieren, ScanOptionen};

fn schreibe(p: &Path, inhalt: &[u8]) {
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, inhalt).unwrap();
}

fn lauf(opt: &ScanOptionen) -> kern::Ergebnis {
    let abbruch = AtomicBool::new(false);
    analysieren(opt, &abbruch, &mut |_| {}).expect("nicht abgebrochen")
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
    let pfade: Vec<String> =
        e.gruppen[0].exemplare.iter().map(|x| x.datei.pfad.file_name().unwrap().to_string_lossy().into_owned()).collect();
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

    let e = lauf(&ScanOptionen { quellen: vec![r.to_path_buf()], leere_dateien_einbeziehen: true, ..Default::default() });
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
    let abbruch = AtomicBool::new(true);
    let res = analysieren(&ScanOptionen { quellen: vec![r.to_path_buf()], ..Default::default() }, &abbruch, &mut |_| {});
    assert!(res.is_err());
}
