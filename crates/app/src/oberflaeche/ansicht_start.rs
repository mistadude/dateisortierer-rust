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
        ui.heading("1. Ordner auswählen");
        ui.add_space(4.0);
        let flaeche = egui::Frame::new().fill(ui.visuals().extreme_bg_color).inner_margin(14.0).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                if ui.button("Ordner hinzufügen …").clicked() {
                    if let Some(liste) = rfd::FileDialog::new().set_title("Ordner wählen").pick_folders() {
                        liste.into_iter().for_each(|p| self.quelle_hinzufuegen(p));
                    }
                }
                ui.label(RichText::new("oder Ordner bzw. ganze Laufwerke hierher ziehen").color(hinweis()));
            });
            ui.horizontal(|ui| {
                ui.label("Pfad:");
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
        });
        // gestrichelter Rahmen: Ablagefläche
        let r = flaeche.response.rect;
        let zieht = ui.input(|i| !i.raw.hovered_files.is_empty());
        let strich = egui::Stroke::new(if zieht { 3.0 } else { 1.5 }, if zieht { blau() } else { hinweis() });
        let ecken = [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom(), r.left_top()];
        ui.painter().extend(egui::Shape::dashed_line(&ecken, strich, 6.0, 4.0));
        ui.add_space(6.0);

        let mut entfernen = None;
        if self.quellen.is_empty() {
            ui.label(RichText::new("Noch kein Ordner ausgewählt.").italics().color(hinweis()));
        }
        for (i, q) in self.quellen.iter().enumerate() {
            ui.horizontal(|ui| {
                if ui.small_button("Entfernen").on_hover_text("Aus der Liste entfernen").clicked() {
                    entfernen = Some(i);
                }
                ui.label(q.display().to_string());
            });
        }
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
                .color(hinweis()),
            );
        }
        ui.add_space(10.0);

        ui.heading("2. Was möchtest du tun?");
        ui.add_space(4.0);
        let bereit = !self.quellen.is_empty() && self.datenbank.is_some();
        let karte = |ui: &mut egui::Ui, titel: &str, satz: &str, knoepfe: &mut dyn FnMut(&mut egui::Ui)| {
            egui::Frame::group(ui.style()).fill(ui.visuals().extreme_bg_color).inner_margin(12.0).show(ui, |ui| {
              ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_width(ui.available_width());
                ui.set_min_height(150.0);
                ui.label(RichText::new(titel).size(17.0).strong());
                ui.label(RichText::new(satz).color(hinweis()));
                ui.add_space(8.0);
                ui.with_layout(egui::Layout::top_down_justified(egui::Align::Center), |ui| knoepfe(ui));
              });
            });
        };
        let mut suchen = false;
        let mut sortieren = false;
        let mut themen = false;
        let mut vorschlaege = false;
        ui.columns(3, |s| {
            karte(&mut s[0], "Duplikate finden", "Sucht Dateien mit genau gleichem Inhalt.", &mut |ui| {
                suchen |= hauptknopf(ui, bereit, "Duplikate suchen").clicked();
            });
            karte(&mut s[1], "Nach Datum sortieren", "Ordnet nach Art und Datum, z. B. Fotos\\2024\\03.", &mut |ui| {
                sortieren |= ui.add_enabled(bereit, egui::Button::new("Sortieren …")).clicked();
            });
            karte(&mut s[2], "Themen mit KI", "Erkennt Inhalte und macht Vorschläge, ganz ohne Internet.", &mut |ui| {
                themen |= ui.add_enabled(bereit, egui::Button::new("Themen wählen …")).clicked();
                vorschlaege |= ui.add_enabled(bereit, egui::Button::new("Vorschläge und Suche …")).clicked();
            });
        });
        if suchen {
            let tiefen = self.tiefenpruefung;
            self.suche_starten(ctx, tiefen);
        }
        if sortieren {
            aktion = Aktion::SortierenZeigen;
        }
        if themen {
            aktion = Aktion::KiZeigen(None);
        }
        if vorschlaege {
            aktion = Aktion::VorschlaegeZeigen;
        }
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Weitere Werkzeuge:").color(hinweis()));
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
        ui.collapsing("Optionen für die Duplikatsuche", |ui| {
            ui.checkbox(&mut self.leere_einbeziehen, "Leere Dateien (0 Byte) ebenfalls als Duplikate zählen");
            ui.checkbox(&mut self.tiefenpruefung, "Tiefenprüfung: alle Dateien neu lesen (langsamer)").on_hover_text(
                "Normalerweise werden unveränderte Dateien aus früheren Suchen nicht erneut gelesen. Die Tiefenprüfung liest trotzdem alles neu – sinnvoll, wenn ein Programm Dateien verändert, ohne das Änderungsdatum anzupassen.",
            );
        });
        ui.label(
            RichText::new("Verschoben wird erst nach deiner Bestätigung. System-, Programm- und Papierkorbordner werden übersprungen.")
                .small()
                .color(hinweis()),
        );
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
                        egui::Label::new(RichText::new(p.display().to_string()).small().color(hinweis()))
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
        ui.label(RichText::new(abbrechen_text).small().color(hinweis()));
        if schon {
            ui.label("Wird abgebrochen …");
        }
    }
}
