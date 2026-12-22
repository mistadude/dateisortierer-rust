//! Automatische Oberflächen-Tests (0.8) mit egui_kittest.
//!
//! Alles in EINEM Test, weil die Umgebungsvariablen für den Datenordner
//! prozessweit gelten.

use super::App;
use eframe::egui;
use egui_kittest::kittest::Queryable;
use egui_kittest::Harness;
use std::time::Duration;

fn warten_bis(h: &mut Harness<'_, App>, text: &str) {
    for _ in 0..600 {
        h.run_steps(2);
        if h.query_by_label_contains(text).is_some() {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("Text nicht erschienen: {text}");
}

#[test]
fn oberflaeche_ablauf() {
    let tmp = tempfile::tempdir().unwrap();
    let daten = tmp.path().join("daten");
    let modelle = tmp.path().join("modelle");
    let quelle = tmp.path().join("quelle");
    std::fs::create_dir_all(&daten).unwrap();
    std::fs::create_dir_all(&modelle).unwrap();
    std::fs::create_dir_all(quelle.join("a")).unwrap();
    std::fs::write(quelle.join("eins.txt"), b"gleicher Inhalt fuer den Test").unwrap();
    std::fs::write(quelle.join("a").join("zwei.txt"), b"gleicher Inhalt fuer den Test").unwrap();
    std::fs::write(quelle.join("anders.txt"), b"etwas anderes").unwrap();
    // SAFETY: einziger Test in diesem Modul; vor dem Start der Oberfläche gesetzt
    unsafe {
        std::env::set_var("DATEISORTIERER_DATEN", &daten);
        std::env::set_var("DATEISORTIERER_MODELLE", &modelle);
    }

    let mut h = Harness::builder().with_size(egui::vec2(1100.0, 760.0)).build_eframe(|cc| App::new(cc));
    h.run_steps(3);

    // Startseite
    h.get_by_label_contains("1. Ordner auswählen");
    h.get_by_label_contains("Noch kein Ordner ausgewählt");
    assert!(h.query_by_label_contains("Datenbank ist beschädigt").is_none());

    // Falscher Pfad ergibt eine Meldung
    h.get_by_role(egui::accesskit::Role::TextInput).click();
    h.run_steps(2);
    h.get_by_role(egui::accesskit::Role::TextInput).type_text("/gibt/es/nicht");
    h.run_steps(2);
    assert_eq!(h.state().eingabe, "/gibt/es/nicht", "Tastatureingabe kam nicht an");
    h.get_by_label("Hinzufügen").click();
    h.run_steps(2);
    h.get_by_label_contains("Ordner nicht gefunden");

    // Ordner hinzufügen
    h.state_mut().eingabe = quelle.display().to_string();
    h.get_by_label("Hinzufügen").click();
    h.run_steps(2);
    assert!(h.query_by_label_contains("Noch kein Ordner ausgewählt").is_none());
    h.get_by_label_contains(&quelle.display().to_string());

    // Weitere Werkzeuge sind vorhanden
    h.get_by_label_contains("Ähnliche Fotos und Serienbilder");
    h.get_by_label_contains("Standort-Prüfung");

    // Suche
    h.get_by_label("Duplikate suchen").click();
    warten_bis(&mut h, "Ergebnis");
    // Gruppe mit beiden Exemplaren, eines bleibt
    assert!(h.query_all_by_label_contains("eins.txt").next().is_some());
    h.get_by_label("Bleibt");
    h.get_by_label_contains("werden frei");
    h.get_by_label("In Quarantäne verschieben …");

    // Einstellungen: Darstellung dunkel, Schriftgröße
    h.state_mut().zustand = super::Zustand::Bereit;
    h.run_steps(2);
    h.get_by_label("Einstellungen").click();
    h.run_steps(3);
    h.get_by_label_contains("Darstellung");
    h.get_by_label("Dunkel").click();
    h.run_steps(3);
    assert!(h.ctx.global_style().visuals.dark_mode, "Dunkle Darstellung nicht aktiv");
    h.get_by_label_contains("Schriftgröße");
    h.get_by_label("Protokoll öffnen");

    // Standort-Prüfung ohne Fotos: leere Liste, kein Absturz
    h.state_mut().zustand = super::Zustand::Bereit;
    h.run_steps(2);
    h.get_by_label("Standort-Prüfung …").click();
    warten_bis(&mut h, "Keine Fotos oder Videos mit genauem Aufnahmeort");
    h.state_mut().zustand = super::Zustand::Bereit;
    h.run_steps(2);

    // Quarantäne-Erinnerung in heller Darstellung
    h.get_by_label("Einstellungen").click();
    h.run_steps(3);
    h.get_by_label("Hell").click();
    h.run_steps(3);
    h.state_mut().zustand = super::Zustand::Bereit;
    h.state_mut().quarantaene_rx = None;
    h.state_mut().quarantaene_info = Some((3, 2048, Some(40)));
    h.run_steps(3);
    h.get_by_label_contains("In der Quarantäne liegen 3 Dateien");
    h.get_by_label_contains("kannst du sie leeren");

    // Sortieren: Vorschau mit Suche und Ordneransicht
    h.get_by_label("Sortieren …").click();
    h.run_steps(3);
    h.get_by_label_contains("Musik nach Interpret und Album");
    h.get_by_label("Vorschau erstellen").click();
    warten_bis(&mut h, "Suche:");
    h.get_by_label("Ordner").click();
    h.run_steps(3);
    h.get_by_label_contains("Dateien,");

    // KI-Vorschläge (0.9): Ansicht, Suche nach Vorschlägen, Fotoübersicht
    for i in 0..3 {
        std::fs::write(
            quelle.join(format!("werkstatt_{i}.txt")),
            format!("Rechnung {i} der Werkstatt: Reifen und Hauptuntersuchung für Ihr Fahrzeug."),
        )
        .unwrap();
    }
    h.state_mut().zustand = super::Zustand::Bereit;
    h.run_steps(2);
    h.get_by_label("Vorschläge und Suche …").click();
    h.run_steps(3);
    h.get_by_label("Vorschläge suchen").click();
    warten_bis(&mut h, "3 Dokumente zum Thema Auto");
    h.get_by_label("Alle 3 ansehen …").click();
    h.run_steps(3);
    h.get_by_label("Keine").click();
    h.run_steps(2);
    h.get_by_label("0 übernehmen …");
    h.get_by_label("Alle auswählen").click();
    h.run_steps(2);
    h.get_by_label("3 übernehmen …").click();
    h.run_steps(3);
    h.get_by_label_contains("Trockenlauf");
    h.get_by_label("Zurück zu den Vorschlägen").click();
    h.run_steps(3);
    h.get_by_label("3 übernehmen …");

    // Protokoll wurde geschrieben
    assert!(daten.join("protokoll.txt").exists() || plattform::protokoll::datei().is_some_and(|p| p.exists()));
}

/// Alle Farben in beiden Darstellungen (Fehler in 0.7: endlose Rekursion
/// bei den Kasten-Farben in heller Darstellung).
#[test]
fn farben_hell_und_dunkel() {
    use std::sync::atomic::Ordering;
    for d in [false, true] {
        super::DUNKEL.store(d, Ordering::Relaxed);
        let farben = [super::orange(), super::rot(), super::gruen(), super::warn_flaeche(), super::info_flaeche()];
        assert!(farben.iter().all(|f| f.a() == 255));
    }
    super::DUNKEL.store(false, Ordering::Relaxed);
}
