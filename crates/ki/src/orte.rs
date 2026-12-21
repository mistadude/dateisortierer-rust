//! Ortsnamen aus Koordinaten – offline (Version 0.8).
//!
//! Eingebettet ist eine Liste größerer Orte (GeoNames, CC BY 4.0, Orte ab
//! etwa 15.000 Einwohnern, Ländernamen auf Deutsch). Fehlt sie (eigener Bau
//! ohne Ortsdaten), liefert `naechster` nichts.

use std::sync::OnceLock;

static DATEN: &str = include_str!(concat!(env!("OUT_DIR"), "/orte.tsv"));

#[derive(Debug, Clone, PartialEq)]
pub struct Ort {
    pub breite: f64,
    pub laenge: f64,
    pub name: String,
    pub land: String,
}

fn orte() -> &'static Vec<Ort> {
    static O: OnceLock<Vec<Ort>> = OnceLock::new();
    O.get_or_init(|| lesen(DATEN))
}

/// Zeilen "Breite<TAB>Länge<TAB>Name<TAB>Land", nach Breite sortiert.
pub fn lesen(text: &str) -> Vec<Ort> {
    let mut v: Vec<Ort> = text
        .lines()
        .filter_map(|z| {
            let mut t = z.split('\t');
            Some(Ort {
                breite: t.next()?.parse().ok()?,
                laenge: t.next()?.parse().ok()?,
                name: t.next()?.to_string(),
                land: t.next().unwrap_or("").to_string(),
            })
        })
        .collect();
    v.sort_by(|a, b| a.breite.total_cmp(&b.breite));
    v
}

pub fn vorhanden() -> bool {
    !orte().is_empty()
}

/// Entfernung in km (Haversine).
pub fn entfernung(a: (f64, f64), b: (f64, f64)) -> f64 {
    let r = 6371.0;
    let (p1, p2) = (a.0.to_radians(), b.0.to_radians());
    let dp = (b.0 - a.0).to_radians();
    let dl = (b.1 - a.1).to_radians();
    let h = (dp / 2.0).sin().powi(2) + p1.cos() * p2.cos() * (dl / 2.0).sin().powi(2);
    2.0 * r * h.sqrt().asin()
}

/// Nächster Ort innerhalb von `max_km`.
pub fn naechster(p: (f64, f64), max_km: f64) -> Option<&'static Ort> {
    naechster_in(orte(), p, max_km)
}

pub fn naechster_in(liste: &[Ort], p: (f64, f64), max_km: f64) -> Option<&Ort> {
    let fenster = max_km / 111.0 + 0.01;
    let start = liste.partition_point(|o| o.breite < p.0 - fenster);
    liste[start..]
        .iter()
        .take_while(|o| o.breite <= p.0 + fenster)
        .map(|o| (o, entfernung(p, (o.breite, o.laenge))))
        .filter(|(_, d)| *d <= max_km)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(o, _)| o)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suche() {
        let l = lesen(
            "48.137\t11.575\tMünchen\tDeutschland\n41.903\t12.496\tRom\tItalien\n43.770\t11.255\tFlorenz\tItalien\n",
        );
        assert_eq!(naechster_in(&l, (41.89, 12.49), 30.0).unwrap().name, "Rom");
        assert!(naechster_in(&l, (0.0, 0.0), 30.0).is_none());
        assert!((entfernung((48.137, 11.575), (41.903, 12.496)) - 697.0).abs() < 10.0);
    }
}
