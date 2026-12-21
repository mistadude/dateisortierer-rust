//! Einstellungen.

use super::*;

impl App {
    pub(super) fn ansicht_einstellungen(
        &mut self,
        umzug: &mut Option<DbOrt>,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
    ) -> Aktion {
        let mut aktion = Aktion::Nichts;
        ui.horizontal(|ui| {
            ui.heading("Einstellungen");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Startseite").clicked() {
                    aktion = Aktion::Startseite;
                }
            });
        });
        ui.separator();

        ui.label(RichText::new("Speicherort der Datenbank").strong());
        ui.label(RichText::new("Die Datenbank ist das Gedächtnis des Programms: Suchergebnisse, erkannte Laufwerke und das Protokoll aller Verschiebungen. Sie enthält keine Dateiinhalte.").small().color(Color32::GRAY));
        for (ort, text) in [
            (DbOrt::System, "Auf diesem Computer (Benutzerprofil) – Standard"),
            (
                DbOrt::Programmordner,
                "Im Programmordner neben Dateisortierer – zum Mitnehmen, z. B. auf einem USB-Stick",
            ),
        ] {
            let pfad = speicherort::pfad_fuer(ort).map(|p| p.display().to_string()).unwrap_or_default();
            ui.horizontal(|ui| {
                if ui.radio(self.db_ort == ort, text).clicked() && self.db_ort != ort {
                    *umzug = Some(ort);
                }
            });
            ui.label(RichText::new(format!("      {pfad}")).small().color(Color32::GRAY));
        }
        ui.add_space(12.0);

        ui.label(RichText::new("Ort der Quarantäne").strong());
        let mut eigener = matches!(self.einst.quarantaene_ort, QuarantaeneOrt::Eigener(_));
        if ui
            .radio_value(&mut eigener, false, "Im durchsuchten Ordner (Standard), z. B. E:\\Fotos\\_Quarantaene")
            .changed()
        {
            self.einst.quarantaene_ort = QuarantaeneOrt::Quellordner;
            self.einstellungen_speichern();
        }
        ui.horizontal(|ui| {
            let text = match &self.einst.quarantaene_ort {
                QuarantaeneOrt::Eigener(p) => format!("Eigener Ordner: {}", p.display()),
                QuarantaeneOrt::Quellordner => "Eigener Ordner …".into(),
            };
            if ui.radio(eigener, text).clicked() || (eigener && ui.button("Ändern …").clicked()) {
                if let Some(p) = rfd::FileDialog::new().set_title("Ordner für die Quarantäne wählen").pick_folder() {
                    self.einst.quarantaene_ort = QuarantaeneOrt::Eigener(p);
                    self.einstellungen_speichern();
                }
            }
        });
        ui.label(RichText::new("Liegt der eigene Ordner auf einem anderen Laufwerk, wird kopiert und geprüft statt umbenannt – langsamer und braucht Platz.").small().color(Color32::GRAY));
        ui.add_space(12.0);

        let mut geaendert = false;
        for (titel, erklaerung, liste) in [
            (
                "Ausgeschlossene Ordner",
                "Werden beim Durchsuchen und Sortieren übersprungen (System-, Programm- und Papierkorbordner sind immer ausgeschlossen).",
                &mut self.einst.ausschluesse,
            ),
            (
                "Bevorzugte Ordner",
                "Liegt ein Duplikat in einem dieser Ordner, wird es bevorzugt behalten – z. B. dein Haupt-Fotoordner.",
                &mut self.einst.bevorzugt,
            ),
        ] {
            ui.label(RichText::new(titel).strong());
            ui.label(RichText::new(erklaerung).small().color(Color32::GRAY));
            let mut weg = None;
            for (i, p) in liste.iter().enumerate() {
                ui.horizontal(|ui| {
                    if ui.small_button("Entfernen").clicked() {
                        weg = Some(i);
                    }
                    ui.label(p.display().to_string());
                });
            }
            if let Some(i) = weg {
                liste.remove(i);
                geaendert = true;
            }
            if ui.button("Ordner hinzufügen …").clicked() {
                if let Some(p) = rfd::FileDialog::new().set_title(titel).pick_folder() {
                    if !liste.contains(&p) {
                        liste.push(p);
                        geaendert = true;
                    }
                }
            }
            ui.add_space(10.0);
        }
        if geaendert {
            self.einstellungen_speichern();
        }

        ui.label(RichText::new("Darstellung").strong());
        ui.horizontal(|ui| {
            for (wert, text) in [("hell", "Hell"), ("dunkel", "Dunkel"), ("system", "Wie das System")] {
                if ui.radio(self.einst.darstellung == wert, text).clicked() {
                    aktion = Aktion::Darstellung(wert);
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label("Schriftgröße:");
            let mut z = self.einst.zoom * 100.0;
            let r = ui.add(egui::Slider::new(&mut z, 70.0..=250.0).step_by(10.0).suffix(" %"));
            if r.drag_stopped() || (r.changed() && !r.dragged()) {
                aktion = Aktion::Schriftgroesse(z / 100.0);
            }
            if ui.button("Zurücksetzen").clicked() {
                aktion = Aktion::Schriftgroesse(1.0);
            }
        });
        ui.label(
            RichText::new("Auch mit der Tastatur: Strg und + / Strg und - / Strg und 0. Bedienung ohne Maus: Tab wechselt zwischen den Schaltflächen, Leertaste oder Eingabetaste löst sie aus.")
                .small()
                .color(Color32::GRAY),
        );
        ui.add_space(10.0);

        ui.label(RichText::new("Protokoll und Datenbank").strong());
        ui.label(
            RichText::new("Das Protokoll hält Fehler und wichtige Schritte fest – hilfreich, wenn etwas nicht klappt. Die Datenbank wird täglich automatisch gesichert (die letzten 3 Sicherungen).")
                .small()
                .color(Color32::GRAY),
        );
        ui.horizontal_wrapped(|ui| {
            if ui.button("Protokoll öffnen").clicked() {
                aktion = Aktion::ProtokollOeffnen;
            }
            if ui.button("Datenordner öffnen").clicked() {
                aktion = Aktion::DatenordnerOeffnen;
            }
            if ui
                .button("Datenbank verkleinern")
                .on_hover_text("Gibt freien Platz in der Datenbankdatei zurück.")
                .clicked()
            {
                aktion = Aktion::DbVerkleinern;
            }
        });
        if let Some(db) = &self.datenbank {
            let liste = datenbank::sicherungen(db);
            if !liste.is_empty() {
                ui.collapsing("Sicherung zurückholen …", |ui| {
                    ui.label(
                        RichText::new("Ersetzt die Datenbank durch eine Sicherung. Deine Dateien bleiben unverändert; Suchergebnisse und Verlauf seit der Sicherung gehen verloren.")
                            .small()
                            .color(orange()),
                    );
                    for (p, t, g) in liste {
                        ui.horizontal(|ui| {
                            ui.label(format!("{} ({})", format::zeitpunkt(Some(t)), format::groesse(g)));
                            if ui.small_button("Zurückholen").clicked() {
                                aktion = Aktion::DbZurueckholen(p.clone());
                            }
                        });
                    }
                });
            }
        }
        ui.add_space(10.0);

        ui.label(RichText::new("KI (Themen mit KI)").strong());
        self.ki_status(ui);
        if ui
            .button("Gespeicherte KI-Ergebnisse und gelernte Beispiele vergessen")
            .on_hover_text("Beim nächsten Mal werden alle Dateien neu geprüft und die Rückfrage beginnt von vorn.")
            .clicked()
        {
            aktion = Aktion::KiVergessen;
        }
        ui.add_space(10.0);

        if let Some(ort) = *umzug {
            let antwort = egui::Modal::new(egui::Id::unique("umzug")).show(ctx, |ui| {
                ui.set_width(460.0);
                ui.heading("Speicherort der Datenbank ändern");
                ui.label("Sollen die bisherigen Daten (gespeicherte Suchergebnisse, Verlauf, Protokoll) mitgenommen werden?");
                ui.label(RichText::new("Empfohlen: Mitnehmen. Ohne Mitnehmen beginnt das Programm am neuen Ort ohne Gedächtnis; Quarantänen bleiben über ihr eigenes Protokoll erreichbar.").small().color(Color32::GRAY));
                ui.add_space(8.0);
                let mut r = None;
                ui.horizontal(|ui| {
                    if ui.button(RichText::new("Mitnehmen").strong()).clicked() {
                        r = Some(Some(true));
                    }
                    if ui.button("Neu beginnen").clicked() {
                        r = Some(Some(false));
                    }
                    if ui.button("Abbrechen").clicked() {
                        r = Some(None);
                    }
                });
                r
            });
            match antwort.inner {
                Some(Some(m)) => {
                    *umzug = None;
                    aktion = Aktion::DbUmziehen(ort, m);
                }
                Some(None) => *umzug = None,
                None if antwort.should_close() => *umzug = None,
                None => {}
            }
        }
        aktion
    }
}
