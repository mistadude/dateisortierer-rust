//! System-, Programm- und versteckte Ordner bleiben unangetastet (0.9.1).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use kern::aktionen::{self, Plan};
use kern::sortieren::{self, SortOptionen, Ziel};

fn schreibe(p: &Path) {
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, p.to_string_lossy().as_bytes()).unwrap();
}

fn planen(quelle: &Path, db: &Path, ausschluss: Vec<PathBuf>) -> Plan {
    let opt = SortOptionen {
        quellen: vec![quelle.to_path_buf()],
        ziel: Ziel::JeQuelle("Sortiert".into()),
        kopieren: false,
        aufnahmedatum: true,
        leere_ordner_entfernen: true,
        datenbank: db.to_path_buf(),
        ausschluss_ordner: ausschluss,
        musik_nach_interpret: true,
    };
    sortieren::planen(&opt, &AtomicBool::new(false), &mut |_| {}).unwrap()
}

/// Dateien wie auf einem Laufwerk C: bzw. einer alten Systemplatte.
const GESPERRT: [&str; 9] = [
    "Windows/System32/kernel32.dll",
    "Windows/Media/ding.wav",
    "Program Files/Spiel/spiel.exe",
    "Program Files (x86)/Alt/readme.txt",
    "ProgramData/Firma/lizenz.txt",
    "Users/ich/AppData/Roaming/Browser/profil.json",
    "Windows.old/notiz.txt",
    "Users/ich/Projekt/.git/config",
    "Users/ich/.versteckt",
];

#[test]
fn sortieren_laesst_system_programme_und_versteckte_ordner_in_ruhe() {
    let t = tempfile::tempdir().unwrap();
    let platte = t.path().join("platte");
    for f in GESPERRT {
        schreibe(&platte.join(f));
    }
    // Leere Ordner im System dürfen beim Aufräumen nicht verschwinden
    for o in ["Windows/System32/leer", "Users/ich/AppData/Local/leer", "Users/ich/Projekt/.git/refs/tags", "Privat/leer"] {
        fs::create_dir_all(platte.join(o)).unwrap();
    }
    schreibe(&platte.join("Users/ich/Bilder/foto.jpg"));
    // „Windows“ ohne System32 ist ein gewöhnlicher Ordner
    schreibe(&platte.join("Texte/Windows/tipps.txt"));

    let db = t.path().join("db/test.db");
    let plan = planen(&platte, &db, vec![platte.join("Privat")]);
    let mut namen: Vec<_> = plan.aktionen.iter().map(|a| a.quelle.file_name().unwrap().to_str().unwrap()).collect();
    namen.sort();
    assert_eq!(namen, ["foto.jpg", "tipps.txt"]);
    assert!(plan.hinweise.iter().any(|h| h.pfad.ends_with("Program Files") && h.meldung.contains("Programmordner")));
    assert!(plan.hinweise.iter().any(|h| h.pfad.ends_with(".git") && h.meldung.contains("Versteckt")));

    let b = aktionen::ausfuehren(&plan, &db, &AtomicBool::new(false), &mut |_| {}).unwrap();
    assert_eq!(b.erfolgreich, 2, "{:?}", b.fehler);
    for f in GESPERRT {
        assert!(platte.join(f).is_file(), "{f} wurde bewegt");
    }
    for o in ["Windows/System32/leer", "Users/ich/AppData/Local/leer", "Users/ich/Projekt/.git/refs/tags", "Privat/leer"] {
        assert!(platte.join(o).is_dir(), "{o} wurde entfernt");
    }
    assert!(!platte.join("Users/ich/Bilder").exists(), "leer gewordener Ordner wird entfernt");
}

#[test]
fn systemordner_als_quelle_wird_abgelehnt() {
    let t = tempfile::tempdir().unwrap();
    let db = t.path().join("test.db");
    let mut quellen = vec![t.path().join("Program Files/Spiel")];
    schreibe(&quellen[0].join("spiel.exe"));
    #[cfg(windows)]
    quellen.push(PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("Media"));
    #[cfg(unix)]
    quellen.push("/etc".into());
    for q in quellen {
        let plan = planen(&q, &db, vec![]);
        assert!(plan.aktionen.is_empty(), "{}", q.display());
        assert!(plan.hinweise.iter().any(|h| h.meldung.contains("hier wird nichts sortiert")));
    }
}

#[test]
fn suche_ueberspringt_programme_und_ihre_daten() {
    let t = tempfile::tempdir().unwrap();
    let platte = t.path().join("platte");
    for f in ["Program Files/a.txt", "Users/ich/AppData/Local/a.txt", "Windows/System32/a.txt", "Fotos/a.txt", "Fotos/b.txt"]
    {
        let p = platte.join(f);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, b"gleicher Inhalt").unwrap();
    }
    let opt = kern::ScanOptionen { quellen: vec![platte], datenbank: t.path().join("db.sqlite"), ..Default::default() };
    let e = kern::analyse::analysieren(&opt, &AtomicBool::new(false), &mut |_| {});
    let e = e.unwrap_or_else(|f| panic!("{f:?}"));
    assert_eq!(e.gruppen.len(), 1);
    assert_eq!(e.gruppen[0].exemplare.len(), 2, "nur die beiden Dateien in Fotos");
}
