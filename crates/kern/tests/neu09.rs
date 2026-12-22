//! Neue Testfälle für Version 0.9 (Kern und Datenbank).

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use kern::aktionen::{self, QuarantaeneOrt};
use kern::Datei;

fn heic() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/daten/klein.heic")
}

#[test]
fn neu09_heic_lesen_und_fingerabdruck() {
    let b = kern::heic::oeffnen(&heic(), u32::MAX).unwrap().to_rgb8();
    assert_eq!((b.width(), b.height()), (640, 480));
    let p = b.get_pixel(5, 5);
    assert!(p[0] > 200 && p[1] < 60 && p[2] < 60, "Farbe links oben: {p:?}");
    assert_eq!(kern::heic::oeffnen(&heic(), 100).unwrap().width(), 100);
    let f = kern::aehnlich::fingerabdruck(&heic()).unwrap();
    assert_eq!((f.2, f.3), (640, 480));
}

#[test]
fn neu09_heic_beschaedigt() {
    let t = tempfile::tempdir().unwrap();
    let p = t.path().join("kaputt.heic");
    fs::write(&p, &fs::read(heic()).unwrap()[..2000]).unwrap();
    assert!(kern::heic::oeffnen(&p, 500).is_err());
    fs::write(&p, b"kein Bild").unwrap();
    assert!(kern::heic::oeffnen(&p, 500).is_err());
}

#[test]
fn neu09_einzelne_dateien_in_quarantaene_und_zurueck() {
    let t = tempfile::tempdir().unwrap();
    let quelle = t.path().join("fotos");
    let db = t.path().join("db/test.db");
    fs::create_dir_all(&quelle).unwrap();
    let a = quelle.join("verwackelt.jpg");
    let b = quelle.join("bleibt.jpg");
    fs::write(&a, b"eins").unwrap();
    fs::write(&b, b"zwei").unwrap();
    let datei =
        Datei { id: None, pfad: a.clone(), groesse: 4, geaendert: fs::metadata(&a).unwrap().modified().ok() };
    let plan = aktionen::quarantaene_einzeln(std::slice::from_ref(&quelle), &[datei], &QuarantaeneOrt::Quellordner);
    assert_eq!(plan.aktionen.len(), 1, "{:?}", plan.hinweise);
    let bericht = aktionen::ausfuehren(&plan, &db, &AtomicBool::new(false), &mut |_| {}).unwrap();
    assert_eq!(bericht.erfolgreich, 1);
    assert!(!a.exists() && b.exists());
    let q = kern::quarantaene::lesen(&bericht.zielordner[0]).unwrap();
    let zurueck = kern::quarantaene::rueckholen_planen(&q);
    aktionen::ausfuehren(&zurueck, &db, &AtomicBool::new(false), &mut |_| {}).unwrap();
    assert_eq!(fs::read(&a).unwrap(), b"eins");
}

#[test]
fn neu09_bildmerkmale_der_ki_speichern() {
    let t = tempfile::tempdir().unwrap();
    let db = datenbank::Datenbank::oeffnen(&t.path().join("x.db")).unwrap();
    assert!(db.ki_merkmal(b"a.jpg", 1, 2).unwrap().is_none());
    db.ki_merkmal_speichern(b"a.jpg", 1, 2, &[0.5, -0.5], [1.0, 2.0, 3.0]).unwrap();
    assert_eq!(db.ki_merkmal(b"a.jpg", 1, 2).unwrap().unwrap(), (vec![0.5, -0.5], [1.0, 2.0, 3.0]));
}
