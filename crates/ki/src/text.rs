//! Text aus Dokumenten lesen: PDF, DOCX, ODT, TXT/MD [F27].
//!
//! PDF-Dateien werden in einem eigenen Hilfsprozess mit Zeitlimit gelesen:
//! beschädigte oder sehr komplexe PDFs können die Bibliothek abstürzen
//! lassen oder sehr lange beschäftigen – das darf das Programm nicht treffen.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// Höchstens so viele Zeichen werden betrachtet.
pub const MAX_ZEICHEN: usize = 60_000;
/// Zeitlimit für eine PDF-Datei.
pub const PDF_ZEITLIMIT: Duration = Duration::from_secs(20);

/// Argument, mit dem das Programm sich selbst als Hilfsprozess startet.
pub const PDF_ARGUMENT: &str = "--ki-pdf-text";
const MARKE: &str = "\u{1e}DATEISORTIERER-TEXT\u{1e}";

static HILFSPROGRAMM: OnceLock<PathBuf> = OnceLock::new();

/// Das Programm meldet hier, dass es als PDF-Hilfsprozess dienen kann
/// (siehe `hilfsprozess`). Ohne Anmeldung (Tests) wird im eigenen Prozess
/// gelesen, mit Zeitlimit, aber ohne Schutz vor Abstürzen.
pub fn hilfsprogramm_setzen(exe: PathBuf) {
    let _ = HILFSPROGRAMM.set(exe);
}

/// Einstieg des Hilfsprozesses: Text auf die Standardausgabe schreiben.
pub fn hilfsprozess(pfad: &Path) -> i32 {
    use std::io::Write;
    let text = pdf_direkt(pfad).unwrap_or_default();
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(MARKE.as_bytes());
    let _ = out.write_all(text.as_bytes());
    let _ = out.flush();
    0
}

fn kuerzen(mut s: String) -> String {
    if s.len() > MAX_ZEICHEN * 4 {
        let mut i = MAX_ZEICHEN * 4;
        while !s.is_char_boundary(i) {
            i -= 1;
        }
        s.truncate(i);
    }
    s
}

fn pdf_direkt(pfad: &Path) -> Option<String> {
    let daten = std::fs::read(pfad).ok()?;
    let r = std::panic::catch_unwind(|| pdf_extract::extract_text_from_mem(&daten));
    match r {
        Ok(Ok(t)) => Some(kuerzen(t)),
        _ => None,
    }
}

/// Text eines PDF (None: kein Text, beschädigt oder Zeitlimit).
pub fn pdf(pfad: &Path) -> Option<String> {
    match HILFSPROGRAMM.get() {
        Some(exe) => pdf_hilfsprozess(exe, pfad),
        None => {
            let p = pfad.to_path_buf();
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let _ = tx.send(pdf_direkt(&p));
            });
            rx.recv_timeout(PDF_ZEITLIMIT).ok().flatten()
        }
    }
}

fn pdf_hilfsprozess(exe: &Path, pfad: &Path) -> Option<String> {
    let mut cmd = Command::new(exe);
    cmd.arg(PDF_ARGUMENT).arg(pfad).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut kind = cmd.spawn().ok()?;
    let mut ausgabe = kind.stdout.take()?;
    let leser = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = ausgabe.by_ref().take((MAX_ZEICHEN * 8) as u64).read_to_end(&mut v);
        v
    });
    let start = Instant::now();
    loop {
        match kind.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if start.elapsed() < PDF_ZEITLIMIT => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = kind.kill();
                let _ = kind.wait();
                return None;
            }
        }
    }
    let v = leser.join().ok()?;
    let s = String::from_utf8_lossy(&v);
    let i = s.rfind(MARKE)?;
    Some(kuerzen(s[i + MARKE.len()..].to_string()))
}

/// Text aus einer XML-Datei in einem ZIP (DOCX, ODT).
fn zip_xml(pfad: &Path, eintrag: &str, absatz_ende: &str) -> Option<String> {
    let f = std::fs::File::open(pfad).ok()?;
    let mut z = zip::ZipArchive::new(f).ok()?;
    let mut e = z.by_name(eintrag).ok()?;
    let mut xml = String::new();
    e.by_ref().take(32 * 1024 * 1024).read_to_string(&mut xml).ok()?;
    Some(kuerzen(xml_zu_text(&xml, absatz_ende)))
}

/// Tags entfernen, Absätze als Zeilenumbruch, Entities auflösen.
pub fn xml_zu_text(xml: &str, absatz_ende: &str) -> String {
    let xml = xml.replace(absatz_ende, "\n").replace("<w:tab/>", " ").replace("<text:tab/>", " ");
    let mut out = String::with_capacity(xml.len() / 4);
    let mut im_tag = false;
    for c in xml.chars() {
        match c {
            '<' => im_tag = true,
            '>' => im_tag = false,
            _ if !im_tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#8364;", "€")
        .replace("&amp;", "&")
}

/// Text eines Dokuments (None: nicht lesbar).
pub fn lesen(pfad: &Path) -> Option<String> {
    let ext = pfad.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "pdf" => pdf(pfad),
        "docx" => zip_xml(pfad, "word/document.xml", "</w:p>"),
        "odt" => zip_xml(pfad, "content.xml", "</text:p>"),
        "txt" | "md" => {
            let mut v = Vec::new();
            std::fs::File::open(pfad).ok()?.take((MAX_ZEICHEN * 4) as u64).read_to_end(&mut v).ok()?;
            Some(String::from_utf8_lossy(&v).into_owned())
        }
        _ => None,
    }
}

/// Kurzer Auszug für das Sprachmodell: Leerraum zusammengefasst.
pub fn auszug(text: &str, zeichen: usize) -> String {
    let mut s = String::new();
    for wort in text.split_whitespace() {
        if s.chars().count() + wort.chars().count() + 1 > zeichen {
            break;
        }
        if !s.is_empty() {
            s.push(' ');
        }
        s.push_str(wort);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xml() {
        let x = r#"<w:document><w:body><w:p><w:r><w:t>Rechnung</w:t></w:r></w:p><w:p><w:r><w:t>A &amp; B</w:t></w:r></w:p></w:body></w:document>"#;
        assert_eq!(xml_zu_text(x, "</w:p>").trim(), "Rechnung\nA & B");
    }

    #[test]
    fn auszug_kuerzt() {
        assert_eq!(auszug("a  b\n\nc d", 5), "a b c");
    }
}
