//! Reisen und Ereignisse aus Aufnahmezeit und -ort erkennen (Version 0.8).
//!
//! - Zuhause: der Ort, an dem an den meisten verschiedenen Tagen
//!   fotografiert wurde.
//! - Reise: zusammenhängende Fotos weit weg von zuhause (über mehrere
//!   Stunden/Tage), benannt nach Land und Orten, z. B. "Italien (Rom, Florenz)".
//! - Ereignis: viele Fotos innerhalb kurzer Zeit (z. B. Geburtstag), auch
//!   ohne Ortsangabe.
//!
//! Alles sind Vorschläge – der Nutzer bestätigt oder benennt sie um.

use std::collections::{BTreeMap, HashMap, HashSet};

use chrono::{NaiveDate, NaiveDateTime};

use crate::orte;

/// Mindestentfernung von zuhause für eine Reise (km).
pub const REISE_KM: f64 = 60.0;
/// Mindestzahl Fotos für eine Reise.
pub const REISE_MIN: usize = 10;
/// Mindestzahl Fotos für ein Ereignis ohne Reise.
pub const EREIGNIS_MIN: usize = 25;
/// Größte Lücke innerhalb eines Ereignisses (Stunden).
pub const EREIGNIS_LUECKE_H: i64 = 3;
/// Größte Lücke innerhalb einer Reise (Stunden).
pub const REISE_LUECKE_H: i64 = 48;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EreignisArt {
    Reise,
    Ereignis,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Ereignis {
    pub art: EreignisArt,
    /// Vorschlag für den Namen (ohne Datum)
    pub name: String,
    pub von: NaiveDateTime,
    pub bis: NaiveDateTime,
    /// Indizes in `KiErgebnis::dateien`
    pub dateien: Vec<usize>,
}

impl Ereignis {
    /// Ordnername: "2023-08-12 Italien (Rom, Florenz)".
    pub fn ordnername(&self, name: &str) -> String {
        let n = name.trim();
        let datum = self.von.format("%Y-%m-%d").to_string();
        kern::metadaten::ordnername(&if n.is_empty() { datum } else { format!("{datum} {n}") })
    }

    /// "12.08.–19.08.2023" bzw. "14.05.2024"
    pub fn zeitraum(&self) -> String {
        let (a, b) = (self.von.date(), self.bis.date());
        if a == b {
            a.format("%d.%m.%Y").to_string()
        } else if a.format("%Y").to_string() == b.format("%Y").to_string() {
            format!("{}–{}", a.format("%d.%m."), b.format("%d.%m.%Y"))
        } else {
            format!("{}–{}", a.format("%d.%m.%Y"), b.format("%d.%m.%Y"))
        }
    }
}

/// Ein Foto mit Zeit (und evtl. Ort).
#[derive(Debug, Clone, PartialEq)]
pub struct Aufnahme {
    pub index: usize,
    pub zeit: NaiveDateTime,
    pub ort: Option<(f64, f64)>,
}

fn zelle(p: (f64, f64)) -> (i32, i32) {
    ((p.0 * 10.0).round() as i32, (p.1 * 10.0).round() as i32)
}

/// Zuhause: Zelle (~10 km) mit den meisten verschiedenen Fototagen (mind. 5).
pub fn zuhause(fotos: &[Aufnahme]) -> Option<(f64, f64)> {
    let mut tage: HashMap<(i32, i32), HashSet<NaiveDate>> = HashMap::new();
    for f in fotos {
        if let Some(o) = f.ort {
            tage.entry(zelle(o)).or_default().insert(f.zeit.date());
        }
    }
    let (z, t) = tage.into_iter().max_by_key(|(z, t)| (t.len(), std::cmp::Reverse(*z)))?;
    (t.len() >= 5).then(|| (z.0 as f64 / 10.0, z.1 as f64 / 10.0))
}

/// Reisen und Ereignisse vorschlagen.
pub fn erkennen(fotos: &[Aufnahme]) -> Vec<Ereignis> {
    let mut f: Vec<&Aufnahme> = fotos.iter().collect();
    f.sort_by_key(|a| a.zeit);
    let heim = zuhause(fotos);
    let weg = |a: &Aufnahme| match (heim, a.ort) {
        (Some(h), Some(o)) => orte::entfernung(h, o) > REISE_KM,
        _ => false,
    };

    // 1. Reisen: Folgen von Fotos weit weg von zuhause (Fotos ohne Ort
    //    dazwischen zählen mit, solange die Lücke klein ist)
    let mut ergebnis = Vec::new();
    let mut vergeben: HashSet<usize> = HashSet::new();
    let mut i = 0;
    while i < f.len() {
        if !weg(f[i]) {
            i += 1;
            continue;
        }
        let mut j = i;
        let mut letzte_weg = i;
        while j + 1 < f.len() {
            let n = f[j + 1];
            if (n.zeit - f[j].zeit).num_hours() > REISE_LUECKE_H {
                break;
            }
            if n.ort.is_some() && !weg(n) {
                break; // zurück zuhause
            }
            j += 1;
            if weg(n) {
                letzte_weg = j;
            }
        }
        let teil = &f[i..=letzte_weg];
        let tage: HashSet<NaiveDate> = teil.iter().map(|a| a.zeit.date()).collect();
        if teil.len() >= REISE_MIN && (tage.len() >= 2 || teil.len() >= 20) {
            ergebnis.push(Ereignis {
                art: EreignisArt::Reise,
                name: reise_name(teil),
                von: teil[0].zeit,
                bis: teil[teil.len() - 1].zeit,
                dateien: teil.iter().map(|a| a.index).collect(),
            });
            vergeben.extend(teil.iter().map(|a| a.index));
        }
        i = letzte_weg + 1;
    }

    // 2. Ereignisse: viele Fotos in kurzer Zeit
    let rest: Vec<&Aufnahme> = f.iter().copied().filter(|a| !vergeben.contains(&a.index)).collect();
    let mut start = 0;
    for k in 1..=rest.len() {
        let ende = k == rest.len() || (rest[k].zeit - rest[k - 1].zeit).num_hours() >= EREIGNIS_LUECKE_H;
        if !ende {
            continue;
        }
        let teil = &rest[start..k];
        if teil.len() >= EREIGNIS_MIN && (teil[teil.len() - 1].zeit - teil[0].zeit).num_hours() <= 24 {
            let ort = mehrheitsort(teil)
                .filter(|o| heim.is_none_or(|h| orte::entfernung(h, (o.breite, o.laenge)) > REISE_KM / 2.0));
            ergebnis.push(Ereignis {
                art: EreignisArt::Ereignis,
                name: match ort {
                    Some(o) => format!("Ereignis in {}", o.name),
                    None => "Ereignis".into(),
                },
                von: teil[0].zeit,
                bis: teil[teil.len() - 1].zeit,
                dateien: teil.iter().map(|a| a.index).collect(),
            });
        }
        start = k;
    }
    ergebnis.sort_by_key(|e| e.von);
    ergebnis
}

fn mehrheitsort(teil: &[&Aufnahme]) -> Option<&'static orte::Ort> {
    let mut n: BTreeMap<String, (usize, &'static orte::Ort)> = BTreeMap::new();
    for a in teil {
        if let Some(o) = a.ort.and_then(|p| orte::naechster(p, 30.0)) {
            n.entry(o.name.clone()).or_insert((0, o)).0 += 1;
        }
    }
    n.into_values().max_by_key(|(c, _)| *c).filter(|(c, _)| *c * 2 >= teil.len()).map(|(_, o)| o)
}

/// "Italien (Rom, Florenz)" – ohne Ortsdatenbank "Reise".
fn reise_name(teil: &[&Aufnahme]) -> String {
    let mut laender: BTreeMap<String, usize> = BTreeMap::new();
    let mut staedte: BTreeMap<String, usize> = BTreeMap::new();
    for a in teil {
        if let Some(o) = a.ort.and_then(|p| orte::naechster(p, 40.0)) {
            *laender.entry(o.land.clone()).or_default() += 1;
            *staedte.entry(o.name.clone()).or_default() += 1;
        }
    }
    let sortiert = |m: BTreeMap<String, usize>| {
        let mut v: Vec<(String, usize)> = m.into_iter().filter(|(k, _)| !k.is_empty()).collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        v.into_iter().map(|(k, _)| k).collect::<Vec<_>>()
    };
    let l = sortiert(laender);
    let s = sortiert(staedte);
    match (l.is_empty(), s.is_empty()) {
        (true, _) => "Reise".into(),
        (false, true) => l.into_iter().take(2).collect::<Vec<_>>().join(", "),
        (false, false) => {
            format!(
                "{} ({})",
                l.into_iter().take(2).collect::<Vec<_>>().join(", "),
                s.into_iter().take(2).collect::<Vec<_>>().join(", ")
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zeit(tag: u32, stunde: u32, minute: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2023, 8, tag).unwrap().and_hms_opt(stunde, minute, 0).unwrap()
    }

    #[test]
    fn reise_und_ereignis() {
        let mut fotos = Vec::new();
        let mut i = 0;
        let mut neu = |z: NaiveDateTime, o: Option<(f64, f64)>, v: &mut Vec<Aufnahme>| {
            v.push(Aufnahme { index: i, zeit: z, ort: o });
            i += 1;
        };
        // Zuhause München an 6 Tagen
        for tag in 1..=6 {
            neu(zeit(tag, 12, 0), Some((48.14, 11.58)), &mut fotos);
        }
        // Reise Rom 10.-12.08., 15 Fotos
        for k in 0..15 {
            neu(zeit(10 + k / 6, 9 + (k % 6), 0), Some((41.90, 12.50)), &mut fotos);
        }
        // Geburtstag zuhause am 20.08., 30 Fotos in 2 Stunden
        for k in 0..30 {
            neu(zeit(20, 15 + k / 20, (k % 20) * 3), Some((48.14, 11.58)), &mut fotos);
        }
        assert_eq!(zuhause(&fotos), Some((48.1, 11.6)));
        let e = erkennen(&fotos);
        assert_eq!(e.len(), 2, "{e:#?}");
        assert_eq!(e[0].art, EreignisArt::Reise);
        assert_eq!(e[0].dateien.len(), 15);
        assert_eq!(e[0].zeitraum(), "10.08.–12.08.2023");
        assert_eq!(e[1].art, EreignisArt::Ereignis);
        assert_eq!(e[1].dateien.len(), 30);
        assert_eq!(e[1].ordnername("Geburtstag Anna"), "2023-08-20 Geburtstag Anna");
    }
}
