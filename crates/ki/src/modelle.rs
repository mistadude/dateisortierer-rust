//! Modellverwaltung [F30, F31].
//!
//! Die Modelle liegen im Ordner `modelle` neben dem Programm. Die Datei
//! `modelle.json` beschreibt sie (Name, Art, Dateien, Prüfsummen, Bedarf).
//! Zusätzlich werden weitere GGUF-Dateien im Ordner als „eigene Modelle“
//! angeboten (ungeprüft).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const VERZEICHNIS: &str = "modelle.json";
/// Umgebungsvariable für einen anderen Modellordner (Tests, Fortgeschrittene).
pub const UMGEBUNG: &str = "DATEISORTIERER_MODELLE";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Verzeichnis {
    pub modelle: Vec<Eintrag>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Eintrag {
    pub id: String,
    pub name: String,
    /// "bild" (Bildmodell), "ocr" (Texterkennung) oder "sprache" (seit 0.7 ungenutzt)
    pub art: String,
    #[serde(default)]
    pub beschreibung: String,
    /// z. B. "schnell" / "gründlich"
    #[serde(default)]
    pub tempo: String,
    /// Ungefährer Arbeitsspeicher-Bedarf in MB
    #[serde(default)]
    pub ram_mb: u64,
    #[serde(default)]
    pub lizenz: String,
    pub dateien: Vec<ModellDatei>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ModellDatei {
    /// "modell", "projektor" (GGUF) bzw. "gewichte", "tokenizer", "konfiguration" (Bildmodell)
    pub rolle: String,
    /// relativ zum Modellordner
    pub pfad: String,
    #[serde(default)]
    pub blake3: String,
    #[serde(default)]
    pub groesse: u64,
}

/// Ein Modell, wie es die Oberfläche anbietet.
#[derive(Debug, Clone, PartialEq)]
pub struct Modell {
    pub eintrag: Eintrag,
    pub ordner: PathBuf,
    /// alle Dateien vorhanden?
    pub vorhanden: bool,
    /// nicht in modelle.json beschrieben (vom Nutzer hineingelegt)
    pub eigenes: bool,
}

impl Modell {
    pub fn datei(&self, rolle: &str) -> Option<PathBuf> {
        self.eintrag.dateien.iter().find(|d| d.rolle == rolle).map(|d| self.ordner.join(&d.pfad))
    }
    pub fn groesse(&self) -> u64 {
        self.eintrag
            .dateien
            .iter()
            .map(|d| std::fs::metadata(self.ordner.join(&d.pfad)).map(|m| m.len()).unwrap_or(d.groesse))
            .sum()
    }
}

/// Der Modellordner: Umgebungsvariable, sonst „modelle“ neben dem Programm,
/// sonst im Datenordner.
pub fn ordner() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os(UMGEBUNG) {
        return Some(PathBuf::from(p));
    }
    let neben = plattform::programmordner().map(|p| p.join("modelle"));
    if let Some(p) = neben.as_ref().filter(|p| p.is_dir()) {
        return Some(p.clone());
    }
    let daten = plattform::datenordner().map(|p| p.join("modelle"));
    if let Some(p) = daten.filter(|p| p.is_dir()) {
        return Some(p);
    }
    neben
}

/// Alle Modelle im Ordner.
pub fn auflisten(ordner: &Path) -> Vec<Modell> {
    let mut liste = Vec::new();
    let mut bekannt: Vec<PathBuf> = Vec::new();
    if let Some(v) = std::fs::read_to_string(ordner.join(VERZEICHNIS))
        .ok()
        .and_then(|t| serde_json::from_str::<Verzeichnis>(&t).ok())
    {
        for e in v.modelle {
            let vorhanden = e.dateien.iter().all(|d| ordner.join(&d.pfad).is_file());
            bekannt.extend(e.dateien.iter().map(|d| ordner.join(&d.pfad)));
            liste.push(Modell { eintrag: e, ordner: ordner.to_path_buf(), vorhanden, eigenes: false });
        }
    }
    // weitere GGUF-Dateien (eine Ebene tief)
    let mut gguf: Vec<PathBuf> = Vec::new();
    let mut sammeln = |d: &Path| {
        if let Ok(rd) = std::fs::read_dir(d) {
            for e in rd.flatten() {
                let p = e.path();
                if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("gguf")) && p.is_file() {
                    gguf.push(p);
                }
            }
        }
    };
    sammeln(ordner);
    if let Ok(rd) = std::fs::read_dir(ordner) {
        for e in rd.flatten() {
            if e.path().is_dir() {
                sammeln(&e.path());
            }
        }
    }
    gguf.sort();
    let ist_projektor = |p: &Path| p.file_name().is_some_and(|n| n.to_string_lossy().to_lowercase().contains("mmproj"));
    for p in &gguf {
        if ist_projektor(p) || bekannt.contains(p) {
            continue;
        }
        let rel = |x: &Path| x.strip_prefix(ordner).unwrap_or(x).to_string_lossy().replace('\\', "/");
        let mut dateien = vec![ModellDatei { rolle: "modell".into(), pfad: rel(p), blake3: String::new(), groesse: 0 }];
        if let Some(proj) = gguf.iter().find(|q| q.parent() == p.parent() && ist_projektor(q)) {
            dateien.push(ModellDatei { rolle: "projektor".into(), pfad: rel(proj), blake3: String::new(), groesse: 0 });
        }
        let name = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let groesse: u64 =
            dateien.iter().map(|d| std::fs::metadata(ordner.join(&d.pfad)).map(|m| m.len()).unwrap_or(0)).sum();
        liste.push(Modell {
            eintrag: Eintrag {
                id: format!("eigen:{}", rel(p)),
                name,
                art: "sprache".into(),
                beschreibung: "eigene Modelldatei (ungeprüft)".into(),
                tempo: String::new(),
                ram_mb: groesse / (1024 * 1024) + 600,
                lizenz: String::new(),
                dateien,
            },
            ordner: ordner.to_path_buf(),
            vorhanden: true,
            eigenes: true,
        });
    }
    liste
}

pub fn sprachmodelle(liste: &[Modell]) -> Vec<&Modell> {
    liste.iter().filter(|m| m.eintrag.art == "sprache").collect()
}

pub fn bildmodell(liste: &[Modell]) -> Option<&Modell> {
    liste.iter().find(|m| m.eintrag.art == "bild" && m.vorhanden)
}

/// Texterkennung (OCR) [F35].
pub fn texterkennung(liste: &[Modell]) -> Option<&Modell> {
    liste.iter().find(|m| m.eintrag.art == "ocr" && m.vorhanden)
}

/// Empfohlenes Sprachmodell für den Arbeitsspeicher dieses Rechners [F30]:
/// das größte, das höchstens ein Drittel des Arbeitsspeichers braucht.
/// `None`: nur schnelle Erkennung empfohlen.
pub fn empfehlung(liste: &[Modell], ram_gesamt: Option<u64>) -> Option<&Modell> {
    let ram_mb = ram_gesamt.map(|b| b / (1024 * 1024)).unwrap_or(8 * 1024);
    let mut kandidaten: Vec<&Modell> = sprachmodelle(liste)
        .into_iter()
        .filter(|m| m.vorhanden && !m.eigenes && m.eintrag.ram_mb > 0 && m.eintrag.ram_mb * 3 <= ram_mb)
        .collect();
    kandidaten.sort_by_key(|m| m.eintrag.ram_mb);
    kandidaten.pop()
}

/// Prüfsumme einer Datei (BLAKE3).
pub fn pruefsumme(pfad: &Path) -> std::io::Result<String> {
    let mut f = std::fs::File::open(pfad)?;
    let mut h = blake3::Hasher::new();
    std::io::copy(&mut f, &mut h)?;
    Ok(h.finalize().to_hex().to_string())
}

/// Dateien eines Modells prüfen (Größe und Prüfsumme) [F31]. Bereits
/// geprüfte, unveränderte Dateien werden über die Datenbank erkannt.
pub fn pruefen(m: &Modell, db: Option<&datenbank::Datenbank>) -> Result<(), String> {
    for d in &m.eintrag.dateien {
        let p = m.ordner.join(&d.pfad);
        let meta = std::fs::metadata(&p).map_err(|_| format!("Datei fehlt: {}", p.display()))?;
        if d.groesse > 0 && meta.len() != d.groesse {
            return Err(format!("{} ist unvollständig oder verändert (Größe passt nicht)", p.display()));
        }
        if d.blake3.is_empty() {
            continue;
        }
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let schluessel = format!("ki_geprueft:{}", p.display());
        let merkmal = format!("{}:{}:{}", meta.len(), mtime, d.blake3);
        if db.and_then(|db| db.einstellung(&schluessel).ok().flatten()).as_deref() == Some(merkmal.as_str()) {
            continue;
        }
        let h = pruefsumme(&p).map_err(|e| format!("{} nicht lesbar: {e}", p.display()))?;
        if !h.eq_ignore_ascii_case(&d.blake3) {
            return Err(format!("{} ist beschädigt oder verändert (Prüfsumme passt nicht)", p.display()));
        }
        if let Some(db) = db {
            let _ = db.einstellung_setzen(&schluessel, Some(&merkmal));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verzeichnis_und_eigene_modelle() {
        let t = tempfile::tempdir().unwrap();
        let o = t.path();
        std::fs::create_dir_all(o.join("qwen")).unwrap();
        std::fs::write(o.join("qwen/q.gguf"), b"abc").unwrap();
        std::fs::write(o.join("qwen/mmproj-q.gguf"), b"p").unwrap();
        std::fs::write(o.join("eigen.gguf"), b"x").unwrap();
        let v = Verzeichnis {
            modelle: vec![Eintrag {
                id: "q".into(),
                name: "Q".into(),
                art: "sprache".into(),
                beschreibung: String::new(),
                tempo: "schnell".into(),
                ram_mb: 1500,
                lizenz: "Apache-2.0".into(),
                dateien: vec![
                    ModellDatei {
                        rolle: "modell".into(),
                        pfad: "qwen/q.gguf".into(),
                        blake3: blake3::hash(b"abc").to_hex().to_string(),
                        groesse: 3,
                    },
                    ModellDatei {
                        rolle: "projektor".into(),
                        pfad: "qwen/mmproj-q.gguf".into(),
                        blake3: String::new(),
                        groesse: 1,
                    },
                ],
            }],
        };
        std::fs::write(o.join(VERZEICHNIS), serde_json::to_string(&v).unwrap()).unwrap();
        let l = auflisten(o);
        assert_eq!(l.len(), 2);
        assert!(l[0].vorhanden && !l[0].eigenes);
        assert!(l[1].eigenes && l[1].eintrag.id == "eigen:eigen.gguf");
        assert!(pruefen(&l[0], None).is_ok());
        assert_eq!(empfehlung(&l, Some(8 * 1024 * 1024 * 1024)).map(|m| m.eintrag.id.as_str()), Some("q"));
        assert!(empfehlung(&l, Some(2 * 1024 * 1024 * 1024)).is_none());
        std::fs::write(o.join("qwen/q.gguf"), b"abd").unwrap();
        assert!(pruefen(&l[0], None).is_err());
    }
}
