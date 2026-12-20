//! Duplikatbericht als CSV und HTML [F7, F8].

use std::fmt::Write as _;

use crate::format;
use crate::modell::Ergebnis;

fn csv_feld(s: &str) -> String {
    if s.contains([';', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// CSV mit Semikolon und UTF-8-BOM, damit Excel Umlaute richtig anzeigt.
pub fn csv(e: &Ergebnis) -> String {
    let mut out = String::from("\u{feff}Gruppe;Exemplar;Groesse_Bytes;Groesse;Geaendert;Pfad;Hardlinks;Hash\r\n");
    for (gi, g) in e.gruppen.iter().enumerate() {
        for (xi, ex) in g.exemplare.iter().enumerate() {
            let hardlinks: Vec<String> = ex.hardlinks.iter().map(|p| p.display().to_string()).collect();
            let _ = write!(
                out,
                "{};{};{};{};{};{};{};{}\r\n",
                gi + 1,
                xi + 1,
                g.groesse,
                csv_feld(&format::groesse(g.groesse)),
                format::zeitpunkt(ex.datei.geaendert),
                csv_feld(&ex.datei.pfad.display().to_string()),
                csv_feld(&hardlinks.join(" | ")),
                g.hash
            );
        }
    }
    out
}

fn html_esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Eigenständige HTML-Seite, im Browser zu öffnen und zu drucken.
pub fn html(e: &Ergebnis) -> String {
    let mut o = String::new();
    o.push_str("<!DOCTYPE html><html lang=\"de\"><head><meta charset=\"utf-8\"><title>Duplikatbericht</title><style>");
    o.push_str("body{font-family:system-ui,sans-serif;margin:2em;color:#222}table{border-collapse:collapse;width:100%;margin-bottom:1.5em}");
    o.push_str("td,th{border:1px solid #ccc;padding:4px 8px;text-align:left;font-size:13px}th{background:#f0f0f0}");
    o.push_str("h2{font-size:15px;margin:1.2em 0 .3em}.k{color:#666}</style></head><body>");
    let _ =
        write!(o, "<h1>Duplikatbericht</h1><p class=\"k\">Erstellt am {}</p>", e.zeitpunkt.format("%d.%m.%Y %H:%M"));
    o.push_str("<table>");
    let zeilen = [
        (
            "Durchsuchte Ordner",
            e.quellen.iter().map(|p| html_esc(&p.display().to_string())).collect::<Vec<_>>().join("<br>"),
        ),
        ("Dateien gesamt", format::zahl(e.dateien_gesamt)),
        ("Datenmenge gesamt", format::groesse(e.bytes_gesamt)),
        ("Duplikatgruppen", format::zahl(e.gruppen.len() as u64)),
        ("Dateien in Duplikatgruppen", format::zahl(e.duplikat_dateien())),
        ("Möglicher Platzgewinn", format::groesse(e.platzgewinn_gesamt())),
        ("Dauer", format::dauer(e.dauer)),
        ("Fehler", format::zahl(e.fehler.len() as u64)),
    ];
    for (k, v) in zeilen {
        let _ = write!(o, "<tr><th>{k}</th><td>{v}</td></tr>");
    }
    o.push_str("</table>");
    for (gi, g) in e.gruppen.iter().enumerate() {
        let _ = write!(
            o,
            "<h2>Gruppe {} – {} Exemplare à {} (Platzgewinn {})</h2><table><tr><th>Pfad</th><th>Geändert</th></tr>",
            gi + 1,
            g.exemplare.len(),
            format::groesse(g.groesse),
            format::groesse(g.platzgewinn())
        );
        for ex in &g.exemplare {
            let mut pfad = html_esc(&ex.datei.pfad.display().to_string());
            for h in &ex.hardlinks {
                let _ = write!(pfad, "<br><span class=\"k\">Hardlink: {}</span>", html_esc(&h.display().to_string()));
            }
            let _ = write!(o, "<tr><td>{pfad}</td><td>{}</td></tr>", format::zeitpunkt(ex.datei.geaendert));
        }
        o.push_str("</table>");
    }
    if !e.fehler.is_empty() {
        o.push_str("<h2>Fehler</h2><table><tr><th>Pfad</th><th>Meldung</th></tr>");
        for f in &e.fehler {
            let _ = write!(
                o,
                "<tr><td>{}</td><td>{}</td></tr>",
                html_esc(&f.pfad.display().to_string()),
                html_esc(&f.meldung)
            );
        }
        o.push_str("</table>");
    }
    o.push_str("</body></html>");
    o
}
