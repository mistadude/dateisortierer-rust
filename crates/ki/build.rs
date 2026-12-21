//! Bettet die Ortsdatenbank (für Reisen) ein, falls beim Bau vorhanden:
//! Umgebungsvariable DATEISORTIERER_ORTE = Pfad zu orte.tsv
//! (erzeugt von werkzeuge/ki/orte_holen.py aus GeoNames, CC BY 4.0).
//! Ohne Datei bleibt die Ortsdatenbank leer: Reisen werden dann nur mit
//! Datum benannt.

fn main() {
    println!("cargo:rerun-if-env-changed=DATEISORTIERER_ORTE");
    let ziel = std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).join("orte.tsv");
    match std::env::var("DATEISORTIERER_ORTE") {
        Ok(p) if std::path::Path::new(&p).is_file() => {
            println!("cargo:rerun-if-changed={p}");
            std::fs::copy(&p, &ziel).unwrap();
        }
        _ => std::fs::write(&ziel, b"").unwrap(),
    }
}
