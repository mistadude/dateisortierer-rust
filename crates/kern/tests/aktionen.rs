//! Tests für Quarantäne, sicheres Verschieben, Rückgängig, Leeren und
//! die Wiederherstellung nach einem Absturz (M3).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use kern::aktionen::{self, Auswahl, GeplanteAktion, LaufArt, Plan};
use kern::{analysieren, ScanOptionen};

fn schreibe(p: &Path, inhalt: &[u8]) {
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, inhalt).unwrap();
}

struct Umgebung {
    _t: tempfile::TempDir,
    daten: PathBuf,
    quarantaene_basis: PathBuf,
    db: PathBuf,
}

fn umgebung() -> Umgebung {
    let t = tempfile::tempdir().unwrap();
    let daten = t.path().join("daten");
    let quarantaene_basis = t.path().join("basis");
    fs::create_dir_all(&quarantaene_basis).unwrap();
    let db = t.path().join("db/test.db");
    Umgebung { daten, quarantaene_basis, db, _t: t }
}

fn suchen(u: &Umgebung) -> kern::Ergebnis {
    let opt = ScanOptionen { quellen: vec![u.daten.clone()], datenbank: u.db.clone(), ..Default::default() };
    analysieren(&opt, &AtomicBool::new(false), &mut |_| {}).unwrap()
}

fn alle_mit_standard(e: &kern::Ergebnis) -> Vec<Auswahl> {
    e.gruppen.iter().enumerate().map(|(i, g)| Auswahl { gruppe: i, behalten: aktionen::standard_behalten(g) }).collect()
}

fn ausfuehren(u: &Umgebung, plan: &Plan) -> aktionen::LaufBericht {
    aktionen::ausfuehren(plan, &u.db, &AtomicBool::new(false), &mut |_| {}).unwrap()
}

#[test]
fn quarantaene_rueckgaengig_und_leeren() {
    let u = umgebung();
    schreibe(&u.daten.join("a/Foto.jpg"), b"Fotoinhalt");
    schreibe(&u.daten.join("b/Foto.jpg"), b"Fotoinhalt"); // gleicher Name!
    schreibe(&u.daten.join("c/Kopie.jpg"), b"Fotoinhalt");
    schreibe(&u.daten.join("einzeln.txt"), b"kein Duplikat");

    let e = suchen(&u);
    assert_eq!(e.gruppen.len(), 1);
    let plan = aktionen::quarantaene_planen(&e, &alle_mit_standard(&e), Some(&u.quarantaene_basis));
    assert_eq!(plan.aktionen.len(), 2);
    assert!(plan.hinweise.is_empty(), "{:?}", plan.hinweise);
    assert!(plan.aktionen.iter().all(|a| a.gleiches_laufwerk));
    // Trockenlauf: noch nichts verändert
    assert!(u.daten.join("b/Foto.jpg").exists());

    let b = ausfuehren(&u, &plan);
    assert_eq!(b.erfolgreich, 2, "{:?}", b.fehler);
    let behalten: Vec<_> =
        ["a/Foto.jpg", "b/Foto.jpg", "c/Kopie.jpg"].iter().filter(|p| u.daten.join(p).exists()).collect();
    assert_eq!(behalten.len(), 1, "genau ein Exemplar bleibt am Ort");
    let qordner = &plan.zielordner[0];
    assert!(qordner.join("manifest.jsonl").exists());
    let q_dateien: Vec<_> =
        fs::read_dir(qordner).unwrap().flatten().filter(|e| e.file_name() != "manifest.jsonl").collect();
    assert_eq!(q_dateien.len(), 2, "beide gleichnamigen Dateien liegen getrennt in der Quarantäne");

    // erneute Suche: keine Duplikate mehr
    assert!(suchen(&u).gruppen.is_empty());

    // Rückgängig: alles wieder an Ort und Stelle
    let lauf = b.lauf_id;
    let rplan = aktionen::rueckgaengig_planen(&u.db, lauf).unwrap();
    assert_eq!(rplan.aktionen.len(), 2);
    let rb = ausfuehren(&u, &rplan);
    assert_eq!(rb.erfolgreich, 2, "{:?}", rb.fehler);
    for p in ["a/Foto.jpg", "b/Foto.jpg", "c/Kopie.jpg"] {
        assert_eq!(fs::read(u.daten.join(p)).unwrap(), b"Fotoinhalt");
    }
    assert!(!qordner.exists(), "leerer Quarantäne-Ordner wird entfernt");
    assert!(aktionen::quarantaene_laeufe(&u.db).unwrap().is_empty());

    // Nochmal in Quarantäne, dann endgültig leeren
    let e = suchen(&u);
    let plan = aktionen::quarantaene_planen(&e, &alle_mit_standard(&e), Some(&u.quarantaene_basis));
    let b = ausfuehren(&u, &plan);
    assert_eq!(aktionen::quarantaene_laeufe(&u.db).unwrap().len(), 1);
    let lb = aktionen::quarantaene_leeren(&u.db, b.lauf_id).unwrap();
    assert_eq!(lb.erfolgreich, 2);
    assert!(!plan.zielordner[0].exists());
    assert!(aktionen::quarantaene_laeufe(&u.db).unwrap().is_empty());
    let uebrig = ["a/Foto.jpg", "b/Foto.jpg", "c/Kopie.jpg"].iter().filter(|p| u.daten.join(p).exists()).count();
    assert_eq!(uebrig, 1, "das behaltene Exemplar bleibt unangetastet");
}

#[test]
fn veraenderte_dateien_werden_nicht_bewegt() {
    let u = umgebung();
    schreibe(&u.daten.join("x1.txt"), b"gleich");
    schreibe(&u.daten.join("x2.txt"), b"gleich");
    let e = suchen(&u);
    std::thread::sleep(std::time::Duration::from_millis(20));
    fs::write(u.daten.join("x2.txt"), b"anders").unwrap();
    fs::write(u.daten.join("x1.txt"), b"anders").unwrap();
    let plan = aktionen::quarantaene_planen(&e, &alle_mit_standard(&e), Some(&u.quarantaene_basis));
    assert!(plan.aktionen.is_empty());
    assert_eq!(plan.hinweise.len(), 1);
}

#[test]
fn aeltestes_exemplar_wird_behalten() {
    let u = umgebung();
    schreibe(&u.daten.join("neu.txt"), b"inhalt");
    schreibe(&u.daten.join("alt.txt"), b"inhalt");
    let alt = std::time::SystemTime::now() - std::time::Duration::from_secs(86400 * 365);
    fs::File::options().write(true).open(u.daten.join("alt.txt")).unwrap().set_modified(alt).unwrap();
    let e = suchen(&u);
    let g = &e.gruppen[0];
    let i = aktionen::standard_behalten(g);
    assert!(g.exemplare[i].datei.pfad.ends_with("alt.txt"));
}

#[test]
fn nie_ueberschreiben_und_kopieren_ueber_laufwerke() {
    let u = umgebung();
    let quelle = u.daten.join("original.bin");
    let inhalt: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();
    schreibe(&quelle, &inhalt);
    let ziel = u.quarantaene_basis.join("ziel/original.bin");
    schreibe(&ziel, b"vorhandene Datei"); // belegter Name
    let mtime = fs::metadata(&quelle).unwrap().modified().unwrap();
    // "anderes Laufwerk" erzwingen -> Kopieren + Prüfen + Löschen
    let plan = Plan {
        art: LaufArt::Quarantaene,
        aktionen: vec![GeplanteAktion {
            quelle: quelle.clone(),
            ziel: ziel.clone(),
            datei_id: None,
            groesse: inhalt.len() as u64,
            mtime_ns: kern::scan::zeit_ns(Some(mtime)),
            hash: None,
            gleiches_laufwerk: false,
        }],
        hinweise: vec![],
        zielordner: vec![],
        bezug: None,
    };
    let b = ausfuehren(&u, &plan);
    assert_eq!(b.erfolgreich, 1, "{:?}", b.fehler);
    assert_eq!(fs::read(&ziel).unwrap(), b"vorhandene Datei", "vorhandene Datei darf nicht überschrieben werden");
    let neu = u.quarantaene_basis.join("ziel/original (2).bin");
    assert_eq!(fs::read(&neu).unwrap(), inhalt);
    assert!(!quelle.exists());
    assert_eq!(fs::metadata(&neu).unwrap().modified().unwrap(), mtime, "Änderungsdatum bleibt erhalten");
}

// ------------------------------------------- Absturz-Simulation [S8] ---

/// Legt im Journal eine Aktion mit gegebenem Zustand an – so, als wäre das
/// Programm genau an dieser Stelle abgestürzt.
fn journal_mit_zustand(db: &Path, quelle: &Path, ziel: &Path, art: &str, groesse: u64, zustand: &str) {
    let d = datenbank::Datenbank::oeffnen(db).unwrap();
    let lauf = d.lauf_beginnen("quarantaene", None).unwrap();
    let id = d
        .aktion_anlegen(
            lauf,
            1,
            art,
            &plattform::pfad_zu_bytes(quelle),
            &plattform::pfad_zu_bytes(ziel),
            None,
            groesse,
            None,
            None,
        )
        .unwrap();
    d.aktion_zustand(id, zustand, None, None).unwrap();
}

fn zustand_der_letzten_aktion(db: &Path) -> String {
    let d = datenbank::Datenbank::oeffnen(db).unwrap();
    let l = d.laeufe().unwrap()[0].id;
    let s = d.aktionen_von(l).unwrap()[0].zustand.clone();
    assert_eq!(d.laeufe().unwrap()[0].status, "abgebrochen");
    s
}

#[test]
fn absturz_nach_reservierung_vor_umbenennen() {
    let u = umgebung();
    let q = u.daten.join("datei.txt");
    let z = u.quarantaene_basis.join("q/0001_datei.txt");
    schreibe(&q, b"inhalt");
    schreibe(&z, b""); // leerer Platzhalter
    journal_mit_zustand(&u.db, &q, &z, "umbenennen", 6, "reserviert");
    let m = aktionen::nach_absturz_aufraeumen(&u.db).unwrap();
    assert_eq!(m.len(), 1);
    assert!(q.exists() && !z.exists(), "Original bleibt, Platzhalter weg");
    assert_eq!(zustand_der_letzten_aktion(&u.db), "zurueckgerollt");
}

#[test]
fn absturz_nach_umbenennen_vor_journal() {
    let u = umgebung();
    let q = u.daten.join("datei.txt");
    let z = u.quarantaene_basis.join("q/0001_datei.txt");
    schreibe(&z, b"inhalt"); // Umbenennen war schon erfolgt
    journal_mit_zustand(&u.db, &q, &z, "umbenennen", 6, "reserviert");
    aktionen::nach_absturz_aufraeumen(&u.db).unwrap();
    assert!(z.exists());
    assert_eq!(zustand_der_letzten_aktion(&u.db), "abgeschlossen");
}

#[test]
fn absturz_waehrend_kopieren() {
    let u = umgebung();
    let q = u.daten.join("datei.txt");
    let z = u.quarantaene_basis.join("q/0001_datei.txt");
    schreibe(&q, b"vollstaendiger Inhalt");
    schreibe(&z, b"vollst"); // unvollständige Kopie
    journal_mit_zustand(&u.db, &q, &z, "kopieren", 21, "reserviert");
    aktionen::nach_absturz_aufraeumen(&u.db).unwrap();
    assert_eq!(fs::read(&q).unwrap(), b"vollstaendiger Inhalt");
    assert!(!z.exists(), "eigene Teilkopie wird entfernt");
    assert_eq!(zustand_der_letzten_aktion(&u.db), "zurueckgerollt");
}

#[test]
fn absturz_nach_gepruefter_kopie_vor_loeschen() {
    let u = umgebung();
    let q = u.daten.join("datei.txt");
    let z = u.quarantaene_basis.join("q/0001_datei.txt");
    schreibe(&q, b"inhalt");
    schreibe(&z, b"inhalt");
    journal_mit_zustand(&u.db, &q, &z, "kopieren", 6, "kopiert");
    aktionen::nach_absturz_aufraeumen(&u.db).unwrap();
    assert!(!q.exists() && z.exists());
    assert_eq!(zustand_der_letzten_aktion(&u.db), "abgeschlossen");
}
