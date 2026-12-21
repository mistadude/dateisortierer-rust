//! Datentypen, die zwischen Kern und Oberfläche ausgetauscht werden.

use std::path::PathBuf;
use std::time::{Duration, SystemTime};

/// Einstellungen für einen Durchlauf.
#[derive(Debug, Clone, Default)]
pub struct ScanOptionen {
    /// Ordner, die durchsucht werden sollen [F1].
    pub quellen: Vec<PathBuf>,
    /// Zusätzliche Ordner, die übersprungen werden sollen [F2].
    pub ausschluss_ordner: Vec<PathBuf>,
    /// Leere Dateien (0 Byte) als Duplikate behandeln? Standard: nein [F16].
    pub leere_dateien_einbeziehen: bool,
    /// Pfad der Datenbankdatei (Ergebnisse früherer Durchläufe) [F5].
    pub datenbank: PathBuf,
    /// Tiefenprüfung: alle Dateien neu lesen, Zwischenspeicher ignorieren [F5].
    pub tiefenpruefung: bool,
}

/// Eine erfasste Datei.
#[derive(Debug, Clone)]
pub struct Datei {
    /// Eintrag in der Datenbank (falls vorhanden).
    pub id: Option<i64>,
    pub pfad: PathBuf,
    pub groesse: u64,
    pub geaendert: Option<SystemTime>,
}

/// Ein physisch eigenständiges Exemplar innerhalb einer Duplikatgruppe.
/// Weitere Pfade, die per Hardlink auf DIESELBE Datei zeigen, stehen in
/// `hardlinks` – sie sind keine Duplikate und sparen keinen Platz [F17].
#[derive(Debug, Clone)]
pub struct Exemplar {
    pub datei: Datei,
    pub hardlinks: Vec<PathBuf>,
}

/// Eine Gruppe inhaltsgleicher Dateien [F6].
#[derive(Debug, Clone)]
pub struct Gruppe {
    /// BLAKE3-Hash des Inhalts als Hex-Text.
    pub hash: String,
    pub groesse: u64,
    pub exemplare: Vec<Exemplar>,
}

impl Gruppe {
    /// Speicherplatz, der frei würde, wenn nur ein Exemplar bliebe [F8].
    pub fn platzgewinn(&self) -> u64 {
        self.groesse * (self.exemplare.len().saturating_sub(1)) as u64
    }
}

/// Dateien, die bewusst nicht geprüft wurden.
#[derive(Debug, Clone, Default)]
pub struct Uebersprungen {
    /// Leere Dateien (0 Byte) [F16].
    pub leere_dateien: u64,
    /// Cloud-Dateien "nur online verfügbar" – werden nie gelesen [N18b].
    pub cloud_platzhalter: u64,
    /// Symbolische Links / Verknüpfungen – werden nicht verfolgt [N4].
    pub verknuepfungen: u64,
    /// Ausgeschlossene Ordner (System, Papierkorb, eigene Ordner) [F2, F15].
    pub ausgeschlossene_ordner: u64,
    /// Sonstiges (z. B. Gerätedateien unter Linux).
    pub sonstige: u64,
}

/// Ein Problem mit einer einzelnen Datei – führt nie zum Abbruch [S6].
#[derive(Debug, Clone)]
pub struct Fehler {
    pub pfad: PathBuf,
    pub meldung: String,
}

/// Ergebnis eines Durchlaufs.
#[derive(Debug, Clone, Default)]
pub struct Ergebnis {
    pub quellen: Vec<PathBuf>,
    pub dateien_gesamt: u64,
    pub bytes_gesamt: u64,
    /// Duplikatgruppen, sortiert nach Platzgewinn (größter zuerst).
    pub gruppen: Vec<Gruppe>,
    /// Gruppen von Pfaden, die per Hardlink auf dieselbe Datei zeigen [F17].
    pub hardlink_gruppen: Vec<Vec<PathBuf>>,
    pub uebersprungen: Uebersprungen,
    pub fehler: Vec<Fehler>,
    pub dauer: Duration,
    pub zeitpunkt: chrono::DateTime<chrono::Local>,
    /// Tatsächlich von der Platte gelesene Datenmenge (Hashen).
    pub bytes_gelesen: u64,
    /// Dateien, deren Prüfergebnis aus einem früheren Durchlauf stammt [F5].
    pub dateien_uebernommen: u64,
    /// Beteiligte Laufwerke [F20].
    pub laufwerke: Vec<plattform::LaufwerkInfo>,
}

impl Ergebnis {
    pub fn platzgewinn_gesamt(&self) -> u64 {
        self.gruppen.iter().map(Gruppe::platzgewinn).sum()
    }
    pub fn duplikat_dateien(&self) -> u64 {
        self.gruppen.iter().map(|g| g.exemplare.len() as u64).sum()
    }
}

/// Phasen eines Durchlaufs, für die Fortschrittsanzeige [F3].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Erfassen,
    TeilHash,
    VollHash,
    Hardlinks,
    Verschieben,
    Planen,
    /// KI: schnelle Regeln (Kamera-Daten, Namen, Stichwörter) [F28]
    KiRegeln,
    /// KI: Bildmodell [F28]
    KiBild,
    /// KI: Sprachmodell [F28] (seit 0.7 nicht mehr genutzt)
    KiSprache,
    /// KI: Texterkennung (OCR) [F35]
    KiText,
    /// Ähnliche Fotos und Serienbilder (0.8)
    Aehnlich,
    /// Standort-Prüfung (0.8)
    Standort,
}

impl Phase {
    pub fn text(self) -> &'static str {
        match self {
            Phase::Erfassen => "Dateien erfassen",
            Phase::TeilHash => "Schnellvergleich (Anfang und Ende der Dateien)",
            Phase::VollHash => "Vollständiger Inhaltsvergleich",
            Phase::Hardlinks => "Hardlinks prüfen",
            Phase::Verschieben => "Dateien verschieben",
            Phase::Planen => "Vorschau wird erstellt (Dateien und Aufnahmedaten lesen)",
            Phase::KiRegeln => "KI: schnelle Erkennung (Kamera-Daten, Namen, Text der Dokumente)",
            Phase::KiBild => "KI: Bilder prüfen (Bildmodell)",
            Phase::KiSprache => "KI: unklare Dateien prüfen (Sprachmodell)",
            Phase::KiText => "KI: Text in Dokument-Fotos und Scans lesen (Texterkennung)",
            Phase::Aehnlich => "Ähnliche Fotos: Bilder vergleichen",
            Phase::Standort => "Standort-Prüfung: Fotos und Videos lesen",
        }
    }
}

/// Fortschrittsmeldung an die Oberfläche [F3].
#[derive(Debug, Clone)]
pub struct Fortschritt {
    pub phase: Phase,
    /// Bisher erfasste Dateien (Phase Erfassen) bzw. bearbeitete Dateien.
    pub dateien_erledigt: u64,
    /// Gesamtzahl in dieser Phase (0 = noch unbekannt, beim Erfassen).
    pub dateien_gesamt: u64,
    pub bytes_erledigt: u64,
    pub bytes_gesamt: u64,
    pub aktuell: Option<PathBuf>,
}

/// Der Nutzer hat den Vorgang abgebrochen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Abgebrochen;

/// Warum ein Durchlauf nicht fertig wurde.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fehlschlag {
    /// Vom Nutzer abgebrochen. Bisherige Ergebnisse sind gespeichert und
    /// werden beim nächsten Durchlauf wiederverwendet [F4].
    Abgebrochen,
    /// Datenbank nicht nutzbar (z. B. Platte voll, keine Schreibrechte).
    Datenbank(String),
    /// Ein Laufwerk wurde während des Vorgangs getrennt [S9]. Bisherige
    /// Ergebnisse sind gespeichert; nach dem Anschließen fortsetzen.
    LaufwerkGetrennt(PathBuf),
}

impl From<Abgebrochen> for Fehlschlag {
    fn from(_: Abgebrochen) -> Self {
        Fehlschlag::Abgebrochen
    }
}

impl From<datenbank::rusqlite::Error> for Fehlschlag {
    fn from(e: datenbank::rusqlite::Error) -> Self {
        Fehlschlag::Datenbank(e.to_string())
    }
}
