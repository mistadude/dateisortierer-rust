//! Grafische Oberfläche (egui), Stand M2:
//! Quellordner wählen -> Durchsuchen (mit Fortschritt/Abbruch/Fortsetzen)
//! -> Duplikatbericht. Ergebnisse werden in der Datenbank gespeichert.
//! REIN LESEND – es werden keine Dateien verändert (S11).

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::thread;

use eframe::egui::{self, Color32, RichText};
use kern::{format, Ergebnis, Fehlschlag, Fortschritt, ScanOptionen};

/// Nachrichten vom Hintergrund-Thread an die Oberfläche.
enum Nachricht {
    Fortschritt(Fortschritt),
    Fertig(Box<Ergebnis>),
    Fehlschlag(Fehlschlag),
}

enum Zustand {
    Bereit,
    Laeuft { rx: Receiver<Nachricht>, abbruch: Arc<AtomicBool>, letzter: Option<Fortschritt> },
    Fertig(Box<Ansicht>),
}

#[derive(PartialEq, Clone, Copy)]
enum Reiter {
    Duplikate,
    Hardlinks,
    Probleme,
}

/// Eine Zeile der Duplikatliste (für flüssiges Scrollen bei sehr vielen Einträgen).
#[derive(Clone, Copy)]
enum Zeile {
    Kopf(usize),
    Datei(usize, usize),
    Hardlink(usize, usize, usize),
}

struct Ansicht {
    ergebnis: Ergebnis,
    reiter: Reiter,
    filter: String,
    zeilen: Vec<Zeile>,
}

impl Ansicht {
    fn new(ergebnis: Ergebnis) -> Self {
        let mut a = Ansicht { ergebnis, reiter: Reiter::Duplikate, filter: String::new(), zeilen: Vec::new() };
        a.zeilen_bauen();
        a
    }

    fn zeilen_bauen(&mut self) {
        let f = self.filter.to_lowercase();
        self.zeilen.clear();
        for (gi, g) in self.ergebnis.gruppen.iter().enumerate() {
            if !f.is_empty()
                && !g.exemplare.iter().any(|x| {
                    x.datei.pfad.to_string_lossy().to_lowercase().contains(&f)
                        || x.hardlinks.iter().any(|h| h.to_string_lossy().to_lowercase().contains(&f))
                })
            {
                continue;
            }
            self.zeilen.push(Zeile::Kopf(gi));
            for (xi, x) in g.exemplare.iter().enumerate() {
                self.zeilen.push(Zeile::Datei(gi, xi));
                for hi in 0..x.hardlinks.len() {
                    self.zeilen.push(Zeile::Hardlink(gi, xi, hi));
                }
            }
        }
    }
}

pub struct App {
    quellen: Vec<PathBuf>,
    eingabe: String,
    leere_einbeziehen: bool,
    tiefenpruefung: bool,
    zustand: Zustand,
    meldung: Option<(String, bool)>, // (Text, ist_fehler)
    datenbank: Option<PathBuf>,
    /// Letzter Durchlauf wurde nicht beendet -> "Fortsetzen" anbieten [F4].
    unterbrochen: Option<(String, Vec<PathBuf>)>,
}

fn datenbank_pfad() -> Option<PathBuf> {
    plattform::datenordner().map(|d| d.join("dateisortierer.db"))
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        cc.egui_ctx.set_visuals(egui::Visuals::light());
        let mut app = App {
            quellen: Vec::new(),
            eingabe: String::new(),
            leere_einbeziehen: false,
            tiefenpruefung: false,
            zustand: Zustand::Bereit,
            meldung: None,
            datenbank: datenbank_pfad(),
            unterbrochen: None,
        };
        app.letzten_durchlauf_laden();
        app
    }

    /// Quellen des letzten Durchlaufs vorbelegen; unterbrochenen erkennen.
    fn letzten_durchlauf_laden(&mut self) {
        let Some(pfad) = &self.datenbank else {
            self.meldung = Some((
                "Datenordner des Programms nicht gefunden – Ergebnisse können nicht gespeichert werden.".into(),
                true,
            ));
            return;
        };
        if !pfad.exists() {
            return;
        }
        match datenbank::Datenbank::oeffnen(pfad).and_then(|db| db.letzter_scan()) {
            Ok(Some(s)) => {
                let quellen: Vec<PathBuf> = s.quellen.iter().map(PathBuf::from).collect();
                if s.status != "fertig" {
                    let wann = chrono::DateTime::from_timestamp(s.start, 0)
                        .map(|t| t.with_timezone(&chrono::Local).format("%d.%m.%Y %H:%M").to_string())
                        .unwrap_or_default();
                    self.unterbrochen = Some((wann, quellen.clone()));
                }
                if self.quellen.is_empty() {
                    self.quellen = quellen.into_iter().filter(|p| p.is_dir()).collect();
                }
            }
            Ok(None) => {}
            Err(e) => self.meldung = Some((format!("Datenbank konnte nicht geöffnet werden: {e}"), true)),
        }
    }

    /// `tiefen`: Tiefenprüfung für DIESEN Durchlauf. "Fortsetzen" ruft immer
    /// mit `false` auf – sonst würden bereits erarbeitete Ergebnisse verworfen.
    fn starten(&mut self, ctx: &egui::Context, tiefen: bool) {
        let Some(db) = self.datenbank.clone() else { return };
        let opt = ScanOptionen {
            quellen: self.quellen.clone(),
            ausschluss_ordner: Vec::new(),
            leere_dateien_einbeziehen: self.leere_einbeziehen,
            datenbank: db,
            tiefenpruefung: tiefen,
        };
        self.unterbrochen = None;
        // Tiefenprüfung gilt nur für einen Durchlauf, danach wieder aus.
        self.tiefenpruefung = false;
        let (tx, rx) = mpsc::channel();
        let abbruch = Arc::new(AtomicBool::new(false));
        let abbruch_t = abbruch.clone();
        let ctx_t = ctx.clone();
        thread::spawn(move || {
            let tx_f = tx.clone();
            let ctx_f = ctx_t.clone();
            let mut melde = move |f: Fortschritt| {
                let _ = tx_f.send(Nachricht::Fortschritt(f));
                ctx_f.request_repaint();
            };
            let r = kern::analysieren(&opt, &abbruch_t, &mut melde);
            let _ = tx.send(match r {
                Ok(e) => Nachricht::Fertig(Box::new(e)),
                Err(f) => Nachricht::Fehlschlag(f),
            });
            ctx_t.request_repaint();
        });
        self.meldung = None;
        self.zustand = Zustand::Laeuft { rx, abbruch, letzter: None };
    }

    fn nachrichten_abholen(&mut self) {
        let mut neu: Option<Zustand> = None;
        if let Zustand::Laeuft { rx, letzter, .. } = &mut self.zustand {
            while let Ok(n) = rx.try_recv() {
                match n {
                    Nachricht::Fortschritt(f) => *letzter = Some(f),
                    Nachricht::Fertig(e) => neu = Some(Zustand::Fertig(Box::new(Ansicht::new(*e)))),
                    Nachricht::Fehlschlag(Fehlschlag::Abgebrochen) => {
                        self.meldung = Some((
                            "Durchsuchen abgebrochen. Es wurde nichts verändert. Bisherige Ergebnisse sind gespeichert – \"Fortsetzen\" macht dort weiter.".into(),
                            false,
                        ));
                        neu = Some(Zustand::Bereit);
                    }
                    Nachricht::Fehlschlag(Fehlschlag::Datenbank(t)) => {
                        self.meldung = Some((format!("Fehler in der Datenbank: {t}"), true));
                        neu = Some(Zustand::Bereit);
                    }
                }
            }
        }
        if let Some(z) = neu {
            let war_abbruch = matches!(z, Zustand::Bereit);
            self.zustand = z;
            if war_abbruch {
                self.letzten_durchlauf_laden();
            }
        }
    }

    fn quelle_hinzufuegen(&mut self, p: PathBuf) {
        if !self.quellen.contains(&p) {
            self.quellen.push(p);
        }
    }

    // ---------- Ansichten ----------

    fn ansicht_bereit(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if let Some((wann, quellen)) = self.unterbrochen.clone() {
            let mut fortsetzen = false;
            egui::Frame::group(ui.style()).fill(Color32::from_rgb(255, 248, 225)).show(ui, |ui| {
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
                    self.starten(ctx, false);
                    return;
                }
            }
            ui.add_space(10.0);
        }
        ui.heading("1. Ordner auswählen");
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

        ui.add_space(8.0);
        ui.checkbox(&mut self.leere_einbeziehen, "Leere Dateien (0 Byte) ebenfalls als Duplikate zählen");
        ui.checkbox(&mut self.tiefenpruefung, "Tiefenprüfung: alle Dateien neu lesen (langsamer)")
            .on_hover_text("Normalerweise werden unveränderte Dateien aus früheren Suchen nicht erneut gelesen. Die Tiefenprüfung liest trotzdem alles neu – sinnvoll, wenn ein Programm Dateien verändert, ohne das Änderungsdatum anzupassen.");
        ui.add_space(12.0);

        ui.heading("2. Durchsuchen");
        ui.label("System-, Programm- und Papierkorbordner werden automatisch übersprungen. Es werden keine Dateien verändert.");
        ui.add_space(6.0);
        let knopf = egui::Button::new(RichText::new("Duplikate suchen").size(16.0)).min_size(egui::vec2(200.0, 34.0));
        if ui.add_enabled(!self.quellen.is_empty() && self.datenbank.is_some(), knopf).clicked() {
            let tiefen = self.tiefenpruefung;
            self.starten(ctx, tiefen);
        }
    }

    fn ansicht_laeuft(&mut self, ui: &mut egui::Ui) {
        let Zustand::Laeuft { abbruch, letzter, .. } = &self.zustand else { return };
        ui.heading("Durchsuchen läuft …");
        ui.add_space(8.0);
        match letzter {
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
        let schon = abbruch.load(Ordering::Relaxed);
        if ui.add_enabled(!schon, egui::Button::new("Abbrechen")).clicked() {
            abbruch.store(true, Ordering::Relaxed);
        }
        if schon {
            ui.label("Wird abgebrochen …");
        }
    }

    fn ansicht_fertig(&mut self, ui: &mut egui::Ui) {
        let mut neuer_scan = false;
        let mut meldung = None;
        let Zustand::Fertig(a) = &mut self.zustand else { return };
        let e = &a.ergebnis;

        ui.horizontal(|ui| {
            ui.heading("Ergebnis");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Neue Suche").clicked() {
                    neuer_scan = true;
                }
                if ui.button("Bericht als HTML speichern …").clicked() {
                    meldung = speichern(e, "html");
                }
                if ui.button("Bericht als CSV (Excel) speichern …").clicked() {
                    meldung = speichern(e, "csv");
                }
            });
        });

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
            ui.label(
                RichText::new(format::groesse(e.platzgewinn_gesamt())).strong().color(Color32::from_rgb(0, 110, 0)),
            );
            ui.label("Probleme:");
            let n = e.fehler.len() as u64;
            ui.label(RichText::new(format::zahl(n)).color(if n > 0 {
                Color32::from_rgb(170, 90, 0)
            } else {
                Color32::GRAY
            }));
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
        ui.label(
            RichText::new("Es wurde nichts verändert. Das Verschieben von Duplikaten in die Quarantäne folgt in einer späteren Version.")
                .small()
                .color(Color32::GRAY),
        );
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
                ui.horizontal(|ui| {
                    ui.label("Filter:");
                    if ui
                        .add(
                            egui::TextEdit::singleline(&mut a.filter)
                                .hint_text("Teil eines Pfads, z. B. Urlaub")
                                .desired_width(300.0),
                        )
                        .changed()
                    {
                        a.zeilen_bauen();
                    }
                });
                if a.ergebnis.gruppen.is_empty() {
                    ui.label("Keine Duplikate gefunden.");
                }
                let zeilenhoehe = ui.text_style_height(&egui::TextStyle::Body) + 4.0;
                let e = &a.ergebnis;
                egui::ScrollArea::both().auto_shrink([false, false]).show_rows(
                    ui,
                    zeilenhoehe,
                    a.zeilen.len(),
                    |ui, bereich| {
                        for z in &a.zeilen[bereich] {
                            match *z {
                                Zeile::Kopf(gi) => {
                                    let g = &e.gruppen[gi];
                                    ui.label(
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
                                    let x = &e.gruppen[gi].exemplare[xi];
                                    ui.horizontal(|ui| {
                                        ui.add_space(16.0);
                                        ui.label(
                                            RichText::new(format::zeitpunkt(x.datei.geaendert))
                                                .monospace()
                                                .color(Color32::GRAY),
                                        );
                                        ui.label(x.datei.pfad.display().to_string());
                                    });
                                }
                                Zeile::Hardlink(gi, xi, hi) => {
                                    let p = &e.gruppen[gi].exemplare[xi].hardlinks[hi];
                                    ui.horizontal(|ui| {
                                        ui.add_space(40.0);
                                        ui.label(
                                            RichText::new(format!("↳ Hardlink (gleiche Datei): {}", p.display()))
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
                if e.fehler.is_empty() {
                    ui.label("Keine Fehler.");
                }
                let zeilenhoehe = ui.text_style_height(&egui::TextStyle::Body) + 4.0;
                egui::ScrollArea::both().auto_shrink([false, false]).show_rows(
                    ui,
                    zeilenhoehe,
                    e.fehler.len(),
                    |ui, bereich| {
                        for f in &e.fehler[bereich] {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(&f.meldung).color(Color32::from_rgb(170, 90, 0)));
                                ui.label(f.pfad.display().to_string());
                            });
                        }
                    },
                );
            }
        }

        if let Some(m) = meldung {
            self.meldung = Some(m);
        }
        if neuer_scan {
            self.zustand = Zustand::Bereit;
            self.meldung = None;
        }
    }
}

/// Bericht speichern; liefert eine Meldung für die Statuszeile.
fn speichern(e: &Ergebnis, art: &str) -> Option<(String, bool)> {
    let name = format!("Duplikatbericht_{}.{art}", e.zeitpunkt.format("%Y-%m-%d_%H%M"));
    let pfad = rfd::FileDialog::new()
        .set_title("Bericht speichern")
        .set_file_name(&name)
        .add_filter(if art == "csv" { "CSV (Excel)" } else { "HTML (Browser)" }, &[art])
        .save_file()?;
    let inhalt = if art == "csv" { kern::bericht::csv(e) } else { kern::bericht::html(e) };
    Some(match std::fs::write(&pfad, inhalt) {
        Ok(()) => (format!("Bericht gespeichert: {}", pfad.display()), false),
        Err(err) => (format!("Bericht konnte nicht gespeichert werden: {err}"), true),
    })
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.nachrichten_abholen();

        egui::Panel::top("kopf").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Dateisortierer").size(20.0).strong());
                ui.label(
                    RichText::new(concat!("Version ", env!("CARGO_PKG_VERSION"), " – Duplikatsuche (nur lesen)"))
                        .color(Color32::GRAY),
                );
            });
        });

        egui::Panel::bottom("status").show(ui, |ui| match &self.meldung {
            Some((t, true)) => {
                ui.label(RichText::new(t).color(Color32::from_rgb(180, 0, 0)));
            }
            Some((t, false)) => {
                ui.label(t);
            }
            None => {
                ui.label(RichText::new("Bereit.").color(Color32::GRAY));
            }
        });

        egui::CentralPanel::default().show(ui, |ui| match self.zustand {
            Zustand::Bereit => self.ansicht_bereit(ui, &ctx),
            Zustand::Laeuft { .. } => self.ansicht_laeuft(ui),
            Zustand::Fertig(_) => self.ansicht_fertig(ui),
        });
    }
}
