//! Ergebnis der Duplikatsuche.

use super::*;


impl App {
    pub(super) fn ansicht_ergebnis(
        a: &mut Ansicht,
        vorschau: &mut Vorschaubilder,
        ui: &mut egui::Ui,
    ) -> (Aktion, Option<(String, bool)>) {
        let mut aktion = Aktion::Nichts;
        let mut meldung = None;
        let (_, n_auswahl, b_auswahl) = a.auswahl();

        ui.heading("Ergebnis");
        // Frei werdender Platz groß, daneben der Hauptknopf
        egui::Frame::group(ui.style()).fill(ui.visuals().extreme_bg_color).inner_margin(12.0).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new(format::groesse(b_auswahl)).size(30.0).strong().color(gruen()));
                    ui.label(format!(
                        "werden frei – {} Dateien aus {} Gruppen",
                        format::zahl(n_auswahl),
                        format::zahl(a.ergebnis.gruppen.len() as u64)
                    ));
                });
                ui.add_space(24.0);
                if hauptknopf(ui, n_auswahl > 0, "In Quarantäne verschieben …")
                    .on_hover_text("Zeigt zuerst eine Vorschau. Verschoben wird erst nach Bestätigung.")
                    .clicked()
                {
                    aktion = Aktion::Planen;
                }
            });
        });
        ui.horizontal_wrapped(|ui| {
            if ui.button("Alle auswählen").clicked() {
                a.auswahl.iter_mut().for_each(|x| x.0 = true);
            }
            if ui.button("Keine").clicked() {
                a.auswahl.iter_mut().for_each(|x| x.0 = false);
            }
            ui.menu_button("Bericht speichern", |ui| {
                if ui.button("Als CSV (Excel) …").clicked() {
                    meldung = speichern(&a.ergebnis, "csv");
                }
                if ui.button("Als HTML …").clicked() {
                    meldung = speichern(&a.ergebnis, "html");
                }
            });
            if ui.button("Weiter: Sortieren …").clicked() {
                aktion = Aktion::SortierenZeigen;
            }
            ui.label("Filter:");
            if ui
                .add(egui::TextEdit::singleline(&mut a.filter).hint_text("Teil eines Pfads").desired_width(180.0))
                .changed()
            {
                a.zeilen_bauen();
            }
        });

        ui.horizontal(|ui| {
            let e = &a.ergebnis;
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
            Reiter::Duplikate => gruppen_liste(a, vorschau, ui),
            Reiter::Hardlinks => {
                let e = &a.ergebnis;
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
                let e = &a.ergebnis;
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

/// Gruppen je Seite.
const SEITE: usize = 25;
const BILD: f32 = 110.0;

/// Duplikatgruppen mit Vorschaubildern, seitenweise; am Ende die Details.
fn gruppen_liste(a: &mut Ansicht, vorschau: &mut Vorschaubilder, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    vorschau.abholen(&ctx);
    let seiten = a.sichtbar.len().div_ceil(SEITE).max(1);
    a.seite = a.seite.min(seiten - 1);
    let Ansicht { ergebnis, sichtbar, seite, auswahl, .. } = a;
    let auf_seite: Vec<usize> = sichtbar.iter().skip(*seite * SEITE).take(SEITE).copied().collect();
    let bilder: Vec<PathBuf> = auf_seite
        .iter()
        .flat_map(|&gi| ergebnis.gruppen[gi].exemplare.iter().take(12).map(|x| x.datei.pfad.clone()))
        .filter(|p| ansicht_vorschlaege::hat_vorschaubild(p))
        .collect();
    vorschau.anfordern(&ctx, &bilder);
    egui::ScrollArea::vertical().id_salt(("gruppen", *seite)).auto_shrink([false, false]).show(ui, |ui| {
        if ergebnis.gruppen.is_empty() {
            ui.label("Keine Duplikate gefunden.");
        } else {
            ui.label(
                RichText::new(
                    "Je Gruppe bleibt ein Exemplar am Ort (Vorschlag: die älteste Datei). Zum Ändern auf ein anderes klicken.",
                )
                .small()
                .color(hinweis()),
            );
        }
        for &gi in &auf_seite {
            let g = &ergebnis.gruppen[gi];
            let (aktiv, behalten) = &mut auswahl[gi];
            egui::Frame::group(ui.style()).fill(ui.visuals().extreme_bg_color).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.checkbox(
                    aktiv,
                    RichText::new(format!(
                        "Gruppe {} – {} Exemplare à {} – Platzgewinn {}",
                        gi + 1,
                        g.exemplare.len(),
                        format::groesse(g.groesse),
                        format::groesse(g.platzgewinn())
                    ))
                    .strong(),
                );
                ui.horizontal_wrapped(|ui| {
                    for (xi, x) in g.exemplare.iter().enumerate() {
                        ui.allocate_ui(egui::vec2(210.0, BILD + 66.0), |ui| {
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                let (rect, antwort) =
                                    ui.allocate_exact_size(egui::vec2(206.0, BILD), egui::Sense::click());
                                // ab dem 13. Exemplar ohne Vorschaubild
                                ansicht_vorschlaege::bild_zeichnen(ui, vorschau, &x.datei.pfad, rect, false);
                                let bleibt = *aktiv && *behalten == xi;
                                if bleibt {
                                    ui.painter().rect_stroke(
                                        rect,
                                        6.0,
                                        egui::Stroke::new(3.0, gruen()),
                                        egui::StrokeKind::Inside,
                                    );
                                }
                                if antwort.on_hover_text(x.datei.pfad.display().to_string()).clicked() {
                                    *behalten = xi;
                                }
                                let (text, farbe) = if !*aktiv {
                                    ("bleibt (Gruppe abgewählt)", hinweis())
                                } else if bleibt {
                                    ("Bleibt", gruen())
                                } else {
                                    ("Quarantäne", orange())
                                };
                                if ui
                                    .add_enabled(*aktiv, egui::Button::selectable(bleibt, RichText::new(text).color(farbe)))
                                    .on_hover_text("Dieses Exemplar behalten")
                                    .clicked()
                                {
                                    *behalten = xi;
                                }
                                let name =
                                    x.datei.pfad.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                                ui.add(egui::Label::new(RichText::new(name).small()).truncate());
                                let ordner =
                                    x.datei.pfad.parent().map(|p| p.display().to_string()).unwrap_or_default();
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(format!("{} · {ordner}", format::zeitpunkt(x.datei.geaendert)))
                                            .small()
                                            .color(hinweis()),
                                    )
                                    .truncate(),
                                );
                                for h in &x.hardlinks {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(format!("Hardlink: {}", h.display())).small().color(hinweis()),
                                        )
                                        .truncate(),
                                    );
                                }
                            });
                        });
                    }
                });
            });
            ui.add_space(6.0);
        }
        if seiten > 1 {
            ui.horizontal(|ui| {
                if ui.add_enabled(*seite > 0, egui::Button::new("< Zurück")).clicked() {
                    *seite -= 1;
                }
                ui.label(format!("Seite {} von {seiten}", *seite + 1));
                if ui.add_enabled(*seite + 1 < seiten, egui::Button::new("Weiter >")).clicked() {
                    *seite += 1;
                }
            });
        }
        ui.collapsing("Details", |ui| {
            let e = &*ergebnis;
            ui.label(format!(
                "Dateien gesamt: {} ({}) · Dauer: {}",
                format::zahl(e.dateien_gesamt),
                format::groesse(e.bytes_gesamt),
                format::dauer(e.dauer)
            ));
            ui.label(format!(
                "Tatsächlich gelesen: {} · Aus früheren Suchen übernommen: {} Dateien",
                format::groesse(e.bytes_gelesen),
                format::zahl(e.dateien_uebernommen)
            ));
            for l in &e.laufwerke {
                let mut t = format!("Laufwerk {} – {}", l.wurzel.display(), l.dateisystem);
                if !l.bezeichnung.is_empty() {
                    t += &format!(" – „{}“", l.bezeichnung);
                }
                t += &format!(" – Kennung {}", l.kennung);
                if l.nur_lesbar {
                    t += " – NUR LESBAR eingebunden";
                }
                ui.label(RichText::new(t).small().color(hinweis()));
            }
        });
    });
}
