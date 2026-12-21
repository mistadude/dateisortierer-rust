//! Startseite und laufende Vorgänge.

use super::*;

impl App {
    pub(super) fn ansicht_bereit(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) -> Aktion {
        let mut q_aktion = Aktion::Nichts;
        // Erinnerung an die Quarantäne (0.8)
        if let Some(rx) = &self.quarantaene_rx {
            if let Ok(info) = rx.try_recv() {
                self.quarantaene_info = info;
                self.quarantaene_rx = None;
            }
        }
        if let Some((dateien, bytes, alter)) = self.quarantaene_info {
            if dateien > 0 {
                let alt = alter.is_some_and(|t| t >= 30);
                egui::Frame::group(ui.style()).fill(if alt { warn_flaeche() } else { info_flaeche() }).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let seit = match alter {
                            Some(t) if t >= 2 => format!(", die ältesten seit {t} Tagen"),
                            Some(1) => ", die ältesten seit gestern".to_string(),
                            Some(_) => ", seit heute".to_string(),
                            None => String::new(),
                        };
                        ui.label(format!(
                            "In der Quarantäne {} {} ({}){seit}.",
                            if dateien == 1 { "liegt" } else { "liegen" },
                            if dateien == 1 {
                                "1 Datei".to_string()
                            } else {
                                format!("{} Dateien", format::zahl(dateien))
                            },
                            format::groesse(bytes),
                        ));
                        if ui.button("Quarantäne verwalten …").clicked() {
                            q_aktion = Aktion::QuarantaeneZeigen;
                        }
                        if ui.small_button("Ausblenden").clicked() {
                            self.quarantaene_info = None;
                        }
                    });
                    if alt {
                        ui.label(
                            RichText::new("Wenn nichts davon fehlt, kannst du sie leeren und den Platz freigeben.")
                                .small(),
                        );
                    }
                });
            }
        }
        if let Some((wann, quellen)) = self.unterbrochen.clone() {
            let mut fortsetzen = false;
            egui::Frame::group(ui.style()).fill(warn_flaeche()).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.label(RichText::new(format!("Die letzte Suche vom {wann} wurde nicht beendet.")).strong());
                ui.label("Bereits geprüfte Dateien sind gespeichert und müssen nicht erneut gelesen werden.");
                ui.horizontal(|ui| {
                    if ui.button("Fortsetzen").clicked() {
                        fortsetzen = true;
                    }
                    if ui.button("Hinweis ausblenden").clicked() {
                        self.unterbrochen = None;
                    }
                });
            });
            if fortsetzen {
                self.quellen = quellen.into_iter().filter(|p| p.is_dir()).collect();
                if self.quellen.is_empty() {
                    self.meldung = Some((
                        "Die Ordner der letzten Suche sind nicht erreichbar (USB-Festplatte angeschlossen?).".into(),
                        true,
                    ));
                } else {
                    self.suche_starten(ctx, false);
                    return Aktion::Nichts;
                }
            }
            ui.add_space(10.0);
        }
        let mut aktion = Aktion::Nichts;
        for (l, offen, zeit) in &self.offene_laeufe {
            let was = match l.art.as_str() {
                "quarantaene" => "Verschieben in die Quarantäne",
                "rueckgaengig" => "Zurückholen",
                _ => "Sortieren",
            };
            egui::Frame::group(ui.style()).fill(warn_flaeche()).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.label(
                    RichText::new(format!(
                        "{was} vom {zeit} wurde unterbrochen – {} Dateien sind noch offen.",
                        format::zahl(*offen)
                    ))
                    .strong(),
                );
                ui.label("Zum Beispiel, weil ein Laufwerk getrennt wurde. Nach dem Anschließen kann der Rest erledigt werden.");
                ui.horizontal(|ui| {
                    if ui.button("Fortsetzen …").clicked() {
                        aktion = Aktion::LaufFortsetzen(l.id);
                    }
                    if ui.button("Nicht fortsetzen").clicked() {
                        aktion = Aktion::LaufVerwerfen(l.id);
                    }
                });
            });
            ui.add_space(6.0);
        }
        ui.horizontal(|ui| {
            ui.heading("1. Ordner auswählen");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Einstellungen …").clicked() {
                    aktion = Aktion::EinstellungenZeigen;
                }
                if ui.button("Verlauf …").clicked() {
                    aktion = Aktion::VerlaufZeigen;
                }
                if ui.button("Quarantäne verwalten …").clicked() {
                    aktion = Aktion::QuarantaeneZeigen;
                }
            });
        });
        ui.label(
            "Wähle einen oder mehrere Ordner (auch ganze Laufwerke), die nach Duplikaten durchsucht werden sollen.",
        );
        ui.add_space(6.0);

        ui.horizontal(|ui| {
            if ui.button("Ordner hinzufügen …").clicked() {
                if let Some(liste) = rfd::FileDialog::new().set_title("Ordner zum Durchsuchen wählen").pick_folders() {
                    liste.into_iter().for_each(|p| self.quelle_hinzufuegen(p));
                }
            }
            ui.label("oder Pfad eingeben:");
            let te = ui.add(
                egui::TextEdit::singleline(&mut self.eingabe)
                    .desired_width(380.0)
                    .hint_text("z. B. D:\\Fotos oder /media/usb"),
            );
            let enter = te.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if (ui.button("Hinzufügen").clicked() || enter) && !self.eingabe.trim().is_empty() {
                let p = PathBuf::from(self.eingabe.trim());
                if p.is_dir() {
                    self.quelle_hinzufuegen(p);
                    self.eingabe.clear();
                    self.meldung = None;
                } else {
                    self.meldung = Some((format!("Ordner nicht gefunden: {}", p.display()), true));
                }
            }
        });

        ui.add_space(8.0);
        let mut entfernen = None;
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            if self.quellen.is_empty() {
                ui.label(RichText::new("Noch kein Ordner ausgewählt.").italics().color(Color32::GRAY));
            }
            for (i, q) in self.quellen.iter().enumerate() {
                ui.horizontal(|ui| {
                    if ui.small_button("Entfernen").on_hover_text("Aus der Liste entfernen").clicked() {
                        entfernen = Some(i);
                    }
                    ui.label(q.display().to_string());
                });
            }
        });
        if let Some(i) = entfernen {
            self.quellen.remove(i);
        }

        if !self.einst.ausschluesse.is_empty() {
            ui.label(
                RichText::new(format!(
                    "{} Ordner sind ausgeschlossen (siehe Einstellungen).",
                    self.einst.ausschluesse.len()
                ))
                .small()
                .color(Color32::GRAY),
            );
        }
        ui.add_space(8.0);
        ui.checkbox(&mut self.leere_einbeziehen, "Leere Dateien (0 Byte) ebenfalls als Duplikate zählen");
        ui.checkbox(&mut self.tiefenpruefung, "Tiefenprüfung: alle Dateien neu lesen (langsamer)").on_hover_text(
            "Normalerweise werden unveränderte Dateien aus früheren Suchen nicht erneut gelesen. Die Tiefenprüfung liest trotzdem alles neu – sinnvoll, wenn ein Programm Dateien verändert, ohne das Änderungsdatum anzupassen.",
        );
        ui.add_space(12.0);

        ui.heading("2. Durchsuchen");
        ui.label("System-, Programm- und Papierkorbordner werden automatisch übersprungen. Beim Suchen werden keine Dateien verändert.");
        ui.add_space(6.0);
        let bereit = !self.quellen.is_empty() && self.datenbank.is_some();
        ui.horizontal(|ui| {
            let knopf =
                egui::Button::new(RichText::new("Duplikate suchen").size(16.0)).min_size(egui::vec2(200.0, 34.0));
            if ui.add_enabled(bereit, knopf).clicked() {
                let tiefen = self.tiefenpruefung;
                self.suche_starten(ctx, tiefen);
            }
            let knopf =
                egui::Button::new(RichText::new("Dateien sortieren …").size(16.0)).min_size(egui::vec2(200.0, 34.0));
            if ui
                .add_enabled(bereit, knopf)
                .on_hover_text("Nach Typ und Datum sortieren, z. B. Sortiert\\Fotos\\2024\\03. Empfohlen: vorher Duplikate entfernen.")
                .clicked()
            {
                aktion = Aktion::SortierenZeigen;
            }
            let knopf =
                egui::Button::new(RichText::new("Themen mit KI …").size(16.0)).min_size(egui::vec2(160.0, 34.0));
            if ui
                .add_enabled(bereit, knopf)
                .on_hover_text("Screenshots, eigene Fotos, Rechnungen und Verträge erkennen – am besten nach dem Sortieren.")
                .clicked()
            {
                aktion = Aktion::KiZeigen(None);
            }
        });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Weitere Werkzeuge:").color(Color32::GRAY));
            if ui
                .add_enabled(bereit, egui::Button::new("Ähnliche Fotos und Serienbilder …"))
                .on_hover_text("Findet verkleinerte Kopien (z. B. per WhatsApp) und Serienbilder und schlägt vor, welches Bild bleibt.")
                .clicked()
            {
                aktion = Aktion::AehnlichStarten;
            }
            if ui
                .add_enabled(!self.quellen.is_empty(), egui::Button::new("Standort-Prüfung …"))
                .on_hover_text("Zeigt Fotos und Videos mit genauem Aufnahmeort und erstellt Kopien ohne Standort zum Weitergeben.")
                .clicked()
            {
                aktion = Aktion::StandortStarten;
            }
        });
        if !matches!(q_aktion, Aktion::Nichts) {
            return q_aktion;
        }
        aktion
    }

    pub(super) fn ansicht_vorgang(ui: &mut egui::Ui, v: &Vorgang, titel: &str, abbrechen_text: &str) {
        let restzeit = v.restzeit();
        ui.heading(titel);
        ui.add_space(8.0);
        match &v.letzter {
            None => {
                ui.spinner();
            }
            Some(f) => {
                ui.label(RichText::new(f.phase.text()).strong());
                if f.dateien_gesamt == 0 {
                    ui.label(format!(
                        "{} Dateien erfasst ({})",
                        format::zahl(f.dateien_erledigt),
                        format::groesse(f.bytes_erledigt)
                    ));
                    ui.add(egui::ProgressBar::new(0.0).animate(true));
                } else {
                    let anteil = if f.bytes_gesamt > 0 {
                        f.bytes_erledigt as f32 / f.bytes_gesamt as f32
                    } else {
                        f.dateien_erledigt as f32 / f.dateien_gesamt as f32
                    };
                    let mut text =
                        format!("{} von {} Dateien", format::zahl(f.dateien_erledigt), format::zahl(f.dateien_gesamt));
                    if f.bytes_gesamt > 0 {
                        text += &format!(
                            " – {} von {}",
                            format::groesse(f.bytes_erledigt),
                            format::groesse(f.bytes_gesamt)
                        );
                    }
                    ui.label(text);
                    ui.add(egui::ProgressBar::new(anteil.clamp(0.0, 1.0)).show_percentage());
                    if let Some(r) = restzeit {
                        ui.label(format!("Geschätzte Restzeit für diesen Schritt: {}", format::dauer(r)));
                    }
                }
                if let Some(p) = &f.aktuell {
                    ui.add(
                        egui::Label::new(RichText::new(p.display().to_string()).small().color(Color32::GRAY))
                            .truncate(),
                    );
                }
            }
        }
        ui.add_space(12.0);
        let schon = v.abbruch.load(Ordering::Relaxed);
        if ui.add_enabled(!schon, egui::Button::new("Abbrechen")).clicked() {
            v.abbruch.store(true, Ordering::Relaxed);
        }
        ui.label(RichText::new(abbrechen_text).small().color(Color32::GRAY));
        if schon {
            ui.label("Wird abgebrochen …");
        }
    }
}
