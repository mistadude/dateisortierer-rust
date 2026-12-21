//! Weitere Werkzeuge (0.8): ähnliche Fotos / Serienbilder und Standort-Prüfung.

use super::*;
use kern::aehnlich::{AehnlicheGruppe, Art};
use kern::standort::StandortDatei;

/// So viele Gruppen je Seite (Vorschaubilder werden nur für diese geladen).
const SEITE: usize = 15;

pub(super) struct AehnlichAnsicht {
    pub quellen: Vec<PathBuf>,
    pub gruppen: Vec<AehnlicheGruppe>,
    /// je Gruppe: (bearbeiten?, Index des zu behaltenden Bildes)
    pub auswahl: Vec<(bool, usize)>,
    pub seite: usize,
}

impl AehnlichAnsicht {
    pub fn neu(quellen: Vec<PathBuf>, gruppen: Vec<AehnlicheGruppe>) -> Self {
        let auswahl = gruppen.iter().map(|g| (true, g.behalten)).collect();
        AehnlichAnsicht { quellen, gruppen, auswahl, seite: 0 }
    }

    /// (Anzahl, Bytes), die in die Quarantäne kämen.
    pub fn umfang(&self) -> (u64, u64) {
        let mut n = 0;
        let mut b = 0;
        for (g, (an, behalten)) in self.gruppen.iter().zip(&self.auswahl) {
            if *an {
                for (i, x) in g.bilder.iter().enumerate() {
                    if i != *behalten {
                        n += 1;
                        b += x.groesse;
                    }
                }
            }
        }
        (n, b)
    }
}

pub(super) struct StandortAnsicht {
    pub dateien: Vec<StandortDatei>,
    pub auswahl: Vec<bool>,
    /// Ortsname je Datei (aus der eingebauten Ortsliste)
    pub orte: Vec<String>,
}

impl StandortAnsicht {
    pub fn neu(dateien: Vec<StandortDatei>) -> Self {
        let orte = dateien
            .iter()
            .map(|d| match ki::orte::naechster(d.ort, 50.0) {
                Some(o) => format!("bei {}, {}", o.name, o.land),
                None => format!("{:.4}, {:.4}", d.ort.0, d.ort.1),
            })
            .collect();
        let auswahl = dateien.iter().map(|d| kern::standort::kopie_moeglich(&d.pfad)).collect();
        StandortAnsicht { dateien, auswahl, orte }
    }
}

impl App {
    pub(super) fn ansicht_aehnlich(&mut self, ui: &mut egui::Ui) -> Aktion {
        let mut aktion = Aktion::Nichts;
        let App { zustand, vorschau, .. } = self;
        let Zustand::Aehnlich(a) = zustand else { return aktion };
        let (n, bytes) = a.umfang();
        ui.horizontal(|ui| {
            ui.heading("Ähnliche Fotos und Serienbilder");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Startseite").clicked() {
                    aktion = Aktion::Startseite;
                }
            });
        });
        if a.gruppen.is_empty() {
            ui.label("Keine ähnlichen Fotos gefunden.");
            return aktion;
        }
        ui.label(format!(
            "{} {}: verkleinerte oder neu gespeicherte Kopien desselben Fotos und Serienbilder. Grün umrandet = wird behalten; anklicken, um ein anderes Bild zu behalten.",
            a.gruppen.len(),
            if a.gruppen.len() == 1 { "Gruppe" } else { "Gruppen" }
        ));
        ui.horizontal(|ui| {
            let knopf = egui::Button::new(
                RichText::new(format!(
                    "Ausgewählte in die Quarantäne … ({} Fotos, {})",
                    format::zahl(n),
                    format::groesse(bytes)
                ))
                .strong(),
            );
            if ui.add_enabled(n > 0, knopf).on_hover_text("Zeigt zuerst eine Vorschau.").clicked() {
                aktion = Aktion::AehnlichPlanen;
            }
            if ui.button("Alle Gruppen").clicked() {
                a.auswahl.iter_mut().for_each(|x| x.0 = true);
            }
            if ui.button("Keine").clicked() {
                a.auswahl.iter_mut().for_each(|x| x.0 = false);
            }
            ui.separator();
            let seiten = a.gruppen.len().div_ceil(SEITE);
            if ui.add_enabled(a.seite > 0, egui::Button::new("< Zurück")).clicked() {
                a.seite -= 1;
            }
            ui.label(format!("Seite {} von {seiten}", a.seite + 1));
            if ui.add_enabled(a.seite + 1 < seiten, egui::Button::new("Weiter >")).clicked() {
                a.seite += 1;
            }
        });
        ui.separator();
        let ctx = ui.ctx().clone();
        vorschau.abholen(&ctx);
        let von = a.seite * SEITE;
        let bis = (von + SEITE).min(a.gruppen.len());
        let pfade: Vec<PathBuf> =
            a.gruppen[von..bis].iter().flat_map(|g| g.bilder.iter().take(12).map(|b| b.pfad.clone())).collect();
        vorschau.anfordern(&ctx, &pfade);
        let auswahl_farbe = gruen();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for gi in von..bis {
                let g = &a.gruppen[gi];
                let (an, behalten) = &mut a.auswahl[gi];
                let art = match g.art {
                    Art::Serie => "Serienbilder",
                    Art::Aehnlich => "Ähnliche Fotos",
                };
                ui.checkbox(
                    an,
                    RichText::new(format!("Gruppe {} – {art} – {} Bilder", gi + 1, g.bilder.len())).strong(),
                );
                ui.horizontal_wrapped(|ui| {
                    for (i, b) in g.bilder.iter().enumerate().take(12) {
                        ui.vertical(|ui| {
                            let (rect, antwort) =
                                ui.allocate_exact_size(egui::vec2(140.0, 140.0), egui::Sense::click());
                            let maler = ui.painter_at(rect);
                            match vorschau.textur(&b.pfad) {
                                Some(t) => {
                                    let gr = t.resolution_vec2();
                                    let f = (132.0 / gr.x.max(gr.y)).min(1.0);
                                    let r = egui::Rect::from_center_size(rect.center(), gr * f);
                                    let ton = if *an && i != *behalten {
                                        Color32::from_white_alpha(150)
                                    } else {
                                        Color32::WHITE
                                    };
                                    maler.image(
                                        t.id(),
                                        r,
                                        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                                        ton,
                                    );
                                }
                                None => {
                                    maler.rect_filled(rect.shrink(4.0), 4.0, ui.visuals().faint_bg_color);
                                }
                            }
                            if *an && i == *behalten {
                                maler.rect_stroke(
                                    rect.shrink(1.0),
                                    6.0,
                                    egui::Stroke::new(3.0, auswahl_farbe),
                                    egui::StrokeKind::Inside,
                                );
                            }
                            let antwort = antwort.on_hover_text(b.pfad.display().to_string());
                            if antwort.clicked() && *an {
                                *behalten = i;
                            }
                            let status = if !*an {
                                RichText::new("–").color(Color32::GRAY)
                            } else if i == *behalten {
                                RichText::new("behalten").color(gruen())
                            } else {
                                RichText::new("Quarantäne").color(orange())
                            };
                            ui.label(status.small());
                            ui.label(
                                RichText::new(format!("{}×{} · {}", b.breite, b.hoehe, format::groesse(b.groesse)))
                                    .small()
                                    .color(Color32::GRAY),
                            );
                            let name = b.pfad.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                            let kurz: String = name.chars().take(22).collect();
                            ui.label(RichText::new(kurz).small().color(Color32::GRAY));
                        });
                    }
                    if g.bilder.len() > 12 {
                        ui.label(format!("… und {} weitere", g.bilder.len() - 12));
                    }
                });
                ui.separator();
            }
        });
        aktion
    }

    pub(super) fn ansicht_standort(&mut self, ui: &mut egui::Ui) -> Aktion {
        let mut aktion = Aktion::Nichts;
        let Zustand::Standort(s) = &mut self.zustand else { return aktion };
        ui.horizontal(|ui| {
            ui.heading("Standort-Prüfung");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Startseite").clicked() {
                    aktion = Aktion::Startseite;
                }
            });
        });
        if s.dateien.is_empty() {
            ui.label("Keine Fotos oder Videos mit genauem Aufnahmeort gefunden – hier ist nichts zu tun.");
            return aktion;
        }
        ui.label(format!(
            "{} Fotos und Videos enthalten den genauen Aufnahmeort. Wer sie bekommt, sieht, wo sie aufgenommen wurden – z. B. dein Zuhause.",
            format::zahl(s.dateien.len() as u64)
        ));
        ui.label(
            RichText::new("Die Originale bleiben unverändert. Für JPEG-Fotos kann das Programm Kopien ohne Standort zum Weitergeben erstellen (Datum, Kamera und Drehung bleiben erhalten).")
                .small()
                .color(Color32::GRAY),
        );
        if s.dateien.is_empty() {
            return aktion;
        }
        let n = s.auswahl.iter().filter(|a| **a).count();
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    n > 0,
                    egui::Button::new(RichText::new(format!("Kopien ohne Standort erstellen … ({n})")).strong()),
                )
                .on_hover_text("Du wählst einen Ordner für die Kopien.")
                .clicked()
            {
                aktion = Aktion::StandortKopien;
            }
            if ui.button("Alle JPEG").clicked() {
                for (a, d) in s.auswahl.iter_mut().zip(&s.dateien) {
                    *a = kern::standort::kopie_moeglich(&d.pfad);
                }
            }
            if ui.button("Keine").clicked() {
                s.auswahl.iter_mut().for_each(|a| *a = false);
            }
        });
        ui.separator();
        let zeilenhoehe = ui.spacing().interact_size.y + 2.0;
        egui::ScrollArea::both().auto_shrink([false, false]).show_rows(
            ui,
            zeilenhoehe,
            s.dateien.len(),
            |ui, bereich| {
                for i in bereich {
                    let d = &s.dateien[i];
                    ui.horizontal(|ui| {
                        let moeglich = kern::standort::kopie_moeglich(&d.pfad);
                        ui.add_enabled(moeglich, egui::Checkbox::without_text(&mut s.auswahl[i]))
                            .on_disabled_hover_text("Kopie ohne Standort nur für JPEG-Fotos möglich");
                        ui.add_sized(
                            [220.0, 18.0],
                            egui::Label::new(RichText::new(&s.orte[i]).color(orange())).truncate(),
                        );
                        ui.label(
                            RichText::new(d.zeit.map(|z| z.format("%d.%m.%Y").to_string()).unwrap_or_default())
                                .monospace()
                                .color(Color32::GRAY),
                        );
                        ui.label(d.pfad.display().to_string());
                    });
                }
            },
        );
        aktion
    }
}
