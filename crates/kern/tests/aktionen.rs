//! Tests für Quarantäne, sicheres Verschieben, Rückgängig, Leeren und
//! die Wiederherstellung nach einem Absturz (M3).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use kern::aktionen::{self, Auswahl, GeplanteAktion, LaufArt, Plan, QuarantaeneOrt};
use kern::quarantaene;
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
    e.gruppen
        .iter()
        .enumerate()
        .map(|(i, g)| Auswahl { gruppe: i, behalten: aktionen::standard_behalten(g, &[]) })
        .collect()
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
    let plan =
        aktionen::quarantaene_planen(&e, &alle_mit_standard(&e), &QuarantaeneOrt::Eigener(u.quarantaene_basis.clone()));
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

    // Zurückholen über das Journal auf der Platte
    let qs = quarantaene::finden(std::slice::from_ref(&u.quarantaene_basis));
    assert_eq!(qs.len(), 1);
    let rplan = quarantaene::rueckholen_planen(&qs[0]);
    assert_eq!(rplan.aktionen.len(), 2);
    let rb = ausfuehren(&u, &rplan);
    assert_eq!(rb.erfolgreich, 2, "{:?}", rb.fehler);
    for p in ["a/Foto.jpg", "b/Foto.jpg", "c/Kopie.jpg"] {
        assert_eq!(fs::read(u.daten.join(p)).unwrap(), b"Fotoinhalt");
    }
    assert!(!qordner.exists(), "leerer Quarantäne-Ordner wird entfernt");
    assert!(quarantaene::finden(std::slice::from_ref(&u.quarantaene_basis)).is_empty());

    // Nochmal in Quarantäne, dann endgültig leeren
    let e = suchen(&u);
    let plan =
        aktionen::quarantaene_planen(&e, &alle_mit_standard(&e), &QuarantaeneOrt::Eigener(u.quarantaene_basis.clone()));
    ausfuehren(&u, &plan);
    let qs = quarantaene::finden(std::slice::from_ref(&u.quarantaene_basis));
    assert_eq!(qs.len(), 1);
    let lb = quarantaene::leeren(&qs[0]);
    assert_eq!(lb.erfolgreich, 2);
    assert!(!plan.zielordner[0].exists());
    assert!(quarantaene::finden(std::slice::from_ref(&u.quarantaene_basis)).is_empty());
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
    let plan =
        aktionen::quarantaene_planen(&e, &alle_mit_standard(&e), &QuarantaeneOrt::Eigener(u.quarantaene_basis.clone()));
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
    let i = aktionen::standard_behalten(g, &[]);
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
            quelle_behalten: false,
        }],
        hinweise: vec![],
        warnungen: vec![],
        zielordner: vec![],
        bezug: None,
        aufraeumen: vec![],
        geschuetzt: vec![],
        fortsetzung_von: None,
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

// ------------------------------------------------------------- M4 ---

#[test]
fn quarantaene_standardmaessig_im_quellordner() {
    let u = umgebung();
    schreibe(&u.daten.join("a/x.txt"), b"gleich");
    schreibe(&u.daten.join("b/x.txt"), b"gleich");
    let e = suchen(&u);
    let plan = aktionen::quarantaene_planen(&e, &alle_mit_standard(&e), &QuarantaeneOrt::Quellordner);
    assert_eq!(plan.aktionen.len(), 1);
    let quelle = plattform::normalisieren(&u.daten).unwrap();
    assert!(plan.zielordner[0].starts_with(quelle.join("_Quarantaene")), "{:?}", plan.zielordner);
    let b = ausfuehren(&u, &plan);
    assert_eq!(b.erfolgreich, 1);
    // erneute Suche: Quarantäne im Quellordner wird übersprungen
    assert!(suchen(&u).gruppen.is_empty());
}

#[test]
fn zurueckholen_ohne_datenbank_und_mit_anderem_laufwerksbuchstaben() {
    let u = umgebung();
    schreibe(&u.daten.join("Fotos/a.jpg"), b"Bild");
    schreibe(&u.daten.join("Fotos/Kopie von a.jpg"), b"Bild");
    let e = suchen(&u);
    let plan = aktionen::quarantaene_planen(&e, &alle_mit_standard(&e), &QuarantaeneOrt::Quellordner);
    assert!(plan.aktionen[0].quelle.ends_with("Kopie von a.jpg"), "Kopie kommt in die Quarantäne");
    ausfuehren(&u, &plan);

    // "Andere Platte / anderer Computer": ganzen Ordner verschieben, Datenbank weg
    fs::remove_file(&u.db).unwrap();
    let neu = u.quarantaene_basis.join("andere_platte");
    fs::rename(&u.daten, &neu).unwrap();
    let qs = quarantaene::finden(std::slice::from_ref(&neu));
    assert_eq!(qs.len(), 1);
    // Pfade normalisiert vergleichen (Windows: Kurznamen wie RUNNER~1)
    let neu_norm = plattform::normalisieren(&neu).unwrap();
    assert!(
        qs[0].dateien[0].ursprung.starts_with(&neu_norm),
        "Ursprung relativ zur neuen Lage: {:?}",
        qs[0].dateien[0].ursprung
    );
    let rplan = quarantaene::rueckholen_planen(&qs[0]);
    let rb = ausfuehren(&u, &rplan);
    assert_eq!(rb.erfolgreich, 1, "{:?}", rb.fehler);
    assert_eq!(fs::read(neu.join("Fotos/Kopie von a.jpg")).unwrap(), b"Bild");
    assert!(!neu.join("_Quarantaene").exists());
}

fn sortieren(u: &Umgebung, kopieren: bool, leere: bool) -> Plan {
    let opt = kern::sortieren::SortOptionen {
        quellen: vec![u.daten.clone()],
        ziel: kern::sortieren::Ziel::JeQuelle("Sortiert".into()),
        kopieren,
        aufnahmedatum: true,
        leere_ordner_entfernen: leere,
        datenbank: u.db.clone(),
        ausschluss_ordner: vec![],
        musik_nach_interpret: true,
    };
    kern::sortieren::planen(&opt, &AtomicBool::new(false), &mut |_| {}).unwrap()
}

fn setze_zeit(p: &Path, jahr: i32, monat: u32) {
    use chrono::TimeZone;
    let t = chrono::Local.with_ymd_and_hms(jahr, monat, 15, 12, 0, 0).unwrap();
    fs::File::options().write(true).open(p).unwrap().set_modified(t.into()).unwrap();
}

#[test]
fn sortieren_nach_typ_und_datum_mit_konflikten_und_rueckgaengig() {
    let u = umgebung();
    schreibe(&u.daten.join("Handy/IMG_1.jpg"), b"foto1");
    setze_zeit(&u.daten.join("Handy/IMG_1.jpg"), 2024, 3);
    schreibe(&u.daten.join("Downloads/Rechnung.pdf"), b"Januar");
    setze_zeit(&u.daten.join("Downloads/Rechnung.pdf"), 2023, 1);
    schreibe(&u.daten.join("Alt/Rechnung.pdf"), b"Februar"); // gleicher Name, anderer Inhalt
    setze_zeit(&u.daten.join("Alt/Rechnung.pdf"), 2023, 1);
    schreibe(&u.daten.join("Alt/Thumbs.db"), b"x");

    let plan = sortieren(&u, false, true);
    assert_eq!(plan.aktionen.len(), 4, "{:?}", plan.aktionen.iter().map(|a| &a.ziel).collect::<Vec<_>>());
    let ziel = plattform::normalisieren(&u.daten).unwrap().join("Sortiert");
    let ziele: Vec<_> = plan.aktionen.iter().map(|a| a.ziel.strip_prefix(&ziel).unwrap().to_path_buf()).collect();
    assert!(ziele.contains(&Path::new("Fotos/2024/03/IMG_1.jpg").to_path_buf()), "{ziele:?}");
    assert!(ziele.contains(&Path::new("Dokumente/2023/01/Rechnung.pdf").to_path_buf()));
    assert!(ziele.contains(&Path::new("Dokumente/2023/01/Rechnung (2).pdf").to_path_buf()));

    let b = ausfuehren(&u, &plan);
    assert_eq!(b.erfolgreich, 4, "{:?}", b.fehler);
    assert!(ziel.join("Fotos/2024/03/IMG_1.jpg").exists());
    assert!(!u.daten.join("Handy").exists(), "leere Ordner wurden entfernt");
    assert!(b.ordner_entfernt >= 2);

    // zweiter Lauf: Zielordner wird nicht erneut einsortiert
    assert!(sortieren(&u, false, false).aktionen.is_empty());

    // gleicher Name + gleicher Inhalt am Ziel -> "bereits vorhanden"
    schreibe(&u.daten.join("Neu/IMG_1.jpg"), b"foto1");
    setze_zeit(&u.daten.join("Neu/IMG_1.jpg"), 2024, 3);
    let p = sortieren(&u, false, false);
    assert!(p.aktionen.is_empty());
    assert!(p.hinweise.iter().any(|h| h.meldung.contains("Bereits am Ziel vorhanden")));

    // Rückgängig
    let r = aktionen::rueckgaengig_planen(&u.db, b.lauf_id).unwrap();
    assert_eq!(r.aktionen.len(), 4);
    let rb = ausfuehren(&u, &r);
    assert_eq!(rb.erfolgreich, 4, "{:?}", rb.fehler);
    assert_eq!(fs::read(u.daten.join("Alt/Rechnung.pdf")).unwrap(), b"Februar");
    assert_eq!(fs::read(u.daten.join("Downloads/Rechnung.pdf")).unwrap(), b"Januar");
}

#[test]
fn sortieren_im_kopiermodus_behaelt_originale() {
    let u = umgebung();
    schreibe(&u.daten.join("lied.mp3"), b"musik");
    let plan = sortieren(&u, true, true);
    assert!(plan.aufraeumen.is_empty(), "im Kopiermodus wird nichts aufgeräumt");
    let b = ausfuehren(&u, &plan);
    assert_eq!(b.erfolgreich, 1, "{:?}", b.fehler);
    assert!(u.daten.join("lied.mp3").exists());
    assert_eq!(fs::read(&plan.aktionen[0].ziel).unwrap(), b"musik");
}

#[test]
fn sortieren_haelt_hashes_in_der_datenbank() {
    let u = umgebung();
    schreibe(&u.daten.join("a/v.bin"), &vec![3u8; 300_000]);
    schreibe(&u.daten.join("b/v.bin"), &vec![3u8; 300_000]);
    assert_eq!(suchen(&u).gruppen.len(), 1);
    let b = ausfuehren(&u, &sortieren(&u, false, false));
    assert_eq!(b.erfolgreich, 2);
    let e = suchen(&u);
    assert_eq!(e.gruppen.len(), 1);
    assert_eq!(e.bytes_gelesen, 0, "nach dem Sortieren muss nichts neu gelesen werden");
}

#[test]
fn exif_aufnahmedatum_wird_gelesen() {
    // Minimales JPEG mit EXIF-Feld DateTimeOriginal erzeugen
    use exif::experimental::Writer;
    use exif::{Field, In, Tag, Value};
    let feld = Field {
        tag: Tag::DateTimeOriginal,
        ifd_num: In::PRIMARY,
        value: Value::Ascii(vec![b"2019:07:21 10:00:00".to_vec()]),
    };
    let mut w = Writer::new();
    w.push_field(&feld);
    let mut tiff = std::io::Cursor::new(Vec::new());
    w.write(&mut tiff, false).unwrap();
    let tiff = tiff.into_inner();
    let mut jpg = vec![0xFF, 0xD8, 0xFF, 0xE1];
    let laenge = (tiff.len() + 8) as u16;
    jpg.extend_from_slice(&laenge.to_be_bytes());
    jpg.extend_from_slice(b"Exif\0\0");
    jpg.extend_from_slice(&tiff);
    jpg.extend_from_slice(&[0xFF, 0xD9]);
    let u = umgebung();
    let p = u.daten.join("urlaub.jpg");
    schreibe(&p, &jpg);
    setze_zeit(&p, 2025, 11); // Änderungsdatum anders als Aufnahmedatum
    assert_eq!(kern::sortieren::aufnahmedatum(&p), Some((2019, 7)));
    let plan = sortieren(&u, false, false);
    assert!(plan.aktionen[0].ziel.ends_with("Fotos/2019/07/urlaub.jpg"), "{:?}", plan.aktionen[0].ziel);
}

#[test]
fn speicherort_umziehen() {
    let t = tempfile::tempdir().unwrap();
    let alt = t.path().join("alt.db");
    datenbank::Datenbank::oeffnen(&alt).unwrap().einstellung_setzen("x", Some("1")).unwrap();
    // Umzug in den Programmordner (hier: Ordner der Test-Programmdatei)
    let ziel = kern::speicherort::umziehen(&alt, kern::speicherort::DbOrt::Programmordner, true).unwrap();
    assert!(!alt.exists());
    assert_eq!(datenbank::Datenbank::oeffnen(&ziel).unwrap().einstellung("x").unwrap().as_deref(), Some("1"));
    assert_eq!(kern::speicherort::aktuell().unwrap().0, kern::speicherort::DbOrt::Programmordner);
    fs::remove_file(&ziel).unwrap();
    let _ = fs::remove_file(ziel.with_extension("db-wal"));
    let _ = fs::remove_file(ziel.with_extension("db-shm"));
}

// ------------------------------------------------------------- M5 ---

#[test]
fn bevorzugter_ordner_wird_behalten() {
    let u = umgebung();
    schreibe(&u.daten.join("Archiv/a.jpg"), b"x");
    schreibe(&u.daten.join("Fotos/Kopie von a.jpg"), b"x");
    let e = suchen(&u);
    let g = &e.gruppen[0];
    let ohne = aktionen::standard_behalten(g, &[]);
    assert!(g.exemplare[ohne].datei.pfad.ends_with("Archiv/a.jpg"));
    let fotos = plattform::normalisieren(&u.daten.join("Fotos")).unwrap();
    let mit = aktionen::standard_behalten(g, &[fotos]);
    assert!(g.exemplare[mit].datei.pfad.ends_with("Fotos/Kopie von a.jpg"), "bevorzugter Ordner geht vor");
}

#[test]
fn ausgeschlossene_ordner_werden_nicht_sortiert() {
    let u = umgebung();
    schreibe(&u.daten.join("Privat/geheim.txt"), b"x");
    schreibe(&u.daten.join("Sonst/notiz.txt"), b"y");
    let opt = kern::sortieren::SortOptionen {
        quellen: vec![u.daten.clone()],
        ziel: kern::sortieren::Ziel::JeQuelle("Sortiert".into()),
        kopieren: false,
        aufnahmedatum: true,
        leere_ordner_entfernen: false,
        datenbank: u.db.clone(),
        ausschluss_ordner: vec![u.daten.join("Privat")],
        musik_nach_interpret: true,
    };
    let plan = kern::sortieren::planen(&opt, &AtomicBool::new(false), &mut |_| {}).unwrap();
    assert_eq!(plan.aktionen.len(), 1);
    assert!(plan.aktionen[0].quelle.ends_with("Sonst/notiz.txt"));
}

#[test]
fn unterbrochener_lauf_wird_angehalten_und_fortgesetzt() {
    let u = umgebung();
    schreibe(&u.daten.join("a/1.txt"), b"eins");
    schreibe(&u.daten.join("b/2.txt"), b"zwei");
    schreibe(&u.daten.join("c/3.txt"), b"drei");
    let plan = sortieren(&u, false, false);
    assert_eq!(plan.aktionen.len(), 3);
    // "Laufwerk getrennt": Ordner der zweiten Datei verschwindet kurz
    let zweite = plan.aktionen[1].quelle.clone();
    let ordner = zweite.parent().unwrap().to_path_buf();
    let versteck = u.quarantaene_basis.join("versteck");
    fs::rename(&ordner, &versteck).unwrap();
    let b = ausfuehren(&u, &plan);
    assert_eq!(b.erfolgreich, 1);
    assert!(b.laufwerk_getrennt.is_some(), "Lauf muss angehalten werden");
    assert_eq!(b.nicht_ausgefuehrt, 2);
    assert!(b.fehler.is_empty(), "keine Fehlerflut");

    // "wieder angeschlossen": fortsetzen
    fs::rename(&versteck, &ordner).unwrap();
    let offen = aktionen::offene_laeufe(&u.db).unwrap();
    assert_eq!(offen.len(), 1);
    assert_eq!(offen[0].1, 2);
    let fplan = aktionen::fortsetzen_planen(&u.db, offen[0].0.id).unwrap();
    assert_eq!(fplan.aktionen.len(), 2);
    let fb = ausfuehren(&u, &fplan);
    assert_eq!(fb.erfolgreich, 2, "{:?}", fb.fehler);
    assert!(aktionen::offene_laeufe(&u.db).unwrap().is_empty());
}
