//! Die KI lässt System-, Programm- und versteckte Ordner in Ruhe (0.9.1).

use std::fs;
use std::path::Path;
use std::sync::atomic::AtomicBool;

use ki::vorschlaege::{self, VorschlagOptionen};

const RECHNUNG: &str = "Musterfirma GmbH\nRechnung\nRechnungsnummer: 2024-001\nRechnungsdatum: 03.02.2024\n\
    Nettobetrag 100,00 EUR\nMwSt 19% 19,00 EUR\nGesamtbetrag 119,00 EUR\nZahlbar bis 17.02.2024\n\
    Werkstatt: Reifen am Fahrzeug gewechselt";

fn schreibe(p: &Path) {
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, RECHNUNG).unwrap();
}

#[test]
fn themen_und_vorschlaege_ohne_programmordner() {
    let t = tempfile::tempdir().unwrap();
    let basis = t.path().join("platte");
    for i in 0..3 {
        for o in ["Papiere", "Program Files/App", "Users/ich/AppData/Roaming/App", "Projekt/.git"] {
            schreibe(&basis.join(o).join(format!("rechnung{i}.txt")));
        }
    }
    let leer = t.path().join("leer");
    fs::create_dir_all(&leer).unwrap();
    let stop = AtomicBool::new(false);

    let opt = ki::KiOptionen {
        ordner: vec![basis.clone()],
        datenbank: t.path().join("a.sqlite"),
        modellordner: Some(leer.clone()),
        ausschluss_ordner: Vec::new(),
        aufnahmedatum: true,
        katalog: ki::Katalog::standard(),
        ereignisse: true,
    };
    let (plan, erg) = ki::themen_planen(&opt, &stop, &mut |_| {}).unwrap();
    assert_eq!(plan.aktionen.len(), 3, "{:?}", plan.aktionen);
    assert!(plan.aktionen.iter().all(|a| a.quelle.parent().unwrap().ends_with("Papiere")));
    assert!(erg.warnungen.iter().any(|w| w.contains("3 System-, Programm- oder versteckte Ordner")), "{:?}", erg.warnungen);

    let opt = VorschlagOptionen {
        ordner: vec![basis.clone()],
        datenbank: t.path().join("b.sqlite"),
        modellordner: Some(leer.clone()),
        ..Default::default()
    };
    let erg = vorschlaege::vorschlagen(&opt, &stop, &mut |_| {}).unwrap();
    assert_eq!(erg.dokumente, 3);
    assert_eq!(erg.liste[0].dateien.len(), 3);

    let opt = VorschlagOptionen { ordner: vec![basis.join("Program Files/App")], ..opt };
    let erg = vorschlaege::vorschlagen(&opt, &stop, &mut |_| {}).unwrap();
    assert_eq!(erg.dokumente, 0, "Programmordner als Quelle wird abgelehnt");
}
