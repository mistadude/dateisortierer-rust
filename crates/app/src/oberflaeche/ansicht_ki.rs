//! Themen mit KI: Ansicht, Rückfrage mit Vorschaubildern.

use super::*;

impl App {
    /// Welche KI-Modelle vorhanden sind.
    pub(super) fn ki_status(&self, ui: &mut egui::Ui) {
        let zeile = |ui: &mut egui::Ui, da: bool, name: &str, fehlt: &str| {
            if da {
                ui.label(RichText::new(format!("{name}: vorhanden")).small().color(gruen()));
            } else {
                ui.label(RichText::new(format!("{name}: fehlt – {fehlt}")).small().color(orange()));
            }
        };
        zeile(
            ui,
            ki::modelle::bildmodell(&self.ki_modelle).is_some(),
            "Bildmodell",
            "Fotos werden nur nach Kamera-Daten und Namen eingeordnet",
        );
        zeile(
            ui,
            ki::modelle::texterkennung(&self.ki_modelle).is_some(),
            "Texterkennung",
            "Fotos und Scans von Dokumenten bleiben unklar",
        );
        if self.ki_modelle.is_empty() {
            ui.label(
                RichText::new(format!(
                    "Erwartet im Ordner „modelle“ neben dem Programm{}.",
                    ki::modelle::ordner().map(|p| format!(" ({})", p.display())).unwrap_or_default()
                ))
                .small()
                .color(Color32::GRAY),
            );
        }
    }

    /// Rückfrage: Gruppe ähnlicher Bilder, Auswahl, Thema [F34].
    pub(super) fn ansicht_rueckfrage(&mut self, ui: &mut egui::Ui) -> Aktion {
        let mut aktion = Aktion::Nichts;
        let App { zustand, vorschau, .. } = self;
        let Zustand::KiRueckfrage { erg, gruppen, auswahl, zugeordnet, uebertragen, .. } = zustand else {
            return aktion;
        };
        let gruppe = &gruppen[0];
        let offen: usize = gruppen.iter().map(|g| g.dateien.len()).sum();
        ui.horizontal(|ui| {
            ui.heading("Um was handelt es sich?");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Fertig – zur Vorschau").on_hover_text("Offene Dateien bleiben liegen.").clicked() {
                    aktion = Aktion::KiZurVorschau;
                }
            });
        });
        let n = gruppe.dateien.len();
        let art = match (gruppe.art, n) {
            (ki::GruppenArt::Aehnlich, _) => format!("{n} ähnliche Bilder"),
            (ki::GruppenArt::Einzeln, 1) => "1 Bild".to_string(),
            (ki::GruppenArt::Einzeln, _) => format!("{n} einzelne Bilder"),
            (ki::GruppenArt::Dokumente, 1) => "1 Dokument".to_string(),
            (ki::GruppenArt::Dokumente, _) => format!("{n} Dokumente"),
        };
        ui.label(format!(
            "Die KI ist sich bei diesen Dateien nicht sicher: {art}. Noch offen insgesamt: {} in {} Gruppen.",
            format::zahl(offen as u64),
            gruppen.len()
        ));
        if *zugeordnet + *uebertragen > 0 {
            ui.label(
                RichText::new(format!(
                    "Bisher von dir zugeordnet: {}, automatisch übertragen auf ähnliche: {}.",
                    format::zahl(*zugeordnet as u64),
                    format::zahl(*uebertragen as u64)
                ))
                .small()
                .color(Color32::GRAY),
            );
        }
        ui.label(
            RichText::new(if gruppe.art == ki::GruppenArt::Dokumente {
                "Häkchen setzen oder entfernen. Abgewählte bleiben offen und kommen später noch einmal."
            } else {
                "Bilder anklicken, um sie ab- oder wieder anzuwählen. Abgewählte bleiben offen und kommen später noch einmal."
            })
                .small()
                .color(Color32::GRAY),
        );
        let gewaehlt = auswahl.iter().filter(|a| **a).count();
        ui.horizontal_wrapped(|ui| {
            if ui.button("Alle anwählen").clicked() {
                auswahl.iter_mut().for_each(|a| *a = true);
            }
            if ui.button("Keine").clicked() {
                auswahl.iter_mut().for_each(|a| *a = false);
            }
            ui.separator();
            ui.label(format!("{gewaehlt} gewählt:"));
            for d in &erg.katalog.themen {
                // Dokument-Themen nur bei Dokumenten bzw. Fotos von Dokumenten sinnvoll – trotzdem anbieten
                if ui
                    .add_enabled(gewaehlt > 0, egui::Button::new(RichText::new(&d.name).strong()))
                    .on_hover_text(&d.erklaerung)
                    .clicked()
                {
                    aktion = Aktion::KiZuordnen(d.thema());
                }
            }
            if gruppe.art != ki::GruppenArt::Dokumente
                && ui
                    .add_enabled(gewaehlt > 0, egui::Button::new("Eigenes Foto (bleibt)"))
                    .on_hover_text("Normales eigenes Foto – bleibt in Fotos\\JJJJ\\MM. Wird gemerkt.")
                    .clicked()
            {
                aktion = Aktion::KiZuordnen(ki::Thema::foto());
            }
            if ui
                .add_enabled(gewaehlt > 0, egui::Button::new("Nichts davon (bleibt liegen)"))
                .on_hover_text("Wird gemerkt und nicht erneut gefragt.")
                .clicked()
            {
                aktion = Aktion::KiZuordnen(ki::Thema::unklar());
            }
            ui.separator();
            if ui.button("Gruppe überspringen").on_hover_text("Diese Dateien bleiben diesmal liegen.").clicked() {
                aktion = Aktion::KiUeberspringen;
            }
        });
        ui.separator();

        let ctx = ui.ctx().clone();
        vorschau.abholen(&ctx);
        if gruppe.art == ki::GruppenArt::Dokumente {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                for (k, &i) in gruppe.dateien.iter().enumerate() {
                    let d = &erg.dateien[i];
                    ui.horizontal(|ui| {
                        ui.checkbox(
                            &mut auswahl[k],
                            d.pfad.file_name().map(|n| n.to_string_lossy()).unwrap_or_default(),
                        );
                        ui.label(RichText::new(&d.befund.grund).small().color(Color32::GRAY))
                            .on_hover_text(d.pfad.display().to_string());
                    });
                }
            });
            return aktion;
        }
        const KACHEL: f32 = 160.0;
        let pfade: Vec<PathBuf> = gruppe.dateien.iter().map(|&i| erg.dateien[i].pfad.clone()).collect();
        vorschau.anfordern(&ctx, &pfade);
        let auswahl_farbe = ui.visuals().selection.stroke.color;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
                for (k, p) in pfade.iter().enumerate() {
                    let an = auswahl[k];
                    let (rect, antwort) =
                        ui.allocate_exact_size(egui::vec2(KACHEL + 8.0, KACHEL + 8.0), egui::Sense::click());
                    let maler = ui.painter_at(rect);
                    let innen = rect.shrink(4.0);
                    match vorschau.textur(p) {
                        Some(t) => {
                            let g = t.resolution_vec2();
                            let f = (KACHEL / g.x.max(g.y)).min(1.0);
                            let r = egui::Rect::from_center_size(innen.center(), g * f);
                            let ton = if an { Color32::WHITE } else { Color32::from_white_alpha(70) };
                            maler.image(
                                t.id(),
                                r,
                                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                                ton,
                            );
                        }
                        None => {
                            maler.rect_filled(innen, 4.0, ui.visuals().faint_bg_color);
                            maler.text(
                                innen.center(),
                                egui::Align2::CENTER_CENTER,
                                "lädt …",
                                egui::FontId::proportional(12.0),
                                Color32::GRAY,
                            );
                        }
                    }
                    if an {
                        maler.rect_stroke(
                            rect.shrink(1.0),
                            6.0,
                            egui::Stroke::new(3.0, auswahl_farbe),
                            egui::StrokeKind::Inside,
                        );
                        maler.circle_filled(rect.right_top() + egui::vec2(-16.0, 16.0), 10.0, auswahl_farbe);
                        // Haken als zwei Linien (die Standardschrift kennt kein Hakenzeichen)
                        let m = rect.right_top() + egui::vec2(-16.0, 16.0);
                        let st = egui::Stroke::new(2.0, Color32::WHITE);
                        maler.line_segment([m + egui::vec2(-5.0, 0.0), m + egui::vec2(-1.5, 4.0)], st);
                        maler.line_segment([m + egui::vec2(-1.5, 4.0), m + egui::vec2(5.0, -4.0)], st);
                    }
                    let d = &erg.dateien[gruppe.dateien[k]];
                    let antwort = antwort.on_hover_text(format!(
                        "{}\n{}",
                        p.file_name().map(|n| n.to_string_lossy()).unwrap_or_default(),
                        d.befund.grund
                    ));
                    if antwort.clicked() {
                        auswahl[k] = !auswahl[k];
                    }
                }
            });
        });
        aktion
    }

    /// Themen auswählen und eigene Themen anlegen. Liefert true bei Änderung.
    fn ansicht_themenwahl(&mut self, ui: &mut egui::Ui) -> bool {
        let mut geaendert = false;
        ui.label(RichText::new("Themen").strong());
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            let kat = &mut self.einst.ki_themen;
            egui::Grid::new("themen").num_columns(2).spacing([24.0, 4.0]).show(ui, |ui| {
                for (k, def) in ki::thema::eingebaute().into_iter().enumerate() {
                    let mut an = kat.hat(&def.kennung);
                    let wohin = def.ordner(std::path::Path::new("")).display().to_string();
                    if ui
                        .checkbox(&mut an, &def.name)
                        .on_hover_text(format!("{}\nOrdner: {wohin}", def.erklaerung))
                        .changed()
                    {
                        if an {
                            kat.themen.push(def.clone());
                        } else {
                            kat.themen.retain(|d| d.kennung != def.kennung);
                        }
                        geaendert = true;
                    }
                    if k % 2 == 1 {
                        ui.end_row();
                    }
                }
            });
            let eigene: Vec<ki::ThemaDef> = kat.themen.iter().filter(|d| !d.eingebaut).cloned().collect();
            if !eigene.is_empty() {
                ui.add_space(4.0);
                ui.label(RichText::new("Eigene Themen:").small());
                for d in eigene {
                    ui.horizontal(|ui| {
                        if ui.small_button("Entfernen").clicked() {
                            kat.themen.retain(|x| x.kennung != d.kennung);
                            geaendert = true;
                        }
                        let art = if d.art == ki::thema::Art::Foto { "Foto" } else { "Dokument" };
                        ui.label(format!("{} ({art})", d.name));
                        if !d.erklaerung.is_empty() {
                            ui.label(RichText::new(&d.erklaerung).small().color(Color32::GRAY));
                        }
                    });
                }
            }
            ui.add_space(4.0);
            ui.collapsing("Eigenes Thema hinzufügen …", |ui| {
                let e = &mut self.ki_neues_thema;
                egui::Grid::new("neues_thema").num_columns(2).show(ui, |ui| {
                    ui.label("Name (= Ordnername):");
                    ui.add(egui::TextEdit::singleline(&mut e.name).hint_text("z. B. Hund oder Auto"));
                    ui.end_row();
                    ui.label("Art:");
                    ui.horizontal(|ui| {
                        ui.radio_value(&mut e.foto, true, "Fotos");
                        ui.radio_value(&mut e.foto, false, "Dokumente");
                    });
                    ui.end_row();
                    ui.label(if e.foto { "Was ist auf den Fotos?" } else { "Kurze Beschreibung:" });
                    ui.add(egui::TextEdit::singleline(&mut e.beschreibung).hint_text(if e.foto {
                        "z. B. unser schwarzer Hund"
                    } else {
                        "z. B. Unterlagen zum Auto"
                    }));
                    ui.end_row();
                    ui.label("Stichwörter (mit Komma):");
                    ui.add(egui::TextEdit::singleline(&mut e.stichwoerter).hint_text(if e.foto {
                        "optional"
                    } else {
                        "z. B. Fahrzeugschein, TÜV, Kennzeichen"
                    }));
                    ui.end_row();
                });
                ui.label(
                    RichText::new("Tipp: Fotos-Themen erkennt die KI am Bildinhalt. Ordne in der Rückfrage ein paar Beispiele zu – dann erkennt sie das Thema deutlich besser.")
                        .small()
                        .color(Color32::GRAY),
                );
                let name_ok = !e.name.trim().is_empty() && !kat.themen.iter().any(|d| d.name.eq_ignore_ascii_case(e.name.trim()));
                if ui.add_enabled(name_ok, egui::Button::new("Thema hinzufügen")).clicked() {
                    let art = if e.foto { ki::thema::Art::Foto } else { ki::thema::Art::Dokument };
                    kat.themen.push(ki::ThemaDef::eigenes(&e.name, art, &e.beschreibung, &e.stichwoerter));
                    *e = NeuesThema { foto: e.foto, ..Default::default() };
                    geaendert = true;
                }
            });
            ui.add_space(4.0);
            if ui
                .checkbox(&mut self.einst.ki_ereignisse, "Reisen und Ereignisse erkennen (Aufnahmeort und -zeit)")
                .on_hover_text("Schlägt Ordner wie „2023-08-12 Italien (Rom, Florenz)“ vor. Du bestätigst jeden Vorschlag.")
                .changed()
            {
                geaendert = true;
            }
        });
        geaendert
    }

    /// Reisen und Ereignisse bestätigen (nach der Rückfrage).
    pub(super) fn ansicht_ereignisse(&mut self, ui: &mut egui::Ui) -> Aktion {
        let mut aktion = Aktion::Nichts;
        let App { zustand, vorschau, .. } = self;
        let Zustand::KiEreignisse { erg, nr, name } = zustand else { return aktion };
        let gesamt = erg.ereignisse.len();
        let v = &erg.ereignisse[*nr];
        let e = &v.ereignis;
        ui.horizontal(|ui| {
            ui.heading(match e.art {
                ki::ereignisse::EreignisArt::Reise => "Reise erkannt",
                ki::ereignisse::EreignisArt::Ereignis => "Ereignis erkannt",
            });
            ui.label(RichText::new(format!("Vorschlag {} von {gesamt}", *nr + 1)).color(Color32::GRAY));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Fertig – zur Vorschau").on_hover_text("Übrige Vorschläge nicht zusammenfassen.").clicked()
                {
                    aktion = Aktion::KiZurVorschau;
                }
            });
        });
        ui.label(format!("{} – {} Fotos", e.zeitraum(), e.dateien.len()));
        ui.horizontal(|ui| {
            ui.label("Ordnername:");
            ui.add(egui::TextEdit::singleline(name).desired_width(360.0));
            ui.label(
                RichText::new(format!(
                    "-> Fotos\\{}\\{}\\{}",
                    ki::analyse::EREIGNIS_ORDNER,
                    e.von.format("%Y"),
                    e.ordnername(name)
                ))
                .small()
                .color(Color32::GRAY),
            );
        });
        ui.horizontal(|ui| {
            if ui.button(RichText::new("Als eigenen Ordner anlegen").strong()).clicked() {
                aktion = Aktion::KiEreignis(true);
            }
            if ui.button("Nicht zusammenfassen").clicked() {
                aktion = Aktion::KiEreignis(false);
            }
        });
        ui.separator();
        // Vorschau: bis zu 24 Fotos, gleichmäßig verteilt
        let schritt = (e.dateien.len() / 24).max(1);
        let pfade: Vec<PathBuf> =
            e.dateien.iter().step_by(schritt).take(24).map(|&i| erg.dateien[i].pfad.clone()).collect();
        let ctx = ui.ctx().clone();
        vorschau.abholen(&ctx);
        vorschau.anfordern(&ctx, &pfade);
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                for p in &pfade {
                    match vorschau.textur(p) {
                        Some(t) => {
                            ui.add(egui::Image::new(t).max_size(egui::vec2(150.0, 150.0)));
                        }
                        None => {
                            ui.add_sized([150.0, 150.0], egui::Label::new("lädt …"));
                        }
                    }
                }
            });
        });
        aktion
    }

    pub(super) fn ansicht_ki(&mut self, ui: &mut egui::Ui) -> Aktion {
        let mut aktion = Aktion::Nichts;
        ui.horizontal(|ui| {
            ui.heading("Themen mit KI sortieren");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Startseite").clicked() {
                    aktion = Aktion::Startseite;
                }
            });
        });
        ui.label("Die lokale KI ordnet Fotos und Dokumente nach Themen – auf Deutsch und Englisch, ganz ohne Internet. Eigene Fotos bleiben in Fotos\\JJJJ\\MM; herausgefiltert wird, was dazwischen stört.");
        ui.label(RichText::new("Was die KI nicht sicher erkennt, zeigt sie dir danach in Gruppen ähnlicher Bilder – du sagst, um was es sich handelt, und die KI merkt es sich. HEIC- und RAW-Fotos werden übersprungen. Verschoben wird erst nach der Vorschau und deiner Bestätigung.").small().color(Color32::GRAY));
        ui.add_space(8.0);
        if self.ansicht_themenwahl(ui) {
            self.einstellungen_speichern();
        }
        ui.add_space(8.0);
        ui.label(RichText::new("Ordner").strong());
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            let mut weg = None;
            if self.ki_ordner.is_empty() {
                ui.label(RichText::new("Kein Ordner gewählt.").italics().color(orange()));
            }
            for (i, p) in self.ki_ordner.iter().enumerate() {
                ui.horizontal(|ui| {
                    if ui.small_button("Entfernen").clicked() {
                        weg = Some(i);
                    }
                    ui.label(p.display().to_string());
                });
            }
            if let Some(i) = weg {
                self.ki_ordner.remove(i);
            }
            if ui.button("Ordner hinzufügen …").clicked() {
                if let Some(p) = rfd::FileDialog::new().set_title("Ordner für die Themen-Sortierung").pick_folder() {
                    if !self.ki_ordner.contains(&p) {
                        self.ki_ordner.push(p);
                    }
                }
            }
        });
        ui.label(
            RichText::new("Die Themenordner entstehen in diesen Ordnern, z. B. …\\Sortiert\\Fotos\\Screenshots.")
                .small()
                .color(Color32::GRAY),
        );
        ui.add_space(8.0);
        ui.label(RichText::new("KI-Modelle").strong());
        self.ki_status(ui);
        ui.add_space(12.0);
        let knopf = egui::Button::new(RichText::new("Analysieren und Vorschau erstellen").size(16.0))
            .min_size(egui::vec2(260.0, 34.0));
        if ui
            .add_enabled(!self.ki_ordner.is_empty() && self.datenbank.is_some(), knopf)
            .on_hover_text("Kann je nach Anzahl der Dateien und Modell länger dauern. Ergebnisse werden gespeichert.")
            .clicked()
        {
            aktion = Aktion::KiStarten;
        }
        aktion
    }
}

/// Pfad und Vorschaubild (Breite, Höhe, RGBA) – None, wenn nicht lesbar.
pub(super) type VorschauErgebnis = (PathBuf, Option<(u32, u32, Vec<u8>)>);

/// Vorschaubilder für die Rückfrage, im Hintergrund geladen [F34].
#[derive(Default)]
pub(super) struct Vorschaubilder {
    texturen: HashMap<PathBuf, egui::TextureHandle>,
    angefragt: HashSet<PathBuf>,
    auftrag: Option<Sender<PathBuf>>,
    ergebnisse: Option<Receiver<VorschauErgebnis>>,
}

impl Vorschaubilder {
    const GROESSE: u32 = 160;
    /// So viele Vorschaubilder bleiben höchstens im Speicher.
    const MAX: usize = 400;

    pub(super) fn anfordern(&mut self, ctx: &egui::Context, pfade: &[PathBuf]) {
        if self.auftrag.is_none() {
            let (tx, rx) = mpsc::channel::<PathBuf>();
            let (tx2, rx2) = mpsc::channel();
            let ctx = ctx.clone();
            thread::spawn(move || {
                while let Ok(p) = rx.recv() {
                    let b = ki::bild::vorschaubild(&p, Self::GROESSE);
                    if tx2.send((p, b)).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                }
            });
            self.auftrag = Some(tx);
            self.ergebnisse = Some(rx2);
        }
        if self.texturen.len() > Self::MAX {
            // nur die aktuell gezeigten behalten
            let jetzt: HashSet<&PathBuf> = pfade.iter().collect();
            self.texturen.retain(|p, _| jetzt.contains(p));
            self.angefragt.retain(|p| jetzt.contains(p));
        }
        for p in pfade {
            if self.angefragt.insert(p.clone()) {
                if let Some(tx) = &self.auftrag {
                    let _ = tx.send(p.clone());
                }
            }
        }
    }

    pub(super) fn abholen(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.ergebnisse else { return };
        while let Ok((p, b)) = rx.try_recv() {
            if let Some((w, h, rgba)) = b {
                let bild = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
                let t = ctx.load_texture(p.to_string_lossy(), bild, egui::TextureOptions::LINEAR);
                self.texturen.insert(p, t);
            }
        }
    }

    pub(super) fn textur(&self, p: &PathBuf) -> Option<&egui::TextureHandle> {
        self.texturen.get(p)
    }

    pub(super) fn leeren(&mut self) {
        self.texturen.clear();
        self.angefragt.clear();
    }
}

/// Eingabe für ein neues eigenes Thema.
#[derive(Default)]
pub(super) struct NeuesThema {
    pub name: String,
    pub foto: bool,
    pub beschreibung: String,
    pub stichwoerter: String,
}
