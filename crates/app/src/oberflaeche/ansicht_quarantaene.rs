//! Quarantäne verwalten und Verlauf.

use super::*;

impl App {
    pub(super) fn ansicht_quarantaene(
        liste: &[QuarantaeneOrdner],
        loeschen: &mut Option<usize>,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
    ) -> Aktion {
        let mut aktion = Aktion::Nichts;
        ui.horizontal(|ui| {
            ui.heading("Quarantäne");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Startseite").clicked() {
                    aktion = Aktion::Startseite;
                }
                if ui
                    .button("Weiteren Ordner durchsuchen …")
                    .on_hover_text("z. B. eine externe Festplatte, auf der eine Quarantäne liegt")
                    .clicked()
                {
                    aktion = Aktion::QuarantaeneOrtHinzufuegen;
                }
            });
        });
        ui.label("Aussortierte Duplikate. Jede Quarantäne führt ein eigenes Protokoll auf der Festplatte – Zurückholen funktioniert deshalb auch an einem anderen Computer.");
        ui.separator();
        if liste.is_empty() {
            ui.label(RichText::new("Keine Quarantäne gefunden (gesucht in den gewählten Ordnern, bekannten Orten und auf allen angeschlossenen Laufwerken).").italics().color(Color32::GRAY));
        }
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for (i, q) in liste.iter().enumerate() {
                egui::Frame::group(ui.style()).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.label(
                        RichText::new(format!(
                            "{} – {} Dateien ({})",
                            if q.zeitpunkt.is_empty() { "unbekannter Zeitpunkt" } else { &q.zeitpunkt },
                            format::zahl(q.dateien.len() as u64),
                            format::groesse(q.bytes)
                        ))
                        .strong(),
                    );
                    ui.label(RichText::new(q.pfad.display().to_string()).small().color(Color32::GRAY));
                    ui.horizontal(|ui| {
                        if ui.button("Zurückholen …").clicked() {
                            aktion = Aktion::Zurueckholen(vec![q.pfad.clone()]);
                        }
                        if ui.button(RichText::new("Endgültig löschen …").color(rot())).clicked() {
                            *loeschen = Some(i);
                        }
                    });
                });
            }
        });
        if let Some(i) = *loeschen {
            let Some(q) = liste.get(i) else {
                *loeschen = None;
                return aktion;
            };
            let antwort = egui::Modal::new(egui::Id::unique("leeren")).show(ctx, |ui| {
                ui.set_width(440.0);
                ui.heading(RichText::new("Endgültig löschen?").color(rot()));
                ui.label(format!(
                    "{} Dateien ({}) in {} werden ENDGÜLTIG gelöscht.",
                    format::zahl(q.dateien.len() as u64),
                    format::groesse(q.bytes),
                    q.pfad.display()
                ));
                ui.label("Das kann nicht rückgängig gemacht werden. Die behaltenen Exemplare bleiben unangetastet.");
                ui.add_space(8.0);
                let mut r = None;
                ui.horizontal(|ui| {
                    if ui.button("Abbrechen").clicked() {
                        r = Some(false);
                    }
                    if ui.button(RichText::new("Endgültig löschen").color(rot()).strong()).clicked() {
                        r = Some(true);
                    }
                });
                r
            });
            match antwort.inner {
                Some(true) => {
                    *loeschen = None;
                    aktion = Aktion::Leeren(i);
                }
                Some(false) => *loeschen = None,
                None if antwort.should_close() => *loeschen = None,
                None => {}
            }
        }
        aktion
    }

    pub(super) fn ansicht_verlauf(liste: &[(LaufEintrag, String)], ui: &mut egui::Ui) -> Aktion {
        let mut aktion = Aktion::Nichts;
        ui.horizontal(|ui| {
            ui.heading("Verlauf: Sortierungen");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Startseite").clicked() {
                    aktion = Aktion::Startseite;
                }
            });
        });
        ui.label(
            "Frühere Sortierungen können hier rückgängig gemacht werden (Quarantäne: über „Quarantäne verwalten“).",
        );
        ui.separator();
        if liste.is_empty() {
            ui.label(RichText::new("Noch keine Sortierung.").italics().color(Color32::GRAY));
        }
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for (l, zeit) in liste {
                egui::Frame::group(ui.style()).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "{zeit} – {} Dateien ({})",
                                format::zahl(l.anzahl),
                                format::groesse(l.bytes)
                            ))
                            .strong(),
                        );
                        if l.fehler > 0 {
                            ui.label(RichText::new(format!("{} Fehler", l.fehler)).color(orange()));
                        }
                        if ui.button("Rückgängig machen …").clicked() {
                            aktion = Aktion::Rueckgaengig(l.id);
                        }
                    });
                });
            }
        });
        aktion
    }
}
