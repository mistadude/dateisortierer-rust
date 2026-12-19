//! Kern des Dateisortierers: die gesamte Fachlogik ohne Oberfläche (N14).
//!
//! Stand Meilenstein M1: Ordner durchsuchen und Duplikate finden.
//! Alles in diesem Stand ist REIN LESEND – es wird keine Datei verändert,
//! verschoben oder gelöscht (S11).

pub mod analyse;
pub mod bericht;
pub mod format;
pub mod hash;
pub mod modell;
pub mod scan;

pub use analyse::analysieren;
pub use modell::*;
