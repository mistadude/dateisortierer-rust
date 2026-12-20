//! Die vier Themen der KI-Sortierung (Wunsch Auftraggeber, M6) [F28].

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Thema {
    /// Bildschirminhalte und Memes
    Screenshot,
    /// Eigene Fotos: Personen, Landschaften, Objekte
    Foto,
    Rechnung,
    Vertrag,
    /// Keins davon oder nicht sicher erkannt – die Datei bleibt liegen.
    Unklar,
}

pub const ALLE: [Thema; 4] = [Thema::Screenshot, Thema::Foto, Thema::Rechnung, Thema::Vertrag];

impl Thema {
    /// Kennung in der Datenbank und in der Antwort des Sprachmodells.
    pub fn kennung(self) -> &'static str {
        match self {
            Thema::Screenshot => "screenshot",
            Thema::Foto => "foto",
            Thema::Rechnung => "rechnung",
            Thema::Vertrag => "vertrag",
            Thema::Unklar => "unklar",
        }
    }

    pub fn aus_kennung(s: &str) -> Option<Thema> {
        [Thema::Screenshot, Thema::Foto, Thema::Rechnung, Thema::Vertrag, Thema::Unklar]
            .into_iter()
            .find(|t| t.kennung() == s)
    }

    /// Name für die Oberfläche.
    pub fn name(self) -> &'static str {
        match self {
            Thema::Screenshot => "Screenshots",
            Thema::Foto => "Eigene Fotos",
            Thema::Rechnung => "Rechnungen",
            Thema::Vertrag => "Verträge",
            Thema::Unklar => "Unklar",
        }
    }

    /// Zielordner unterhalb des Sortier-Ziels:
    /// Fotos\Screenshots\JJJJ\MM, Fotos\Eigene Fotos\JJJJ\MM,
    /// Dokumente\Rechnungen\JJJJ, Dokumente\Verträge\JJJJ.
    /// Einordnung nach Inhalt: das Foto einer Rechnung kommt zu den Rechnungen.
    pub fn ordner(self, basis: &Path) -> Option<PathBuf> {
        let (kat, name) = match self {
            Thema::Screenshot => ("Fotos", "Screenshots"),
            Thema::Foto => ("Fotos", "Eigene Fotos"),
            Thema::Rechnung => ("Dokumente", "Rechnungen"),
            Thema::Vertrag => ("Dokumente", "Verträge"),
            Thema::Unklar => return None,
        };
        Some(basis.join(kat).join(name))
    }

    /// Mit Monatsordner (Fotos) oder nur Jahr (Dokumente)?
    pub fn mit_monat(self) -> bool {
        matches!(self, Thema::Screenshot | Thema::Foto)
    }
}

/// Ergebnis der Erkennung für eine Datei.
#[derive(Debug, Clone, PartialEq)]
pub struct Befund {
    pub thema: Thema,
    /// 0.0 … 1.0
    pub sicherheit: f32,
    /// 1 = Regeln, 2 = Bildmodell, 3 = Sprachmodell
    pub stufe: u8,
    /// Kurze Begründung für die Vorschau.
    pub grund: String,
}

impl Befund {
    pub fn neu(thema: Thema, sicherheit: f32, stufe: u8, grund: impl Into<String>) -> Self {
        Befund { thema, sicherheit: sicherheit.clamp(0.0, 1.0), stufe, grund: grund.into() }
    }
    pub fn unklar(stufe: u8, grund: impl Into<String>) -> Self {
        Befund::neu(Thema::Unklar, 0.0, stufe, grund)
    }
}

/// Ab dieser Sicherheit wird ein Vorschlag übernommen; darunter bleibt die
/// Datei liegen (Wunsch Auftraggeber: unklare Fälle bleiben, wo sie sind).
pub const SCHWELLE: f32 = 0.6;
