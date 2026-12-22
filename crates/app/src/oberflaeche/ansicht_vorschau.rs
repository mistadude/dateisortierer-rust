//! Vorschau (Trockenlauf) und Bericht.

use super::*;

impl App {
    pub(super) fn ansicht_vorschau(
        plan: &mut Plan,
        bestaetigen: &mut bool,
        zurueck: &Zurueck,
        quarantaene_ort: &QuarantaeneOrt,
        filter: &mut VorschauFilter,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
    ) -> Aktion {
        filter.pruefen(plan);
        let mut aktion = Aktion::Nichts;
        let (titel, verb, bewegung) = match plan.art {
            LaufArt::Quarantaene => (
                "Vorschau: Duplikate in die Quarantäne verschieben",
                "Jetzt verschieben",
                "in die Quarantäne verschoben",
            ),
            LaufArt::Rueckgaengig => {
                ("Vorschau: Dateien zurückholen", "Jetzt zurückholen", "an ihren Ursprungsort zurückgeholt")
            }
            LaufArt::Sortieren => ("Vorschau: Dateien sortieren", "Jetzt sortieren", "einsortiert"),
            LaufArt::Themen => (
                "Vorschau: Themen-Sortierung mit KI (Vorschläge)",
                "Vorschläge übernehmen",
                "in die Themenordner verschoben",
            ),
        };
        ui.heading(titel);
        ui.label(RichText::new("Trockenlauf – es wurde noch nichts verändert.").strong().color(gruen()));
        ui.add_space(6.0);
        egui::Grid::new("plan").num_columns(2).spacing([24.0, 4.0]).show(ui, |ui| {
            ui.label("Dateien:");
            ui.label(RichText::new(format::zahl(plan.aktionen.len() as u64)).strong());
            ui.end_row();
            ui.label("Datenmenge:");
            ui.label(format::groesse(plan.bytes()));
            ui.end_row();
            ui.label("Nicht bearbeitet:");
            ui.label(RichText::new(format::zahl(plan.hinweise.len() as u64)).color(if plan.hinweise.is_empty() {
                hinweis()
            } else {
                orange()
            }));
            ui.end_row();
            if plan.art == LaufArt::Themen {
                let mut je: std::collections::BTreeMap<String, u64> = Default::default();
                for a in &plan.aktionen {
                    let t = plan
                        .zielordner
                        .iter()
                        .find(|z| a.ziel.starts_with(z))
                        .and_then(|z| z.file_name())
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    *je.entry(t).or_default() += 1;
                }
                ui.label("Themen:");
                ui.label(je.iter().map(|(k, n)| format!("{k}: {}", format::zahl(*n))).collect::<Vec<_>>().join(" · "));
                ui.end_row();
            }
            if plan.art == LaufArt::Sortieren {
                let mut je: std::collections::BTreeMap<&str, u64> = Default::default();
                for a in &plan.aktionen {
                    *je.entry(sortieren::kategorie(&a.quelle)).or_default() += 1;
                }
                ui.label("Kategorien:");
                ui.label(je.iter().map(|(k, n)| format!("{k}: {}", format::zahl(*n))).collect::<Vec<_>>().join(" · "));
                ui.end_row();
            }
        });
        for o in &plan.zielordner {
            let art = match plan.art {
                LaufArt::Sortieren => "Ziel",
                LaufArt::Themen => "Themenordner",
                _ => "Quarantäne-Ordner",
            };
            ui.label(RichText::new(format!("{art}: {}", o.display())).small().color(hinweis()));
        }
        if plan.art == LaufArt::Quarantaene {
            let ort = match quarantaene_ort {
                QuarantaeneOrt::Quellordner => "im durchsuchten Ordner (Standard)".to_string(),
                QuarantaeneOrt::Eigener(p) => format!("eigener Ordner {}", p.display()),
            };
            ui.label(
                RichText::new(format!(
                    "Quarantäne-Ort: {ort} – änderbar unter Einstellungen. Die Dateien werden nur verschoben, nicht gelöscht, und lassen sich jederzeit zurückholen."
                ))
                .small()
                .color(hinweis()),
            );
        }
        if !plan.warnungen.is_empty() {
            egui::Frame::group(ui.style()).fill(warn_flaeche()).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                for w in &plan.warnungen {
                    ui.label(RichText::new(w).color(orange()));
                }
            });
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let zurueck_text = match zurueck {
                Zurueck::Ergebnis(_) => "Zurück zur Auswahl",
                Zurueck::Sortieren => "Zurück zu den Sortier-Einstellungen",
                Zurueck::Ki => "Zurück",
                Zurueck::Vorschlaege(_) => "Zurück zu den Vorschlägen",
                _ => "Zurück",
            };
            if ui.button(zurueck_text).clicked() {
                aktion = Aktion::Zurueck;
            }
            if hauptknopf(ui, !plan.aktionen.is_empty(), verb).clicked() {
                *bestaetigen = true;
            }
        });
        ui.separator();
        if !plan.hinweise.is_empty() {
            egui::CollapsingHeader::new(format!("Nicht bearbeitete Dateien ({})", plan.hinweise.len())).show(
                ui,
                |ui| {
                    fehlerliste(ui, &plan.hinweise, "");
                },
            );
        }
        if plan.art == LaufArt::Themen {
            ui.label(
                RichText::new("Die KI macht Vorschläge. Falsch eingeordnete Dateien mit „Weglassen“ aus der Liste nehmen – sie bleiben dann liegen.")
                    .small()
                    .color(hinweis()),
            );
        }
        // Suche, Filter, Ansicht (0.8)
        ui.horizontal_wrapped(|ui| {
            ui.label("Suche:");
            if ui
                .add(
                    egui::TextEdit::singleline(&mut filter.suche)
                        .hint_text("Teil eines Namens oder Pfads")
                        .desired_width(220.0),
                )
                .changed()
            {
                filter.neu_berechnen(plan);
            }
            if filter.bereiche.len() > 1 {
                let aktuell = filter.bereich.clone().unwrap_or_else(|| "Alle".into());
                egui::ComboBox::from_id_salt("bereich").selected_text(aktuell).show_ui(ui, |ui| {
                    if ui.selectable_label(filter.bereich.is_none(), "Alle").clicked() {
                        filter.bereich = None;
                        filter.neu_berechnen(plan);
                    }
                    for (b, n) in filter.bereiche.clone() {
                        if ui
                            .selectable_label(
                                filter.bereich.as_deref() == Some(b.as_str()),
                                format!("{b} ({})", format::zahl(n)),
                            )
                            .clicked()
                        {
                            filter.bereich = Some(b);
                            filter.neu_berechnen(plan);
                        }
                    }
                });
            }
            ui.separator();
            ui.selectable_value(&mut filter.ordneransicht, false, "Liste");
            ui.selectable_value(&mut filter.ordneransicht, true, "Ordner")
                .on_hover_text("So sehen die Zielordner danach aus");
            if filter.sichtbar.len() != plan.aktionen.len() {
                ui.label(
                    RichText::new(format!(
                        "{} von {} angezeigt",
                        format::zahl(filter.sichtbar.len() as u64),
                        format::zahl(plan.aktionen.len() as u64)
                    ))
                    .color(hinweis()),
                );
            }
        });
        let themen = plan.art == LaufArt::Themen;
        let mut weglassen: Option<usize> = None;
        if filter.ordneransicht {
            egui::ScrollArea::both().auto_shrink([false, false]).show(ui, |ui| {
                for (ordner, (anzahl, bytes, liste)) in filter.ordner(plan) {
                    egui::CollapsingHeader::new(format!(
                        "{}  –  {} Dateien, {}",
                        ordner.display(),
                        format::zahl(anzahl),
                        format::groesse(bytes)
                    ))
                    .id_salt(&ordner)
                    .show(ui, |ui| {
                        for &i in liste.iter().take(500) {
                            let a = &plan.aktionen[i];
                            ui.horizontal(|ui| {
                                if themen && ui.small_button("Weglassen").clicked() {
                                    weglassen = Some(i);
                                }
                                ui.label(
                                    a.ziel.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                                );
                                ui.label(
                                    RichText::new(format!("von {}", a.quelle.display())).small().color(hinweis()),
                                );
                            });
                        }
                        if liste.len() > 500 {
                            ui.label(format!("… und {} weitere", liste.len() - 500));
                        }
                    });
                }
            });
        } else {
            let zeilenhoehe = ui.text_style_height(&egui::TextStyle::Body) + 6.0;
            let sichtbar = &filter.sichtbar;
            egui::ScrollArea::both().auto_shrink([false, false]).show_rows(
                ui,
                zeilenhoehe,
                sichtbar.len(),
                |ui, bereich| {
                    for &i in &sichtbar[bereich] {
                        let a = &plan.aktionen[i];
                        ui.horizontal(|ui| {
                            if themen && ui.small_button("Weglassen").clicked() {
                                weglassen = Some(i);
                            }
                            ui.label(a.quelle.display().to_string());
                            ui.label(RichText::new("nach").strong());
                            ui.label(RichText::new(a.ziel.display().to_string()).color(hinweis()));
                        });
                    }
                },
            );
        }

        if let Some(i) = weglassen {
            let a = plan.aktionen.remove(i);
            plan.hinweise.push(Fehler { pfad: a.quelle, meldung: format!("{WEGGELASSEN} – bleibt liegen") });
            filter.neu_berechnen(plan);
        }

        if *bestaetigen {
            let antwort = egui::Modal::new(egui::Id::unique("bestaetigen")).show(ctx, |ui| {
                ui.set_width(420.0);
                ui.heading("Bitte bestätigen");
                ui.label(format!(
                    "{} Dateien ({}) werden {bewegung}.",
                    format::zahl(plan.aktionen.len() as u64),
                    format::groesse(plan.bytes()),
                ));
                ui.label("Jeder Schritt wird protokolliert. Vorhandene Dateien werden nie überschrieben.");
                ui.add_space(8.0);
                let mut r = None;
                ui.horizontal(|ui| {
                    if ui.button(RichText::new(verb).strong()).clicked() {
                        r = Some(true);
                    }
                    if ui.button("Abbrechen").clicked() {
                        r = Some(false);
                    }
                });
                r
            });
            match antwort.inner {
                Some(true) => {
                    *bestaetigen = false;
                    aktion = Aktion::Ausfuehren;
                }
                Some(false) => *bestaetigen = false,
                None if antwort.should_close() => *bestaetigen = false,
                None => {}
            }
        }
        aktion
    }

    pub(super) fn ansicht_bericht(b: &LaufBericht, art: LaufArt, vorschlaege: bool, ui: &mut egui::Ui) -> Aktion {
        let mut aktion = Aktion::Nichts;
        let titel = match art {
            LaufArt::Quarantaene => "In die Quarantäne verschoben",
            LaufArt::Rueckgaengig => "Zurückgeholt",
            LaufArt::Sortieren => "Sortiert",
            LaufArt::Themen => "Nach Themen sortiert",
        };
        ui.heading(titel);
        ui.add_space(6.0);
        egui::Grid::new("bericht").num_columns(2).spacing([24.0, 4.0]).show(ui, |ui| {
            ui.label("Erfolgreich:");
            ui.label(
                RichText::new(format!("{} Dateien ({})", format::zahl(b.erfolgreich), format::groesse(b.bytes)))
                    .strong()
                    .color(gruen()),
            );
            ui.end_row();
            ui.label("Fehler:");
            ui.label(RichText::new(format::zahl(b.fehler.len() as u64)).color(if b.fehler.is_empty() {
                hinweis()
            } else {
                orange()
            }));
            ui.end_row();
            if b.nicht_ausgefuehrt > 0 {
                ui.label("Wegen Abbruch nicht ausgeführt:");
                ui.label(format::zahl(b.nicht_ausgefuehrt));
                ui.end_row();
            }
            if matches!(art, LaufArt::Sortieren | LaufArt::Themen) {
                ui.label("Entfernte leere Ordner:");
                ui.label(format::zahl(b.ordner_entfernt));
                ui.end_row();
            }
            ui.label("Dauer:");
            ui.label(format::dauer(b.dauer));
            ui.end_row();
        });
        for z in &b.zielordner {
            ui.label(RichText::new(z.display().to_string()).small().color(hinweis()));
        }
        if let Some(p) = &b.laufwerk_getrennt {
            ui.label(
                RichText::new(format!(
                    "Angehalten: {} ist nicht mehr erreichbar (Laufwerk getrennt?). Nach dem Anschließen auf der Startseite „Fortsetzen“.",
                    p.display()
                ))
                .color(orange()),
            );
        }
        ui.add_space(8.0);
        // Nach dem normalen Sortieren: Rückfrage KI [F24]
        if art == LaufArt::Sortieren && b.erfolgreich > 0 && b.laufwerk_getrennt.is_none() {
            egui::Frame::group(ui.style()).fill(info_flaeche()).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.label(RichText::new("Sollen die sortierten Dateien zusätzlich mit der KI nach Themen geordnet werden?").strong());
                ui.label("Erkannt werden Screenshots, eigene Fotos, Rechnungen und Verträge (deutsch und englisch). Unklare Dateien bleiben, wo sie sind. Vor dem Verschieben gibt es eine Vorschau.");
                ui.horizontal(|ui| {
                    if hauptknopf(ui, true, "Ja, mit KI nach Themen sortieren …").clicked() {
                        aktion = Aktion::KiZeigen(Some(b.zielordner.clone()));
                    }
                    ui.label(RichText::new("Sonst einfach mit den Knöpfen unten weitermachen.").small().color(hinweis()));
                });
            });
            ui.add_space(8.0);
        }
        ui.horizontal(|ui| {
            if b.erfolgreich > 0 && art != LaufArt::Rueckgaengig && ui.button("Rückgängig machen …").clicked() {
                aktion = match art {
                    LaufArt::Quarantaene => Aktion::Zurueckholen(b.zielordner.clone()),
                    _ => Aktion::Rueckgaengig(b.lauf_id),
                };
            }
            if art == LaufArt::Quarantaene && ui.button(RichText::new("Weiter: Dateien sortieren …").strong()).clicked()
            {
                aktion = Aktion::SortierenZeigen;
            }
            if ui.button("Quarantäne verwalten …").clicked() {
                aktion = Aktion::QuarantaeneZeigen;
            }
            if vorschlaege && ui.button("Zurück zu den Vorschlägen").clicked() {
                aktion = Aktion::VorschlaegeWeiter;
            }
            if !vorschlaege && ui.button("Erneut suchen").clicked() {
                aktion = Aktion::NeueSuche;
            }
        });
        ui.separator();
        fehlerliste(ui, &b.fehler, "");
        aktion
    }
}

/// Suche, Filter und Ansicht der Vorschau (0.8).
#[derive(Default)]
pub(super) struct VorschauFilter {
    /// Kennung des Plans, für den die Werte gelten
    plan: (usize, usize),
    pub suche: String,
    /// gewählter Bereich (Kategorie bzw. Thema), None = alle
    pub bereich: Option<String>,
    /// verfügbare Bereiche mit Anzahl
    pub bereiche: Vec<(String, u64)>,
    pub ordneransicht: bool,
    /// Indizes der angezeigten Aktionen
    pub sichtbar: Vec<usize>,
}

impl VorschauFilter {
    /// Bereich einer Aktion: Thema (KI), Kategorie (Sortieren) bzw. Ordner.
    fn bereich_von(plan: &Plan, a: &aktionen::GeplanteAktion) -> String {
        let z = plan.zielordner.iter().find(|z| a.ziel.starts_with(z));
        match (plan.art, z) {
            (LaufArt::Themen, Some(z)) => z.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            (LaufArt::Sortieren, Some(z)) => a
                .ziel
                .strip_prefix(z)
                .ok()
                .and_then(|r| r.components().next())
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .unwrap_or_default(),
            _ => String::new(),
        }
    }

    /// Neu aufbauen, wenn ein anderer Plan angezeigt wird.
    pub fn pruefen(&mut self, plan: &Plan) {
        let k = (plan as *const Plan as usize, plan.aktionen.len());
        if self.plan.0 != k.0 {
            *self = VorschauFilter { plan: k, ..Default::default() };
            let mut m: std::collections::BTreeMap<String, u64> = Default::default();
            for a in &plan.aktionen {
                *m.entry(Self::bereich_von(plan, a)).or_default() += 1;
            }
            self.bereiche = m.into_iter().filter(|(b, _)| !b.is_empty()).collect();
            self.neu_berechnen(plan);
        } else if self.plan.1 != k.1 {
            self.plan = k;
            self.neu_berechnen(plan);
        }
    }

    pub fn neu_berechnen(&mut self, plan: &Plan) {
        self.plan.1 = plan.aktionen.len();
        let s = self.suche.to_lowercase();
        self.sichtbar = plan
            .aktionen
            .iter()
            .enumerate()
            .filter(|(_, a)| self.bereich.as_ref().is_none_or(|b| &Self::bereich_von(plan, a) == b))
            .filter(|(_, a)| {
                s.is_empty()
                    || a.quelle.to_string_lossy().to_lowercase().contains(&s)
                    || a.ziel.to_string_lossy().to_lowercase().contains(&s)
            })
            .map(|(i, _)| i)
            .collect();
    }

    /// Angezeigte Aktionen nach Zielordner: Ordner -> (Anzahl, Bytes, Indizes).
    pub fn ordner(&self, plan: &Plan) -> std::collections::BTreeMap<PathBuf, (u64, u64, Vec<usize>)> {
        let mut m: std::collections::BTreeMap<PathBuf, (u64, u64, Vec<usize>)> = Default::default();
        for &i in &self.sichtbar {
            let a = &plan.aktionen[i];
            let o = a.ziel.parent().map(|p| p.to_path_buf()).unwrap_or_default();
            let e = m.entry(o).or_default();
            e.0 += 1;
            e.1 += a.groesse;
            e.2.push(i);
        }
        m
    }
}
