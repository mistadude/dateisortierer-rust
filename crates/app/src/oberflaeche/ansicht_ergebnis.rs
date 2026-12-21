//! Ergebnis der Duplikatsuche.

use super::*;

impl App {
    pub(super) fn ansicht_ergebnis(a: &mut Ansicht, ui: &mut egui::Ui) -> (Aktion, Option<(String, bool)>) {
        let mut aktion = Aktion::Nichts;
        let mut meldung = None;
        let (_, n_auswahl, b_auswahl) = a.auswahl();

        ui.horizontal(|ui| {
            ui.heading("Ergebnis");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Startseite").clicked() {
                    aktion = Aktion::Startseite;
                }
                if ui.button("Weiter: Sortieren …").clicked() {
                    aktion = Aktion::SortierenZeigen;
                }
                if ui.button("Bericht als HTML …").clicked() {
                    meldung = speichern(&a.ergebnis, "html");
                }
                if ui.button("Bericht als CSV (Excel) …").clicked() {
                    meldung = speichern(&a.ergebnis, "csv");
                }
            });
        });

        let e = &a.ergebnis;
        egui::Grid::new("zusammenfassung").num_columns(4).spacing([24.0, 4.0]).show(ui, |ui| {
            ui.label("Dateien gesamt:");
            ui.label(
                RichText::new(format!("{} ({})", format::zahl(e.dateien_gesamt), format::groesse(e.bytes_gesamt)))
                    .strong(),
            );
            ui.label("Dauer:");
            ui.label(format::dauer(e.dauer));
            ui.end_row();
            ui.label("Duplikatgruppen:");
            ui.label(RichText::new(format::zahl(e.gruppen.len() as u64)).strong());
            ui.label("Dateien in Gruppen:");
            ui.label(format::zahl(e.duplikat_dateien()));
            ui.end_row();
            ui.label("Möglicher Platzgewinn:");
            ui.label(RichText::new(format::groesse(e.platzgewinn_gesamt())).strong().color(gruen()));
            ui.label("Probleme:");
            let n = e.fehler.len() as u64;
            ui.label(RichText::new(format::zahl(n)).color(if n > 0 { orange() } else { Color32::GRAY }));
            ui.end_row();
            ui.label("Tatsächlich gelesen:");
            ui.label(format::groesse(e.bytes_gelesen));
            ui.label("Aus früheren Suchen übernommen:");
            ui.label(format!("{} Dateien", format::zahl(e.dateien_uebernommen)));
            ui.end_row();
        });
        for l in &e.laufwerke {
            let mut t = format!("Laufwerk {} – {}", l.wurzel.display(), l.dateisystem);
            if !l.bezeichnung.is_empty() {
                t += &format!(" – „{}“", l.bezeichnung);
            }
            t += &format!(" – Kennung {}", l.kennung);
            if l.nur_lesbar {
                t += " – NUR LESBAR eingebunden";
            }
            ui.label(RichText::new(t).small().color(Color32::GRAY));
        }
        ui.separator();

        ui.horizontal(|ui| {
            ui.selectable_value(&mut a.reiter, Reiter::Duplikate, format!("Duplikate ({})", e.gruppen.len()));
            ui.selectable_value(&mut a.reiter, Reiter::Hardlinks, format!("Hardlinks ({})", e.hardlink_gruppen.len()));
            ui.selectable_value(
                &mut a.reiter,
                Reiter::Probleme,
                format!("Probleme & Übersprungenes ({})", e.fehler.len()),
            );
        });
        ui.separator();

        match a.reiter {
            Reiter::Duplikate => {
                if a.ergebnis.gruppen.is_empty() {
                    ui.label("Keine Duplikate gefunden.");
                    return (aktion, meldung);
                }
                ui.horizontal(|ui| {
                    let knopf = egui::Button::new(
                        RichText::new(format!(
                            "Ausgewählte Duplikate in die Quarantäne … ({} Dateien, {})",
                            format::zahl(n_auswahl),
                            format::groesse(b_auswahl)
                        ))
                        .strong(),
                    );
                    if ui
                        .add_enabled(n_auswahl > 0, knopf)
                        .on_hover_text("Zeigt zuerst eine Vorschau. Verschoben wird erst nach Bestätigung.")
                        .clicked()
                    {
                        aktion = Aktion::Planen;
                    }
                    if ui.button("Alle auswählen").clicked() {
                        a.auswahl.iter_mut().for_each(|x| x.0 = true);
                    }
                    if ui.button("Keine").clicked() {
                        a.auswahl.iter_mut().for_each(|x| x.0 = false);
                    }
                    ui.label("Filter:");
                    if ui
                        .add(
                            egui::TextEdit::singleline(&mut a.filter)
                                .hint_text("Teil eines Pfads")
                                .desired_width(200.0),
                        )
                        .changed()
                    {
                        a.zeilen_bauen();
                    }
                });
                ui.label(
                    RichText::new(
                        "Je Gruppe bleibt das markierte Exemplar („behalten“) am Ort, die anderen kommen in die Quarantäne. Vorschlag: jeweils die älteste Datei.",
                    )
                    .small()
                    .color(Color32::GRAY),
                );
                let zeilenhoehe = ui.spacing().interact_size.y + 2.0;
                let Ansicht { ergebnis, zeilen, auswahl, .. } = a;
                egui::ScrollArea::both().auto_shrink([false, false]).show_rows(
                    ui,
                    zeilenhoehe,
                    zeilen.len(),
                    |ui, bereich| {
                        for z in &zeilen[bereich] {
                            match *z {
                                Zeile::Kopf(gi) => {
                                    let g = &ergebnis.gruppen[gi];
                                    ui.checkbox(
                                        &mut auswahl[gi].0,
                                        RichText::new(format!(
                                            "Gruppe {} – {} Exemplare à {} – Platzgewinn {}",
                                            gi + 1,
                                            g.exemplare.len(),
                                            format::groesse(g.groesse),
                                            format::groesse(g.platzgewinn())
                                        ))
                                        .strong(),
                                    );
                                }
                                Zeile::Datei(gi, xi) => {
                                    let x = &ergebnis.gruppen[gi].exemplare[xi];
                                    let (aktiv, behalten) = &mut auswahl[gi];
                                    ui.horizontal(|ui| {
                                        ui.add_space(24.0);
                                        ui.add_enabled_ui(*aktiv, |ui| {
                                            ui.radio_value(behalten, xi, "");
                                        });
                                        let (text, farbe) = if !*aktiv {
                                            ("–", Color32::GRAY)
                                        } else if *behalten == xi {
                                            ("behalten", gruen())
                                        } else {
                                            ("Quarantäne", orange())
                                        };
                                        ui.add_sized([95.0, 18.0], egui::Label::new(RichText::new(text).color(farbe)));
                                        ui.label(
                                            RichText::new(format::zeitpunkt(x.datei.geaendert))
                                                .monospace()
                                                .color(Color32::GRAY),
                                        );
                                        ui.label(x.datei.pfad.display().to_string());
                                    });
                                }
                                Zeile::Hardlink(gi, xi, hi) => {
                                    let p = &ergebnis.gruppen[gi].exemplare[xi].hardlinks[hi];
                                    ui.horizontal(|ui| {
                                        ui.add_space(140.0);
                                        ui.label(
                                            RichText::new(format!("Hardlink (gleiche Datei): {}", p.display()))
                                                .color(Color32::GRAY),
                                        );
                                    });
                                }
                            }
                        }
                    },
                );
            }
            Reiter::Hardlinks => {
                ui.label("Diese Pfade zeigen auf dieselbe physische Datei. Sie belegen nur einmal Platz und sind deshalb keine Duplikate.");
                egui::ScrollArea::both().auto_shrink([false, false]).show(ui, |ui| {
                    for (i, g) in e.hardlink_gruppen.iter().enumerate() {
                        ui.label(RichText::new(format!("Hardlink-Gruppe {}", i + 1)).strong());
                        for p in g {
                            ui.label(format!("    {}", p.display()));
                        }
                    }
                });
            }
            Reiter::Probleme => {
                let u = &e.uebersprungen;
                egui::Grid::new("uebersprungen").num_columns(2).spacing([24.0, 2.0]).show(ui, |ui| {
                    for (k, v) in [
                        ("Leere Dateien (0 Byte)", u.leere_dateien),
                        ("Cloud-Dateien „nur online verfügbar“ (nicht gelesen)", u.cloud_platzhalter),
                        ("Verknüpfungen / symbolische Links (nicht verfolgt)", u.verknuepfungen),
                        ("Übersprungene Ordner (System, Papierkorb, Quarantäne)", u.ausgeschlossene_ordner),
                        ("Sonstige Einträge", u.sonstige),
                    ] {
                        ui.label(k);
                        ui.label(format::zahl(v));
                        ui.end_row();
                    }
                });
                ui.separator();
                fehlerliste(ui, &e.fehler, "Keine Fehler.");
            }
        }
        (aktion, meldung)
    }
}
