//! Sortier-Einstellungen.

use super::*;

impl App {
    pub(super) fn ansicht_sortieren(&mut self, ui: &mut egui::Ui) -> Aktion {
        let mut aktion = Aktion::Nichts;
        let mut geaendert = false;
        ui.horizontal(|ui| {
            ui.heading("Dateien sortieren");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Startseite").clicked() {
                    aktion = Aktion::Startseite;
                }
            });
        });
        ui.label("Dateien werden nach Typ und Datum einsortiert: <Ziel>\\Fotos\\2024\\03\\, <Ziel>\\Dokumente\\2023\\11\\ usw.");
        ui.label(RichText::new("Tipp: Vorher Duplikate suchen und in die Quarantäne verschieben – dann wird nichts doppelt einsortiert.").small().color(Color32::GRAY));
        ui.add_space(8.0);
        ui.label(RichText::new("Zu sortierende Ordner").strong());
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            if self.quellen.is_empty() {
                ui.label(
                    RichText::new("Kein Ordner gewählt – bitte auf der Startseite hinzufügen.")
                        .italics()
                        .color(orange()),
                );
            }
            for q in &self.quellen {
                ui.label(q.display().to_string());
            }
        });
        ui.add_space(8.0);
        ui.label(RichText::new("Ziel").strong());
        let mut je_quelle = matches!(self.einst.sortier_ziel, Ziel::JeQuelle(_));
        if ui
            .radio_value(
                &mut je_quelle,
                true,
                format!(
                    "Unterordner „{}“ im jeweiligen Ordner (gleiches Laufwerk, schnell)",
                    sortieren::STANDARD_ZIELNAME
                ),
            )
            .changed()
        {
            self.einst.sortier_ziel = Ziel::JeQuelle(sortieren::STANDARD_ZIELNAME.into());
            geaendert = true;
        }
        ui.horizontal(|ui| {
            let eigener =
                if let Ziel::Gemeinsam(p) = &self.einst.sortier_ziel { p.display().to_string() } else { String::new() };
            let text = if eigener.is_empty() {
                "Eigener Zielordner …".to_string()
            } else {
                format!("Eigener Zielordner: {eigener}")
            };
            if ui.radio(!je_quelle, text).clicked() || (!je_quelle && ui.button("Ändern …").clicked()) {
                if let Some(p) = rfd::FileDialog::new().set_title("Zielordner wählen").pick_folder() {
                    self.einst.sortier_ziel = Ziel::Gemeinsam(p);
                    geaendert = true;
                }
            }
        });
        ui.add_space(8.0);
        ui.label(RichText::new("Optionen").strong());
        geaendert |= ui
            .checkbox(
                &mut self.einst.sort_aufnahmedatum,
                "Datum aus den Dateiinformationen: Fotos und Videos nach Aufnahmedatum, Dokumente nach Erstelldatum",
            )
            .on_hover_text("Liest EXIF (auch HEIC/RAW), Video-Metadaten (MP4/MOV) und PDF/Word/ODT-Eigenschaften. Fehlt die Angabe oder ist die Kamerauhr offensichtlich falsch, gilt das Änderungsdatum der Datei.")
            .changed();
        geaendert |= ui
            .checkbox(&mut self.einst.sort_musik, "Musik nach Interpret und Album (aus den Musik-Tags)")
            .on_hover_text("Musik\\Interpret\\Album. Ohne Tags bleibt es bei Musik\\Jahr.")
            .changed();
        geaendert |= ui
            .checkbox(
                &mut self.einst.sort_kopieren,
                "Kopieren statt Verschieben (Originale bleiben, braucht mehr Platz)",
            )
            .changed();
        ui.add_enabled_ui(!self.einst.sort_kopieren, |ui| {
            geaendert |= ui
                .checkbox(
                    &mut self.einst.sort_leere_ordner,
                    "Danach leere Ordner entfernen (auch solche mit nur Thumbs.db/desktop.ini)",
                )
                .changed();
        });
        if geaendert {
            self.einstellungen_speichern();
        }
        ui.add_space(12.0);
        let knopf = egui::Button::new(RichText::new("Vorschau erstellen").size(16.0)).min_size(egui::vec2(200.0, 34.0));
        if ui
            .add_enabled(!self.quellen.is_empty(), knopf)
            .on_hover_text("Zeigt zuerst genau, was wohin kommt. Verschoben wird erst nach Bestätigung.")
            .clicked()
        {
            aktion = Aktion::SortierPlanStarten;
        }
        aktion
    }
}
