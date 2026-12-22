//! HEIC/HEIF (iPhone-Fotos) lesen (Version 0.9).
//!
//! Baustein: heifer (reines Rust, MIT/Apache 2.0). Wie bei PDF wird in einem
//! eigenen Hilfsprozess gelesen: Stürzt der Baustein an einer beschädigten
//! Datei ab, läuft das Programm weiter.
//!
//! Hinweis: mit erzeugten Testbildern geprüft, noch nicht mit Originalen
//! aus einem iPhone.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// Argument, mit dem das Programm sich selbst als HEIC-Leser startet.
pub const ARGUMENT: &str = "--heic-bild";
const MARKE: &[u8] = b"\x1eDS-HEIC\x1e";
const ZEITLIMIT: Duration = Duration::from_secs(30);
/// Größte Datei, die gelesen wird.
const MAX_DATEI: u64 = 200 * 1024 * 1024;

static HILFSPROGRAMM: OnceLock<PathBuf> = OnceLock::new();

/// Das Programm meldet hier, dass es als Hilfsprozess dienen kann.
pub fn hilfsprogramm_setzen(exe: PathBuf) {
    let _ = HILFSPROGRAMM.set(exe);
}

pub fn ist_heic(pfad: &Path) -> bool {
    pfad.extension().is_some_and(|e| e.eq_ignore_ascii_case("heic") || e.eq_ignore_ascii_case("heif"))
}

/// Breite, Höhe, RGB-Bytes – höchstens `max` Pixel an der längeren Seite.
fn direkt(pfad: &Path, max: u32) -> Option<(u32, u32, Vec<u8>)> {
    if std::fs::metadata(pfad).ok()?.len() > MAX_DATEI {
        return None;
    }
    let daten = std::fs::read(pfad).ok()?;
    std::panic::catch_unwind(|| {
        // Drehung aus dem Bildbehälter ist dabei schon angewendet
        let b = heifer::decode_srgb_rgba8(&daten, &Default::default()).ok()?;
        let rgba = image::RgbaImage::from_raw(b.width, b.height, b.data)?;
        let mut bild = image::DynamicImage::ImageRgba8(rgba);
        if bild.width() > max || bild.height() > max {
            bild = bild.thumbnail(max, max);
        }
        let rgb = bild.to_rgb8();
        Some((rgb.width(), rgb.height(), rgb.into_raw()))
    })
    .ok()
    .flatten()
}

/// Einstieg des Hilfsprozesses.
pub fn hilfsprozess(pfad: &Path, max: u32) -> i32 {
    let Some((b, h, rgb)) = direkt(pfad, max) else { return 1 };
    let mut aus = std::io::stdout().lock();
    let ok = aus
        .write_all(MARKE)
        .and_then(|_| aus.write_all(&b.to_le_bytes()))
        .and_then(|_| aus.write_all(&h.to_le_bytes()))
        .and_then(|_| aus.write_all(&rgb))
        .and_then(|_| aus.flush())
        .is_ok();
    i32::from(!ok)
}

fn im_hilfsprozess(exe: &Path, pfad: &Path, max: u32) -> Option<(u32, u32, Vec<u8>)> {
    let mut cmd = Command::new(exe);
    cmd.arg(ARGUMENT).arg(pfad).arg(max.to_string()).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // kein Konsolenfenster
    }
    let mut kind = cmd.spawn().ok()?;
    let mut ausgabe = kind.stdout.take()?;
    let leser = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = ausgabe.by_ref().take(512 * 1024 * 1024).read_to_end(&mut v);
        v
    });
    let start = Instant::now();
    loop {
        match kind.try_wait() {
            Ok(Some(s)) if s.success() => break,
            Ok(None) if start.elapsed() < ZEITLIMIT => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = kind.kill();
                let _ = kind.wait();
                return None;
            }
        }
    }
    let v = leser.join().ok()?;
    let v = v.strip_prefix(MARKE)?;
    let b = u32::from_le_bytes(v.get(0..4)?.try_into().ok()?);
    let h = u32::from_le_bytes(v.get(4..8)?.try_into().ok()?);
    Some((b, h, v.get(8..)?.to_vec()))
}

/// HEIC-Bild öffnen, höchstens `max` Pixel an der längeren Seite.
pub fn oeffnen(pfad: &Path, max: u32) -> Result<image::DynamicImage, String> {
    let r = match HILFSPROGRAMM.get() {
        Some(exe) => im_hilfsprozess(exe, pfad, max),
        None => direkt(pfad, max),
    };
    r.and_then(|(b, h, rgb)| image::RgbImage::from_raw(b, h, rgb))
        .map(image::DynamicImage::ImageRgb8)
        .ok_or_else(|| "HEIC-Bild nicht lesbar".to_string())
}
