//! Themen-Erkennung mit lokaler KI (Meilenstein M6) [F24-F31].
//!
//! Vier Themen: Screenshots, Eigene Fotos, Rechnungen, Verträge. Erkannt
//! wird mit Regeln, Bildmodell und Texterkennung; was unklar bleibt, fragt
//! das Programm mit Vorschaubildern nach – oder es bleibt liegen. Alles
//! läuft offline auf dem Prozessor.

pub mod analyse;
pub mod bild;
pub mod ereignisse;
pub mod modelle;
pub mod ocr;
pub mod orte;
pub mod regeln;
/// Sprachmodell (Qwen über llama.cpp) – seit 0.7 abgeschaltet, nur mit
/// dem Merkmal "sprachmodell" übersetzt.
#[cfg(feature = "sprachmodell")]
pub mod sprache;
pub mod text;
pub mod thema;

pub use analyse::{
    analysieren, gruppieren, planen, themen_planen, zuordnen, Gruppe, GruppenArt, KiErgebnis, KiOptionen,
};
pub use thema::{Befund, Katalog, Thema, ThemaDef};
