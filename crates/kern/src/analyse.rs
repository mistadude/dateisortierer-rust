//! Gesamtablauf: Erfassen -> nach Größe gruppieren -> Teil-Hash ->
//! Voll-Hash -> Hardlinks prüfen -> Duplikatgruppen (Architektur 5.2).
//!
//! Ab M2 liegt alles in der Datenbank [N11]: Zwischenergebnisse werden
//! laufend gespeichert, ein abgebrochener Durchlauf kann fortgesetzt
//! werden [F4], unveränderte Dateien werden nicht erneut gelesen [F5].
//!
//! REIN LESEND: Es wird keine Datei verändert (S11).

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use datenbank::{rusqlite::params, Datenbank};

use crate::hash::{self, HashFehler, TEIL_BYTES};
use crate::modell::*;
use crate::scan::{self, fehlertext, ns_zeit};

/// Meldet Fortschritt höchstens alle 100 ms (Oberfläche nicht fluten).
struct Melder<'a> {
    melde: &'a mut dyn FnMut(Fortschritt),
    letzte: Instant,
}

impl<'a> Melder<'a> {
    fn new(melde: &'a mut dyn FnMut(Fortschritt)) -> Self {
        Self { melde, letzte: Instant::now() - Duration::from_secs(1) }
    }
    fn evtl(&mut self, f: impl FnOnce() -> Fortschritt) {
        if self.letzte.elapsed() >= Duration::from_millis(100) {
            self.letzte = Instant::now();
            (self.melde)(f());
        }
    }
    fn sofort(&mut self, f: Fortschritt) {
        self.letzte = Instant::now();
        (self.melde)(f);
    }
}

/// Schreibt in Paketen fest, damit bei Abbruch/Absturz wenig verloren geht [F4].
struct Paket<'a> {
    db: &'a Datenbank,
    seit: u32,
    zeit: Instant,
}

impl<'a> Paket<'a> {
    fn neu(db: &'a Datenbank) -> Result<Self, Fehlschlag> {
        db.anfangen()?;
        Ok(Paket { db, seit: 0, zeit: Instant::now() })
    }
    fn evtl(&mut self) -> Result<(), Fehlschlag> {
        self.seit += 1;
        if self.seit >= 500 || self.zeit.elapsed() >= Duration::from_secs(2) {
            self.db.festschreiben()?;
            self.db.anfangen()?;
            self.seit = 0;
            self.zeit = Instant::now();
        }
        Ok(())
    }
    fn ende(self) -> Result<(), Fehlschlag> {
        self.db.festschreiben()?;
        Ok(())
    }
}

struct Kandidat {
    id: i64,
    lid: i64,
    pfad: PathBuf,
    groesse: u64,
    vorhanden: bool,
}

fn hashfehler_eintragen(fehler: &mut Vec<Fehler>, pfad: &std::path::Path, e: HashFehler) -> Result<(), Fehlschlag> {
    match e {
        HashFehler::Abbruch => Err(Fehlschlag::Abgebrochen),
        HashFehler::Io(io) => {
            fehler.push(Fehler { pfad: pfad.to_path_buf(), meldung: fehlertext(&io) });
            Ok(())
        }
        HashFehler::Veraendert => {
            fehler.push(Fehler {
                pfad: pfad.to_path_buf(),
                meldung: "Datei hat sich während der Prüfung verändert – nicht verglichen".into(),
            });
            Ok(())
        }
    }
}

fn kandidaten(
    db: &Datenbank,
    sql: &str,
    scan: i64,
    wurzeln: &HashMap<i64, PathBuf>,
) -> Result<Vec<Kandidat>, Fehlschlag> {
    let mut st = db.verbindung.prepare(sql)?;
    let zeilen = st.query_map(params![scan, (2 * TEIL_BYTES) as i64], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, Vec<u8>>(2)?,
            r.get::<_, i64>(3)?,
            r.get::<_, bool>(4)?,
        ))
    })?;
    let mut v = Vec::new();
    for z in zeilen {
        let (id, lid, rel, groesse, vorhanden) = z?;
        let Some(w) = wurzeln.get(&lid) else { continue };
        v.push(Kandidat { id, lid, pfad: w.join(plattform::bytes_zu_pfad(&rel)), groesse: groesse as u64, vorhanden });
    }
    Ok(v)
}

/// Führt einen kompletten Durchlauf aus. `melde` wird mit Fortschritt
/// aufgerufen; `abbruch` kann jederzeit gesetzt werden.
pub fn analysieren(
    opt: &ScanOptionen,
    abbruch: &AtomicBool,
    melde: &mut dyn FnMut(Fortschritt),
) -> Result<Ergebnis, Fehlschlag> {
    let db = Datenbank::oeffnen(&opt.datenbank)?;
    let quellen_text: Vec<String> = opt.quellen.iter().map(|p| p.display().to_string()).collect();
    let scan = db.scan_beginnen(&quellen_text)?;
    let r = durchlauf(opt, &db, scan, abbruch, melde);
    let status = match &r {
        Ok(_) => "fertig",
        Err(Fehlschlag::Abgebrochen) | Err(Fehlschlag::LaufwerkGetrennt(_)) => "abgebrochen",
        Err(_) => "fehler",
    };
    let _ = db.scan_beenden(scan, status);
    r
}

fn durchlauf(
    opt: &ScanOptionen,
    db: &Datenbank,
    scan: i64,
    abbruch: &AtomicBool,
    melde: &mut dyn FnMut(Fortschritt),
) -> Result<Ergebnis, Fehlschlag> {
    let start = Instant::now();
    let zeitpunkt = chrono::Local::now();

    // 1. Erfassen (schreibt in die Datenbank)
    let erfasst = scan::erfassen(opt, db, scan, abbruch, melde)?;
    let scan::Erfasst { quellen, dateien_gesamt, bytes_gesamt, uebersprungen, mut fehler, laufwerke } = erfasst;
    let wurzeln: HashMap<i64, PathBuf> = laufwerke.iter().map(|(id, l)| (*id, l.wurzel.clone())).collect();
    let mut melder = Melder::new(melde);
    // Laufwerke merken, um ein Trennen während des Lesens zu erkennen [S9]
    let anker: HashMap<i64, plattform::Anker> =
        wurzeln.iter().filter_map(|(id, w)| plattform::Anker::neu(w).map(|a| (*id, a))).collect();
    let getrennt = |lid: i64| -> Option<Fehlschlag> {
        anker.get(&lid).filter(|a| !a.noch_da()).map(|a| Fehlschlag::LaufwerkGetrennt(a.pfad.clone()))
    };
    let mut bytes_gelesen: u64 = 0;
    // Dateien, deren Inhalt in diesem Durchlauf gelesen wurde
    let mut gelesen_ids: HashSet<i64> = HashSet::new();

    // 2. + 3. Teil-Hash für alle Dateien, deren Größe mehrfach vorkommt.
    //    In Pfad-Reihenfolge: schont drehende Festplatten (Architektur 5.3).
    let teil = kandidaten(
        db,
        "SELECT id, laufwerk_id, pfad, groesse, teilhash IS NOT NULL FROM dateien
         WHERE zuletzt_gesehen = ?1 AND ?2 >= 0 AND groesse IN
           (SELECT groesse FROM dateien WHERE zuletzt_gesehen = ?1 GROUP BY groesse HAVING COUNT(*) > 1)
         ORDER BY laufwerk_id, pfad",
        scan,
        &wurzeln,
    )?;
    let gesamt = teil.len() as u64;
    let mut paket = Paket::neu(db)?;
    for (n, k) in teil.iter().enumerate() {
        if abbruch.load(Ordering::Relaxed) {
            paket.ende()?;
            return Err(Fehlschlag::Abgebrochen);
        }
        melder.evtl(|| Fortschritt {
            phase: Phase::TeilHash,
            dateien_erledigt: n as u64,
            dateien_gesamt: gesamt,
            bytes_erledigt: 0,
            bytes_gesamt: 0,
            aktuell: Some(k.pfad.clone()),
        });
        if k.vorhanden {
            continue;
        }
        gelesen_ids.insert(k.id);
        match hash::teil_hash(&k.pfad, k.groesse) {
            Ok(h) => {
                db.teilhash_setzen(k.id, &h)?;
                bytes_gelesen += k.groesse.min(2 * TEIL_BYTES);
                paket.evtl()?;
            }
            Err(e) => {
                if let Some(f) = getrennt(k.lid) {
                    paket.ende()?;
                    return Err(f);
                }
                hashfehler_eintragen(&mut fehler, &k.pfad, e)?
            }
        }
    }
    paket.ende()?;

    // 4. Voll-Hash, nur wo Größe und Teil-Hash gleich sind.
    //    Kleine Dateien: Teil-Hash umfasst bereits den ganzen Inhalt.
    db.verbindung.execute(
        "UPDATE dateien SET vollhash = 'k' || teilhash
         WHERE zuletzt_gesehen = ?1 AND vollhash IS NULL AND teilhash IS NOT NULL AND groesse <= ?2
           AND (groesse, teilhash) IN (SELECT groesse, teilhash FROM dateien
                WHERE zuletzt_gesehen = ?1 AND teilhash IS NOT NULL GROUP BY groesse, teilhash HAVING COUNT(*) > 1)",
        params![scan, (2 * TEIL_BYTES) as i64],
    )?;
    let voll = kandidaten(
        db,
        "SELECT id, laufwerk_id, pfad, groesse, vollhash IS NOT NULL FROM dateien
         WHERE zuletzt_gesehen = ?1 AND groesse > ?2 AND teilhash IS NOT NULL
           AND (groesse, teilhash) IN (SELECT groesse, teilhash FROM dateien
                WHERE zuletzt_gesehen = ?1 AND teilhash IS NOT NULL GROUP BY groesse, teilhash HAVING COUNT(*) > 1)
         ORDER BY laufwerk_id, pfad",
        scan,
        &wurzeln,
    )?;
    // Bereits früher geprüfte Dateien zählen als erledigt: Ein fortgesetzter
    // Durchlauf beginnt in der Anzeige dort, wo er abgebrochen wurde [F4].
    let bytes_ges: u64 = voll.iter().map(|k| k.groesse).sum();
    let mut bytes_erl: u64 = voll.iter().filter(|k| k.vorhanden).map(|k| k.groesse).sum();
    let gesamt = voll.len() as u64;
    let mut paket = Paket::neu(db)?;
    for (n, k) in voll.iter().enumerate() {
        if k.vorhanden {
            continue;
        }
        // Anfang/Ende wurden in diesem Durchlauf schon gelesen: nicht doppelt zählen
        if !gelesen_ids.insert(k.id) {
            bytes_gelesen = bytes_gelesen.saturating_sub(k.groesse.min(2 * TEIL_BYTES));
        }
        let vorher = bytes_erl;
        // Große Dateien (ab 1 MB) immer sofort melden: höchstens eine
        // Meldung je MB, die Anzeige springt nicht.
        let meldung = Fortschritt {
            phase: Phase::VollHash,
            dateien_erledigt: n as u64,
            dateien_gesamt: gesamt,
            bytes_erledigt: vorher,
            bytes_gesamt: bytes_ges,
            aktuell: Some(k.pfad.clone()),
        };
        if k.groesse >= 1024 * 1024 {
            melder.sofort(meldung);
        } else {
            melder.evtl(|| meldung);
        }
        let mut hier: u64 = 0;
        let r = hash::voll_hash(&k.pfad, k.groesse, abbruch, |b| {
            hier += b;
            melder.evtl(|| Fortschritt {
                phase: Phase::VollHash,
                dateien_erledigt: n as u64,
                dateien_gesamt: gesamt,
                bytes_erledigt: vorher + hier,
                bytes_gesamt: bytes_ges,
                aktuell: Some(k.pfad.clone()),
            });
        });
        bytes_erl = vorher + k.groesse;
        bytes_gelesen += hier;
        match r {
            Ok(h) => {
                db.vollhash_setzen(k.id, &format!("g{h}"))?;
                paket.evtl()?;
            }
            Err(HashFehler::Abbruch) => {
                paket.ende()?;
                return Err(Fehlschlag::Abgebrochen);
            }
            Err(e) => {
                if let Some(f) = getrennt(k.lid) {
                    paket.ende()?;
                    return Err(f);
                }
                hashfehler_eintragen(&mut fehler, &k.pfad, e)?
            }
        }
    }
    paket.ende()?;
    // Dateien, die geprüft werden mussten, aber nicht gelesen wurden,
    // weil ihr Ergebnis aus einem früheren Durchlauf stammt [F5].
    let uebernommen = teil.iter().filter(|k| !gelesen_ids.contains(&k.id)).count() as u64;

    // 5. Gruppen bilden und Hardlinks prüfen – mit frisch geöffneten Dateien,
    //    damit alle verglichenen Datei-IDs aus demselben Moment stammen [F17].
    let mut st = db.verbindung.prepare(
        "SELECT vollhash, groesse, laufwerk_id, pfad, mtime_ns, id FROM dateien
         WHERE zuletzt_gesehen = ?1 AND vollhash IN (SELECT vollhash FROM dateien
               WHERE zuletzt_gesehen = ?1 AND vollhash IS NOT NULL GROUP BY vollhash HAVING COUNT(*) > 1)
         ORDER BY vollhash, laufwerk_id, pfad",
    )?;
    let mut roh: Vec<(String, u64, Vec<Datei>)> = Vec::new();
    let zeilen = st.query_map([scan], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, i64>(2)?,
            r.get::<_, Vec<u8>>(3)?,
            r.get::<_, Option<i64>>(4)?,
            r.get::<_, i64>(5)?,
        ))
    })?;
    for z in zeilen {
        let (h, groesse, lid, rel, mtime, id) = z?;
        let Some(w) = wurzeln.get(&lid) else { continue };
        let d = Datei {
            id: Some(id),
            pfad: w.join(plattform::bytes_zu_pfad(&rel)),
            groesse: groesse as u64,
            geaendert: ns_zeit(mtime),
        };
        match roh.last_mut() {
            Some((lh, _, v)) if *lh == h => v.push(d),
            _ => roh.push((h, groesse as u64, vec![d])),
        }
    }
    drop(st);

    let mut gruppen: Vec<Gruppe> = Vec::new();
    let mut hardlink_gruppen: Vec<Vec<PathBuf>> = Vec::new();
    let gesamt = roh.len() as u64;
    for (n, (h, groesse, dateien)) in roh.into_iter().enumerate() {
        if abbruch.load(Ordering::Relaxed) {
            return Err(Fehlschlag::Abgebrochen);
        }
        melder.evtl(|| Fortschritt {
            phase: Phase::Hardlinks,
            dateien_erledigt: n as u64,
            dateien_gesamt: gesamt,
            bytes_erledigt: 0,
            bytes_gesamt: 0,
            aktuell: None,
        });
        let mut exemplare: Vec<(Option<same_file::Handle>, Exemplar)> = Vec::new();
        for d in dateien {
            let handle = same_file::Handle::from_path(&d.pfad).ok();
            if let Some(hd) = &handle {
                if let Some((_, ex)) = exemplare.iter_mut().find(|(eh, _)| eh.as_ref() == Some(hd)) {
                    ex.hardlinks.push(d.pfad);
                    continue;
                }
            }
            exemplare.push((handle, Exemplar { datei: d, hardlinks: Vec::new() }));
        }
        for (_, ex) in exemplare.iter().filter(|(_, ex)| !ex.hardlinks.is_empty()) {
            let mut g = vec![ex.datei.pfad.clone()];
            g.extend(ex.hardlinks.iter().cloned());
            hardlink_gruppen.push(g);
        }
        if exemplare.len() > 1 {
            let ex: Vec<Exemplar> = exemplare.into_iter().map(|(_, e)| e).collect();
            gruppen.push(Gruppe { hash: h[1..].to_string(), groesse, exemplare: ex });
        }
    }
    gruppen.sort_by(|a, b| b.platzgewinn().cmp(&a.platzgewinn()).then_with(|| a.hash.cmp(&b.hash)));
    hardlink_gruppen.sort();

    let mut lw: Vec<plattform::LaufwerkInfo> = laufwerke.into_values().collect();
    lw.sort_by(|a, b| a.wurzel.cmp(&b.wurzel));

    Ok(Ergebnis {
        quellen,
        dateien_gesamt,
        bytes_gesamt,
        gruppen,
        hardlink_gruppen,
        uebersprungen,
        fehler,
        dauer: start.elapsed(),
        zeitpunkt,
        bytes_gelesen,
        dateien_uebernommen: uebernommen,
        laufwerke: lw,
    })
}
