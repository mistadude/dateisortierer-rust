//! Grafische Oberfläche (egui), Stand M3:
//! Ordner wählen -> Durchsuchen (Fortschritt/Abbruch/Fortsetzen) -> Duplikate
//! mit Auswahl, welches Exemplar bleibt -> Vorschau (Trockenlauf) -> nach
//! Bestätigung in die Quarantäne verschieben -> Rückgängig / Quarantäne leeren.
//!
//! Dateien werden NUR nach ausdrücklicher Bestätigung bewegt (S1, S11).

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread;

use eframe::egui::{self, Color32, RichText};
use kern::aktionen::{self, Auswahl, LaufArt, LaufBericht, Plan, QuarantaeneLauf};
use kern::{format, Ergebnis, Fehler, Fehlschlag, Fortschritt, ScanOptionen};

const ORANGE: Color32 = Color32::from_rgb(170, 90, 0);
const ROT: Color32 = Color32::from_rgb(180, 0, 0);
const GRUEN: Color32 = Color32::from_rgb(0, 110, 0);

/// Nachrichten vom Hintergrund-Thread an die Oberfläche.
enum Nachricht {
    Fortschritt(Fortschritt),
    SucheFertig(Box<Ergebnis>),
    AusfuehrungFertig(Box<LaufBericht>),
    Fehlschlag(Fehlschlag),
}

/// Ein laufender Hintergrund-Vorgang.
struct Vorgang {
    rx: Receiver<Nachricht>,
    abbruch: Arc<AtomicBool>,
    letzter: Option<Fortschritt>,
}

enum Zustand {
    Bereit,
    Sucht(Vorgang),
    Ergebnis(Box<Ansicht>),
    Vorschau { plan: Box<Plan>, zurueck: Option<Box<Ansicht>>, bestaetigen: bool },
    Fuehrt(Vorgang, LaufArt),
    Bericht { bericht: Box<LaufBericht>, art: LaufArt },
    Quarantaene { liste: Vec<QuarantaeneLauf>, loeschen: Option<usize> },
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
    /// je Gruppe: (bearbeiten?, Index des zu behaltenden Exemplars)
    auswahl: Vec<(bool, usize)>,
}

impl Ansicht {
    fn new(ergebnis: Ergebnis) -> Self {
        let auswahl = ergebnis.gruppen.iter().map(|g| (true, aktionen::standard_behalten(g))).collect();
        let mut a = Ansicht { ergebnis, reiter: Reiter::Duplikate, filter: String::new(), zeilen: Vec::new(), auswahl };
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

    /// Ausgewählte Gruppen als Auswahl für den Plan, plus Anzahl/Größe.
    fn auswahl(&self) -> (Vec<Auswahl>, u64, u64) {
        let mut v = Vec::new();
        let (mut n, mut b) = (0, 0);
        for (gi, (aktiv, behalten)) in self.auswahl.iter().enumerate() {
            if *aktiv {
                v.push(Auswahl { gruppe: gi, behalten: *behalten });
                let g = &self.ergebnis.gruppen[gi];
                n += g.exemplare.len() as u64 - 1;
                b += g.platzgewinn();
            }
        }
        (v, n, b)
    }
}

/// Was nach dem Zeichnen einer Ansicht passieren soll (vermeidet
/// Konflikte beim gleichzeitigen Lesen und Ändern des Zustands).
enum Aktion {
    Nichts,
    NeueSuche,
    Startseite,
    QuarantaeneZeigen,
    Planen,
    ZurueckZumErgebnis,
    Ausfuehren,
    Rueckgaengig(i64),
    Leeren(usize),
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
    /// Meldungen der Aufräumarbeiten nach einem Absturz [S8].
    absturz_meldungen: Vec<String>,
}

fn datenbank_pfad() -> Option<PathBuf> {
    plattform::datenordner().map(|d| d.join("dateisortierer.db"))
}

fn fehlschlag_text(f: &Fehlschlag) -> String {
    match f {
        Fehlschlag::Abgebrochen => "Abgebrochen.".into(),
        Fehlschlag::Datenbank(t) => format!("Fehler in der Datenbank: {t}"),
    }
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
            absturz_meldungen: Vec::new(),
        };
        // Zuerst unterbrochene Dateiaktionen sauber abschließen [S8]
        if let Some(db) = &app.datenbank {
            match aktionen::nach_absturz_aufraeumen(db) {
                Ok(m) => app.absturz_meldungen = m,
                Err(f) => app.meldung = Some((fehlschlag_text(&f), true)),
            }
        }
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

    /// Startet einen Hintergrund-Thread und liefert den Vorgang.
    fn hintergrund(
        ctx: &egui::Context,
        arbeit: impl FnOnce(&AtomicBool, &mut dyn FnMut(Fortschritt)) -> Nachricht + Send + 'static,
    ) -> Vorgang {
        let (tx, rx): (Sender<Nachricht>, Receiver<Nachricht>) = mpsc::channel();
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
            let n = arbeit(&abbruch_t, &mut melde);
            let _ = tx.send(n);
            ctx_t.request_repaint();
        });
        Vorgang { rx, abbruch, letzter: None }
    }

    /// `tiefen`: Tiefenprüfung für DIESEN Durchlauf. "Fortsetzen" ruft immer
    /// mit `false` auf – sonst würden bereits erarbeitete Ergebnisse verworfen.
    fn suche_starten(&mut self, ctx: &egui::Context, tiefen: bool) {
        let Some(db) = self.datenbank.clone() else { return };
        let opt = ScanOptionen {
            quellen: self.quellen.clone(),
            ausschluss_ordner: Vec::new(),
            leere_dateien_einbeziehen: self.leere_einbeziehen,
            datenbank: db,
            tiefenpruefung: tiefen,
        };
        self.unterbrochen = None;
        self.tiefenpruefung = false; // gilt nur für einen Durchlauf
        self.meldung = None;
        let v = Self::hintergrund(ctx, move |abbruch, melde| match kern::analysieren(&opt, abbruch, melde) {
            Ok(e) => Nachricht::SucheFertig(Box::new(e)),
            Err(f) => Nachricht::Fehlschlag(f),
        });
        self.zustand = Zustand::Sucht(v);
    }

    fn ausfuehrung_starten(&mut self, ctx: &egui::Context, plan: Plan) {
        let Some(db) = self.datenbank.clone() else { return };
        let art = plan.art;
        let v = Self::hintergrund(ctx, move |abbruch, melde| match aktionen::ausfuehren(&plan, &db, abbruch, melde) {
            Ok(b) => Nachricht::AusfuehrungFertig(Box::new(b)),
            Err(f) => Nachricht::Fehlschlag(f),
        });
        self.meldung = None;
        self.zustand = Zustand::Fuehrt(v, art);
    }

    fn nachrichten_abholen(&mut self) {
        let (vorgang, art) = match &mut self.zustand {
            Zustand::Sucht(v) => (v, None),
            Zustand::Fuehrt(v, a) => (v, Some(*a)),
            _ => return,
        };
        let mut neu: Option<Zustand> = None;
        while let Ok(n) = vorgang.rx.try_recv() {
            match n {
                Nachricht::Fortschritt(f) => vorgang.letzter = Some(f),
                Nachricht::SucheFertig(e) => neu = Some(Zustand::Ergebnis(Box::new(Ansicht::new(*e)))),
                Nachricht::AusfuehrungFertig(b) => {
                    neu = Some(Zustand::Bericht { bericht: b, art: art.unwrap_or(LaufArt::Quarantaene) })
                }
                Nachricht::Fehlschlag(Fehlschlag::Abgebrochen) => {
                    self.meldung = Some((
                        "Durchsuchen abgebrochen. Es wurde nichts verändert. Bisherige Ergebnisse sind gespeichert – \"Fortsetzen\" macht dort weiter.".into(),
                        false,
                    ));
                    neu = Some(Zustand::Bereit);
                }
                Nachricht::Fehlschlag(f) => {
                    self.meldung = Some((fehlschlag_text(&f), true));
                    neu = Some(Zustand::Bereit);
                }
            }
        }
        if let Some(z) = neu {
            let zur_startseite = matches!(z, Zustand::Bereit);
            self.zustand = z;
            if zur_startseite {
                self.letzten_durchlauf_laden();
            }
        }
    }

    fn quelle_hinzufuegen(&mut self, p: PathBuf) {
        if !self.quellen.contains(&p) {
            self.quellen.push(p);
        }
    }

    fn quarantaene_laden(&mut self) {
        let liste = match &self.datenbank {
            Some(db) => match aktionen::quarantaene_laeufe(db) {
                Ok(l) => l,
                Err(f) => {
                    self.meldung = Some((fehlschlag_text(&f), true));
                    Vec::new()
                }
            },
            None => Vec::new(),
        };
        self.zustand = Zustand::Quarantaene { liste, loeschen: None };
    }

    fn aktion_ausfuehren(&mut self, a: Aktion, ctx: &egui::Context) {
        match a {
            Aktion::Nichts => {}
            Aktion::NeueSuche => {
                if self.quellen.is_empty() {
                    self.zustand = Zustand::Bereit;
                } else {
                    self.suche_starten(ctx, false);
                }
            }
            Aktion::Startseite => {
                self.zustand = Zustand::Bereit;
                self.letzten_durchlauf_laden();
            }
            Aktion::QuarantaeneZeigen => self.quarantaene_laden(),
            Aktion::Planen => {
                if let Zustand::Ergebnis(a) = std::mem::replace(&mut self.zustand, Zustand::Bereit) {
                    let (auswahl, _, _) = a.auswahl();
                    let plan = aktionen::quarantaene_planen(&a.ergebnis, &auswahl, None);
                    self.zustand = Zustand::Vorschau { plan: Box::new(plan), zurueck: Some(a), bestaetigen: false };
                }
            }
            Aktion::ZurueckZumErgebnis => {
                if let Zustand::Vorschau { zurueck: Some(a), .. } =
                    std::mem::replace(&mut self.zustand, Zustand::Bereit)
                {
                    self.zustand = Zustand::Ergebnis(a);
                } else {
                    self.quarantaene_laden();
                }
            }
            Aktion::Ausfuehren => {
                if let Zustand::Vorschau { plan, .. } = std::mem::replace(&mut self.zustand, Zustand::Bereit) {
                    self.ausfuehrung_starten(ctx, *plan);
                }
            }
            Aktion::Rueckgaengig(lauf) => {
                if let Some(db) = &self.datenbank {
                    match aktionen::rueckgaengig_planen(db, lauf) {
                        Ok(plan) => {
                            self.zustand = Zustand::Vorschau { plan: Box::new(plan), zurueck: None, bestaetigen: false }
                        }
                        Err(f) => self.meldung = Some((fehlschlag_text(&f), true)),
                    }
                }
            }
            Aktion::Leeren(i) => {
                let lauf = match &self.zustand {
                    Zustand::Quarantaene { liste, .. } => liste.get(i).map(|l| l.lauf.id),
                    _ => None,
                };
                if let (Some(lauf), Some(db)) = (lauf, self.datenbank.clone()) {
                    match aktionen::quarantaene_leeren(&db, lauf) {
                        Ok(b) => {
                            let mut t = format!(
                                "Endgültig gelöscht: {} Dateien ({}).",
                                format::zahl(b.erfolgreich),
                                format::groesse(b.bytes)
                            );
                            if !b.fehler.is_empty() {
                                t += &format!(" {} Dateien konnten nicht gelöscht werden.", b.fehler.len());
                            }
                            self.meldung = Some((t, !b.fehler.is_empty()));
                        }
                        Err(f) => self.meldung = Some((fehlschlag_text(&f), true)),
                    }
                    self.quarantaene_laden();
                }
            }
        }
    }

    // ------------------------------------------------------- Ansichten --

    fn ansicht_bereit(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) -> Aktion {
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
                    self.suche_starten(ctx, false);
                    return Aktion::Nichts;
                }
            }
            ui.add_space(10.0);
        }
        let mut aktion = Aktion::Nichts;
        ui.horizontal(|ui| {
            ui.heading("1. Ordner auswählen");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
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

        ui.add_space(8.0);
        ui.checkbox(&mut self.leere_einbeziehen, "Leere Dateien (0 Byte) ebenfalls als Duplikate zählen");
        ui.checkbox(&mut self.tiefenpruefung, "Tiefenprüfung: alle Dateien neu lesen (langsamer)").on_hover_text(
            "Normalerweise werden unveränderte Dateien aus früheren Suchen nicht erneut gelesen. Die Tiefenprüfung liest trotzdem alles neu – sinnvoll, wenn ein Programm Dateien verändert, ohne das Änderungsdatum anzupassen.",
        );
        ui.add_space(12.0);

        ui.heading("2. Durchsuchen");
        ui.label("System-, Programm- und Papierkorbordner werden automatisch übersprungen. Beim Suchen werden keine Dateien verändert.");
        ui.add_space(6.0);
        let knopf = egui::Button::new(RichText::new("Duplikate suchen").size(16.0)).min_size(egui::vec2(200.0, 34.0));
        if ui.add_enabled(!self.quellen.is_empty() && self.datenbank.is_some(), knopf).clicked() {
            let tiefen = self.tiefenpruefung;
            self.suche_starten(ctx, tiefen);
        }
        aktion
    }

    fn ansicht_vorgang(ui: &mut egui::Ui, v: &Vorgang, titel: &str, abbrechen_text: &str) {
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

    fn ansicht_ergebnis(a: &mut Ansicht, ui: &mut egui::Ui) -> (Aktion, Option<(String, bool)>) {
        let mut aktion = Aktion::Nichts;
        let mut meldung = None;
        let (_, n_auswahl, b_auswahl) = a.auswahl();

        ui.horizontal(|ui| {
            ui.heading("Ergebnis");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Startseite").clicked() {
                    aktion = Aktion::Startseite;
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
            ui.label(RichText::new(format::groesse(e.platzgewinn_gesamt())).strong().color(GRUEN));
            ui.label("Probleme:");
            let n = e.fehler.len() as u64;
            ui.label(RichText::new(format::zahl(n)).color(if n > 0 { ORANGE } else { Color32::GRAY }));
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
                                            ("behalten", GRUEN)
                                        } else {
                                            ("Quarantäne", ORANGE)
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

    fn ansicht_vorschau(
        plan: &Plan,
        bestaetigen: &mut bool,
        hat_zurueck: bool,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
    ) -> Aktion {
        let mut aktion = Aktion::Nichts;
        let (titel, verb) = match plan.art {
            LaufArt::Quarantaene => ("Vorschau: Duplikate in die Quarantäne verschieben", "Jetzt verschieben"),
            LaufArt::Rueckgaengig => ("Vorschau: Dateien aus der Quarantäne zurückholen", "Jetzt zurückholen"),
        };
        ui.heading(titel);
        ui.label(RichText::new("Trockenlauf – es wurde noch nichts verändert.").strong().color(GRUEN));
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
                Color32::GRAY
            } else {
                ORANGE
            }));
            ui.end_row();
        });
        for o in &plan.zielordner {
            ui.label(RichText::new(format!("Quarantäne-Ordner: {}", o.display())).small().color(Color32::GRAY));
        }
        if plan.art == LaufArt::Quarantaene {
            ui.label(
                RichText::new(
                    "Die Dateien werden nur verschoben, nicht gelöscht. Sie lassen sich jederzeit zurückholen.",
                )
                .small()
                .color(Color32::GRAY),
            );
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui.button(if hat_zurueck { "Zurück zur Auswahl" } else { "Zurück" }).clicked() {
                aktion = Aktion::ZurueckZumErgebnis;
            }
            let knopf = egui::Button::new(RichText::new(verb).strong());
            if ui.add_enabled(!plan.aktionen.is_empty(), knopf).clicked() {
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
        let zeilenhoehe = ui.text_style_height(&egui::TextStyle::Body) + 4.0;
        egui::ScrollArea::both().auto_shrink([false, false]).show_rows(
            ui,
            zeilenhoehe,
            plan.aktionen.len(),
            |ui, bereich| {
                for a in &plan.aktionen[bereich.clone()] {
                    ui.horizontal(|ui| {
                        ui.label(a.quelle.display().to_string());
                        ui.label(RichText::new("nach").strong());
                        ui.label(RichText::new(a.ziel.display().to_string()).color(Color32::GRAY));
                    });
                }
            },
        );

        if *bestaetigen {
            let antwort = egui::Modal::new(egui::Id::unique("bestaetigen")).show(ctx, |ui| {
                ui.set_width(420.0);
                ui.heading("Bitte bestätigen");
                ui.label(format!(
                    "{} Dateien ({}) werden {}.",
                    format::zahl(plan.aktionen.len() as u64),
                    format::groesse(plan.bytes()),
                    match plan.art {
                        LaufArt::Quarantaene => "in die Quarantäne verschoben",
                        LaufArt::Rueckgaengig => "an ihren Ursprungsort zurückgeholt",
                    }
                ));
                ui.label("Jeder Schritt wird protokolliert und kann rückgängig gemacht werden.");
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

    fn ansicht_bericht(b: &LaufBericht, art: LaufArt, ui: &mut egui::Ui) -> Aktion {
        let mut aktion = Aktion::Nichts;
        let titel = match art {
            LaufArt::Quarantaene => "In die Quarantäne verschoben",
            LaufArt::Rueckgaengig => "Aus der Quarantäne zurückgeholt",
        };
        ui.heading(titel);
        ui.add_space(6.0);
        egui::Grid::new("bericht").num_columns(2).spacing([24.0, 4.0]).show(ui, |ui| {
            ui.label("Erfolgreich:");
            ui.label(
                RichText::new(format!("{} Dateien ({})", format::zahl(b.erfolgreich), format::groesse(b.bytes)))
                    .strong()
                    .color(GRUEN),
            );
            ui.end_row();
            ui.label("Fehler:");
            ui.label(RichText::new(format::zahl(b.fehler.len() as u64)).color(if b.fehler.is_empty() {
                Color32::GRAY
            } else {
                ORANGE
            }));
            ui.end_row();
            if b.nicht_ausgefuehrt > 0 {
                ui.label("Wegen Abbruch nicht ausgeführt:");
                ui.label(format::zahl(b.nicht_ausgefuehrt));
                ui.end_row();
            }
            ui.label("Dauer:");
            ui.label(format::dauer(b.dauer));
            ui.end_row();
        });
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if art == LaufArt::Quarantaene && b.erfolgreich > 0 && ui.button("Rückgängig machen …").clicked() {
                aktion = Aktion::Rueckgaengig(b.lauf_id);
            }
            if ui.button("Quarantäne verwalten …").clicked() {
                aktion = Aktion::QuarantaeneZeigen;
            }
            if ui.button("Erneut suchen").clicked() {
                aktion = Aktion::NeueSuche;
            }
            if ui.button("Startseite").clicked() {
                aktion = Aktion::Startseite;
            }
        });
        ui.separator();
        fehlerliste(ui, &b.fehler, "");
        aktion
    }

    fn ansicht_quarantaene(
        liste: &[QuarantaeneLauf],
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
            });
        });
        ui.label("Hier liegen Dateien, die als Duplikate aussortiert wurden. Sie können zurückgeholt oder endgültig gelöscht werden.");
        ui.separator();
        if liste.is_empty() {
            ui.label(RichText::new("Die Quarantäne ist leer.").italics().color(Color32::GRAY));
        }
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for (i, q) in liste.iter().enumerate() {
                egui::Frame::group(ui.style()).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.label(
                        RichText::new(format!(
                            "{} – {} Dateien ({})",
                            q.zeitpunkt,
                            format::zahl(q.lauf.anzahl),
                            format::groesse(q.lauf.bytes)
                        ))
                        .strong(),
                    );
                    for o in &q.ordner {
                        ui.label(RichText::new(o.display().to_string()).small().color(Color32::GRAY));
                    }
                    ui.horizontal(|ui| {
                        if ui.button("Zurückholen …").clicked() {
                            aktion = Aktion::Rueckgaengig(q.lauf.id);
                        }
                        if ui.button(RichText::new("Endgültig löschen …").color(ROT)).clicked() {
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
                ui.heading(RichText::new("Endgültig löschen?").color(ROT));
                ui.label(format!(
                    "{} Dateien ({}) aus der Quarantäne vom {} werden ENDGÜLTIG gelöscht.",
                    format::zahl(q.lauf.anzahl),
                    format::groesse(q.lauf.bytes),
                    q.zeitpunkt
                ));
                ui.label("Das kann nicht rückgängig gemacht werden. Die behaltenen Exemplare bleiben unangetastet.");
                ui.add_space(8.0);
                let mut r = None;
                ui.horizontal(|ui| {
                    if ui.button("Abbrechen").clicked() {
                        r = Some(false);
                    }
                    if ui.button(RichText::new("Endgültig löschen").color(ROT).strong()).clicked() {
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
}

fn fehlerliste(ui: &mut egui::Ui, fehler: &[Fehler], leer: &str) {
    if fehler.is_empty() {
        if !leer.is_empty() {
            ui.label(leer);
        }
        return;
    }
    let zeilenhoehe = ui.text_style_height(&egui::TextStyle::Body) + 4.0;
    egui::ScrollArea::both().id_salt("fehler").auto_shrink([false, true]).max_height(260.0).show_rows(
        ui,
        zeilenhoehe,
        fehler.len(),
        |ui, bereich| {
            for f in &fehler[bereich] {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&f.meldung).color(ORANGE));
                    ui.label(f.pfad.display().to_string());
                });
            }
        },
    );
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
                ui.label(RichText::new(concat!("Version ", env!("CARGO_PKG_VERSION"))).color(Color32::GRAY));
            });
        });

        egui::Panel::bottom("status").show(ui, |ui| match &self.meldung {
            Some((t, true)) => {
                ui.label(RichText::new(t).color(ROT));
            }
            Some((t, false)) => {
                ui.label(t);
            }
            None => {
                ui.label(RichText::new("Bereit.").color(Color32::GRAY));
            }
        });

        let mut aktion = Aktion::Nichts;
        egui::CentralPanel::default().show(ui, |ui| {
            aktion = match &mut self.zustand {
                Zustand::Bereit => self.ansicht_bereit(ui, &ctx),
                Zustand::Sucht(v) => {
                    Self::ansicht_vorgang(ui, v, "Durchsuchen läuft …", "Beim Durchsuchen wird nichts verändert.");
                    Aktion::Nichts
                }
                Zustand::Ergebnis(a) => {
                    let (ak, m) = Self::ansicht_ergebnis(a, ui);
                    if m.is_some() {
                        self.meldung = m;
                    }
                    ak
                }
                Zustand::Vorschau { plan, zurueck, bestaetigen } => {
                    Self::ansicht_vorschau(plan, bestaetigen, zurueck.is_some(), ui, &ctx)
                }
                Zustand::Fuehrt(v, _) => {
                    Self::ansicht_vorgang(
                        ui,
                        v,
                        "Dateien werden verschoben …",
                        "Abbrechen wirkt nach der aktuellen Datei – nie mitten in einer Datei.",
                    );
                    Aktion::Nichts
                }
                Zustand::Bericht { bericht, art } => Self::ansicht_bericht(bericht, *art, ui),
                Zustand::Quarantaene { liste, loeschen } => Self::ansicht_quarantaene(liste, loeschen, ui, &ctx),
            };
        });
        self.aktion_ausfuehren(aktion, &ctx);

        // Meldungen nach einem Absturz einmalig anzeigen [S8]
        if !self.absturz_meldungen.is_empty() {
            let r = egui::Modal::new(egui::Id::unique("absturz")).show(&ctx, |ui| {
                ui.set_width(560.0);
                ui.heading("Unterbrochene Dateiaktionen wurden aufgeräumt");
                ui.label("Das Programm wurde zuletzt während des Verschiebens beendet (z. B. Absturz, Stromausfall, Kabel gezogen). Folgendes wurde sicher abgeschlossen oder zurückgerollt:");
                egui::ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
                    for m in &self.absturz_meldungen {
                        ui.label(RichText::new(m).small());
                    }
                });
                ui.button("OK").clicked()
            });
            if r.inner || r.should_close() {
                self.absturz_meldungen.clear();
            }
        }
    }
}
