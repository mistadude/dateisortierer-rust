//! Neue Testfälle für Version 0.9 (KI-Vorschläge, Sprachmodell).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use ki::sprache::Vorlage;
use ki::vorschlaege::{self, VorschlagArt, VorschlagOptionen};

#[test]
fn neu09_regeln_der_vorschlaege() {
    // Kann weg
    assert!(vorschlaege::wegwerf_grund([500.0, 10.0, 5.0], true).unwrap().contains("schwarz"));
    assert!(vorschlaege::wegwerf_grund([0.0, 200.0, 2.0], false).unwrap().contains("Fläche"));
    assert!(vorschlaege::wegwerf_grund([8.0, 120.0, 40.0], true).unwrap().contains("verwackelt"));
    assert_eq!(vorschlaege::wegwerf_grund([8.0, 120.0, 40.0], false), None);
    assert_eq!(vorschlaege::wegwerf_grund([400.0, 120.0, 40.0], true), None);
    // Ereignisse nach Inhalt
    assert_eq!(vorschlaege::ereignisname("Ereignis in Augsburg", "Geburtstag"), "Geburtstag in Augsburg");
    assert_eq!(vorschlaege::ereignisname("Ereignis", "Konzert"), "Konzert");
    assert_eq!(vorschlaege::ereignisname("Italien (Rom)", "Konzert"), "Italien (Rom)");
    // Antworten des Sprachmodells
    assert_eq!(vorschlaege::thema_aus_antwort("Auto.\nWeil …"), Some("Auto".into()));
    assert_eq!(vorschlaege::thema_aus_antwort("<think>\n</think>\n**Versicherung**"), Some("Versicherung".into()));
    assert_eq!(vorschlaege::thema_aus_antwort("Sonstiges"), None);
    assert_eq!(vorschlaege::thema_aus_antwort("Das ist ein Brief von der Bank an dich"), None);
    // Stichwörter deutsch und englisch
    assert_eq!(vorschlaege::thema_nach_stichwort("Termin in der Werkstatt, Reifen", "a.txt"), Some("Auto"));
    assert_eq!(vorschlaege::thema_nach_stichwort("Your insurance policy", "a.txt"), Some("Versicherung"));
    assert_eq!(vorschlaege::thema_nach_stichwort("Hallo Oma", "a.txt"), None);
}

#[test]
fn neu09_vorlage_des_sprachmodells() {
    assert_eq!(Vorlage::erkennen("<|im_start|> <think>"), Vorlage::ChatMl { denkt: true });
    assert_eq!(Vorlage::erkennen("<|im_start|>"), Vorlage::ChatMl { denkt: false });
    assert_eq!(Vorlage::erkennen("<start_of_turn>"), Vorlage::Gemma3);
    assert_eq!(Vorlage::erkennen("<|turn>"), Vorlage::Gemma4);
    assert!(Vorlage::Gemma3.bauen("s", "n").ends_with("<start_of_turn>model\n"));
}

fn schreibe(p: &Path, t: &str) {
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, t).unwrap();
}

fn werkstatt(basis: &Path) {
    for i in 0..3 {
        schreibe(
            &basis.join(format!("Eingang/brief_{i}.txt")),
            &format!("Rechnung Nummer {i} der Werkstatt: Reifen und Hauptuntersuchung für Ihr Fahrzeug."),
        );
    }
    schreibe(&basis.join("Eingang/beleg.txt"), "Kaufbeleg Waschmaschine, zwei Jahre Garantie, bitte aufbewahren.");
}

#[test]
fn neu09_dokument_vorschlaege_ohne_modelle() {
    let t = tempfile::tempdir().unwrap();
    let basis = t.path().join("basis");
    werkstatt(&basis);
    let opt = VorschlagOptionen {
        ordner: vec![basis.clone()],
        datenbank: t.path().join("db.sqlite"),
        modellordner: Some(t.path().join("keine")),
        ..Default::default()
    };
    let erg = vorschlaege::vorschlagen(&opt, &AtomicBool::new(false), &mut |_| {}).unwrap();
    let auto = erg.liste.iter().find(|v| v.art == VorschlagArt::DokumentThema).expect("Thema Auto");
    assert_eq!((auto.ordner.as_str(), auto.dateien.len()), ("Auto", 3));
    let wichtig = erg.liste.iter().find(|v| v.art == VorschlagArt::Wichtig).expect("Wichtig");
    assert_eq!(wichtig.dateien.len(), 1);

    // abgewählte Dateien bleiben liegen, der Ordnername ist änderbar
    let mut v = auto.clone();
    v.ordner = "Mein Auto".into();
    v.dateien[0].gewaehlt = false;
    let plan = vorschlaege::plan_verschieben(&v, true);
    assert_eq!(plan.aktionen.len(), 2);
    assert!(plan.aktionen.iter().all(|a| a.ziel.to_string_lossy().contains("Mein Auto")));
    let db = t.path().join("db.sqlite");
    let b = kern::aktionen::ausfuehren(&plan, &db, &AtomicBool::new(false), &mut |_| {}).unwrap();
    assert_eq!(b.erfolgreich, 2);
    assert!(v.dateien[0].pfad.exists() && !v.dateien[1].pfad.exists());
}

/// Mit echten Modellen (nur im Bau auf GitHub).
#[test]
fn neu09_vorschlaege_und_suche_mit_bildmodell() {
    let (Some(modelle), Some(bilder)) = (std::env::var_os("DATEISORTIERER_MODELLE"), std::env::var_os("KI_TESTBILDER"))
    else {
        eprintln!("übersprungen: DATEISORTIERER_MODELLE / KI_TESTBILDER nicht gesetzt");
        return;
    };
    let t = tempfile::tempdir().unwrap();
    let opt = VorschlagOptionen {
        ordner: vec![PathBuf::from(bilder)],
        datenbank: t.path().join("db.sqlite"),
        modellordner: Some(PathBuf::from(modelle)),
        ..Default::default()
    };
    let stop = AtomicBool::new(false);
    let erg = vorschlaege::vorschlagen(&opt, &stop, &mut |_| {}).unwrap();
    eprintln!("Warnungen: {:?}", erg.warnungen);
    for v in &erg.liste {
        eprintln!("Vorschlag: {}", v.titel);
        for d in &v.dateien {
            eprintln!("    {} ({})", d.pfad.file_name().unwrap().to_string_lossy(), d.grund);
        }
    }
    assert!(erg.warnungen.is_empty(), "{:?}", erg.warnungen);
    assert!(erg.fotos > 0);
    for frage in ["Rechnung", "Hund"] {
        let s = vorschlaege::suchen(&opt, frage, &stop, &mut |_| {}).unwrap();
        assert!(s.warnungen.is_empty(), "{:?}", s.warnungen);
        let v = &s.liste[0];
        eprintln!("Suche {frage}: {}", v.titel);
        for d in v.dateien.iter().take(5) {
            eprintln!("    {} ({})", d.pfad.file_name().unwrap().to_string_lossy(), d.grund);
        }
    }
}

/// Mit echtem Sprachmodell (nur im Bau auf GitHub).
#[test]
fn neu09_sprachmodell_selbsttest_und_vorschlaege() {
    let Some(modell) = std::env::var_os("DATEISORTIERER_TEST_SPRACHMODELL").map(PathBuf::from) else {
        eprintln!("übersprungen: DATEISORTIERER_TEST_SPRACHMODELL nicht gesetzt");
        return;
    };
    let projektor = std::env::var_os("DATEISORTIERER_TEST_PROJEKTOR").map(PathBuf::from);
    let text = ki::sprache::selbsttest_direkt(&modell, projektor.as_deref()).expect("Selbsttest");
    eprintln!("Selbsttest: {text}");
    let t = tempfile::tempdir().unwrap();
    let basis = t.path().join("basis");
    werkstatt(&basis);
    let opt = VorschlagOptionen {
        ordner: vec![basis],
        datenbank: t.path().join("db.sqlite"),
        modellordner: Some(t.path().join("keine")),
        sprachmodell: Some((modell, projektor)),
        ..Default::default()
    };
    let erg = vorschlaege::vorschlagen(&opt, &AtomicBool::new(false), &mut |_| {}).unwrap();
    for v in &erg.liste {
        eprintln!("Vorschlag: {} ({} Dateien)", v.titel, v.dateien.len());
    }
    assert!(!erg.warnungen.iter().any(|w| w.contains("Sprachmodell nicht nutzbar")), "{:?}", erg.warnungen);
}
