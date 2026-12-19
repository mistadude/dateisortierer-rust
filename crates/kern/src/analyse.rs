//! Gesamtablauf M1: Erfassen -> nach Größe gruppieren -> Teil-Hash ->
//! Voll-Hash -> Hardlinks prüfen -> Duplikatgruppen (Architektur 5.2).
//!
//! REIN LESEND: Es wird keine Datei verändert (S11).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::hash::{self, HashFehler};
use crate::modell::*;
use crate::scan::{self, fehlertext};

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

fn hashfehler_eintragen(fehler: &mut Vec<Fehler>, d: &Datei, e: HashFehler) -> Result<(), Abgebrochen> {
    match e {
        HashFehler::Abbruch => Err(Abgebrochen),
        HashFehler::Io(io) => {
            fehler.push(Fehler { pfad: d.pfad.clone(), meldung: fehlertext(&io) });
            Ok(())
        }
        HashFehler::Veraendert => {
            fehler.push(Fehler {
                pfad: d.pfad.clone(),
                meldung: "Datei hat sich während der Prüfung verändert – nicht verglichen".into(),
            });
            Ok(())
        }
    }
}

/// Führt einen kompletten Durchlauf aus. `melde` wird mit Fortschritt
/// aufgerufen; `abbruch` kann jederzeit gesetzt werden.
pub fn analysieren(
    opt: &ScanOptionen,
    abbruch: &AtomicBool,
    melde: &mut dyn FnMut(Fortschritt),
) -> Result<Ergebnis, Abgebrochen> {
    let start = Instant::now();
    let zeitpunkt = chrono::Local::now();

    // 1. Erfassen
    let erfasst = scan::erfassen(opt, abbruch, melde)?;
    let scan::Erfasst { quellen, dateien, dateien_gesamt, bytes_gesamt, uebersprungen, mut fehler } = erfasst;
    let mut melder = Melder::new(melde);

    // 2. Nach Größe gruppieren – nur Größen, die mehrfach vorkommen
    let mut nach_groesse: HashMap<u64, Vec<usize>> = HashMap::new();
    for (i, d) in dateien.iter().enumerate() {
        nach_groesse.entry(d.groesse).or_default().push(i);
    }
    let mut kandidaten: Vec<usize> = nach_groesse.into_values().filter(|v| v.len() > 1).flatten().collect();
    // In Pfad-Reihenfolge lesen: schont drehende Festplatten (Architektur 5.3)
    kandidaten.sort_by(|a, b| dateien[*a].pfad.cmp(&dateien[*b].pfad));

    // 3. Teil-Hash
    let gesamt = kandidaten.len() as u64;
    let mut teil: HashMap<(u64, String), Vec<usize>> = HashMap::new();
    for (n, &i) in kandidaten.iter().enumerate() {
        if abbruch.load(Ordering::Relaxed) {
            return Err(Abgebrochen);
        }
        let d = &dateien[i];
        melder.evtl(|| Fortschritt {
            phase: Phase::TeilHash,
            dateien_erledigt: n as u64,
            dateien_gesamt: gesamt,
            bytes_erledigt: 0,
            bytes_gesamt: 0,
            aktuell: Some(d.pfad.clone()),
        });
        match hash::teil_hash(&d.pfad, d.groesse) {
            Ok(h) => teil.entry((d.groesse, h)).or_default().push(i),
            Err(e) => hashfehler_eintragen(&mut fehler, d, e)?,
        }
    }

    // 4. Voll-Hash – nur wo der Teil-Hash gleich ist. Bei kleinen Dateien
    //    war der Teil-Hash bereits der vollständige Inhalt.
    let mut voll: HashMap<String, Vec<usize>> = HashMap::new();
    let mut zu_lesen: Vec<usize> = Vec::new();
    for ((groesse, h), idx) in teil.into_iter().filter(|(_, v)| v.len() > 1) {
        if hash::teil_ist_voll(groesse) {
            voll.insert(format!("k{h}"), idx);
        } else {
            zu_lesen.extend(idx);
        }
    }
    zu_lesen.sort_by(|a, b| dateien[*a].pfad.cmp(&dateien[*b].pfad));
    let bytes_ges: u64 = zu_lesen.iter().map(|&i| dateien[i].groesse).sum();
    let mut bytes_erl: u64 = 0;
    let gesamt = zu_lesen.len() as u64;
    for (n, &i) in zu_lesen.iter().enumerate() {
        let d = &dateien[i];
        melder.sofort(Fortschritt {
            phase: Phase::VollHash,
            dateien_erledigt: n as u64,
            dateien_gesamt: gesamt,
            bytes_erledigt: bytes_erl,
            bytes_gesamt: bytes_ges,
            aktuell: Some(d.pfad.clone()),
        });
        let vorher = bytes_erl;
        let mut gelesen_hier: u64 = 0;
        let r = hash::voll_hash(&d.pfad, d.groesse, abbruch, |b| {
            gelesen_hier += b;
            melder.evtl(|| Fortschritt {
                phase: Phase::VollHash,
                dateien_erledigt: n as u64,
                dateien_gesamt: gesamt,
                bytes_erledigt: vorher + gelesen_hier,
                bytes_gesamt: bytes_ges,
                aktuell: Some(d.pfad.clone()),
            });
        });
        bytes_erl = vorher + d.groesse;
        match r {
            Ok(h) => voll.entry(format!("g{h}")).or_default().push(i),
            Err(e) => hashfehler_eintragen(&mut fehler, d, e)?,
        }
    }

    // 5. Hardlinks: Pfade, die auf dieselbe physische Datei zeigen, sind
    //    KEINE Duplikate [F17]. Prüfung mit frisch geöffneten Dateien.
    let mut gruppen: Vec<Gruppe> = Vec::new();
    let mut hardlink_gruppen: Vec<Vec<std::path::PathBuf>> = Vec::new();
    let roh: Vec<(String, Vec<usize>)> = voll.into_iter().filter(|(_, v)| v.len() > 1).collect();
    let gesamt = roh.len() as u64;
    for (n, (schluessel, idx)) in roh.into_iter().enumerate() {
        if abbruch.load(Ordering::Relaxed) {
            return Err(Abgebrochen);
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
        for i in idx {
            let d = dateien[i].clone();
            let handle = same_file::Handle::from_path(&d.pfad).ok();
            if let Some(h) = &handle {
                if let Some((_, ex)) = exemplare.iter_mut().find(|(eh, _)| eh.as_ref() == Some(h)) {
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
            let mut ex: Vec<Exemplar> = exemplare.into_iter().map(|(_, e)| e).collect();
            ex.sort_by(|a, b| a.datei.pfad.cmp(&b.datei.pfad));
            let groesse = ex[0].datei.groesse;
            gruppen.push(Gruppe { hash: schluessel[1..].to_string(), groesse, exemplare: ex });
        }
    }

    gruppen.sort_by(|a, b| b.platzgewinn().cmp(&a.platzgewinn()).then_with(|| a.hash.cmp(&b.hash)));
    hardlink_gruppen.sort();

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
    })
}
