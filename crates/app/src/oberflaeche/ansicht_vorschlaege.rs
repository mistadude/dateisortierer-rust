//! KI-Vorschläge und Inhaltssuche (Version 0.9) mit Foto-Übersicht: Vor dem
//! Übernehmen sieht man ALLE betroffenen Fotos, kann sie groß ansehen und
//! einzelne abwählen.

use super::*;
use ki::vorschlaege::{VorschlagArt, Vorschlaege};

#[derive(Default)]
pub(super) struct VorschlagAnsicht {
    pub ergebnis: Option<Vorschlaege>,
    /// geöffneter Vorschlag
    pub offen: Option<usize>,
    /// groß angezeigtes Foto
    pub gross: Option<usize>,
    pub frage: String,
}

/// Höhe und Breite einer Kachel.
const KACHEL: f32 = 150.0;
const KACHEL_HOEHE: f32 = KACHEL + 46.0;

fn dateiname(p: &std::path::Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

pub(super) fn hat_vorschaubild(p: &std::path::Path) -> bool {
    ki::regeln::art(p) == ki::regeln::Art::Bild
}

/// Ein Vorschaubild in ein Rechteck zeichnen (oder den Dateityp).
pub(super) fn bild_zeichnen(
    ui: &egui::Ui,
    vorschau: &Vorschaubilder,
    pfad: &PathBuf,
    rect: egui::Rect,
    blass: bool,
) {
    let maler = ui.painter_at(rect);
    maler.rect_filled(rect, 6.0, ui.visuals().faint_bg_color);
    if let Some(t) = vorschau.textur(pfad) {
        let g = t.resolution_vec2();
        let f = (rect.width() / g.x).min(rect.height() / g.y).min(1.0);
        let ton = if blass { Color32::from_white_alpha(80) } else { Color32::WHITE };
        maler.image(
            t.id(),
            egui::Rect::from_center_size(rect.center(), g * f),
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            ton,
        );
        return;
    }
    let text = if !hat_vorschaubild(pfad) {
        pfad.extension().map(|e| e.to_string_lossy().to_uppercase()).unwrap_or_else(|| "Datei".into())
    } else if vorschau.nicht_lesbar(pfad) {
        "keine Vorschau".into()
    } else {
        "lädt …".into()
    };
    maler.text(rect.center(), egui::Align2::CENTER_CENTER, text, egui::FontId::proportional(15.0), hinweis());
}

/// Raster aller Fotos: anklicken wählt an/ab, „Ansehen“ zeigt groß.
/// Nur sichtbare Zeilen werden gezeichnet und geladen.
pub(super) fn foto_raster(
    ui: &mut egui::Ui,
    vorschau: &mut Vorschaubilder,
    pfade: &[PathBuf],
    hinweise: &[String],
    auswahl: &mut [bool],
    gross: &mut Option<usize>,
) {
    let ctx = ui.ctx().clone();
    vorschau.abholen(&ctx);
    let spalten = ((ui.available_width() - 12.0) / (KACHEL + 8.0)).floor().max(1.0) as usize;
    let zeilen = pfade.len().div_ceil(spalten);
    egui::ScrollArea::vertical().id_salt("raster").auto_shrink([false, false]).show_rows(
        ui,
        KACHEL_HOEHE,
        zeilen,
        |ui, bereich| {
            let von = bereich.start * spalten;
            let bis = (bereich.end * spalten).min(pfade.len());
            let bilder: Vec<PathBuf> = pfade[von..bis].iter().filter(|p| hat_vorschaubild(p)).cloned().collect();
            vorschau.anfordern(&ctx, &bilder);
            for z in bereich {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    for k in z * spalten..((z + 1) * spalten).min(pfade.len()) {
                        ui.allocate_ui(egui::vec2(KACHEL, KACHEL_HOEHE - 4.0), |ui| {
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                let (rect, antwort) =
                                    ui.allocate_exact_size(egui::vec2(KACHEL, KACHEL), egui::Sense::click());
                                bild_zeichnen(ui, vorschau, &pfade[k], rect.shrink(3.0), !auswahl[k]);
                                if auswahl[k] {
                                    ui.painter().rect_stroke(
                                        rect.shrink(1.0),
                                        6.0,
                                        egui::Stroke::new(3.0, blau()),
                                        egui::StrokeKind::Inside,
                                    );
                                }
                                let antwort = antwort.on_hover_text(format!(
                                    "{}\n{}",
                                    pfade[k].display(),
                                    hinweise.get(k).map(String::as_str).unwrap_or_default()
                                ));
                                if antwort.clicked() {
                                    auswahl[k] = !auswahl[k];
                                }
                                ui.horizontal(|ui| {
                                    ui.checkbox(&mut auswahl[k], "");
                                    if ui.small_button("Ansehen").clicked() {
                                        *gross = Some(k);
                                    }
                                });
                                ui.add(egui::Label::new(RichText::new(dateiname(&pfade[k])).small()).truncate());
                            });
                        });
                    }
                });
            }
        },
    );
}

/// Ein Foto groß ansehen, blättern und an-/abwählen.
pub(super) fn gross_ansehen(
    ctx: &egui::Context,
    bilder: &mut Vorschaubilder,
    pfade: &[PathBuf],
    hinweise: &[String],
    auswahl: &mut [bool],
    gross: &mut Option<usize>,
) {
    let Some(k) = *gross else { return };
    if k >= pfade.len() {
        *gross = None;
        return;
    }
    bilder.abholen(ctx);
    if hat_vorschaubild(&pfade[k]) {
        bilder.anfordern(ctx, std::slice::from_ref(&pfade[k]));
    }
    let platz = ctx.content_rect().size();
    let r = egui::Modal::new(egui::Id::unique("gross")).show(ctx, |ui| {
        let breite = (platz.x - 120.0).clamp(300.0, 1000.0);
        let hoehe = (platz.y - 220.0).clamp(200.0, 800.0);
        ui.set_width(breite);
        let (rect, _) = ui.allocate_exact_size(egui::vec2(breite, hoehe), egui::Sense::hover());
        bild_zeichnen(ui, bilder, &pfade[k], rect, false);
        ui.label(format!("{} von {}: {}", k + 1, pfade.len(), pfade[k].display()));
        if let Some(h) = hinweise.get(k) {
            ui.label(RichText::new(h).color(hinweis()));
        }
        ui.horizontal(|ui| {
            let links = ui.input(|i| i.key_pressed(egui::Key::ArrowLeft));
            let rechts = ui.input(|i| i.key_pressed(egui::Key::ArrowRight));
            if (ui.add_enabled(k > 0, egui::Button::new("< Vorheriges")).clicked() || links) && k > 0 {
                *gross = Some(k - 1);
            }
            if (ui.add_enabled(k + 1 < pfade.len(), egui::Button::new("Nächstes >")).clicked() || rechts)
                && k + 1 < pfade.len()
            {
                *gross = Some(k + 1);
            }
            ui.checkbox(&mut auswahl[k], "ausgewählt");
            if ui.button("Schließen").clicked() {
                *gross = None;
            }
        });
    });
    if r.should_close() {
        *gross = None;
    }
}

impl App {
    pub(super) fn ansicht_vorschlaege(&mut self, ui: &mut egui::Ui) -> Aktion {
        let mut aktion = Aktion::Nichts;
        let App { zustand, vorschau, grossbild, ki_ordner, datenbank, ki_modelle, einst, .. } = self;
        let Zustand::Vorschlaege(a) = zustand else { return aktion };

        // ---- geöffneter Vorschlag: Foto-Übersicht
        if let (Some(nr), Some(erg)) = (a.offen, a.ergebnis.as_mut()) {
            if let Some(v) = erg.liste.get_mut(nr) {
                if ui.button("< Zurück zu den Vorschlägen").clicked() {
                    a.offen = None;
                    a.gross = None;
                    vorschau.leeren();
                    return aktion;
                }
                ui.heading(&v.titel);
                ui.label(RichText::new(&v.erklaerung).color(hinweis()));
                let kann_weg = v.art == VorschlagArt::KannWeg;
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Alle auswählen").clicked() {
                        v.dateien.iter_mut().for_each(|d| d.gewaehlt = true);
                    }
                    if ui.button("Keine").clicked() {
                        v.dateien.iter_mut().for_each(|d| d.gewaehlt = false);
                    }
                    if !kann_weg {
                        ui.label("Ordnername:");
                        ui.add(egui::TextEdit::singleline(&mut v.ordner).desired_width(220.0));
                    }
                    let n = v.gewaehlt();
                    let text = if kann_weg {
                        format!("{n} in die Quarantäne …")
                    } else {
                        format!("{n} übernehmen …")
                    };
                    let bereit = n > 0 && (kann_weg || !v.ordner.trim().is_empty());
                    if hauptknopf(ui, bereit, &text).on_hover_text("Zeigt zuerst eine Vorschau.").clicked() {
                        aktion = Aktion::VorschlagUebernehmen;
                    }
                });
                ui.separator();
                let pfade: Vec<PathBuf> = v.dateien.iter().map(|d| d.pfad.clone()).collect();
                let texte: Vec<String> = v.dateien.iter().map(|d| d.grund.clone()).collect();
                let mut auswahl: Vec<bool> = v.dateien.iter().map(|d| d.gewaehlt).collect();
                let ctx = ui.ctx().clone();
                foto_raster(ui, vorschau, &pfade, &texte, &mut auswahl, &mut a.gross);
                gross_ansehen(&ctx, grossbild, &pfade, &texte, &mut auswahl, &mut a.gross);
                for (d, w) in v.dateien.iter_mut().zip(auswahl) {
                    d.gewaehlt = w;
                }
                return aktion;
            }
            a.offen = None;
        }

        // ---- Übersicht
        ui.heading("KI-Vorschläge und Fotosuche");
        ui.label("Die KI schaut sich Fotos und Dokumente an und macht Vorschläge. Verschoben wird nur, was du übernimmst und in der Vorschau bestätigst.");
        ui.add_space(8.0);
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(RichText::new("Ordner").strong());
            let mut weg = None;
            for (i, p) in ki_ordner.iter().enumerate() {
                ui.horizontal(|ui| {
                    if ui.small_button("Entfernen").clicked() {
                        weg = Some(i);
                    }
                    ui.label(p.display().to_string());
                });
            }
            if let Some(i) = weg {
                ki_ordner.remove(i);
            }
            if ui.button("Ordner hinzufügen …").clicked() {
                if let Some(p) = rfd::FileDialog::new().set_title("Ordner für die Vorschläge").pick_folder() {
                    if !ki_ordner.contains(&p) {
                        ki_ordner.push(p);
                    }
                }
            }
        });
        let bereit = !ki_ordner.is_empty() && datenbank.is_some();
        ui.add_space(8.0);
        if hauptknopf(ui, bereit, "Vorschläge suchen")
            .on_hover_text("Beim ersten Mal wird jedes Foto angesehen – das kann lange dauern. Danach geht es schnell.")
            .clicked()
        {
            aktion = Aktion::VorschlaegeStarten;
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.label("In Fotos suchen:");
            let te = ui.add(
                egui::TextEdit::singleline(&mut a.frage).desired_width(300.0).hint_text("z. B. Hund am Strand"),
            );
            let enter = te.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if (ui.add_enabled(bereit && !a.frage.trim().is_empty(), egui::Button::new("Suchen")).clicked() || enter)
                && bereit
                && !a.frage.trim().is_empty()
            {
                aktion = Aktion::VorschlaegeSuchen;
            }
        });
        let sprache = ki::modelle::sprachmodelle(ki_modelle)
            .iter()
            .find(|m| m.eintrag.id == einst.ki_sprachmodell)
            .map(|m| m.eintrag.name.clone());
        ui.label(
            RichText::new(match sprache {
                Some(n) => format!("Sprachmodell für Dokumente: {n}"),
                None => "Ohne Sprachmodell werden Dokumente nach Stichwörtern geordnet. Ein Modell kannst du in den Einstellungen wählen.".into(),
            })
            .small()
            .color(hinweis()),
        );
        ui.separator();

        let Some(erg) = &a.ergebnis else { return aktion };
        egui::ScrollArea::vertical().id_salt("vorschlaege").auto_shrink([false, false]).show(ui, |ui| {
            for w in &erg.warnungen {
                ui.label(RichText::new(w).color(orange()));
            }
            if !erg.hinweise.is_empty() {
                ui.collapsing(format!("{} Dateien nicht lesbar", erg.hinweise.len()), |ui| {
                    fehlerliste(ui, &erg.hinweise, "");
                });
            }
            if erg.liste.is_empty() {
                ui.label(format!(
                    "Keine Vorschläge. Geprüft: {} Fotos und {} Dokumente.",
                    format::zahl(erg.fotos as u64),
                    format::zahl(erg.dokumente as u64)
                ));
            }
            for (i, v) in erg.liste.iter().enumerate() {
                egui::Frame::group(ui.style()).fill(ui.visuals().extreme_bg_color).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.label(RichText::new(&v.titel).strong().size(17.0));
                    ui.label(RichText::new(&v.erklaerung).color(hinweis()));
                    let text = match v.dateien.len() {
                        1 => "Ansehen …".to_string(),
                        n => format!("Alle {n} ansehen …"),
                    };
                    if ui.button(text).clicked() {
                        a.offen = Some(i);
                        vorschau.leeren();
                    }
                });
                ui.add_space(6.0);
            }
        });
        aktion
    }

    /// Abschnitt „Sprachmodell“ der Einstellungen.
    pub(super) fn sprachmodell_wahl(&mut self, ui: &mut egui::Ui) -> Aktion {
        let mut aktion = Aktion::Nichts;
        ui.label(RichText::new("Sprachmodell (für KI-Vorschläge zu Dokumenten)").strong());
        if !ki::sprache::EINGEBAUT {
            ui.label("In diesem Programm nicht enthalten.");
            return aktion;
        }
        ui.label(
            RichText::new("Freiwillig. Lege die Modelldatei (.gguf) und, falls vorhanden, die mmproj-Datei zusammen in einen eigenen Unterordner von „modelle“. Vor dem Speichern prüft ein Test, ob das Modell auf diesem Rechner läuft.")
                .small()
                .color(hinweis()),
        );
        let laeuft = self.sprach_test.as_ref().map(|t| t.0.clone());
        let modelle: Vec<(String, String, u64)> = ki::modelle::sprachmodelle(&self.ki_modelle)
            .iter()
            .filter(|m| m.vorhanden)
            .map(|m| (m.eintrag.id.clone(), m.eintrag.name.clone(), m.eintrag.ram_mb))
            .collect();
        ui.add_enabled_ui(laeuft.is_none(), |ui| {
            if ui.radio(self.einst.ki_sprachmodell.is_empty(), "Kein Sprachmodell (Standard)").clicked() {
                aktion = Aktion::SprachmodellWaehlen(String::new());
            }
            for (id, name, ram) in &modelle {
                let text = format!("{name} (braucht etwa {} GB Arbeitsspeicher)", ram.div_ceil(1024));
                if ui.radio(self.einst.ki_sprachmodell == *id, text).clicked() && self.einst.ki_sprachmodell != *id {
                    aktion = Aktion::SprachmodellWaehlen(id.clone());
                }
            }
        });
        if modelle.is_empty() {
            ui.label(RichText::new("Keine .gguf-Datei im Modellordner gefunden.").small().color(orange()));
        }
        if laeuft.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Selbsttest läuft – das kann einige Minuten dauern …");
            });
        }
        if let Some((ok, t)) = &self.sprach_ergebnis {
            ui.label(RichText::new(t).color(if *ok { gruen() } else { rot() }));
        }
        ui.horizontal(|ui| {
            if ui.button("Modellordner öffnen").clicked() {
                aktion = Aktion::ModellordnerOeffnen;
            }
            if ui.button("Neu einlesen").clicked() {
                self.ki_modelle_laden();
            }
        });
        aktion
    }
}
