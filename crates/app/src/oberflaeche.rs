//! Grafische Oberfläche (egui), Stand M4:
//! Ordner wählen -> Durchsuchen -> Duplikate (Auswahl, was bleibt) ->
//! Quarantäne -> Sortieren nach Typ und Datum. Jede Änderung erst nach
//! Vorschau (Trockenlauf) und Bestätigung (S1, S11). Dazu: Quarantäne
//! verwalten, Verlauf mit Rückgängig, Einstellungen.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread;

use datenbank::LaufEintrag;
use eframe::egui::{self, Color32, RichText};
use kern::aktionen::{self, Auswahl, LaufArt, LaufBericht, Plan, QuarantaeneOrt};
use kern::quarantaene::{self, QuarantaeneOrdner};
use kern::sortieren::{self, Ziel};
use kern::speicherort::{self, DbOrt};
use kern::{format, Ergebnis, Fehler, Fehlschlag, Fortschritt, ScanOptionen};

const ORANGE: Color32 = Color32::from_rgb(170, 90, 0);
const ROT: Color32 = Color32::from_rgb(180, 0, 0);
const GRUEN: Color32 = Color32::from_rgb(0, 110, 0);

/// Nachrichten vom Hintergrund-Thread an die Oberfläche.
enum Nachricht {
    Fortschritt(Fortschritt),
    SucheFertig(Box<Ergebnis>),
    PlanFertig(Box<Plan>),
    AusfuehrungFertig(Box<LaufBericht>),
    Fehlschlag(Fehlschlag),
}

/// Ein laufender Hintergrund-Vorgang.
struct Vorgang {
    rx: Receiver<Nachricht>,
    abbruch: Arc<AtomicBool>,
    letzter: Option<Fortschritt>,
    /// Beginn der aktuellen Phase: (Phase, Zeitpunkt, Stand zu Beginn) – für die Restzeit [F3]
    phase_start: Option<(kern::Phase, std::time::Instant, u64)>,
}

impl Vorgang {
    fn fortschritt(&mut self, f: Fortschritt) {
        let stand = if f.bytes_gesamt > 0 { f.bytes_erledigt } else { f.dateien_erledigt };
        if self.phase_start.map(|(p, _, _)| p) != Some(f.phase) {
            self.phase_start = Some((f.phase, std::time::Instant::now(), stand));
        }
        self.letzter = Some(f);
    }

    /// Geschätzte Restzeit der aktuellen Phase [F3] – erst nach einigen
    /// Sekunden, damit die Schätzung nicht wild springt.
    fn restzeit(&self) -> Option<std::time::Duration> {
        let f = self.letzter.as_ref()?;
        let (_, start, stand0) = self.phase_start?;
        let (stand, gesamt) = if f.bytes_gesamt > 0 {
            (f.bytes_erledigt, f.bytes_gesamt)
        } else {
            (f.dateien_erledigt, f.dateien_gesamt)
        };
        let vergangen = start.elapsed();
        if gesamt == 0 || stand <= stand0 || vergangen.as_secs() < 3 {
            return None;
        }
        let rate = (stand - stand0) as f64 / vergangen.as_secs_f64();
        Some(std::time::Duration::from_secs_f64(gesamt.saturating_sub(stand) as f64 / rate))
    }
}

/// Wohin "Zurück" aus der Vorschau führt.
enum Zurueck {
    Ergebnis(Box<Ansicht>),
    Sortieren,
    Quarantaene,
    Verlauf,
    Startseite,
}

enum Zustand {
    Bereit,
    Sucht(Vorgang),
    Ergebnis(Box<Ansicht>),
    Sortieren,
    Planen(Vorgang),
    Vorschau { plan: Box<Plan>, zurueck: Zurueck, bestaetigen: bool },
    Fuehrt(Vorgang, LaufArt),
    Bericht { bericht: Box<LaufBericht>, art: LaufArt },
    Quarantaene { liste: Vec<QuarantaeneOrdner>, loeschen: Option<usize> },
    Verlauf { liste: Vec<(LaufEintrag, String)> },
    Einstellungen { umzug: Option<DbOrt> },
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
    fn new(ergebnis: Ergebnis, bevorzugt: &[PathBuf]) -> Self {
        let auswahl = ergebnis.gruppen.iter().map(|g| (true, aktionen::standard_behalten(g, bevorzugt))).collect();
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
    QuarantaeneOrtHinzufuegen,
    Planen,
    Zurueck,
    Ausfuehren,
    /// Sortier-Lauf zurückdrehen (Journal in der Datenbank)
    Rueckgaengig(i64),
    /// Quarantäne-Ordner zurückholen (Journal auf der Platte)
    Zurueckholen(Vec<PathBuf>),
    Leeren(usize),
    SortierenZeigen,
    SortierPlanStarten,
    VerlaufZeigen,
    EinstellungenZeigen,
    DbUmziehen(DbOrt, bool),
    LaufFortsetzen(i64),
    LaufVerwerfen(i64),
}

/// Einstellungen, die in der Datenbank gespeichert werden.
struct Einstellungen {
    quarantaene_ort: QuarantaeneOrt,
    sortier_ziel: Ziel,
    sort_kopieren: bool,
    sort_aufnahmedatum: bool,
    sort_leere_ordner: bool,
    /// Orte, an denen schon einmal Quarantäne-Ordner angelegt wurden.
    quarantaene_orte: Vec<PathBuf>,
    /// Vom Durchsuchen und Sortieren ausgeschlossene Ordner [F2].
    ausschluesse: Vec<PathBuf>,
    /// Dateien in diesen Ordnern werden bevorzugt behalten [F9].
    bevorzugt: Vec<PathBuf>,
}

impl Default for Einstellungen {
    fn default() -> Self {
        Einstellungen {
            quarantaene_ort: QuarantaeneOrt::Quellordner,
            sortier_ziel: Ziel::JeQuelle(sortieren::STANDARD_ZIELNAME.into()),
            sort_kopieren: false,
            sort_aufnahmedatum: true,
            sort_leere_ordner: false,
            quarantaene_orte: Vec::new(),
            ausschluesse: Vec::new(),
            bevorzugt: Vec::new(),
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
    db_ort: DbOrt,
    einst: Einstellungen,
    /// Letzter Durchlauf wurde nicht beendet -> "Fortsetzen" anbieten [F4].
    unterbrochen: Option<(String, Vec<PathBuf>)>,
    /// Meldungen der Aufräumarbeiten nach einem Absturz [S8].
    absturz_meldungen: Vec<String>,
    /// Unterbrochene Verschiebe-/Sortier-Läufe (Lauf, offene Dateien, Zeitpunkt) [S9].
    offene_laeufe: Vec<(LaufEintrag, u64, String)>,
    /// Ergebnisansicht, während die Quarantäne-Vorschau im Hintergrund entsteht.
    wartend: Option<Box<Ansicht>>,
}

fn fehlschlag_text(f: &Fehlschlag) -> String {
    match f {
        Fehlschlag::Abgebrochen => "Abgebrochen.".into(),
        Fehlschlag::Datenbank(t) => format!("Fehler in der Datenbank: {t}"),
        Fehlschlag::LaufwerkGetrennt(p) => format!(
            "{} ist nicht mehr erreichbar (Laufwerk getrennt?). Bisherige Ergebnisse sind gespeichert – nach dem Anschließen „Fortsetzen“.",
            p.display()
        ),
    }
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        cc.egui_ctx.set_visuals(egui::Visuals::light());
        let (db_ort, datenbank) = match speicherort::aktuell() {
            Some((o, p)) => (o, Some(p)),
            None => (DbOrt::System, None),
        };
        let mut app = App {
            quellen: Vec::new(),
            eingabe: String::new(),
            leere_einbeziehen: false,
            tiefenpruefung: false,
            zustand: Zustand::Bereit,
            meldung: None,
            datenbank,
            db_ort,
            einst: Einstellungen::default(),
            unterbrochen: None,
            absturz_meldungen: Vec::new(),
            offene_laeufe: Vec::new(),
            wartend: None,
        };
        // Zuerst unterbrochene Dateiaktionen sauber abschließen [S8]
        if let Some(db) = &app.datenbank {
            match aktionen::nach_absturz_aufraeumen(db) {
                Ok(m) => app.absturz_meldungen = m,
                Err(f) => app.meldung = Some((fehlschlag_text(&f), true)),
            }
        }
        app.einstellungen_laden();
        app.letzten_durchlauf_laden();
        app
    }

    fn db(&self) -> Option<datenbank::Datenbank> {
        datenbank::Datenbank::oeffnen(self.datenbank.as_ref()?).ok()
    }

    fn einstellungen_laden(&mut self) {
        let Some(db) = self.db() else { return };
        let lies = |k: &str| db.einstellung(k).ok().flatten();
        let mut e = Einstellungen::default();
        if let Some(p) = lies("quarantaene_ort").filter(|p| !p.is_empty()) {
            e.quarantaene_ort = QuarantaeneOrt::Eigener(PathBuf::from(p));
        }
        if let Some(p) = lies("sortier_ziel").filter(|p| !p.is_empty()) {
            e.sortier_ziel = Ziel::Gemeinsam(PathBuf::from(p));
        }
        e.sort_kopieren = lies("sort_kopieren").as_deref() == Some("1");
        e.sort_aufnahmedatum = lies("sort_aufnahmedatum").as_deref() != Some("0");
        e.sort_leere_ordner = lies("sort_leere_ordner").as_deref() == Some("1");
        let liste = |k: &str| -> Vec<PathBuf> {
            lies(k).map(|t| t.lines().filter(|z| !z.is_empty()).map(PathBuf::from).collect()).unwrap_or_default()
        };
        e.quarantaene_orte = liste("quarantaene_orte");
        e.ausschluesse = liste("ausschluesse");
        e.bevorzugt = liste("bevorzugte_ordner");
        self.einst = e;
    }

    fn einstellungen_speichern(&mut self) {
        let Some(db) = self.db() else { return };
        let e = &self.einst;
        let pfad = |o: Option<&PathBuf>| o.map(|p| p.display().to_string()).unwrap_or_default();
        let q = match &e.quarantaene_ort {
            QuarantaeneOrt::Eigener(p) => pfad(Some(p)),
            QuarantaeneOrt::Quellordner => String::new(),
        };
        let z = match &e.sortier_ziel {
            Ziel::Gemeinsam(p) => pfad(Some(p)),
            Ziel::JeQuelle(_) => String::new(),
        };
        let text = |l: &[PathBuf]| l.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join("\n");
        let orte = text(&e.quarantaene_orte);
        let ausschluesse = text(&e.ausschluesse);
        let bevorzugt = text(&e.bevorzugt);
        let b = |x: bool| if x { "1" } else { "0" };
        for (k, v) in [
            ("quarantaene_ort", q.as_str()),
            ("sortier_ziel", z.as_str()),
            ("sort_kopieren", b(e.sort_kopieren)),
            ("sort_aufnahmedatum", b(e.sort_aufnahmedatum)),
            ("sort_leere_ordner", b(e.sort_leere_ordner)),
            ("quarantaene_orte", orte.as_str()),
            ("ausschluesse", ausschluesse.as_str()),
            ("bevorzugte_ordner", bevorzugt.as_str()),
        ] {
            if let Err(err) = db.einstellung_setzen(k, Some(v)) {
                self.meldung = Some((format!("Einstellungen konnten nicht gespeichert werden: {err}"), true));
            }
        }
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
        self.offene_laeufe = aktionen::offene_laeufe(pfad).unwrap_or_default();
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
        Vorgang { rx, abbruch, letzter: None, phase_start: None }
    }

    /// `tiefen`: Tiefenprüfung für DIESEN Durchlauf. "Fortsetzen" ruft immer
    /// mit `false` auf – sonst würden bereits erarbeitete Ergebnisse verworfen.
    fn suche_starten(&mut self, ctx: &egui::Context, tiefen: bool) {
        let Some(db) = self.datenbank.clone() else { return };
        let opt = ScanOptionen {
            quellen: self.quellen.clone(),
            ausschluss_ordner: self.einst.ausschluesse.clone(),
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

    fn sortier_plan_starten(&mut self, ctx: &egui::Context) {
        let Some(db) = self.datenbank.clone() else { return };
        let opt = sortieren::SortOptionen {
            quellen: self.quellen.clone(),
            ziel: self.einst.sortier_ziel.clone(),
            kopieren: self.einst.sort_kopieren,
            aufnahmedatum: self.einst.sort_aufnahmedatum,
            leere_ordner_entfernen: self.einst.sort_leere_ordner,
            datenbank: db,
            ausschluss_ordner: self.einst.ausschluesse.clone(),
        };
        self.einstellungen_speichern();
        self.meldung = None;
        let v = Self::hintergrund(ctx, move |abbruch, melde| match sortieren::planen(&opt, abbruch, melde) {
            Ok(p) => Nachricht::PlanFertig(Box::new(p)),
            Err(f) => Nachricht::Fehlschlag(f),
        });
        self.zustand = Zustand::Planen(v);
    }

    fn ausfuehrung_starten(&mut self, ctx: &egui::Context, plan: Plan) {
        let Some(db) = self.datenbank.clone() else { return };
        let art = plan.art;
        // Orte neuer Quarantäne-Ordner merken (für "Quarantäne verwalten")
        if art == LaufArt::Quarantaene {
            for z in &plan.zielordner {
                if let Some(basis) = z.parent().and_then(|p| p.parent()) {
                    if !self.einst.quarantaene_orte.iter().any(|o| o == basis) {
                        self.einst.quarantaene_orte.push(basis.to_path_buf());
                    }
                }
            }
            self.einstellungen_speichern();
        }
        let v = Self::hintergrund(ctx, move |abbruch, melde| match aktionen::ausfuehren(&plan, &db, abbruch, melde) {
            Ok(b) => Nachricht::AusfuehrungFertig(Box::new(b)),
            Err(f) => Nachricht::Fehlschlag(f),
        });
        self.meldung = None;
        self.zustand = Zustand::Fuehrt(v, art);
    }

    fn nachrichten_abholen(&mut self) {
        let (vorgang, art) = match &mut self.zustand {
            Zustand::Sucht(v) | Zustand::Planen(v) => (v, None),
            Zustand::Fuehrt(v, a) => (v, Some(*a)),
            _ => return,
        };
        let mut neu: Option<Zustand> = None;
        while let Ok(n) = vorgang.rx.try_recv() {
            match n {
                Nachricht::Fortschritt(f) => vorgang.fortschritt(f),
                Nachricht::SucheFertig(e) => {
                    neu = Some(Zustand::Ergebnis(Box::new(Ansicht::new(*e, &self.einst.bevorzugt))))
                }
                Nachricht::PlanFertig(p) => {
                    let zurueck = match self.wartend.take() {
                        Some(a) => Zurueck::Ergebnis(a),
                        None => Zurueck::Sortieren,
                    };
                    neu = Some(Zustand::Vorschau { plan: p, zurueck, bestaetigen: false })
                }
                Nachricht::AusfuehrungFertig(b) => {
                    neu = Some(Zustand::Bericht { bericht: b, art: art.unwrap_or(LaufArt::Quarantaene) })
                }
                Nachricht::Fehlschlag(Fehlschlag::Abgebrochen) => {
                    self.meldung = Some((
                        "Abgebrochen. Es wurde nichts verändert. Bisherige Suchergebnisse sind gespeichert – \"Fortsetzen\" macht dort weiter.".into(),
                        false,
                    ));
                    neu = Some(Zustand::Bereit);
                }
                Nachricht::Fehlschlag(f) => {
                    self.meldung = Some((fehlschlag_text(&f), true));
                    neu = Some(match self.wartend.take() {
                        Some(a) => Zustand::Ergebnis(a),
                        None => Zustand::Bereit,
                    });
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

    /// Quarantäne-Ordner suchen: in den gewählten Ordnern, am eingestellten
    /// Ort, an bekannten Orten und auf allen angeschlossenen Laufwerken.
    fn quarantaene_laden(&mut self) {
        let mut orte: Vec<PathBuf> = self.quellen.clone();
        if let QuarantaeneOrt::Eigener(p) = &self.einst.quarantaene_ort {
            orte.push(p.clone());
        }
        orte.extend(self.einst.quarantaene_orte.iter().cloned());
        orte.extend(plattform::laufwerkswurzeln());
        let liste = quarantaene::finden(&orte);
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
            Aktion::QuarantaeneOrtHinzufuegen => {
                if let Some(p) = rfd::FileDialog::new().set_title("Ordner mit Quarantäne wählen").pick_folder() {
                    if !self.einst.quarantaene_orte.contains(&p) {
                        self.einst.quarantaene_orte.push(p);
                        self.einstellungen_speichern();
                    }
                }
                self.quarantaene_laden();
            }
            Aktion::Planen => {
                if let Zustand::Ergebnis(a) = std::mem::replace(&mut self.zustand, Zustand::Bereit) {
                    // im Hintergrund, damit die Oberfläche bei sehr vielen Dateien nicht stockt
                    let (auswahl, _, _) = a.auswahl();
                    let ergebnis = a.ergebnis.clone();
                    let ort = self.einst.quarantaene_ort.clone();
                    self.wartend = Some(a);
                    let v = Self::hintergrund(ctx, move |_, _| {
                        Nachricht::PlanFertig(Box::new(aktionen::quarantaene_planen(&ergebnis, &auswahl, &ort)))
                    });
                    self.zustand = Zustand::Planen(v);
                }
            }
            Aktion::Zurueck => {
                if let Zustand::Vorschau { zurueck, .. } = std::mem::replace(&mut self.zustand, Zustand::Bereit) {
                    match zurueck {
                        Zurueck::Ergebnis(a) => self.zustand = Zustand::Ergebnis(a),
                        Zurueck::Sortieren => self.zustand = Zustand::Sortieren,
                        Zurueck::Quarantaene => self.quarantaene_laden(),
                        Zurueck::Verlauf => self.aktion_ausfuehren(Aktion::VerlaufZeigen, ctx),
                        Zurueck::Startseite => self.aktion_ausfuehren(Aktion::Startseite, ctx),
                    }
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
                            self.zustand = Zustand::Vorschau {
                                plan: Box::new(plan),
                                zurueck: Zurueck::Verlauf,
                                bestaetigen: false,
                            }
                        }
                        Err(f) => self.meldung = Some((fehlschlag_text(&f), true)),
                    }
                }
            }
            Aktion::Zurueckholen(ordner) => {
                let mut plan: Option<Plan> = None;
                for o in ordner {
                    if let Ok(q) = quarantaene::lesen(&o) {
                        let p = quarantaene::rueckholen_planen(&q);
                        match &mut plan {
                            None => plan = Some(p),
                            Some(gesamt) => {
                                gesamt.aktionen.extend(p.aktionen);
                                gesamt.hinweise.extend(p.hinweise);
                            }
                        }
                    }
                }
                match plan {
                    Some(p) => {
                        self.zustand =
                            Zustand::Vorschau { plan: Box::new(p), zurueck: Zurueck::Quarantaene, bestaetigen: false }
                    }
                    None => self.meldung = Some(("Quarantäne-Ordner nicht gefunden.".into(), true)),
                }
            }
            Aktion::Leeren(i) => {
                let q = match &self.zustand {
                    Zustand::Quarantaene { liste, .. } => liste.get(i).cloned(),
                    _ => None,
                };
                if let Some(q) = q {
                    let b = quarantaene::leeren(&q);
                    let mut t = format!(
                        "Endgültig gelöscht: {} Dateien ({}).",
                        format::zahl(b.erfolgreich),
                        format::groesse(b.bytes)
                    );
                    if !b.fehler.is_empty() {
                        t += &format!(" {} Dateien konnten nicht gelöscht werden.", b.fehler.len());
                    }
                    self.meldung = Some((t, !b.fehler.is_empty()));
                    self.quarantaene_laden();
                }
            }
            Aktion::SortierenZeigen => self.zustand = Zustand::Sortieren,
            Aktion::SortierPlanStarten => self.sortier_plan_starten(ctx),
            Aktion::VerlaufZeigen => {
                let liste = match &self.datenbank {
                    Some(db) => aktionen::verlauf(db).unwrap_or_default(),
                    None => Vec::new(),
                };
                self.zustand = Zustand::Verlauf { liste };
            }
            Aktion::EinstellungenZeigen => self.zustand = Zustand::Einstellungen { umzug: None },
            Aktion::LaufFortsetzen(lauf) => {
                if let Some(db) = &self.datenbank {
                    match aktionen::fortsetzen_planen(db, lauf) {
                        Ok(plan) => {
                            self.zustand = Zustand::Vorschau {
                                plan: Box::new(plan),
                                zurueck: Zurueck::Startseite,
                                bestaetigen: false,
                            }
                        }
                        Err(f) => self.meldung = Some((fehlschlag_text(&f), true)),
                    }
                }
            }
            Aktion::LaufVerwerfen(lauf) => {
                if let Some(db) = &self.datenbank {
                    let _ = aktionen::lauf_verwerfen(db, lauf);
                }
                self.letzten_durchlauf_laden();
            }
            Aktion::DbUmziehen(ort, mitnehmen) => {
                let Some(von) = self.datenbank.clone() else { return };
                match speicherort::umziehen(&von, ort, mitnehmen) {
                    Ok(neu) => {
                        self.meldung = Some((format!("Datenbank liegt jetzt hier: {}", neu.display()), false));
                        self.datenbank = Some(neu);
                        self.db_ort = ort;
                        if mitnehmen {
                            self.einstellungen_laden();
                        } else {
                            self.einstellungen_speichern();
                        }
                    }
                    Err(t) => self.meldung = Some((t, true)),
                }
                self.zustand = Zustand::Einstellungen { umzug: None };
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
        for (l, offen, zeit) in &self.offene_laeufe {
            let was = match l.art.as_str() {
                "quarantaene" => "Verschieben in die Quarantäne",
                "rueckgaengig" => "Zurückholen",
                _ => "Sortieren",
            };
            egui::Frame::group(ui.style()).fill(Color32::from_rgb(255, 248, 225)).show(ui, |ui| {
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
        });
        aktion
    }

    fn ansicht_vorgang(ui: &mut egui::Ui, v: &Vorgang, titel: &str, abbrechen_text: &str) {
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
        zurueck: &Zurueck,
        quarantaene_ort: &QuarantaeneOrt,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
    ) -> Aktion {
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
            let art = if plan.art == LaufArt::Sortieren { "Ziel" } else { "Quarantäne-Ordner" };
            ui.label(RichText::new(format!("{art}: {}", o.display())).small().color(Color32::GRAY));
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
                .color(Color32::GRAY),
            );
        }
        if !plan.warnungen.is_empty() {
            egui::Frame::group(ui.style()).fill(Color32::from_rgb(255, 248, 225)).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                for w in &plan.warnungen {
                    ui.label(RichText::new(w).color(ORANGE));
                }
            });
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let zurueck_text = match zurueck {
                Zurueck::Ergebnis(_) => "Zurück zur Auswahl",
                Zurueck::Sortieren => "Zurück zu den Sortier-Einstellungen",
                _ => "Zurück",
            };
            if ui.button(zurueck_text).clicked() {
                aktion = Aktion::Zurueck;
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
                for a in &plan.aktionen[bereich] {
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

    fn ansicht_bericht(b: &LaufBericht, art: LaufArt, ui: &mut egui::Ui) -> Aktion {
        let mut aktion = Aktion::Nichts;
        let titel = match art {
            LaufArt::Quarantaene => "In die Quarantäne verschoben",
            LaufArt::Rueckgaengig => "Zurückgeholt",
            LaufArt::Sortieren => "Sortiert",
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
            if art == LaufArt::Sortieren {
                ui.label("Entfernte leere Ordner:");
                ui.label(format::zahl(b.ordner_entfernt));
                ui.end_row();
            }
            ui.label("Dauer:");
            ui.label(format::dauer(b.dauer));
            ui.end_row();
        });
        for z in &b.zielordner {
            ui.label(RichText::new(z.display().to_string()).small().color(Color32::GRAY));
        }
        if let Some(p) = &b.laufwerk_getrennt {
            ui.label(
                RichText::new(format!(
                    "Angehalten: {} ist nicht mehr erreichbar (Laufwerk getrennt?). Nach dem Anschließen auf der Startseite „Fortsetzen“.",
                    p.display()
                ))
                .color(ORANGE),
            );
        }
        ui.add_space(8.0);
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
        liste: &[QuarantaeneOrdner],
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
                if ui
                    .button("Weiteren Ordner durchsuchen …")
                    .on_hover_text("z. B. eine externe Festplatte, auf der eine Quarantäne liegt")
                    .clicked()
                {
                    aktion = Aktion::QuarantaeneOrtHinzufuegen;
                }
            });
        });
        ui.label("Aussortierte Duplikate. Jede Quarantäne führt ein eigenes Protokoll auf der Festplatte – Zurückholen funktioniert deshalb auch an einem anderen Computer.");
        ui.separator();
        if liste.is_empty() {
            ui.label(RichText::new("Keine Quarantäne gefunden (gesucht in den gewählten Ordnern, bekannten Orten und auf allen angeschlossenen Laufwerken).").italics().color(Color32::GRAY));
        }
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for (i, q) in liste.iter().enumerate() {
                egui::Frame::group(ui.style()).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.label(
                        RichText::new(format!(
                            "{} – {} Dateien ({})",
                            if q.zeitpunkt.is_empty() { "unbekannter Zeitpunkt" } else { &q.zeitpunkt },
                            format::zahl(q.dateien.len() as u64),
                            format::groesse(q.bytes)
                        ))
                        .strong(),
                    );
                    ui.label(RichText::new(q.pfad.display().to_string()).small().color(Color32::GRAY));
                    ui.horizontal(|ui| {
                        if ui.button("Zurückholen …").clicked() {
                            aktion = Aktion::Zurueckholen(vec![q.pfad.clone()]);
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
                    "{} Dateien ({}) in {} werden ENDGÜLTIG gelöscht.",
                    format::zahl(q.dateien.len() as u64),
                    format::groesse(q.bytes),
                    q.pfad.display()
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

    fn ansicht_sortieren(&mut self, ui: &mut egui::Ui) -> Aktion {
        let mut aktion = Aktion::Nichts;
        let mut geaendert = false;
        ui.horizontal(|ui| {
            ui.heading("Dateien sortieren");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Startseite").clicked() {
                    aktion = Aktion::Startseite;
                }
            });
        });
        ui.label("Dateien werden nach Typ und Datum einsortiert: <Ziel>\\Fotos\\2024\\03\\, <Ziel>\\Dokumente\\2023\\11\\ usw.");
        ui.label(RichText::new("Tipp: Vorher Duplikate suchen und in die Quarantäne verschieben – dann wird nichts doppelt einsortiert.").small().color(Color32::GRAY));
        ui.add_space(8.0);
        ui.label(RichText::new("Zu sortierende Ordner").strong());
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            if self.quellen.is_empty() {
                ui.label(
                    RichText::new("Kein Ordner gewählt – bitte auf der Startseite hinzufügen.").italics().color(ORANGE),
                );
            }
            for q in &self.quellen {
                ui.label(q.display().to_string());
            }
        });
        ui.add_space(8.0);
        ui.label(RichText::new("Ziel").strong());
        let mut je_quelle = matches!(self.einst.sortier_ziel, Ziel::JeQuelle(_));
        if ui
            .radio_value(
                &mut je_quelle,
                true,
                format!(
                    "Unterordner „{}“ im jeweiligen Ordner (gleiches Laufwerk, schnell)",
                    sortieren::STANDARD_ZIELNAME
                ),
            )
            .changed()
        {
            self.einst.sortier_ziel = Ziel::JeQuelle(sortieren::STANDARD_ZIELNAME.into());
            geaendert = true;
        }
        ui.horizontal(|ui| {
            let eigener =
                if let Ziel::Gemeinsam(p) = &self.einst.sortier_ziel { p.display().to_string() } else { String::new() };
            let text = if eigener.is_empty() {
                "Eigener Zielordner …".to_string()
            } else {
                format!("Eigener Zielordner: {eigener}")
            };
            if ui.radio(!je_quelle, text).clicked() || (!je_quelle && ui.button("Ändern …").clicked()) {
                if let Some(p) = rfd::FileDialog::new().set_title("Zielordner wählen").pick_folder() {
                    self.einst.sortier_ziel = Ziel::Gemeinsam(p);
                    geaendert = true;
                }
            }
        });
        ui.add_space(8.0);
        ui.label(RichText::new("Optionen").strong());
        geaendert |= ui
            .checkbox(
                &mut self.einst.sort_aufnahmedatum,
                "Fotos nach Aufnahmedatum (aus den Bilddaten, auch HEIC/RAW); sonst Änderungsdatum",
            )
            .changed();
        geaendert |= ui
            .checkbox(
                &mut self.einst.sort_kopieren,
                "Kopieren statt Verschieben (Originale bleiben, braucht mehr Platz)",
            )
            .changed();
        ui.add_enabled_ui(!self.einst.sort_kopieren, |ui| {
            geaendert |= ui
                .checkbox(
                    &mut self.einst.sort_leere_ordner,
                    "Danach leere Ordner entfernen (auch solche mit nur Thumbs.db/desktop.ini)",
                )
                .changed();
        });
        if geaendert {
            self.einstellungen_speichern();
        }
        ui.add_space(12.0);
        let knopf = egui::Button::new(RichText::new("Vorschau erstellen").size(16.0)).min_size(egui::vec2(200.0, 34.0));
        if ui
            .add_enabled(!self.quellen.is_empty(), knopf)
            .on_hover_text("Zeigt zuerst genau, was wohin kommt. Verschoben wird erst nach Bestätigung.")
            .clicked()
        {
            aktion = Aktion::SortierPlanStarten;
        }
        aktion
    }

    fn ansicht_verlauf(liste: &[(LaufEintrag, String)], ui: &mut egui::Ui) -> Aktion {
        let mut aktion = Aktion::Nichts;
        ui.horizontal(|ui| {
            ui.heading("Verlauf: Sortierungen");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Startseite").clicked() {
                    aktion = Aktion::Startseite;
                }
            });
        });
        ui.label(
            "Frühere Sortierungen können hier rückgängig gemacht werden (Quarantäne: über „Quarantäne verwalten“).",
        );
        ui.separator();
        if liste.is_empty() {
            ui.label(RichText::new("Noch keine Sortierung.").italics().color(Color32::GRAY));
        }
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for (l, zeit) in liste {
                egui::Frame::group(ui.style()).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "{zeit} – {} Dateien ({})",
                                format::zahl(l.anzahl),
                                format::groesse(l.bytes)
                            ))
                            .strong(),
                        );
                        if l.fehler > 0 {
                            ui.label(RichText::new(format!("{} Fehler", l.fehler)).color(ORANGE));
                        }
                        if ui.button("Rückgängig machen …").clicked() {
                            aktion = Aktion::Rueckgaengig(l.id);
                        }
                    });
                });
            }
        });
        aktion
    }

    fn ansicht_einstellungen(&mut self, umzug: &mut Option<DbOrt>, ui: &mut egui::Ui, ctx: &egui::Context) -> Aktion {
        let mut aktion = Aktion::Nichts;
        ui.horizontal(|ui| {
            ui.heading("Einstellungen");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Startseite").clicked() {
                    aktion = Aktion::Startseite;
                }
            });
        });
        ui.separator();

        ui.label(RichText::new("Speicherort der Datenbank").strong());
        ui.label(RichText::new("Die Datenbank ist das Gedächtnis des Programms: Suchergebnisse, erkannte Laufwerke und das Protokoll aller Verschiebungen. Sie enthält keine Dateiinhalte.").small().color(Color32::GRAY));
        for (ort, text) in [
            (DbOrt::System, "Auf diesem Computer (Benutzerprofil) – Standard"),
            (
                DbOrt::Programmordner,
                "Im Programmordner neben Dateisortierer – zum Mitnehmen, z. B. auf einem USB-Stick",
            ),
        ] {
            let pfad = speicherort::pfad_fuer(ort).map(|p| p.display().to_string()).unwrap_or_default();
            ui.horizontal(|ui| {
                if ui.radio(self.db_ort == ort, text).clicked() && self.db_ort != ort {
                    *umzug = Some(ort);
                }
            });
            ui.label(RichText::new(format!("      {pfad}")).small().color(Color32::GRAY));
        }
        ui.add_space(12.0);

        ui.label(RichText::new("Ort der Quarantäne").strong());
        let mut eigener = matches!(self.einst.quarantaene_ort, QuarantaeneOrt::Eigener(_));
        if ui
            .radio_value(&mut eigener, false, "Im durchsuchten Ordner (Standard), z. B. E:\\Fotos\\_Quarantaene")
            .changed()
        {
            self.einst.quarantaene_ort = QuarantaeneOrt::Quellordner;
            self.einstellungen_speichern();
        }
        ui.horizontal(|ui| {
            let text = match &self.einst.quarantaene_ort {
                QuarantaeneOrt::Eigener(p) => format!("Eigener Ordner: {}", p.display()),
                QuarantaeneOrt::Quellordner => "Eigener Ordner …".into(),
            };
            if ui.radio(eigener, text).clicked() || (eigener && ui.button("Ändern …").clicked()) {
                if let Some(p) = rfd::FileDialog::new().set_title("Ordner für die Quarantäne wählen").pick_folder() {
                    self.einst.quarantaene_ort = QuarantaeneOrt::Eigener(p);
                    self.einstellungen_speichern();
                }
            }
        });
        ui.label(RichText::new("Liegt der eigene Ordner auf einem anderen Laufwerk, wird kopiert und geprüft statt umbenannt – langsamer und braucht Platz.").small().color(Color32::GRAY));
        ui.add_space(12.0);

        let mut geaendert = false;
        for (titel, erklaerung, liste) in [
            (
                "Ausgeschlossene Ordner",
                "Werden beim Durchsuchen und Sortieren übersprungen (System-, Programm- und Papierkorbordner sind immer ausgeschlossen).",
                &mut self.einst.ausschluesse,
            ),
            (
                "Bevorzugte Ordner",
                "Liegt ein Duplikat in einem dieser Ordner, wird es bevorzugt behalten – z. B. dein Haupt-Fotoordner.",
                &mut self.einst.bevorzugt,
            ),
        ] {
            ui.label(RichText::new(titel).strong());
            ui.label(RichText::new(erklaerung).small().color(Color32::GRAY));
            let mut weg = None;
            for (i, p) in liste.iter().enumerate() {
                ui.horizontal(|ui| {
                    if ui.small_button("Entfernen").clicked() {
                        weg = Some(i);
                    }
                    ui.label(p.display().to_string());
                });
            }
            if let Some(i) = weg {
                liste.remove(i);
                geaendert = true;
            }
            if ui.button("Ordner hinzufügen …").clicked() {
                if let Some(p) = rfd::FileDialog::new().set_title(titel).pick_folder() {
                    if !liste.contains(&p) {
                        liste.push(p);
                        geaendert = true;
                    }
                }
            }
            ui.add_space(10.0);
        }
        if geaendert {
            self.einstellungen_speichern();
        }

        if let Some(ort) = *umzug {
            let antwort = egui::Modal::new(egui::Id::unique("umzug")).show(ctx, |ui| {
                ui.set_width(460.0);
                ui.heading("Speicherort der Datenbank ändern");
                ui.label("Sollen die bisherigen Daten (gespeicherte Suchergebnisse, Verlauf, Protokoll) mitgenommen werden?");
                ui.label(RichText::new("Empfohlen: Mitnehmen. Ohne Mitnehmen beginnt das Programm am neuen Ort ohne Gedächtnis; Quarantänen bleiben über ihr eigenes Protokoll erreichbar.").small().color(Color32::GRAY));
                ui.add_space(8.0);
                let mut r = None;
                ui.horizontal(|ui| {
                    if ui.button(RichText::new("Mitnehmen").strong()).clicked() {
                        r = Some(Some(true));
                    }
                    if ui.button("Neu beginnen").clicked() {
                        r = Some(Some(false));
                    }
                    if ui.button("Abbrechen").clicked() {
                        r = Some(None);
                    }
                });
                r
            });
            match antwort.inner {
                Some(Some(m)) => {
                    *umzug = None;
                    aktion = Aktion::DbUmziehen(ort, m);
                }
                Some(None) => *umzug = None,
                None if antwort.should_close() => *umzug = None,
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
            // Zustand kurz herausnehmen, damit Ansichten auch `self` nutzen können
            let mut zustand = std::mem::replace(&mut self.zustand, Zustand::Bereit);
            aktion = match &mut zustand {
                Zustand::Bereit => self.ansicht_bereit(ui, &ctx),
                Zustand::Sucht(v) => {
                    Self::ansicht_vorgang(ui, v, "Durchsuchen läuft …", "Beim Durchsuchen wird nichts verändert.");
                    Aktion::Nichts
                }
                Zustand::Planen(v) => {
                    Self::ansicht_vorgang(ui, v, "Vorschau wird erstellt …", "Es wird noch nichts verändert.");
                    Aktion::Nichts
                }
                Zustand::Ergebnis(a) => {
                    let (ak, m) = Self::ansicht_ergebnis(a, ui);
                    if m.is_some() {
                        self.meldung = m;
                    }
                    ak
                }
                Zustand::Sortieren => self.ansicht_sortieren(ui),
                Zustand::Vorschau { plan, zurueck, bestaetigen } => {
                    Self::ansicht_vorschau(plan, bestaetigen, zurueck, &self.einst.quarantaene_ort, ui, &ctx)
                }
                Zustand::Fuehrt(v, art) => {
                    let titel = if *art == LaufArt::Sortieren {
                        "Dateien werden sortiert …"
                    } else {
                        "Dateien werden verschoben …"
                    };
                    Self::ansicht_vorgang(
                        ui,
                        v,
                        titel,
                        "Abbrechen wirkt nach der aktuellen Datei – nie mitten in einer Datei.",
                    );
                    Aktion::Nichts
                }
                Zustand::Bericht { bericht, art } => Self::ansicht_bericht(bericht, *art, ui),
                Zustand::Quarantaene { liste, loeschen } => Self::ansicht_quarantaene(liste, loeschen, ui, &ctx),
                Zustand::Verlauf { liste } => Self::ansicht_verlauf(liste, ui),
                Zustand::Einstellungen { umzug } => {
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| self.ansicht_einstellungen(umzug, ui, &ctx))
                        .inner
                }
            };
            // nur zurücklegen, wenn die Ansicht den Zustand nicht selbst gewechselt hat
            if matches!(self.zustand, Zustand::Bereit) {
                self.zustand = zustand;
            }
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
