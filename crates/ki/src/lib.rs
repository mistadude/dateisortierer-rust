//! Themen-Erkennung mit lokaler KI (Meilenstein M6) [F24-F31].
//!
//! Vier Themen: Screenshots, Eigene Fotos, Rechnungen, Verträge. Unklare
//! Dateien bleiben, wo sie sind. Alles läuft offline auf dem Prozessor.

pub mod analyse;
pub mod bild;
pub mod modelle;
pub mod regeln;
pub mod sprache;
pub mod text;
pub mod thema;

pub use analyse::{analysieren, planen, themen_planen, KiErgebnis, KiOptionen};
pub use thema::{Befund, Thema};
