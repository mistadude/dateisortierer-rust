//! Grafische Oberfläche (egui), Stand M6:
//! Ordner wählen -> Durchsuchen -> Duplikate (Auswahl, was bleibt) ->
//! Quarantäne -> Sortieren nach Typ und Datum -> auf Wunsch Themen mit KI.
//! Jede Änderung erst nach Vorschau (Trockenlauf) und Bestätigung (S1, S11,
//! F25). Dazu: Quarantäne verwalten, Verlauf mit Rückgängig, Einstellungen.

mod ansicht_einstellungen;
mod ansicht_ergebnis;
mod ansicht_ki;
mod ansicht_quarantaene;
mod ansicht_sortieren;
mod ansicht_start;
mod ansicht_vorschlaege;
mod ansicht_vorschau;
mod ansicht_werkzeuge;
#[cfg(test)]
mod tests;

use ansicht_ki::{NeuesThema, Vorschaubilder};
use ansicht_vorschau::VorschauFilter;
use ansicht_vorschlaege::VorschlagAnsicht;
use ansicht_werkzeuge::{AehnlichAnsicht, StandortAnsicht};
use std::collections::{HashMap, HashSet};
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

/// Hinweis für in der KI-Vorschau weggelassene Dateien.
const WEGGELASSEN: &str = "vom Nutzer weggelassen";

// Farben passend zur Darstellung (hell/dunkel) [N20]
static DUNKEL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
fn dunkel() -> bool {
    DUNKEL.load(std::sync::atomic::Ordering::Relaxed)
}
fn orange() -> Color32 {
    if dunkel() {
        Color32::from_rgb(255, 170, 70)
    } else {
        Color32::from_rgb(170, 90, 0)
    }
}
fn rot() -> Color32 {
    if dunkel() {
        Color32::from_rgb(255, 110, 100)
    } else {
        Color32::from_rgb(180, 0, 0)
    }
}
fn gruen() -> Color32 {
    if dunkel() {
        Color32::from_rgb(110, 210, 110)
    } else {
        Color32::from_rgb(0, 110, 0)
    }
}
/// Nebentext (dunkel genug zum Lesen).
fn hinweis() -> Color32 {
    if dunkel() {
        Color32::from_rgb(180, 188, 200)
    } else {
        Color32::from_rgb(61, 70, 87)
    }
}
/// Farbe des Hauptknopfs und der Auswahl.
fn blau() -> Color32 {
    Color32::from_rgb(27, 86, 196)
}
/// Der eine farbige Knopf je Ansicht; gesperrt ist er grau.
fn hauptknopf(ui: &mut egui::Ui, aktiv: bool, text: &str) -> egui::Response {
    let mut t = RichText::new(text).size(16.0).strong();
    if aktiv {
        t = t.color(Color32::WHITE);
    }
    let mut knopf = egui::Button::new(t).min_size(egui::vec2(200.0, 36.0));
    if aktiv {
        knopf = knopf.fill(blau());
    }
    ui.add_enabled(aktiv, knopf)
}
/// Schriftgrößen und Farben für beide Darstellungen.
fn stil_setzen(ctx: &egui::Context) {
    use egui::{FontId, TextStyle};
    ctx.all_styles_mut(|s| {
        for (art, groesse) in
            [(TextStyle::Heading, 21.0), (TextStyle::Body, 15.0), (TextStyle::Button, 15.0), (TextStyle::Small, 13.5)]
        {
            s.text_styles.insert(art, FontId::proportional(groesse));
        }
        s.spacing.button_padding = egui::vec2(10.0, 4.0);
    });
    ctx.style_mut_of(egui::Theme::Light, |s| {
        let v = &mut s.visuals;
        v.panel_fill = Color32::from_rgb(244, 245, 247);
        v.extreme_bg_color = Color32::WHITE;
        v.faint_bg_color = Color32::from_rgb(232, 234, 239);
        let text = Color32::from_rgb(28, 35, 48);
        v.widgets.noninteractive.fg_stroke.color = text;
        v.widgets.inactive.fg_stroke.color = text;
        v.widgets.noninteractive.bg_stroke.color = Color32::from_rgb(217, 221, 228);
        v.selection.bg_fill = Color32::from_rgb(227, 236, 251);
        v.selection.stroke.color = Color32::from_rgb(18, 60, 140);
    });
}
/// Hintergrund für Warn-Kästen.
fn warn_flaeche() -> Color32 {
    if dunkel() {
        Color32::from_rgb(70, 55, 20)
    } else {
        Color32::from_rgb(255, 248, 225)
    }
}
/// Hintergrund für Hinweis-Kästen.
fn info_flaeche() -> Color32 {
    if dunkel() {
        Color32::from_rgb(25, 50, 75)
    } else {
        Color32::from_rgb(232, 244, 253)
    }
}

/// Breite des Inhalts (Version 0.9).
const INHALT_BREITE: f32 = 940.0;

/// Nachrichten vom Hintergrund-Thread an die Oberfläche.
enum Nachricht {
    Fortschritt(Fortschritt),
    SucheFertig(Box<Ergebnis>),
    PlanFertig(Box<Plan>),
    /// Plan der Themen-Sortierung (KI) [F24, F25]
    KiAnalyseFertig(Box<ki::KiErgebnis>),
    AusfuehrungFertig(Box<LaufBericht>),
    /// Ähnliche Fotos (0.8)
    AehnlichFertig(Vec<PathBuf>, Vec<kern::aehnlich::AehnlicheGruppe>),
    /// Standort-Prüfung (0.8)
    StandortFertig(Vec<kern::standort::StandortDatei>),
    /// Kopien ohne Standort erstellt: (Anzahl, Ordner, Fehler)
    KopienFertig(usize, PathBuf, Vec<Fehler>),
    /// KI-Vorschläge bzw. Suchergebnis (0.9)
    VorschlaegeFertig(Box<ki::vorschlaege::Vorschlaege>),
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
    Ki,
    Aehnlich(Box<AehnlichAnsicht>),
    Vorschlaege(Box<VorschlagAnsicht>),
}

enum Zustand {
    Bereit,
    Sucht(Vorgang),
    Ergebnis(Box<Ansicht>),
    Sortieren,
    Planen(Vorgang),
    /// KI-Themen: Ordner und Modell wählen [F24, F30]
    Ki,
    KiAnalyse(Vorgang),
    /// KI-Vorschläge und Fotosuche (0.9)
    Vorschlaege(Box<VorschlagAnsicht>),
    /// Werkzeuge (ähnliche Fotos, Standort) im Hintergrund
    Werkzeug(Vorgang, &'static str),
    Aehnlich(Box<AehnlichAnsicht>),
    Standort(Box<StandortAnsicht>),
    /// Rückfrage mit Vorschaubildern [F34]
    /// Reisen und Ereignisse bestätigen
    KiEreignisse {
        erg: Box<ki::KiErgebnis>,
        nr: usize,
        /// Name des aktuellen Vorschlags (bearbeitbar)
        name: String,
        /// je Foto des Vorschlags: mitnehmen?
        auswahl: Vec<bool>,
        /// groß angezeigtes Foto
        gross: Option<usize>,
    },
    KiRueckfrage {
        erg: Box<ki::KiErgebnis>,
        gruppen: Vec<ki::Gruppe>,
        /// Auswahl je Datei der aktuellen Gruppe
        auswahl: Vec<bool>,
        /// übersprungene Dateien
        ausgenommen: HashSet<usize>,
        /// bisher zugeordnet bzw. übertragen
        zugeordnet: usize,
        uebertragen: usize,
    },
    Vorschau {
        plan: Box<Plan>,
        zurueck: Zurueck,
        bestaetigen: bool,
    },
    Fuehrt(Vorgang, LaufArt),
    Bericht {
        bericht: Box<LaufBericht>,
        art: LaufArt,
    },
    Quarantaene {
        liste: Vec<QuarantaeneOrdner>,
        loeschen: Option<usize>,
    },
    Verlauf {
        liste: Vec<(LaufEintrag, String)>,
    },
    Einstellungen {
        umzug: Option<DbOrt>,
    },
}

#[derive(PartialEq, Clone, Copy)]
enum Reiter {
    Duplikate,
    Hardlinks,
    Probleme,
}

struct Ansicht {
    ergebnis: Ergebnis,
    reiter: Reiter,
    filter: String,
    /// Gruppen, die zum Filter passen
    sichtbar: Vec<usize>,
    seite: usize,
    /// je Gruppe: (bearbeiten?, Index des zu behaltenden Exemplars)
    auswahl: Vec<(bool, usize)>,
}

impl Ansicht {
    fn new(ergebnis: Ergebnis, bevorzugt: &[PathBuf]) -> Self {
        let auswahl = ergebnis.gruppen.iter().map(|g| (true, aktionen::standard_behalten(g, bevorzugt))).collect();
        let mut a = Ansicht { ergebnis, reiter: Reiter::Duplikate, filter: String::new(), sichtbar: Vec::new(), seite: 0, auswahl };
        a.zeilen_bauen();
        a
    }

    fn zeilen_bauen(&mut self) {
        let f = self.filter.to_lowercase();
        self.sichtbar = self
            .ergebnis
            .gruppen
            .iter()
            .enumerate()
            .filter(|(_, g)| {
                f.is_empty()
                    || g.exemplare.iter().any(|x| {
                        x.datei.pfad.to_string_lossy().to_lowercase().contains(&f)
                            || x.hardlinks.iter().any(|h| h.to_string_lossy().to_lowercase().contains(&f))
                    })
            })
            .map(|(i, _)| i)
            .collect();
        self.seite = 0;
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
    /// Ansicht „Themen mit KI“; optional mit vorbelegten Ordnern
    KiZeigen(Option<Vec<PathBuf>>),
    KiStarten,
    KiVergessen,
    /// Rückfrage: gewählte Dateien gehören zu diesem Thema [F34]
    KiZuordnen(ki::Thema),
    KiUeberspringen,
    KiZurVorschau,
    /// Reise/Ereignis: als Ordner anlegen (true) oder nicht
    KiEreignis(bool),
    VorschlaegeZeigen,
    VorschlaegeStarten,
    VorschlaegeSuchen,
    VorschlagUebernehmen,
    /// nach dem Verschieben zu den übrigen Vorschlägen
    VorschlaegeWeiter,
    SprachmodellWaehlen(String),
    ModellordnerOeffnen,
    AehnlichStarten,
    AehnlichPlanen,
    StandortStarten,
    StandortKopien,
    Darstellung(&'static str),
    /// Schriftgröße (Zoom, 1.0 = 100 %)
    Schriftgroesse(f32),
    ProtokollOeffnen,
    DatenordnerOeffnen,
    DbVerkleinern,
    DbZurueckholen(PathBuf),
}

/// Einstellungen, die in der Datenbank gespeichert werden.
struct Einstellungen {
    quarantaene_ort: QuarantaeneOrt,
    sortier_ziel: Ziel,
    sort_kopieren: bool,
    sort_aufnahmedatum: bool,
    sort_leere_ordner: bool,
    /// Musik nach Interpret/Album (0.8)
    sort_musik: bool,
    /// Orte, an denen schon einmal Quarantäne-Ordner angelegt wurden.
    quarantaene_orte: Vec<PathBuf>,
    /// Vom Durchsuchen und Sortieren ausgeschlossene Ordner [F2].
    ausschluesse: Vec<PathBuf>,
    /// Dateien in diesen Ordnern werden bevorzugt behalten [F9].
    bevorzugt: Vec<PathBuf>,
    /// Gewählte KI-Themen (0.8)
    ki_themen: ki::Katalog,
    /// Reisen und Ereignisse vorschlagen (0.8)
    ki_ereignisse: bool,
    /// Gewähltes Sprachmodell (leer: keines) (0.9)
    ki_sprachmodell: String,
    /// Darstellung: "hell", "dunkel" oder "system" [N20]
    darstellung: String,
    /// Schriftgröße/Zoom [N21], 1.0 = 100 %
    zoom: f32,
}

impl Default for Einstellungen {
    fn default() -> Self {
        Einstellungen {
            quarantaene_ort: QuarantaeneOrt::Quellordner,
            sortier_ziel: Ziel::JeQuelle(sortieren::STANDARD_ZIELNAME.into()),
            sort_kopieren: false,
            sort_aufnahmedatum: true,
            sort_leere_ordner: false,
            sort_musik: true,
            quarantaene_orte: Vec::new(),
            ausschluesse: Vec::new(),
            bevorzugt: Vec::new(),
            ki_themen: ki::Katalog::standard(),
            ki_ereignisse: true,
            ki_sprachmodell: String::new(),
            darstellung: "hell".into(),
            zoom: 1.0,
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
    /// Bericht des letzten Programmabsturzes (absturz.txt)
    letzter_absturz: Option<String>,
    /// Ergebnis der Datenbank-Prüfung beim Start (None = in Ordnung)
    db_fehler: Option<String>,
    /// Unterbrochene Verschiebe-/Sortier-Läufe (Lauf, offene Dateien, Zeitpunkt) [S9].
    offene_laeufe: Vec<(LaufEintrag, u64, String)>,
    /// Ergebnisansicht, während die Quarantäne-Vorschau im Hintergrund entsteht.
    wartend: Option<Box<Ansicht>>,
    /// Ordner für die Themen-Sortierung mit KI (meist das Sortier-Ziel).
    ki_ordner: Vec<PathBuf>,
    /// Modelle im Modellordner (beim Öffnen der Ansichten gelesen).
    ki_modelle: Vec<ki::modelle::Modell>,
    /// Vorschaubilder der Rückfrage
    vorschau: Vorschaubilder,
    /// große Ansicht eines Fotos
    grossbild: Vorschaubilder,
    /// Übrige Vorschläge, während einer ausgeführt wird
    vorschlag_rest: Option<Box<VorschlagAnsicht>>,
    /// laufender Selbsttest eines Sprachmodells: (id, Ergebnis)
    sprach_test: Option<(String, Receiver<Result<String, String>>)>,
    sprach_ergebnis: Option<(bool, String)>,
    /// Eingabe für ein neues eigenes KI-Thema
    ki_neues_thema: NeuesThema,
    /// Standort-Liste, während Kopien erstellt werden
    wartend_standort: Option<Box<StandortAnsicht>>,
    /// Suche/Filter der Vorschau
    vorschau_filter: VorschauFilter,
    /// Quarantäne-Erinnerung: (Dateien, Bytes, Alter in Tagen)
    quarantaene_info: Option<QuarantaeneInfo>,
    quarantaene_rx: Option<Receiver<Option<QuarantaeneInfo>>>,
}

fn fehlschlag_text(f: &Fehlschlag) -> String {
    let t = fehlschlag_text_roh(f);
    if !matches!(f, Fehlschlag::Abgebrochen) {
        plattform::protokoll::fehler(&t);
    }
    t
}

fn fehlschlag_text_roh(f: &Fehlschlag) -> String {
    match f {
        Fehlschlag::Abgebrochen => "Abgebrochen.".into(),
        Fehlschlag::Datenbank(t) => format!("Fehler in der Datenbank: {t}"),
        Fehlschlag::LaufwerkGetrennt(p) => format!(
            "{} ist nicht mehr erreichbar (Laufwerk getrennt?). Bisherige Ergebnisse sind gespeichert – nach dem Anschließen „Fortsetzen“.",
            p.display()
        ),
    }
}

/// Quarantäne-Erinnerung: (Dateien, Bytes, Alter der ältesten in Tagen)
type QuarantaeneInfo = (u64, u64, Option<i64>);

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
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
            letzter_absturz: None,
            db_fehler: None,
            offene_laeufe: Vec::new(),
            wartend: None,
            ki_ordner: Vec::new(),
            ki_modelle: Vec::new(),
            vorschau: Vorschaubilder::default(),
            grossbild: Vorschaubilder::mit_groesse(1200, 6),
            vorschlag_rest: None,
            sprach_test: None,
            sprach_ergebnis: None,
            ki_neues_thema: NeuesThema { foto: true, ..Default::default() },
            wartend_standort: None,
            vorschau_filter: VorschauFilter::default(),
            quarantaene_info: None,
            quarantaene_rx: None,
        };
        // Absturz beim letzten Mal?
        app.letzter_absturz = plattform::protokoll::absturz_datei()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .filter(|t| !t.is_empty());
        // Datenbank prüfen, im Hintergrund täglich sichern (0.8)
        if let Some(db) = &app.datenbank {
            if let Ok(d) = datenbank::Datenbank::oeffnen(db) {
                if let Ok(Some(f)) = d.pruefen() {
                    plattform::protokoll::fehler(&format!("Datenbank-Prüfung: {f}"));
                    app.db_fehler = Some(f);
                }
            }
            if app.db_fehler.is_none() {
                let p = db.clone();
                thread::spawn(move || match datenbank::sicherung_falls_noetig(&p) {
                    Ok(Some(z)) => plattform::protokoll::info(&format!("Datenbank gesichert: {}", z.display())),
                    Ok(None) => {}
                    Err(e) => plattform::protokoll::fehler(&format!("Datenbank-Sicherung fehlgeschlagen: {e}")),
                });
            }
        }
        // Zuerst unterbrochene Dateiaktionen sauber abschließen [S8]
        if let Some(db) = &app.datenbank {
            match aktionen::nach_absturz_aufraeumen(db) {
                Ok(m) => app.absturz_meldungen = m,
                Err(f) => app.meldung = Some((fehlschlag_text(&f), true)),
            }
        }
        app.einstellungen_laden();
        app.darstellung_anwenden(&cc.egui_ctx);
        app.quarantaene_pruefen(&cc.egui_ctx);
        app.letzten_durchlauf_laden();
        app
    }

    /// Nach der Rückfrage: Reisen/Ereignisse ab `nr` bestätigen lassen, sonst Vorschau.
    fn ereignisse_oder_vorschau(&mut self, erg: Box<ki::KiErgebnis>, nr: usize) -> Zustand {
        if let Some(v) = erg.ereignisse.get(nr) {
            let name = v.ereignis.name.clone();
            let auswahl = vec![true; v.ereignis.dateien.len()];
            self.vorschau.leeren();
            return Zustand::KiEreignisse { erg, nr, name, auswahl, gross: None };
        }
        self.vorschau.leeren();
        let mut plan = ki::planen(&erg, self.einst.sort_aufnahmedatum);
        plan.geschuetzt = self.einst.ausschluesse.clone();
        Zustand::Vorschau { plan: Box::new(plan), zurueck: Zurueck::Ki, bestaetigen: false }
    }

    /// Nach der Analyse: offene Dateien nachfragen oder gleich zur Vorschau.
    fn rueckfrage_oder_vorschau(&mut self, erg: Box<ki::KiErgebnis>, ausgenommen: HashSet<usize>) -> Zustand {
        let gruppen = ki::gruppieren(&erg, &ausgenommen);
        if gruppen.is_empty() {
            return self.ereignisse_oder_vorschau(erg, 0);
        }
        let auswahl = vec![true; gruppen[0].dateien.len()];
        Zustand::KiRueckfrage { erg, gruppen, auswahl, ausgenommen, zugeordnet: 0, uebertragen: 0 }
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
        e.sort_musik = lies("sort_musik").as_deref() != Some("0");
        let liste = |k: &str| -> Vec<PathBuf> {
            lies(k).map(|t| t.lines().filter(|z| !z.is_empty()).map(PathBuf::from).collect()).unwrap_or_default()
        };
        e.quarantaene_orte = liste("quarantaene_orte");
        e.ausschluesse = liste("ausschluesse");
        e.bevorzugt = liste("bevorzugte_ordner");
        e.ki_themen =
            lies("ki_themen").and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_else(ki::Katalog::standard);
        e.ki_ereignisse = lies("ki_ereignisse").map(|t| t != "0").unwrap_or(true);
        e.ki_sprachmodell = lies("ki_sprachmodell").unwrap_or_default();
        e.darstellung = lies("darstellung").unwrap_or_else(|| "hell".into());
        e.zoom = lies("schriftgroesse").and_then(|z| z.parse().ok()).unwrap_or(1.0f32).clamp(0.7, 2.5);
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
            ("sort_musik", b(e.sort_musik)),
            ("quarantaene_orte", orte.as_str()),
            ("ausschluesse", ausschluesse.as_str()),
            ("bevorzugte_ordner", bevorzugt.as_str()),
        ] {
            if let Err(err) = db.einstellung_setzen(k, Some(v)) {
                self.meldung = Some((format!("Einstellungen konnten nicht gespeichert werden: {err}"), true));
            }
        }
        let _ = db.einstellung_setzen("darstellung", Some(&e.darstellung));
        if let Ok(t) = serde_json::to_string(&e.ki_themen) {
            let _ = db.einstellung_setzen("ki_themen", Some(&t));
        }
        let _ = db.einstellung_setzen("ki_sprachmodell", Some(&e.ki_sprachmodell));
        let _ = db.einstellung_setzen("ki_ereignisse", Some(if e.ki_ereignisse { "1" } else { "0" }));
        let _ = db.einstellung_setzen("schriftgroesse", Some(&format!("{:.2}", e.zoom)));
    }

    /// Modelle neu einlesen.
    fn ki_modelle_laden(&mut self) {
        self.ki_modelle = ki::modelle::ordner().map(|o| ki::modelle::auflisten(&o)).unwrap_or_default();
    }

    /// Darstellung anwenden [N20].
    fn darstellung_anwenden(&self, ctx: &egui::Context) {
        stil_setzen(ctx);
        ctx.set_zoom_factor(self.einst.zoom);
        ctx.set_theme(match self.einst.darstellung.as_str() {
            "dunkel" => egui::ThemePreference::Dark,
            "system" => egui::ThemePreference::System,
            _ => egui::ThemePreference::Light,
        });
    }

    fn ki_starten(&mut self, ctx: &egui::Context) {
        let Some(db) = self.datenbank.clone() else { return };
        let opt = ki::KiOptionen {
            ordner: self.ki_ordner.clone(),
            datenbank: db,
            modellordner: None,
            ausschluss_ordner: self.einst.ausschluesse.clone(),
            aufnahmedatum: self.einst.sort_aufnahmedatum,
            katalog: self.einst.ki_themen.clone(),
            ereignisse: self.einst.ki_ereignisse,
        };
        self.meldung = None;
        let v = Self::hintergrund(ctx, move |abbruch, melde| match ki::themen_planen(&opt, abbruch, melde) {
            Ok((_, erg)) => Nachricht::KiAnalyseFertig(Box::new(erg)),
            Err(f) => Nachricht::Fehlschlag(f),
        });
        self.zustand = Zustand::KiAnalyse(v);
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
            // Ruhezustand verhindern, solange der Vorgang läuft (0.8)
            let _wach = plattform::wach::Wachhalter::neu("Dateisortierer arbeitet");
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
            musik_nach_interpret: self.einst.sort_musik,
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
        let ki_laeuft = matches!(self.zustand, Zustand::KiAnalyse(_));
        let (vorgang, art) = match &mut self.zustand {
            Zustand::Sucht(v) | Zustand::Planen(v) | Zustand::KiAnalyse(v) | Zustand::Werkzeug(v, _) => (v, None),
            Zustand::Fuehrt(v, a) => (v, Some(*a)),
            _ => return,
        };
        let mut neu: Option<Zustand> = None;
        let mut ki_fertig: Option<Box<ki::KiErgebnis>> = None;
        let mut abgerissen = false;
        loop {
            let n = match vorgang.rx.try_recv() {
                Ok(n) => n,
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    // Hintergrund-Arbeit ohne Ergebnis beendet = Absturz im Thread
                    abgerissen = neu.is_none() && ki_fertig.is_none();
                    break;
                }
            };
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
                Nachricht::KiAnalyseFertig(erg) => ki_fertig = Some(erg),
                Nachricht::VorschlaegeFertig(erg) => {
                    let mut a = self.vorschlag_rest.take().unwrap_or_default();
                    // eine Suche wird gleich geöffnet
                    a.offen = erg.liste.first().filter(|v| v.art == ki::vorschlaege::VorschlagArt::Suche).map(|_| 0);
                    a.gross = None;
                    a.ergebnis = Some(*erg);
                    neu = Some(Zustand::Vorschlaege(a));
                }
                Nachricht::AehnlichFertig(q, g) => {
                    plattform::protokoll::info(&format!("Ähnliche Fotos: {} Gruppen", g.len()));
                    neu = Some(Zustand::Aehnlich(Box::new(AehnlichAnsicht::neu(q, g))))
                }
                Nachricht::StandortFertig(d) => neu = Some(Zustand::Standort(Box::new(StandortAnsicht::neu(d)))),
                Nachricht::KopienFertig(n, ordner, fehler) => {
                    self.meldung = Some((
                        if fehler.is_empty() {
                            format!("{n} Kopien ohne Standort erstellt in {}.", ordner.display())
                        } else {
                            format!(
                                "{n} Kopien ohne Standort erstellt in {}; {} nicht möglich (z. B. {}: {}).",
                                ordner.display(),
                                fehler.len(),
                                fehler[0].pfad.display(),
                                fehler[0].meldung
                            )
                        },
                        !fehler.is_empty(),
                    ));
                    let _ = plattform::protokoll::oeffnen(&ordner);
                    neu = self.wartend_standort.take().map(Zustand::Standort);
                }
                Nachricht::AusfuehrungFertig(b) => {
                    neu = Some(Zustand::Bericht { bericht: b, art: art.unwrap_or(LaufArt::Quarantaene) })
                }
                Nachricht::Fehlschlag(Fehlschlag::Abgebrochen) if ki_laeuft => {
                    self.meldung = Some((
                        "KI-Analyse abgebrochen. Es wurde nichts verschoben. Bisherige Ergebnisse sind gespeichert – ein neuer Start macht dort weiter.".into(),
                        false,
                    ));
                    neu = Some(Zustand::Ki);
                }
                Nachricht::Fehlschlag(f) if ki_laeuft => {
                    self.meldung = Some((fehlschlag_text(&f), true));
                    neu = Some(Zustand::Ki);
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
        if abgerissen {
            self.meldung = Some((
                "Unerwarteter Fehler – der Vorgang wurde abgebrochen. Details stehen im Protokoll (Einstellungen -> Protokoll öffnen).".into(),
                true,
            ));
            neu = Some(Zustand::Bereit);
        }
        if let Some(erg) = ki_fertig {
            neu = Some(self.rueckfrage_oder_vorschau(erg, HashSet::new()));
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
    /// Quarantäne-Erinnerung im Hintergrund ermitteln (bekannte Orte).
    fn quarantaene_pruefen(&mut self, ctx: &egui::Context) {
        let mut orte: Vec<PathBuf> = self.einst.quarantaene_orte.clone();
        if let QuarantaeneOrt::Eigener(p) = &self.einst.quarantaene_ort {
            orte.push(p.clone());
        }
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let liste = quarantaene::finden(&orte);
            let dateien: u64 = liste.iter().map(|q| q.dateien.len() as u64).sum();
            let bytes: u64 = liste.iter().map(|q| q.bytes).sum();
            let heute = chrono::Local::now().date_naive();
            let alter = liste
                .iter()
                .filter(|q| !q.dateien.is_empty())
                .filter_map(|q| chrono::NaiveDate::parse_from_str(q.zeitpunkt.get(..10)?, "%d.%m.%Y").ok())
                .map(|d| (heute - d).num_days())
                .max();
            let _ = tx.send(Some((dateien, bytes, alter)));
            ctx.request_repaint();
        });
        self.quarantaene_rx = Some(rx);
    }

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
                self.quarantaene_pruefen(ctx);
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
                        Zurueck::Ki => self.zustand = Zustand::Ki,
                        Zurueck::Aehnlich(a) => self.zustand = Zustand::Aehnlich(a),
                        Zurueck::Vorschlaege(a) => self.zustand = Zustand::Vorschlaege(a),
                    }
                }
            }
            Aktion::Ausfuehren => {
                if let Zustand::Vorschau { plan, zurueck, .. } = std::mem::replace(&mut self.zustand, Zustand::Bereit) {
                    self.vorschlag_rest = None;
                    if let Zurueck::Vorschlaege(mut a) = zurueck {
                        // den übernommenen Vorschlag aus der Liste nehmen
                        if let (Some(nr), Some(e)) = (a.offen.take(), a.ergebnis.as_mut()) {
                            if nr < e.liste.len() {
                                e.liste.remove(nr);
                            }
                        }
                        self.vorschlag_rest = Some(a);
                    }
                    if plan.art == LaufArt::Themen {
                        // Weggelassene merken: nicht erneut vorschlagen
                        let weg: Vec<PathBuf> = plan
                            .hinweise
                            .iter()
                            .filter(|h| h.meldung.starts_with(WEGGELASSEN))
                            .map(|h| h.pfad.clone())
                            .collect();
                        if let Some(db) = &self.datenbank {
                            let _ = ki::analyse::ablehnen(db, &weg);
                        }
                    }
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
            Aktion::EinstellungenZeigen => {
                self.ki_modelle_laden();
                self.zustand = Zustand::Einstellungen { umzug: None }
            }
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
            Aktion::KiZeigen(ordner) => {
                if let Some(o) = ordner {
                    self.ki_ordner = o.into_iter().filter(|p| p.is_dir()).collect();
                }
                if self.ki_ordner.is_empty() {
                    // Standard: Sortier-Ziel der gewählten Ordner, sonst die Ordner selbst
                    self.ki_ordner = match &self.einst.sortier_ziel {
                        Ziel::Gemeinsam(p) if p.is_dir() => vec![p.clone()],
                        Ziel::JeQuelle(n) => self
                            .quellen
                            .iter()
                            .map(|q| if q.join(n).is_dir() { q.join(n) } else { q.clone() })
                            .collect(),
                        _ => self.quellen.clone(),
                    };
                }
                self.ki_modelle_laden();
                self.zustand = Zustand::Ki;
            }
            Aktion::KiStarten => self.ki_starten(ctx),
            Aktion::VorschlaegeZeigen => {
                if self.ki_ordner.is_empty() {
                    self.ki_ordner = self.quellen.clone();
                }
                self.ki_modelle_laden();
                self.vorschlag_rest = None;
                self.zustand = Zustand::Vorschlaege(Box::default());
            }
            Aktion::VorschlaegeStarten => self.vorschlaege_starten(ctx, false),
            Aktion::VorschlaegeSuchen => self.vorschlaege_starten(ctx, true),
            Aktion::VorschlaegeWeiter => {
                if let Some(a) = self.vorschlag_rest.take() {
                    self.vorschau.leeren();
                    self.zustand = Zustand::Vorschlaege(a);
                }
            }
            Aktion::VorschlagUebernehmen => {
                if let Zustand::Vorschlaege(a) = std::mem::replace(&mut self.zustand, Zustand::Bereit) {
                    let v = a.offen.and_then(|n| a.ergebnis.as_ref()?.liste.get(n));
                    let Some(v) = v else {
                        self.zustand = Zustand::Vorschlaege(a);
                        return;
                    };
                    let mut plan = if v.art == ki::vorschlaege::VorschlagArt::KannWeg {
                        ki::vorschlaege::plan_quarantaene(v, &self.ki_ordner, &self.einst.quarantaene_ort)
                    } else {
                        ki::vorschlaege::plan_verschieben(v, self.einst.sort_aufnahmedatum)
                    };
                    plan.geschuetzt = self.einst.ausschluesse.clone();
                    self.zustand = Zustand::Vorschau {
                        plan: Box::new(plan),
                        zurueck: Zurueck::Vorschlaege(a),
                        bestaetigen: false,
                    };
                }
            }
            Aktion::SprachmodellWaehlen(id) => self.sprachmodell_pruefen(ctx, id),
            Aktion::ModellordnerOeffnen => {
                if let Some(p) = ki::modelle::ordner() {
                    let _ = plattform::protokoll::oeffnen(&p);
                } else {
                    self.meldung = Some(("Ordner „modelle“ neben dem Programm nicht gefunden.".into(), true));
                }
            }
            Aktion::AehnlichStarten => {
                let Some(db) = self.datenbank.clone() else { return };
                let quellen = self.quellen.clone();
                let ausschluss = self.einst.ausschluesse.clone();
                self.meldung = None;
                let v = Self::hintergrund(ctx, move |abbruch, melde| {
                    match kern::aehnlich::suchen(&quellen, &ausschluss, &db, abbruch, melde) {
                        Ok(g) => Nachricht::AehnlichFertig(quellen, g),
                        Err(f) => Nachricht::Fehlschlag(f),
                    }
                });
                self.zustand = Zustand::Werkzeug(v, "Ähnliche Fotos werden gesucht …");
            }
            Aktion::AehnlichPlanen => {
                if let Zustand::Aehnlich(a) = std::mem::replace(&mut self.zustand, Zustand::Bereit) {
                    let ergebnis = kern::aehnlich::als_ergebnis(&a.quellen, &a.gruppen);
                    let auswahl: Vec<aktionen::Auswahl> = a
                        .auswahl
                        .iter()
                        .enumerate()
                        .filter(|(_, (an, _))| *an)
                        .map(|(gruppe, (_, behalten))| aktionen::Auswahl { gruppe, behalten: *behalten })
                        .collect();
                    let mut plan = aktionen::quarantaene_planen(&ergebnis, &auswahl, &self.einst.quarantaene_ort);
                    // keine gemeinsame Prüfsumme: die Bilder sind nur ähnlich
                    plan.aktionen.iter_mut().for_each(|x| x.hash = None);
                    self.zustand =
                        Zustand::Vorschau { plan: Box::new(plan), zurueck: Zurueck::Aehnlich(a), bestaetigen: false };
                }
            }
            Aktion::StandortStarten => {
                let quellen = self.quellen.clone();
                let ausschluss = self.einst.ausschluesse.clone();
                self.meldung = None;
                let v = Self::hintergrund(ctx, move |abbruch, melde| {
                    match kern::standort::suchen(&quellen, &ausschluss, abbruch, melde) {
                        Ok(d) => Nachricht::StandortFertig(d),
                        Err(f) => Nachricht::Fehlschlag(f),
                    }
                });
                self.zustand = Zustand::Werkzeug(v, "Fotos und Videos werden auf Standortangaben geprüft …");
            }
            Aktion::StandortKopien => {
                let Some(ordner) =
                    rfd::FileDialog::new().set_title("Ordner für die Kopien ohne Standort").pick_folder()
                else {
                    return;
                };
                if let Zustand::Standort(s) = std::mem::replace(&mut self.zustand, Zustand::Bereit) {
                    let pfade: Vec<PathBuf> =
                        s.dateien.iter().zip(&s.auswahl).filter(|(_, a)| **a).map(|(d, _)| d.pfad.clone()).collect();
                    self.wartend_standort = Some(s);
                    let v = Self::hintergrund(ctx, move |abbruch, melde| {
                        let mut fehler = Vec::new();
                        let mut n = 0;
                        for (i, p) in pfade.iter().enumerate() {
                            if abbruch.load(Ordering::Relaxed) {
                                break;
                            }
                            melde(Fortschritt {
                                phase: kern::Phase::Standort,
                                dateien_erledigt: i as u64,
                                dateien_gesamt: pfade.len() as u64,
                                bytes_erledigt: 0,
                                bytes_gesamt: 0,
                                aktuell: Some(p.clone()),
                            });
                            match kern::standort::kopie_ohne_standort(p, &ordner) {
                                Ok(_) => n += 1,
                                Err(m) => fehler.push(Fehler { pfad: p.clone(), meldung: m }),
                            }
                        }
                        Nachricht::KopienFertig(n, ordner, fehler)
                    });
                    self.zustand = Zustand::Werkzeug(v, "Kopien ohne Standort werden erstellt …");
                }
            }
            Aktion::KiZuordnen(thema) => {
                let Some(db) = self.datenbank.clone() else { return };
                if let Zustand::KiRueckfrage { mut erg, gruppen, auswahl, ausgenommen, zugeordnet, uebertragen } =
                    std::mem::replace(&mut self.zustand, Zustand::Bereit)
                {
                    let gewaehlt: Vec<usize> =
                        gruppen[0].dateien.iter().zip(&auswahl).filter(|(_, a)| **a).map(|(i, _)| *i).collect();
                    match ki::zuordnen(&db, &mut erg, &gewaehlt, thema) {
                        Ok(n) => {
                            self.meldung = (n > 0).then(|| {
                                (
                                    format!(
                                        "{} weitere ähnliche Bilder wurden ebenfalls zugeordnet.",
                                        format::zahl(n as u64)
                                    ),
                                    false,
                                )
                            });
                            let z = self.rueckfrage_oder_vorschau(erg, ausgenommen);
                            self.zustand = match z {
                                Zustand::KiRueckfrage { erg, gruppen, auswahl, ausgenommen, .. } => {
                                    Zustand::KiRueckfrage {
                                        erg,
                                        gruppen,
                                        auswahl,
                                        ausgenommen,
                                        zugeordnet: zugeordnet + gewaehlt.len(),
                                        uebertragen: uebertragen + n,
                                    }
                                }
                                z => z,
                            };
                        }
                        Err(f) => {
                            self.meldung = Some((fehlschlag_text(&f), true));
                            self.zustand =
                                Zustand::KiRueckfrage { erg, gruppen, auswahl, ausgenommen, zugeordnet, uebertragen };
                        }
                    }
                }
            }
            Aktion::KiUeberspringen => {
                if let Zustand::KiRueckfrage { erg, gruppen, mut ausgenommen, zugeordnet, uebertragen, .. } =
                    std::mem::replace(&mut self.zustand, Zustand::Bereit)
                {
                    ausgenommen.extend(gruppen[0].dateien.iter().copied());
                    self.zustand = match self.rueckfrage_oder_vorschau(erg, ausgenommen) {
                        Zustand::KiRueckfrage { erg, gruppen, auswahl, ausgenommen, .. } => {
                            Zustand::KiRueckfrage { erg, gruppen, auswahl, ausgenommen, zugeordnet, uebertragen }
                        }
                        z => z,
                    };
                }
            }
            Aktion::KiZurVorschau => match std::mem::replace(&mut self.zustand, Zustand::Bereit) {
                // aus der Rückfrage: noch Reisen/Ereignisse bestätigen
                Zustand::KiRueckfrage { erg, .. } => self.zustand = self.ereignisse_oder_vorschau(erg, 0),
                Zustand::KiEreignisse { erg, .. } => self.zustand = self.ereignisse_oder_vorschau(erg, usize::MAX),
                z => self.zustand = z,
            },
            Aktion::KiEreignis(ja) => {
                if let Zustand::KiEreignisse { mut erg, nr, name, auswahl, .. } =
                    std::mem::replace(&mut self.zustand, Zustand::Bereit)
                {
                    if ja {
                        // abgewählte Fotos gehören nicht zum Ereignis
                        let mut an = auswahl.iter();
                        erg.ereignisse[nr].ereignis.dateien.retain(|_| an.next().copied().unwrap_or(true));
                        erg.ereignisse[nr].angenommen = Some(name.trim().to_string());
                    }
                    self.zustand = self.ereignisse_oder_vorschau(erg, nr + 1);
                }
            }
            Aktion::Schriftgroesse(z) => {
                self.einst.zoom = z.clamp(0.7, 2.5);
                self.einstellungen_speichern();
                self.darstellung_anwenden(ctx);
            }
            Aktion::ProtokollOeffnen => {
                if let Some(p) = plattform::protokoll::datei() {
                    if !p.exists() {
                        plattform::protokoll::info("Protokoll angelegt");
                    }
                    if let Err(e) = plattform::protokoll::oeffnen(&p) {
                        self.meldung =
                            Some((format!("Protokoll konnte nicht geöffnet werden: {e} ({})", p.display()), true));
                    }
                }
            }
            Aktion::DatenordnerOeffnen => {
                if let Some(p) = self.datenbank.as_ref().and_then(|d| d.parent().map(|p| p.to_path_buf())) {
                    let _ = plattform::protokoll::oeffnen(&p);
                }
            }
            Aktion::DbVerkleinern => {
                if let Some(p) = self.datenbank.clone() {
                    let vorher = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
                    match datenbank::Datenbank::oeffnen(&p).and_then(|d| d.verkleinern()) {
                        Ok(()) => {
                            let nachher = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
                            self.meldung = Some((
                                format!(
                                    "Datenbank verkleinert: {} -> {}.",
                                    format::groesse(vorher),
                                    format::groesse(nachher)
                                ),
                                false,
                            ));
                        }
                        Err(e) => self.meldung = Some((format!("Fehler in der Datenbank: {e}"), true)),
                    }
                }
            }
            Aktion::DbZurueckholen(sicherung) => {
                if let Some(p) = self.datenbank.clone() {
                    match datenbank::sicherung_zurueckholen(&p, &sicherung) {
                        Ok(()) => {
                            plattform::protokoll::info(&format!("Sicherung zurückgeholt: {}", sicherung.display()));
                            self.einstellungen_laden();
                            self.darstellung_anwenden(ctx);
                            self.meldung = Some((
                                "Sicherung zurückgeholt. Die bisherige Datenbank liegt im Sicherungsordner.".into(),
                                false,
                            ));
                        }
                        Err(e) => self.meldung = Some((format!("Zurückholen fehlgeschlagen: {e}"), true)),
                    }
                }
            }
            Aktion::Darstellung(d) => {
                self.einst.darstellung = d.into();
                self.einstellungen_speichern();
                self.darstellung_anwenden(ctx);
            }
            Aktion::KiVergessen => {
                if let Some(db) = self.db() {
                    match db.ki_vergessen() {
                        Ok(n) => {
                            self.meldung = Some((
                                format!("{} gespeicherte KI-Ergebnisse gelöscht.", format::zahl(n as u64)),
                                false,
                            ))
                        }
                        Err(e) => self.meldung = Some((format!("Fehler in der Datenbank: {e}"), true)),
                    }
                }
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

    /// Vorschläge oder Fotosuche im Hintergrund.
    fn vorschlaege_starten(&mut self, ctx: &egui::Context, suche: bool) {
        let Some(db) = self.datenbank.clone() else { return };
        let Zustand::Vorschlaege(a) = std::mem::replace(&mut self.zustand, Zustand::Bereit) else { return };
        let frage = a.frage.clone();
        self.vorschlag_rest = Some(a);
        let sprachmodell = self.sprachmodell_dateien(&self.einst.ki_sprachmodell);
        let opt = ki::vorschlaege::VorschlagOptionen {
            ordner: self.ki_ordner.clone(),
            datenbank: db,
            modellordner: None,
            ausschluss_ordner: self.einst.ausschluesse.clone(),
            sprachmodell,
        };
        self.meldung = None;
        self.vorschau.leeren();
        let v = Self::hintergrund(ctx, move |abbruch, melde| {
            let r = if suche {
                ki::vorschlaege::suchen(&opt, &frage, abbruch, melde)
            } else {
                ki::vorschlaege::vorschlagen(&opt, abbruch, melde)
            };
            match r {
                Ok(e) => Nachricht::VorschlaegeFertig(Box::new(e)),
                Err(f) => Nachricht::Fehlschlag(f),
            }
        });
        self.zustand = Zustand::Werkzeug(v, "Die KI schaut sich deine Dateien an …");
    }

    /// Modelldatei und mmproj-Datei eines gewählten Sprachmodells.
    fn sprachmodell_dateien(&self, id: &str) -> Option<(PathBuf, Option<PathBuf>)> {
        let m = ki::modelle::sprachmodelle(&self.ki_modelle).into_iter().find(|m| m.eintrag.id == id && m.vorhanden)?;
        Some((m.datei("modell")?, m.datei("projektor")))
    }

    /// Sprachmodell wählen: erst nach bestandenem Selbsttest speichern.
    fn sprachmodell_pruefen(&mut self, ctx: &egui::Context, id: String) {
        self.sprach_ergebnis = None;
        if id.is_empty() {
            self.einst.ki_sprachmodell = id;
            self.einstellungen_speichern();
            return;
        }
        let Some((modell, projektor)) = self.sprachmodell_dateien(&id) else { return };
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let _wach = plattform::wach::Wachhalter::neu("Dateisortierer prüft das Sprachmodell");
            let _ = tx.send(ki::sprache::selbsttest(&modell, projektor.as_deref()));
            ctx.request_repaint();
        });
        self.sprach_test = Some((id, rx));
    }

    fn sprachtest_abholen(&mut self) {
        let Some((id, rx)) = &self.sprach_test else { return };
        let r = match rx.try_recv() {
            Ok(r) => r,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Err("Der Selbsttest wurde unerwartet beendet.".into()),
        };
        let id = id.clone();
        self.sprach_test = None;
        match r {
            Ok(t) => {
                self.einst.ki_sprachmodell = id;
                self.einstellungen_speichern();
                self.sprach_ergebnis = Some((true, t));
            }
            Err(t) => {
                plattform::protokoll::fehler(&format!("Sprachmodell-Test: {t}"));
                self.sprach_ergebnis = Some((false, format!("Nicht übernommen: {t}")));
            }
        }
    }

    /// Kopfleiste: Name, Version und Navigation.
    fn kopfleiste(&mut self, ui: &mut egui::Ui) -> Aktion {
        let mut aktion = Aktion::Nichts;
        let beschaeftigt = matches!(
            self.zustand,
            Zustand::Sucht(_) | Zustand::Planen(_) | Zustand::KiAnalyse(_) | Zustand::Werkzeug(..) | Zustand::Fuehrt(..)
        );
        let hier = match &self.zustand {
            Zustand::Verlauf { .. } => 1,
            Zustand::Quarantaene { .. } => 2,
            Zustand::Einstellungen { .. } => 3,
            _ => 0,
        };
        ui.horizontal(|ui| {
            ui.label(RichText::new("Dateisortierer").size(18.0).strong());
            ui.label(RichText::new(env!("CARGO_PKG_VERSION")).small().color(hinweis()));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_enabled_ui(!beschaeftigt, |ui| {
                    // von rechts nach links
                    for (nr, text) in [(3, "Einstellungen"), (2, "Quarantäne"), (1, "Verlauf"), (0, "Startseite")] {
                        if ui.selectable_label(hier == nr, text).clicked() {
                            aktion = match nr {
                                1 => Aktion::VerlaufZeigen,
                                2 => Aktion::QuarantaeneZeigen,
                                3 => Aktion::EinstellungenZeigen,
                                _ => Aktion::Startseite,
                            };
                        }
                    }
                });
            });
        });
        aktion
    }

    // ------------------------------------------------------- Ansichten --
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
                    ui.label(RichText::new(&f.meldung).color(orange()));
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
        DUNKEL.store(ui.visuals().dark_mode, std::sync::atomic::Ordering::Relaxed);
        // Schriftgröße per Strg +/- geändert? Merken. [N21]
        let z = ui.ctx().zoom_factor();
        if (z - self.einst.zoom).abs() > 0.01 {
            self.einst.zoom = z.clamp(0.7, 2.5);
            self.einstellungen_speichern();
        }
        let ctx = ui.ctx().clone();
        self.nachrichten_abholen();

        self.sprachtest_abholen();
        // Ordner mit der Maus hineinziehen (nur auf der Startseite)
        if matches!(self.zustand, Zustand::Bereit) {
            let gezogen: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().filter_map(|f| { let p = f.path(); (!p.as_os_str().is_empty()).then(|| p.to_path_buf()) }).collect());
            for p in gezogen {
                if p.is_dir() {
                    self.quelle_hinzufuegen(p);
                    self.meldung = None;
                } else {
                    self.meldung = Some(("Bitte Ordner hineinziehen, keine einzelnen Dateien.".into(), true));
                }
            }
        }

        let nav = egui::Panel::top("kopf")
            .show(ui, |ui| {
                ui.add_space(4.0);
                let a = self.kopfleiste(ui);
                ui.add_space(3.0);
                a
            })
            .inner;

        egui::Panel::bottom("status").show(ui, |ui| match &self.meldung {
            Some((t, true)) => {
                ui.label(RichText::new(t).color(rot()));
            }
            Some((t, false)) => {
                ui.label(t);
            }
            None => {
                ui.label(RichText::new("Bereit.").color(hinweis()));
            }
        });

        let mut aktion = Aktion::Nichts;
        egui::CentralPanel::default().show(ui, |ui| {
            // Inhalt höchstens etwa 900 Pixel breit, mittig
            let mut rect = ui.available_rect_before_wrap();
            let rand = ((rect.width() - INHALT_BREITE) / 2.0).max(0.0);
            rect.min.x += rand;
            rect.max.x -= rand;
            let mut innen = ui.new_child(egui::UiBuilder::new().max_rect(rect));
            let ui = &mut innen;
            // Zustand kurz herausnehmen, damit Ansichten auch `self` nutzen können
            let mut zustand = std::mem::replace(&mut self.zustand, Zustand::Bereit);
            aktion = match &mut zustand {
                Zustand::Bereit => egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| self.ansicht_bereit(ui, &ctx))
                    .inner,
                Zustand::Vorschlaege(_) => {
                    std::mem::swap(&mut self.zustand, &mut zustand);
                    let a = self.ansicht_vorschlaege(ui);
                    std::mem::swap(&mut self.zustand, &mut zustand);
                    a
                }
                Zustand::Sucht(v) => {
                    Self::ansicht_vorgang(ui, v, "Durchsuchen läuft …", "Beim Durchsuchen wird nichts verändert.");
                    Aktion::Nichts
                }
                Zustand::Planen(v) => {
                    Self::ansicht_vorgang(ui, v, "Vorschau wird erstellt …", "Es wird noch nichts verändert.");
                    Aktion::Nichts
                }
                Zustand::Ergebnis(a) => {
                    let (ak, m) = Self::ansicht_ergebnis(a, &mut self.vorschau, ui);
                    if m.is_some() {
                        self.meldung = m;
                    }
                    ak
                }
                Zustand::Sortieren => self.ansicht_sortieren(ui),
                Zustand::Ki => egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| self.ansicht_ki(ui))
                    .inner,
                Zustand::KiEreignisse { .. } => {
                    std::mem::swap(&mut self.zustand, &mut zustand);
                    let a = self.ansicht_ereignisse(ui);
                    std::mem::swap(&mut self.zustand, &mut zustand);
                    a
                }
                Zustand::KiRueckfrage { .. } => {
                    // diese Ansicht arbeitet direkt auf self.zustand
                    std::mem::swap(&mut self.zustand, &mut zustand);
                    let a = self.ansicht_rueckfrage(ui);
                    std::mem::swap(&mut self.zustand, &mut zustand);
                    a
                }
                Zustand::Werkzeug(v, titel) => {
                    Self::ansicht_vorgang(ui, v, titel, "Es wird nichts verändert.");
                    Aktion::Nichts
                }
                Zustand::Aehnlich(_) | Zustand::Standort(_) => {
                    // diese Ansichten arbeiten direkt auf self.zustand
                    std::mem::swap(&mut self.zustand, &mut zustand);
                    let a = if matches!(self.zustand, Zustand::Aehnlich(_)) {
                        self.ansicht_aehnlich(ui)
                    } else {
                        self.ansicht_standort(ui)
                    };
                    std::mem::swap(&mut self.zustand, &mut zustand);
                    a
                }
                Zustand::KiAnalyse(v) => {
                    Self::ansicht_vorgang(
                        ui,
                        v,
                        "KI-Analyse läuft …",
                        "Es wird nichts verschoben. Ergebnisse werden laufend gespeichert – nach einem Abbruch geht es dort weiter.",
                    );
                    Aktion::Nichts
                }
                Zustand::Vorschau { plan, zurueck, bestaetigen } => {
                    Self::ansicht_vorschau(
                        plan,
                        bestaetigen,
                        zurueck,
                        &self.einst.quarantaene_ort,
                        &mut self.vorschau_filter,
                        ui,
                        &ctx,
                    )
                }
                Zustand::Fuehrt(v, art) => {
                    let titel = match art {
                        LaufArt::Sortieren => "Dateien werden sortiert …",
                        LaufArt::Themen => "Dateien werden in die Themenordner verschoben …",
                        _ => "Dateien werden verschoben …",
                    };
                    Self::ansicht_vorgang(
                        ui,
                        v,
                        titel,
                        "Abbrechen wirkt nach der aktuellen Datei – nie mitten in einer Datei.",
                    );
                    Aktion::Nichts
                }
                Zustand::Bericht { bericht, art } => {
                    Self::ansicht_bericht(bericht, *art, self.vorschlag_rest.is_some(), ui)
                }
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
        if !matches!(nav, Aktion::Nichts) {
            aktion = nav;
        }
        self.aktion_ausfuehren(aktion, &ctx);

        // Meldungen nach einem Absturz einmalig anzeigen [S8]
        if let Some(bericht) = &self.letzter_absturz {
            let mut zu = false;
            egui::Modal::new(egui::Id::unique("letzter_absturz")).show(&ctx, |ui| {
                ui.set_width(560.0);
                ui.heading("Das Programm wurde beim letzten Mal unerwartet beendet");
                ui.label("Dateien sind dadurch nicht verloren gegangen: Unterbrochene Verschiebungen werden beim Start automatisch abgeschlossen oder zurückgerollt. Wenn du den Fehler melden möchtest, schicke bitte den Bericht bzw. das Protokoll mit.");
                egui::ScrollArea::vertical().max_height(200.0).show(ui, |ui| {
                    ui.label(RichText::new(bericht.lines().take(12).collect::<Vec<_>>().join("\n")).small().monospace());
                });
                ui.horizontal(|ui| {
                    if ui.button("Protokoll öffnen").clicked() {
                        if let Some(p) = plattform::protokoll::datei() {
                            let _ = plattform::protokoll::oeffnen(&p);
                        }
                    }
                    if ui.button("OK").clicked() {
                        zu = true;
                    }
                });
            });
            if zu {
                if let Some(p) = plattform::protokoll::absturz_datei() {
                    let _ = std::fs::rename(&p, p.with_file_name("absturz.gelesen.txt"));
                }
                self.letzter_absturz = None;
            }
        }
        if let (Some(f), Some(db)) = (self.db_fehler.clone(), self.datenbank.clone()) {
            let mut zu = false;
            let neueste = datenbank::sicherungen(&db).into_iter().next();
            egui::Modal::new(egui::Id::unique("db_fehler")).show(&ctx, |ui| {
                ui.set_width(560.0);
                ui.heading("Die Datenbank ist beschädigt");
                ui.label(format!("Die Prüfung beim Start meldet: {f}"));
                ui.label("Deine Dateien sind davon nicht betroffen – die Datenbank enthält nur Suchergebnisse, Einstellungen und den Verlauf.");
                ui.horizontal(|ui| {
                    if let Some((p, t, _)) = &neueste {
                        if ui.button(format!("Sicherung vom {} zurückholen", format::zeitpunkt(Some(*t)))).clicked() {
                            match datenbank::sicherung_zurueckholen(&db, p) {
                                Ok(()) => {
                                    plattform::protokoll::info("Datenbank aus Sicherung zurückgeholt");
                                    self.meldung = Some(("Sicherung zurückgeholt.".into(), false));
                                    self.einstellungen_laden();
                                }
                                Err(e) => self.meldung = Some((format!("Zurückholen fehlgeschlagen: {e}"), true)),
                            }
                            zu = true;
                        }
                    }
                    if ui.button("Trotzdem weiter").clicked() {
                        zu = true;
                    }
                });
            });
            if zu {
                self.db_fehler = None;
            }
        }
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
