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

fn optionen(u: &Umgebung, modellordner: PathBuf) -> KiOptionen {
    KiOptionen {
        ordner: vec![u.basis.clone()],
        datenbank: u.db.clone(),
        modellordner: Some(modellordner),
        ausschluss_ordner: Vec::new(),
        aufnahmedatum: true,
        katalog: ki::Katalog::standard(),
        ereignisse: true,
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

    let opt = optionen(&u, u.modelle.clone());
    let abbruch = AtomicBool::new(false);
    let (plan, erg) = ki::themen_planen(&opt, &abbruch, &mut |_| {}).unwrap();
    let thema = |n: &str| {
        erg.dateien.iter().find(|d| d.pfad.ends_with(n)).map(|d| d.befund.thema.kennung().to_string()).unwrap()
    };
    assert_eq!(thema("Bildschirmfoto 2024-03-01 um 10.00.00.png"), "screenshots");
    assert_eq!(thema("bild.png"), "screenshots");
    assert_eq!(thema("IMG_0001.jpg"), "foto", "eigene Fotos bleiben");
    assert_eq!(thema("IMG-20240301-WA0001.png"), "messenger");
    assert_eq!(thema("scan_0001.txt"), "rechnungen");
    assert_eq!(thema("doc1.md"), "rechnungen");
    assert_eq!(thema("doc2.docx"), "vertraege");
    assert_eq!(thema("anleitung.txt"), "unklar");
    assert_eq!(thema("gescannt.pdf"), "unklar");
    assert_eq!(erg.uebersprungen, 1);
    assert!(erg.warnungen.iter().any(|w| w.contains("Bildmodell nicht gefunden")));

    assert_eq!(plan.aktionen.len(), 6, "{:#?}", plan.aktionen);
    // Windows: Kurznamen (RUNNER~1) -> normalisiert vergleichen
    let bn = plattform::normalisieren(b).unwrap();
    let ziel = |n: &str| plan.aktionen.iter().find(|a| a.quelle.ends_with(n)).map(|a| a.ziel.clone()).unwrap();
    assert!(plan.aktionen.iter().all(|a| !a.quelle.ends_with("IMG_0001.jpg")), "eigene Fotos bleiben");
    assert!(ziel("IMG-20240301-WA0001.png").starts_with(bn.join("Fotos/Messenger-Bilder")));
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
    assert!(b.join("Fotos/2021/08/IMG_0001.jpg").exists(), "eigene Fotos bleiben liegen");
    assert!(b.join("Dokumente/2024/anleitung.txt").exists(), "unklare Dateien bleiben liegen");
    assert!(b.join("Fotos/Messenger-Bilder").is_dir());

    // Erneuter Lauf: Themenordner nicht erneut; unklare Dateien werden neu
    // geprüft, die Entscheidung des Nutzers (bild.png) bleibt [F26]
    let (plan2, erg2) = ki::themen_planen(&opt, &abbruch, &mut |_| {}).unwrap();
    assert!(plan2.aktionen.is_empty());
    assert_eq!(erg2.dateien.len(), 4);
    assert_eq!(erg2.wiederverwendet, 2, "Entscheidung des Nutzers und eigenes Foto");

    // Rückgängig über den Verlauf
    let lauf = bericht.lauf_id;
    let rueck = kern::aktionen::rueckgaengig_planen(&u.db, lauf).unwrap();
    assert_eq!(rueck.aktionen.len(), 5);
}

/// Rückfrage: Gruppen ähnlicher Bilder, Zuordnung durch den Nutzer,
/// Übertragung auf ähnliche Bilder und dauerhaftes Merken [F34].
#[test]
fn rueckfrage_gruppen_und_uebertragen() {
    use ki::analyse::{DateiBefund, GruppenArt};
    let u = umgebung();
    let merkmal = |a: f32, b: f32| {
        let n = (a * a + b * b).sqrt();
        let mut v = vec![0f32; 8];
        v[0] = a / n;
        v[1] = b / n;
        v
    };
    let datei = |name: &str, m: Option<Vec<f32>>| DateiBefund {
        pfad: u.basis.join(name),
        basis: u.basis.clone(),
        groesse: 10,
        mtime_ns: 1,
        befund: ki::Befund::unklar(2, "unsicher"),
        merkmal: m,
        fragen: true,
    };
    let mut erg = ki::KiErgebnis {
        dateien: vec![
            datei("hund1.jpg", Some(merkmal(1.0, 0.0))),
            datei("hund2.jpg", Some(merkmal(1.0, 0.1))),
            datei("hund3.jpg", Some(merkmal(1.0, 0.2))),
            datei("auto.jpg", Some(merkmal(0.0, 1.0))),
            datei("brief.pdf", None),
        ],
        ..Default::default()
    };
    let gruppen = ki::gruppieren(&erg, &Default::default());
    assert_eq!(gruppen.len(), 3, "{gruppen:?}");
    assert_eq!(gruppen[0].art, GruppenArt::Aehnlich);
    assert_eq!(gruppen[0].dateien, vec![0, 1, 2]);
    assert_eq!(gruppen[1].art, GruppenArt::Einzeln);
    assert_eq!(gruppen[2].art, GruppenArt::Dokumente);

    // Nutzer wählt nur das erste Bild ab der Gruppe aus -> ähnliche werden übertragen
    let n = ki::zuordnen(&u.db, &mut erg, &[0], Thema::neu("eigen:hund")).unwrap();
    assert_eq!(n, 2);
    assert!(erg.dateien[..3].iter().all(|d| d.befund.thema.kennung() == "eigen:hund" && !d.fragen));
    assert!(erg.dateien[3].fragen, "unähnliches Bild bleibt offen");
    // "nichts davon"
    ki::zuordnen(&u.db, &mut erg, &[3], Thema::unklar()).unwrap();
    assert!(!erg.dateien[3].fragen);
    assert_eq!(ki::gruppieren(&erg, &Default::default()).len(), 1);

    // gemerkt: Beispiele und Entscheidungen liegen in der Datenbank
    let db = datenbank::Datenbank::oeffnen(&u.db).unwrap();
    assert_eq!(db.ki_beispiele().unwrap().len(), 2);
    let e = db.ki_ergebnis(b"hund2.jpg", 10, 1).unwrap().unwrap();
    assert_eq!(e.thema, "eigen:hund");
    assert_eq!(e.modell, ki::analyse::BEISPIEL);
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
    assert!(ki::modelle::bildmodell(&liste).is_some(), "Bildmodell fehlt");
    assert!(ki::modelle::texterkennung(&liste).is_some(), "Texterkennung fehlt");

    let u = umgebung();
    // neutrale Namen, damit der Name das Ergebnis nicht verrät;
    // der echte Name beginnt mit dem erwarteten Thema ("foto_katzen.jpg")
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
    let soll = |d: &ki::analyse::DateiBefund| -> String {
        let neutral = d.pfad.file_name().unwrap().to_string_lossy().into_owned();
        erwartet.get(&neutral).cloned().unwrap_or(neutral)
    };
    let opt = optionen(&u, modelle.clone());
    let start = std::time::Instant::now();
    let (_, mut erg) = ki::themen_planen(&opt, &AtomicBool::new(false), &mut |_| {}).unwrap();
    let dauer = start.elapsed();
    eprintln!("\n=== Bildmodell + Texterkennung – {} Dateien in {:.1} s", erg.dateien.len(), dauer.as_secs_f32());
    for w in &erg.warnungen {
        eprintln!("  Warnung: {w}");
    }
    for h in &erg.hinweise {
        eprintln!("  Hinweis: {}: {}", h.pfad.display(), h.meldung);
    }
    assert!(erg.warnungen.is_empty(), "Modelle nicht nutzbar: {:?}", erg.warnungen);
    let mut treffer = 0;
    let mut gefragt = 0;
    for d in &erg.dateien {
        let n = soll(d);
        let erw = match n.split('_').next().unwrap_or("") {
            "screenshot" => "screenshots",
            "rechnung" => "rechnungen",
            "vertrag" => "vertraege",
            x => x,
        };
        let ist = if d.befund.sicherheit >= ki::thema::SCHWELLE { d.befund.thema.clone() } else { Thema::unklar() };
        let ok = ist.kennung() == erw;
        treffer += ok as u32;
        gefragt += d.fragen as u32;
        eprintln!(
            "  {} {:36} -> {:12} {:3.0} %  Stufe {}  {}{}",
            if ok {
                "OK    "
            } else if d.fragen {
                "FRAGE "
            } else {
                "FALSCH"
            },
            n,
            erg.katalog.name(&ist),
            d.befund.sicherheit * 100.0,
            d.befund.stufe,
            d.befund.grund,
            if d.fragen { "  [Rückfrage]" } else { "" }
        );
    }
    eprintln!("  Treffer: {treffer} von {}, in der Rückfrage: {gefragt}", erg.dateien.len());

    // Rückfrage durchspielen: Nutzer ordnet jede Gruppe nach dem ersten Bild zu
    let gruppen = ki::gruppieren(&erg, &Default::default());
    for g in &gruppen {
        let namen: Vec<String> = g.dateien.iter().map(|&i| soll(&erg.dateien[i])).collect();
        eprintln!("  Gruppe {:?}: {}", g.art, namen.join(", "));
    }
    if let Some(g) = gruppen.first() {
        let thema = Thema::unklar();
        let n = ki::zuordnen(&u.db, &mut erg, &g.dateien[..1], thema.clone()).unwrap();
        eprintln!("  Zuordnung {thema:?}: {n} ähnliche übertragen");
    }

    let katzen = erwartet.iter().find(|(_, v)| v.as_str() == "foto_katzen.jpg").map(|(k, _)| k.clone());
    if let Some(d) = katzen.and_then(|k| erg.dateien.iter().find(|d| d.pfad.ends_with(&k))) {
        assert_eq!(d.befund.thema, Thema::foto(), "Katzenfoto nicht als Foto erkannt");
    }
}
