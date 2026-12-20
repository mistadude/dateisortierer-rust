//! KI-Ablauf ohne Modelle (nur Regeln) und – falls vorhanden – mit Modellen.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use ki::{KiOptionen, Thema};

fn schreibe(p: &Path, inhalt: &[u8]) {
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, inhalt).unwrap();
}

fn kamera_jpeg(hersteller: &str) -> Vec<u8> {
    use exif::experimental::Writer;
    use exif::{Field, In, Tag, Value};
    let felder = [
        Field { tag: Tag::Make, ifd_num: In::PRIMARY, value: Value::Ascii(vec![hersteller.as_bytes().to_vec()]) },
        Field {
            tag: Tag::DateTimeOriginal,
            ifd_num: In::PRIMARY,
            value: Value::Ascii(vec![b"2021:08:15 10:00:00".to_vec()]),
        },
    ];
    let mut w = Writer::new();
    for f in &felder {
        w.push_field(f);
    }
    let mut tiff = std::io::Cursor::new(Vec::new());
    w.write(&mut tiff, false).unwrap();
    let tiff = tiff.into_inner();
    let mut jpg = vec![0xFF, 0xD8, 0xFF, 0xE1];
    jpg.extend_from_slice(&((tiff.len() + 8) as u16).to_be_bytes());
    jpg.extend_from_slice(b"Exif\0\0");
    jpg.extend_from_slice(&tiff);
    jpg.extend_from_slice(&[0xFF, 0xD9]);
    jpg
}

fn png(p: &Path, w: u32, h: u32) {
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    image::RgbImage::from_pixel(w, h, image::Rgb([240, 240, 240])).save(p).unwrap();
}

fn docx(p: &Path, absaetze: &[&str]) {
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    let f = fs::File::create(p).unwrap();
    let mut z = zip::ZipWriter::new(f);
    z.start_file("word/document.xml", zip::write::SimpleFileOptions::default()).unwrap();
    let mut xml = String::from("<w:document><w:body>");
    for a in absaetze {
        xml.push_str(&format!("<w:p><w:r><w:t>{a}</w:t></w:r></w:p>"));
    }
    xml.push_str("</w:body></w:document>");
    z.write_all(xml.as_bytes()).unwrap();
    z.finish().unwrap();
}

struct Umgebung {
    _t: tempfile::TempDir,
    basis: PathBuf,
    db: PathBuf,
    modelle: PathBuf,
}

fn umgebung() -> Umgebung {
    let t = tempfile::tempdir().unwrap();
    let basis = t.path().join("Sortiert");
    let db = t.path().join("daten/db.sqlite");
    fs::create_dir_all(db.parent().unwrap()).unwrap();
    let modelle = t.path().join("leer");
    fs::create_dir_all(&modelle).unwrap();
    Umgebung { basis, db, modelle, _t: t }
}

fn optionen(u: &Umgebung, modellordner: PathBuf, sprachmodell: Option<String>) -> KiOptionen {
    KiOptionen {
        ordner: vec![u.basis.clone()],
        datenbank: u.db.clone(),
        modellordner: Some(modellordner),
        sprachmodell,
        ausschluss_ordner: Vec::new(),
        aufnahmedatum: true,
    }
}

#[test]
fn ohne_modelle_nur_regeln() {
    let u = umgebung();
    let b = &u.basis;
    png(&b.join("Fotos/2024/03/Bildschirmfoto 2024-03-01 um 10.00.00.png"), 64, 48);
    png(&b.join("Fotos/2024/03/bild.png"), 1366, 768);
    schreibe(&b.join("Fotos/2021/08/IMG_0001.jpg"), &kamera_jpeg("Canon"));
    png(&b.join("Fotos/2024/03/IMG-20240301-WA0001.png"), 800, 600);
    schreibe(&b.join("Fotos/2024/03/IMG_9999.heic"), b"heic");
    schreibe(
        &b.join("Dokumente/2024/scan_0001.txt"),
        "Musterfirma GmbH\nRechnung\nRechnungsnummer: 2024-001\nRechnungsdatum: 03.02.2024\nNettobetrag 100,00 EUR\n\
         MwSt 19% 19,00 EUR\nGesamtbetrag 119,00 EUR\nZahlbar bis 17.02.2024"
            .as_bytes(),
    );
    schreibe(
        &b.join("Dokumente/2024/doc1.md"),
        b"ACME Ltd\nINVOICE\nInvoice number: 1234\nBill to: John Doe\nSubtotal $100\nVAT 20%\nAmount due: $120",
    );
    docx(
        &b.join("Dokumente/2024/doc2.docx"),
        &[
            "SERVICE AGREEMENT",
            "This Agreement is made between ACME (hereinafter Provider) and the Client.",
            "Termination: either party may terminate. Governing law: England.",
            "IN WITNESS WHEREOF the parties have signed this Agreement.",
        ],
    );
    schreibe(
        &b.join("Dokumente/2024/anleitung.txt"),
        b"Bedienungsanleitung fuer die Kaffeemaschine. Bitte lesen Sie diese Anleitung sorgfaeltig durch.",
    );
    schreibe(&b.join("Dokumente/2024/gescannt.pdf"), b"%PDF-1.4 kaputt");

    let opt = optionen(&u, u.modelle.clone(), None);
    let abbruch = AtomicBool::new(false);
    let (plan, erg) = ki::themen_planen(&opt, &abbruch, &mut |_| {}).unwrap();
    let thema = |n: &str| erg.dateien.iter().find(|d| d.pfad.ends_with(n)).map(|d| d.befund.thema);
    assert_eq!(thema("Bildschirmfoto 2024-03-01 um 10.00.00.png"), Some(Thema::Screenshot));
    assert_eq!(thema("bild.png"), Some(Thema::Screenshot));
    assert_eq!(thema("IMG_0001.jpg"), Some(Thema::Foto));
    assert_eq!(thema("IMG-20240301-WA0001.png"), Some(Thema::Unklar));
    assert_eq!(thema("scan_0001.txt"), Some(Thema::Rechnung));
    assert_eq!(thema("doc1.md"), Some(Thema::Rechnung));
    assert_eq!(thema("doc2.docx"), Some(Thema::Vertrag));
    assert_eq!(thema("anleitung.txt"), Some(Thema::Unklar));
    assert_eq!(thema("gescannt.pdf"), Some(Thema::Unklar));
    assert_eq!(erg.uebersprungen, 1);
    assert!(erg.warnungen.iter().any(|w| w.contains("Bildmodell nicht gefunden")));

    assert_eq!(plan.aktionen.len(), 6, "{:#?}", plan.aktionen);
    // Windows: Kurznamen (RUNNER~1) -> normalisiert vergleichen
    let bn = plattform::normalisieren(b).unwrap();
    let ziel = |n: &str| plan.aktionen.iter().find(|a| a.quelle.ends_with(n)).map(|a| a.ziel.clone()).unwrap();
    assert!(ziel("IMG_0001.jpg").ends_with("Fotos/Eigene Fotos/2021/08/IMG_0001.jpg"));
    assert!(ziel("bild.png").starts_with(bn.join("Fotos/Screenshots")));
    assert!(ziel("doc2.docx").starts_with(bn.join("Dokumente/Verträge")));
    assert_eq!(ziel("doc2.docx").parent().unwrap().parent().unwrap(), bn.join("Dokumente/Verträge"));

    // Nutzer lässt einen Vorschlag weg -> wird gemerkt, nicht erneut vorgeschlagen
    let mut plan = plan;
    let i = plan.aktionen.iter().position(|a| a.quelle.ends_with("bild.png")).unwrap();
    let weg = plan.aktionen.remove(i);
    ki::analyse::ablehnen(&u.db, std::slice::from_ref(&weg.quelle)).unwrap();

    // Ausführen (erst nach Bestätigung in der Oberfläche) [F25]
    let bericht = kern::aktionen::ausfuehren(&plan, &u.db, &abbruch, &mut |_| {}).unwrap();
    assert_eq!(bericht.erfolgreich, 5);
    assert!(weg.quelle.exists());
    assert!(b.join("Fotos/Eigene Fotos/2021/08/IMG_0001.jpg").exists());
    assert!(b.join("Fotos/2024/03/IMG-20240301-WA0001.png").exists(), "unklare Dateien bleiben liegen");
    assert!(!b.join("Fotos/2021").exists(), "leer gewordene Ordner werden entfernt");

    // Erneuter Lauf: Ergebnisse aus der Datenbank, Themenordner nicht erneut [F26]
    let (plan2, erg2) = ki::themen_planen(&opt, &abbruch, &mut |_| {}).unwrap();
    assert!(plan2.aktionen.is_empty());
    assert_eq!(erg2.wiederverwendet, erg2.dateien.len() as u64);

    // Rückgängig über den Verlauf
    let lauf = bericht.lauf_id;
    let rueck = kern::aktionen::rueckgaengig_planen(&u.db, lauf).unwrap();
    assert_eq!(rueck.aktionen.len(), 5);
}

/// Mit echten Modellen – läuft nur, wenn der Modellordner angegeben ist
/// (GitHub-Bau: DATEISORTIERER_MODELLE und KI_TESTBILDER).
#[test]
fn mit_modellen() {
    let (Some(modelle), Some(bilder)) = (std::env::var_os("DATEISORTIERER_MODELLE"), std::env::var_os("KI_TESTBILDER"))
    else {
        eprintln!("übersprungen: DATEISORTIERER_MODELLE / KI_TESTBILDER nicht gesetzt");
        return;
    };
    let modelle = PathBuf::from(modelle);
    let liste = ki::modelle::auflisten(&modelle);
    for m in &liste {
        eprintln!("Modell {} ({}) vorhanden={}", m.eintrag.id, m.eintrag.art, m.vorhanden);
        ki::modelle::pruefen(m, None).unwrap();
    }
    let sprach: Vec<String> =
        ki::modelle::sprachmodelle(&liste).iter().filter(|m| !m.eigenes).map(|m| m.eintrag.id.clone()).collect();
    assert!(!sprach.is_empty(), "keine Sprachmodelle in modelle.json");

    let mut fehler = Vec::new();
    for wahl in std::iter::once(None).chain(sprach.into_iter().map(Some)) {
        let u = umgebung();
        // Testbilder: Name beginnt mit dem erwarteten Thema, z. B. "foto_katzen.jpg"
        // neutrale Namen, damit der Name das Ergebnis nicht verrät
        let mut namen: Vec<String> =
            fs::read_dir(&bilder).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        namen.sort();
        let mut erwartet = std::collections::HashMap::new();
        for (i, n) in namen.iter().enumerate() {
            let ext = Path::new(n).extension().unwrap().to_string_lossy().into_owned();
            let neutral = format!("datei_{i:02}.{ext}");
            schreibe(&u.basis.join("Eingang").join(&neutral), &fs::read(Path::new(&bilder).join(n)).unwrap());
            erwartet.insert(neutral, n.clone());
        }
        let opt = optionen(&u, modelle.clone(), wahl.clone());
        let start = std::time::Instant::now();
        let (_, erg) = ki::themen_planen(&opt, &AtomicBool::new(false), &mut |_| {}).unwrap();
        let dauer = start.elapsed();
        eprintln!("\n=== Sprachmodell: {:?} – {} Dateien in {:.1} s", wahl, erg.dateien.len(), dauer.as_secs_f32());
        for w in &erg.warnungen {
            eprintln!("  Warnung: {w}");
        }
        for h in &erg.hinweise {
            eprintln!("  Hinweis: {}: {}", h.pfad.display(), h.meldung);
        }
        assert!(
            !erg.warnungen.iter().any(|w| w.contains("nicht nutzbar")),
            "Modell konnte nicht geladen werden: {:?}",
            erg.warnungen
        );
        let mut treffer = 0;
        for d in &erg.dateien {
            let neutral = d.pfad.file_name().unwrap().to_string_lossy().into_owned();
            let n = erwartet.get(&neutral).cloned().unwrap_or(neutral);
            let soll = n.split('_').next().unwrap_or("");
            let ist = if d.befund.sicherheit >= ki::thema::SCHWELLE { d.befund.thema } else { Thema::Unklar };
            let ok = ist.kennung() == soll;
            treffer += ok as u32;
            eprintln!(
                "  {} {:40} -> {:12} {:3.0} %  Stufe {}  {}",
                if ok { "OK  " } else { "FALSCH" },
                n,
                ist.name(),
                d.befund.sicherheit * 100.0,
                d.befund.stufe,
                d.befund.grund
            );
        }
        eprintln!("  Treffer: {treffer} von {}", erg.dateien.len());
        // Mindestanforderung: das eindeutige Foto wird erkannt
        let katzen = erwartet.iter().find(|(_, v)| v.as_str() == "foto_katzen.jpg").map(|(k, _)| k.clone());
        if let Some(d) = katzen.and_then(|k| erg.dateien.iter().find(|d| d.pfad.ends_with(&k))) {
            if d.befund.thema != Thema::Foto {
                fehler.push(format!("{wahl:?}: Katzenfoto nicht als Foto erkannt"));
            }
        }
    }
    assert!(fehler.is_empty(), "{fehler:?}");
}
