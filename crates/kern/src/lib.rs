//! Kern des Dateisortierers: die gesamte Fachlogik ohne Oberfläche (N14).
//!
//! Stand Meilenstein M3: Ordner durchsuchen, Duplikate finden (rein lesend,
//! S11) und Duplikate sicher in die Quarantäne verschieben (Modul aktionen).
//! Dateien werden nur in ausdrücklich bestätigten Schritten verändert.

pub mod aehnlich;
pub mod aktionen;
pub mod analyse;
pub mod bericht;
pub mod format;
pub mod hash;
pub mod heic;
pub mod metadaten;
pub mod modell;
pub mod quarantaene;
pub mod scan;
pub mod sortieren;
pub mod speicherort;
pub mod standort;

pub use analyse::analysieren;
pub use modell::*;
