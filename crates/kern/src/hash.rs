//! Inhalts-Hashes mit BLAKE3 [N13].
//!
//! Teil-Hash: Anfang und Ende einer Datei (je TEIL_BYTES) – schneller
//! Vorfilter. Voll-Hash: kompletter Inhalt – entscheidet endgültig [F6].

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::Abgebrochen;

/// Größe von Anfangs- und Endstück für den Teil-Hash (Architektur E3).
pub const TEIL_BYTES: u64 = 64 * 1024;
/// Lesepuffer für den Voll-Hash.
const PUFFER: usize = 1024 * 1024;

#[derive(Debug)]
pub enum HashFehler {
    Io(io::Error),
    Abbruch,
    /// Datei hat sich seit dem Erfassen verändert (Größe stimmt nicht mehr).
    Veraendert,
}

impl From<io::Error> for HashFehler {
    fn from(e: io::Error) -> Self {
        HashFehler::Io(e)
    }
}

impl From<Abgebrochen> for HashFehler {
    fn from(_: Abgebrochen) -> Self {
        HashFehler::Abbruch
    }
}

/// Ist eine Datei so klein, dass Teil-Hash und Voll-Hash dasselbe lesen?
pub fn teil_ist_voll(groesse: u64) -> bool {
    groesse <= 2 * TEIL_BYTES
}

/// Teil-Hash: Größe + erste und letzte TEIL_BYTES.
/// Bei kleinen Dateien ist das automatisch der vollständige Inhalt.
pub fn teil_hash(pfad: &Path, erwartete_groesse: u64) -> Result<String, HashFehler> {
    let mut f = File::open(pfad)?;
    let groesse = f.metadata()?.len();
    if groesse != erwartete_groesse {
        return Err(HashFehler::Veraendert);
    }
    let mut h = blake3::Hasher::new();
    h.update(&groesse.to_le_bytes());
    if teil_ist_voll(groesse) {
        let mut buf = Vec::with_capacity(groesse as usize);
        f.read_to_end(&mut buf)?;
        if buf.len() as u64 != groesse {
            return Err(HashFehler::Veraendert);
        }
        h.update(&buf);
    } else {
        let mut buf = vec![0u8; TEIL_BYTES as usize];
        f.read_exact(&mut buf)?;
        h.update(&buf);
        f.seek(SeekFrom::End(-(TEIL_BYTES as i64)))?;
        f.read_exact(&mut buf)?;
        h.update(&buf);
    }
    Ok(h.finalize().to_hex().to_string())
}

/// Voll-Hash über den gesamten Inhalt. Prüft regelmäßig auf Abbruch,
/// damit auch sehr große Dateien schnell abgebrochen werden können.
pub fn voll_hash(
    pfad: &Path,
    erwartete_groesse: u64,
    abbruch: &AtomicBool,
    mut gelesen: impl FnMut(u64),
) -> Result<String, HashFehler> {
    let mut f = File::open(pfad)?;
    let mut h = blake3::Hasher::new();
    let mut buf = vec![0u8; PUFFER];
    let mut summe: u64 = 0;
    loop {
        if abbruch.load(Ordering::Relaxed) {
            return Err(HashFehler::Abbruch);
        }
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        summe += n as u64;
        gelesen(n as u64);
    }
    if summe != erwartete_groesse {
        return Err(HashFehler::Veraendert);
    }
    Ok(h.finalize().to_hex().to_string())
}
