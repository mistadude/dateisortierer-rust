//! Datenbank des Dateisortierers (SQLite, fest eingebaut).
//!
//! Regeln (Architektur 4):
//! - WAL-Modus, Lesezugriffe mit Wartezeit (busy_timeout).
//! - Es gibt immer nur EINEN Schreiber: in M2 ist das der Hintergrund-Thread
//!   des Durchlaufs. Die Oberfläche liest nur.
//! - Pfade werden relativ zur Laufwerkswurzel und verlustfrei als Bytes
//!   gespeichert; das Laufwerk über seine eindeutige Kennung [F20].

use std::path::{Path, PathBuf};

pub use rusqlite;
use rusqlite::{params, Connection, OptionalExtension};

/// Aktuelle Schema-Version. Bei Änderungen erhöhen und Migration ergänzen.
const SCHEMA_VERSION: i32 = 7;

/// Ein gespeichertes KI-Ergebnis [F26].
#[derive(Debug, Clone, PartialEq)]
pub struct KiEintrag {
    /// "screenshot", "foto", "rechnung", "vertrag" oder "unklar"
    pub thema: String,
    pub sicherheit: f64,
    /// 1 = Regeln, 2 = Bildmodell, 3 = Sprachmodell
    pub stufe: i64,
    /// Kennung des Sprachmodells, das beteiligt war ("" = keins)
    pub modell: String,
    pub grund: String,
}

pub struct Datenbank {
    pub verbindung: Connection,
}

/// Stand eines früheren Durchlaufs.
#[derive(Debug, Clone)]
pub struct ScanEintrag {
    pub id: i64,
    pub start: i64,
    pub status: String,
    pub quellen: Vec<String>,
}

/// Ein Lauf, der Dateien verändert (Quarantäne, Rückgängig, Sortieren).
#[derive(Debug, Clone)]
pub struct LaufEintrag {
    pub id: i64,
    pub art: String,
    pub start: i64,
    pub status: String,
    pub bezug: Option<i64>,
    /// Abgeschlossene Aktionen und deren Datenmenge.
    pub anzahl: u64,
    pub bytes: u64,
    pub fehler: u64,
}

/// Eine Aktion im Journal.
#[derive(Debug, Clone)]
pub struct AktionEintrag {
    pub id: i64,
    pub lauf_id: i64,
    pub nr: i64,
    pub art: String,
    pub quelle: Vec<u8>,
    pub ziel: Vec<u8>,
    pub datei_id: Option<i64>,
    pub groesse: u64,
    pub mtime_ns: Option<i64>,
    pub hash: Option<String>,
    pub zustand: String,
    pub fehler: Option<String>,
}

/// Bekannte Daten zu einer Datei aus einem früheren Durchlauf.
#[derive(Debug, Clone)]
pub struct DateiEintrag {
    pub id: i64,
    pub groesse: u64,
    pub mtime_ns: Option<i64>,
}

impl Datenbank {
    /// Öffnet (oder erzeugt) die Datenbank und bringt das Schema auf Stand.
    pub fn oeffnen(pfad: &Path) -> rusqlite::Result<Self> {
        if let Some(ordner) = pfad.parent() {
            let _ = std::fs::create_dir_all(ordner);
        }
        let v = Connection::open(pfad)?;
        v.busy_timeout(std::time::Duration::from_secs(5))?;
        v.pragma_update(None, "journal_mode", "WAL")?;
        v.pragma_update(None, "synchronous", "NORMAL")?;
        v.pragma_update(None, "foreign_keys", "ON")?;
        let db = Datenbank { verbindung: v };
        db.schema()?;
        Ok(db)
    }

    fn schema(&self) -> rusqlite::Result<()> {
        let version: i32 = self.verbindung.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if version >= SCHEMA_VERSION {
            return Ok(());
        }
        if version < 1 {
            self.schema_v1()?;
        }
        if version < 2 {
            self.schema_v2()?;
        }
        if version < 3 {
            self.verbindung.execute_batch(
                "BEGIN;
                CREATE TABLE IF NOT EXISTS einstellungen (
                    schluessel TEXT PRIMARY KEY,
                    wert       TEXT NOT NULL
                );
                PRAGMA user_version = 3;
                COMMIT;",
            )?;
        }
        if version < 4 {
            // KI-Ergebnisse [F26]. Schlüssel: Name, Größe, Änderungszeit –
            // bleibt beim Verschieben gültig, ohne den Pfad nachzuführen.
            self.verbindung.execute_batch(
                "BEGIN;
                CREATE TABLE IF NOT EXISTS ki_ergebnisse (
                    name       BLOB    NOT NULL,
                    groesse    INTEGER NOT NULL,
                    mtime_ns   INTEGER NOT NULL,
                    thema      TEXT    NOT NULL,
                    sicherheit REAL    NOT NULL,
                    stufe      INTEGER NOT NULL,
                    modell     TEXT    NOT NULL,
                    grund      TEXT    NOT NULL,
                    zeit       INTEGER NOT NULL,
                    PRIMARY KEY (name, groesse, mtime_ns)
                );
                PRAGMA user_version = 4;
                COMMIT;",
            )?;
        }
        if version < 5 {
            // Vom Nutzer zugeordnete Beispielbilder (Bildmerkmale) [F34]
            self.verbindung.execute_batch(
                "BEGIN;
                CREATE TABLE IF NOT EXISTS ki_beispiele (
                    id      INTEGER PRIMARY KEY,
                    merkmal BLOB    NOT NULL,
                    thema   TEXT    NOT NULL,
                    zeit    INTEGER NOT NULL
                );
                PRAGMA user_version = 5;
                COMMIT;",
            )?;
        }
        if version < 6 {
            // Bild-Fingerabdrücke für ähnliche Fotos und Serienbilder (0.8)
            self.verbindung.execute_batch(
                "BEGIN;
                CREATE TABLE IF NOT EXISTS bildmerkmale (
                    name     BLOB    NOT NULL,
                    groesse  INTEGER NOT NULL,
                    mtime_ns INTEGER NOT NULL,
                    dhash    INTEGER NOT NULL,
                    schaerfe REAL    NOT NULL,
                    breite   INTEGER NOT NULL,
                    hoehe    INTEGER NOT NULL,
                    PRIMARY KEY (name, groesse, mtime_ns)
                );
                PRAGMA user_version = 6;
                COMMIT;",
            )?;
        }
        if version < 7 {
            // Bildmerkmale der KI (für Vorschläge und Inhaltssuche, 0.9)
            self.verbindung.execute_batch(
                "BEGIN;
                CREATE TABLE IF NOT EXISTS ki_merkmale (
                    name       BLOB    NOT NULL,
                    groesse    INTEGER NOT NULL,
                    mtime_ns   INTEGER NOT NULL,
                    merkmal    BLOB    NOT NULL,
                    schaerfe   REAL    NOT NULL,
                    helligkeit REAL    NOT NULL,
                    streuung   REAL    NOT NULL,
                    PRIMARY KEY (name, groesse, mtime_ns)
                );
                PRAGMA user_version = 7;
                COMMIT;",
            )?;
        }
        Ok(())
    }

    // ------------------------------------------------- Pflege (0.8) --

    /// Kurze Prüfung der Datenbankdatei. `None` = in Ordnung.
    pub fn pruefen(&self) -> rusqlite::Result<Option<String>> {
        let t: String = self.verbindung.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
        Ok((t != "ok").then_some(t))
    }

    /// Vollständige Kopie in eine neue Datei (auch während des Betriebs sicher).
    pub fn sichern(&self, ziel: &Path) -> rusqlite::Result<()> {
        self.verbindung.backup(rusqlite::MAIN_DB, ziel, None)
    }

    /// Freien Platz zurückgeben und Abfragen optimieren.
    pub fn verkleinern(&self) -> rusqlite::Result<()> {
        self.verbindung.execute_batch("PRAGMA wal_checkpoint(TRUNCATE); VACUUM; PRAGMA optimize;")
    }

    // ------------------------------------------------ Bildmerkmale (0.8) --

    /// Gespeicherter Bild-Fingerabdruck: (dHash, Schärfe, Breite, Höhe).
    pub fn bildmerkmal(
        &self,
        name: &[u8],
        groesse: u64,
        mtime_ns: i64,
    ) -> rusqlite::Result<Option<(u64, f64, u32, u32)>> {
        self.verbindung
            .query_row(
                "SELECT dhash, schaerfe, breite, hoehe FROM bildmerkmale WHERE name = ?1 AND groesse = ?2 AND mtime_ns = ?3",
                params![name, groesse as i64, mtime_ns],
                |r| Ok((r.get::<_, i64>(0)? as u64, r.get(1)?, r.get::<_, i64>(2)? as u32, r.get::<_, i64>(3)? as u32)),
            )
            .optional()
    }

    pub fn bildmerkmal_speichern(
        &self,
        name: &[u8],
        groesse: u64,
        mtime_ns: i64,
        m: (u64, f64, u32, u32),
    ) -> rusqlite::Result<()> {
        self.verbindung.execute(
            "INSERT OR REPLACE INTO bildmerkmale (name, groesse, mtime_ns, dhash, schaerfe, breite, hoehe)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![name, groesse as i64, mtime_ns, m.0 as i64, m.1, m.2 as i64, m.3 as i64],
        )?;
        Ok(())
    }

    // ---------------------------------------------------- KI-Merkmale (0.9) --

    /// Gespeichertes Bildmerkmal: (Merkmal, [Schärfe, Helligkeit, Streuung]).
    pub fn ki_merkmal(
        &self,
        name: &[u8],
        groesse: u64,
        mtime_ns: i64,
    ) -> rusqlite::Result<Option<(Vec<f32>, [f32; 3])>> {
        self.verbindung
            .query_row(
                "SELECT merkmal, schaerfe, helligkeit, streuung FROM ki_merkmale
                 WHERE name = ?1 AND groesse = ?2 AND mtime_ns = ?3",
                params![name, groesse as i64, mtime_ns],
                |r| {
                    let b: Vec<u8> = r.get(0)?;
                    let m = b.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
                    Ok((m, [r.get::<_, f64>(1)? as f32, r.get::<_, f64>(2)? as f32, r.get::<_, f64>(3)? as f32]))
                },
            )
            .optional()
    }

    pub fn ki_merkmal_speichern(
        &self,
        name: &[u8],
        groesse: u64,
        mtime_ns: i64,
        merkmal: &[f32],
        werte: [f32; 3],
    ) -> rusqlite::Result<()> {
        let b: Vec<u8> = merkmal.iter().flat_map(|x| x.to_le_bytes()).collect();
        self.verbindung.execute(
            "INSERT OR REPLACE INTO ki_merkmale (name, groesse, mtime_ns, merkmal, schaerfe, helligkeit, streuung)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![name, groesse as i64, mtime_ns, b, werte[0], werte[1], werte[2]],
        )?;
        Ok(())
    }

    // --------------------------------------------------- KI-Ergebnisse --

    /// Gespeichertes KI-Ergebnis einer Datei [F26].
    pub fn ki_ergebnis(&self, name: &[u8], groesse: u64, mtime_ns: i64) -> rusqlite::Result<Option<KiEintrag>> {
        self.verbindung
            .query_row(
                "SELECT thema, sicherheit, stufe, modell, grund FROM ki_ergebnisse
                 WHERE name = ?1 AND groesse = ?2 AND mtime_ns = ?3",
                params![name, groesse as i64, mtime_ns],
                |r| {
                    Ok(KiEintrag {
                        thema: r.get(0)?,
                        sicherheit: r.get(1)?,
                        stufe: r.get(2)?,
                        modell: r.get(3)?,
                        grund: r.get(4)?,
                    })
                },
            )
            .optional()
    }

    pub fn ki_speichern(&self, name: &[u8], groesse: u64, mtime_ns: i64, e: &KiEintrag) -> rusqlite::Result<()> {
        self.verbindung.execute(
            "INSERT INTO ki_ergebnisse (name, groesse, mtime_ns, thema, sicherheit, stufe, modell, grund, zeit)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(name, groesse, mtime_ns) DO UPDATE SET thema = excluded.thema,
                 sicherheit = excluded.sicherheit, stufe = excluded.stufe, modell = excluded.modell,
                 grund = excluded.grund, zeit = excluded.zeit",
            params![name, groesse as i64, mtime_ns, e.thema, e.sicherheit, e.stufe, e.modell, e.grund, jetzt()],
        )?;
        Ok(())
    }

    /// Alle KI-Ergebnisse und gelernten Beispiele löschen.
    pub fn ki_vergessen(&self) -> rusqlite::Result<usize> {
        let n = self.verbindung.execute("DELETE FROM ki_ergebnisse", [])?;
        self.verbindung.execute("DELETE FROM ki_beispiele", [])?;
        Ok(n)
    }

    /// Beispielbild merken (Bildmerkmal als f32, Little Endian) [F34].
    pub fn ki_beispiel_speichern(&self, merkmal: &[f32], thema: &str) -> rusqlite::Result<()> {
        let b: Vec<u8> = merkmal.iter().flat_map(|x| x.to_le_bytes()).collect();
        self.verbindung.execute(
            "INSERT INTO ki_beispiele (merkmal, thema, zeit) VALUES (?1, ?2, ?3)",
            params![b, thema, jetzt()],
        )?;
        Ok(())
    }

    /// Alle gemerkten Beispiele: (Bildmerkmal, Thema).
    pub fn ki_beispiele(&self) -> rusqlite::Result<Vec<(Vec<f32>, String)>> {
        let mut st = self.verbindung.prepare("SELECT merkmal, thema FROM ki_beispiele ORDER BY id")?;
        let zeilen = st.query_map([], |r| {
            let b: Vec<u8> = r.get(0)?;
            let m = b.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
            Ok((m, r.get::<_, String>(1)?))
        })?;
        zeilen.collect()
    }

    // ---------------------------------------------------- Einstellungen --

    pub fn einstellung(&self, schluessel: &str) -> rusqlite::Result<Option<String>> {
        self.verbindung
            .query_row("SELECT wert FROM einstellungen WHERE schluessel = ?1", [schluessel], |r| r.get(0))
            .optional()
    }

    pub fn einstellung_setzen(&self, schluessel: &str, wert: Option<&str>) -> rusqlite::Result<()> {
        match wert {
            Some(w) => self.verbindung.execute(
                "INSERT INTO einstellungen (schluessel, wert) VALUES (?1, ?2)
                 ON CONFLICT(schluessel) DO UPDATE SET wert = excluded.wert",
                params![schluessel, w],
            )?,
            None => self.verbindung.execute("DELETE FROM einstellungen WHERE schluessel = ?1", [schluessel])?,
        };
        Ok(())
    }

    /// Alles aus dem WAL in die Hauptdatei schreiben (vor dem Kopieren).
    pub fn zusammenfuehren(&self) -> rusqlite::Result<()> {
        self.verbindung.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
    }

    /// Datenbank-id eines Laufwerks über seine Kennung.
    pub fn laufwerk_id(&self, kennung: &str) -> rusqlite::Result<Option<i64>> {
        self.verbindung.query_row("SELECT id FROM laufwerke WHERE kennung = ?1", [kennung], |r| r.get(0)).optional()
    }

    /// Version 2 (M3): Läufe und Aktions-Journal [S3, S8].
    fn schema_v2(&self) -> rusqlite::Result<()> {
        self.verbindung.execute_batch(
            "BEGIN;
            CREATE TABLE IF NOT EXISTS laeufe (
                id     INTEGER PRIMARY KEY,
                art    TEXT NOT NULL,      -- quarantaene | rueckgaengig | sortieren
                start  INTEGER NOT NULL,
                ende   INTEGER,
                status TEXT NOT NULL,      -- laeuft | fertig | mit_fehlern | abgebrochen
                                           -- | rueckgaengig_gemacht | geleert
                bezug  INTEGER             -- bei rueckgaengig: der zurückgedrehte Lauf
            );
            CREATE TABLE IF NOT EXISTS aktionen (
                id       INTEGER PRIMARY KEY,
                lauf_id  INTEGER NOT NULL REFERENCES laeufe(id),
                nr       INTEGER NOT NULL,
                art      TEXT NOT NULL,    -- umbenennen | kopieren
                quelle   BLOB NOT NULL,    -- absoluter Pfad
                ziel     BLOB NOT NULL,    -- absoluter Pfad
                datei_id INTEGER,          -- dateien.id, falls bekannt
                groesse  INTEGER NOT NULL,
                mtime_ns INTEGER,
                hash     TEXT,
                zustand  TEXT NOT NULL,    -- geplant | reserviert | kopiert | abgeschlossen
                                           -- | zurueckgerollt | fehler | uebersprungen
                fehler   TEXT
            );
            CREATE INDEX IF NOT EXISTS i_aktionen_lauf ON aktionen (lauf_id);
            CREATE INDEX IF NOT EXISTS i_aktionen_zustand ON aktionen (zustand);
            PRAGMA user_version = 2;
            COMMIT;",
        )
    }

    fn schema_v1(&self) -> rusqlite::Result<()> {
        self.verbindung.execute_batch(
            "BEGIN;
            CREATE TABLE IF NOT EXISTS laufwerke (
                id              INTEGER PRIMARY KEY,
                kennung         TEXT NOT NULL UNIQUE,
                wurzel          BLOB NOT NULL,
                dateisystem     TEXT NOT NULL,
                bezeichnung     TEXT NOT NULL,
                zuletzt_gesehen INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS scans (
                id      INTEGER PRIMARY KEY,
                start   INTEGER NOT NULL,
                ende    INTEGER,
                status  TEXT NOT NULL,          -- laeuft | fertig | abgebrochen
                quellen TEXT NOT NULL           -- eine Quelle je Zeile
            );
            CREATE TABLE IF NOT EXISTS dateien (
                id              INTEGER PRIMARY KEY,
                laufwerk_id     INTEGER NOT NULL REFERENCES laufwerke(id),
                pfad            BLOB NOT NULL,  -- relativ zur Laufwerkswurzel
                groesse         INTEGER NOT NULL,
                mtime_ns        INTEGER,
                teilhash        TEXT,
                vollhash        TEXT,
                hash_verfahren  TEXT,
                zuletzt_gesehen INTEGER NOT NULL,  -- scans.id
                UNIQUE (laufwerk_id, pfad)
            );
            CREATE INDEX IF NOT EXISTS i_dateien_scan_groesse ON dateien (zuletzt_gesehen, groesse);
            CREATE INDEX IF NOT EXISTS i_dateien_scan_voll ON dateien (zuletzt_gesehen, vollhash);
            PRAGMA user_version = 1;
            COMMIT;",
        )
    }

    // ------------------------------------------------------------ Scans --

    pub fn scan_beginnen(&self, quellen: &[String]) -> rusqlite::Result<i64> {
        self.verbindung.execute(
            "INSERT INTO scans (start, status, quellen) VALUES (?1, 'laeuft', ?2)",
            params![jetzt(), quellen.join("\n")],
        )?;
        Ok(self.verbindung.last_insert_rowid())
    }

    pub fn scan_beenden(&self, id: i64, status: &str) -> rusqlite::Result<()> {
        self.verbindung
            .execute("UPDATE scans SET ende = ?1, status = ?2 WHERE id = ?3", params![jetzt(), status, id])?;
        Ok(())
    }

    /// Letzter Durchlauf (für "Fortsetzen" und vorbelegte Quellen).
    pub fn letzter_scan(&self) -> rusqlite::Result<Option<ScanEintrag>> {
        self.verbindung
            .query_row("SELECT id, start, status, quellen FROM scans ORDER BY id DESC LIMIT 1", [], |r| {
                let q: String = r.get(3)?;
                Ok(ScanEintrag {
                    id: r.get(0)?,
                    start: r.get(1)?,
                    status: r.get(2)?,
                    quellen: q.lines().map(str::to_string).filter(|s| !s.is_empty()).collect(),
                })
            })
            .optional()
    }

    // -------------------------------------------------------- Laufwerke --

    /// Laufwerk anlegen oder aktualisieren; liefert die id.
    pub fn laufwerk_merken(
        &self,
        kennung: &str,
        wurzel: &[u8],
        dateisystem: &str,
        bezeichnung: &str,
        scan: i64,
    ) -> rusqlite::Result<i64> {
        self.verbindung.execute(
            "INSERT INTO laufwerke (kennung, wurzel, dateisystem, bezeichnung, zuletzt_gesehen)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(kennung) DO UPDATE SET wurzel = excluded.wurzel,
                 dateisystem = excluded.dateisystem, bezeichnung = excluded.bezeichnung,
                 zuletzt_gesehen = excluded.zuletzt_gesehen",
            params![kennung, wurzel, dateisystem, bezeichnung, scan],
        )?;
        self.verbindung.query_row("SELECT id FROM laufwerke WHERE kennung = ?1", [kennung], |r| r.get(0))
    }

    // ---------------------------------------------------------- Dateien --

    pub fn datei_suchen(&self, laufwerk: i64, pfad: &[u8]) -> rusqlite::Result<Option<DateiEintrag>> {
        let mut st = self
            .verbindung
            .prepare_cached("SELECT id, groesse, mtime_ns FROM dateien WHERE laufwerk_id = ?1 AND pfad = ?2")?;
        st.query_row(params![laufwerk, pfad], |r| {
            Ok(DateiEintrag { id: r.get(0)?, groesse: r.get::<_, i64>(1)? as u64, mtime_ns: r.get(2)? })
        })
        .optional()
    }

    /// Datei unverändert: nur als "gesehen" markieren (Hashes bleiben erhalten).
    pub fn datei_gesehen(&self, id: i64, scan: i64) -> rusqlite::Result<()> {
        self.verbindung
            .prepare_cached("UPDATE dateien SET zuletzt_gesehen = ?1 WHERE id = ?2")?
            .execute(params![scan, id])?;
        Ok(())
    }

    /// Datei verändert: neue Werte, Hashes verwerfen.
    pub fn datei_geaendert(&self, id: i64, groesse: u64, mtime_ns: Option<i64>, scan: i64) -> rusqlite::Result<()> {
        self.verbindung
            .prepare_cached(
                "UPDATE dateien SET groesse = ?1, mtime_ns = ?2, teilhash = NULL, vollhash = NULL,
                 hash_verfahren = NULL, zuletzt_gesehen = ?3 WHERE id = ?4",
            )?
            .execute(params![groesse as i64, mtime_ns, scan, id])?;
        Ok(())
    }

    pub fn datei_neu(
        &self,
        laufwerk: i64,
        pfad: &[u8],
        groesse: u64,
        mtime_ns: Option<i64>,
        scan: i64,
    ) -> rusqlite::Result<()> {
        self.verbindung
            .prepare_cached(
                "INSERT INTO dateien (laufwerk_id, pfad, groesse, mtime_ns, zuletzt_gesehen)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
            )?
            .execute(params![laufwerk, pfad, groesse as i64, mtime_ns, scan])?;
        Ok(())
    }

    pub fn teilhash_setzen(&self, id: i64, h: &str) -> rusqlite::Result<()> {
        self.verbindung
            .prepare_cached("UPDATE dateien SET teilhash = ?1, hash_verfahren = 'blake3' WHERE id = ?2")?
            .execute(params![h, id])?;
        Ok(())
    }

    pub fn vollhash_setzen(&self, id: i64, h: &str) -> rusqlite::Result<()> {
        self.verbindung
            .prepare_cached("UPDATE dateien SET vollhash = ?1, hash_verfahren = 'blake3' WHERE id = ?2")?
            .execute(params![h, id])?;
        Ok(())
    }

    /// Tiefenprüfung [F5]: alle Hashes der in diesem Durchlauf gesehenen
    /// Dateien verwerfen, damit alles neu gelesen wird.
    pub fn hashes_verwerfen(&self, scan: i64) -> rusqlite::Result<()> {
        self.verbindung.execute(
            "UPDATE dateien SET teilhash = NULL, vollhash = NULL, hash_verfahren = NULL WHERE zuletzt_gesehen = ?1",
            [scan],
        )?;
        Ok(())
    }

    /// Einträge unter einem Quellordner entfernen, die in diesem Durchlauf
    /// nicht mehr gesehen wurden (gelöschte/verschobene Dateien).
    pub fn verschwundene_entfernen(
        &self,
        laufwerk: i64,
        praefix: &[u8],
        trenner: &[u8],
        scan: i64,
    ) -> rusqlite::Result<usize> {
        if praefix.is_empty() {
            return self.verbindung.execute(
                "DELETE FROM dateien WHERE laufwerk_id = ?1 AND zuletzt_gesehen < ?2",
                params![laufwerk, scan],
            );
        }
        let mut mit_trenner = praefix.to_vec();
        mit_trenner.extend_from_slice(trenner);
        self.verbindung.execute(
            "DELETE FROM dateien WHERE laufwerk_id = ?1 AND zuletzt_gesehen < ?2
             AND (pfad = ?3 OR substr(pfad, 1, ?4) = ?5)",
            params![laufwerk, scan, praefix, mit_trenner.len() as i64, mit_trenner],
        )
    }

    /// Laufwerk-id und Wurzel einer Datei.
    pub fn datei_laufwerk(&self, datei_id: i64) -> rusqlite::Result<Option<(i64, Vec<u8>)>> {
        self.verbindung
            .query_row(
                "SELECT l.id, l.wurzel FROM dateien d JOIN laufwerke l ON l.id = d.laufwerk_id WHERE d.id = ?1",
                [datei_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
    }

    /// Datei wurde auf demselben Laufwerk verschoben: Pfad anpassen,
    /// Hashes bleiben erhalten (Architektur 6.2).
    pub fn datei_umbenannt(&self, datei_id: i64, neuer_rel: &[u8]) -> rusqlite::Result<()> {
        // Falls am Ziel schon ein (veralteter) Eintrag existiert, diesen entfernen.
        self.verbindung.execute(
            "DELETE FROM dateien WHERE id <> ?1 AND pfad = ?2
             AND laufwerk_id = (SELECT laufwerk_id FROM dateien WHERE id = ?1)",
            params![datei_id, neuer_rel],
        )?;
        self.verbindung.execute("UPDATE dateien SET pfad = ?1 WHERE id = ?2", params![neuer_rel, datei_id])?;
        Ok(())
    }

    pub fn datei_entfernen(&self, datei_id: i64) -> rusqlite::Result<()> {
        self.verbindung.execute("DELETE FROM dateien WHERE id = ?1", [datei_id])?;
        Ok(())
    }

    // ------------------------------------------------- Läufe und Journal --

    pub fn lauf_beginnen(&self, art: &str, bezug: Option<i64>) -> rusqlite::Result<i64> {
        self.verbindung.execute(
            "INSERT INTO laeufe (art, start, status, bezug) VALUES (?1, ?2, 'laeuft', ?3)",
            params![art, jetzt(), bezug],
        )?;
        Ok(self.verbindung.last_insert_rowid())
    }

    pub fn lauf_status(&self, id: i64, status: &str) -> rusqlite::Result<()> {
        self.verbindung
            .execute("UPDATE laeufe SET status = ?1, ende = ?2 WHERE id = ?3", params![status, jetzt(), id])?;
        Ok(())
    }

    pub fn laeufe(&self) -> rusqlite::Result<Vec<LaufEintrag>> {
        let mut st = self.verbindung.prepare(
            "SELECT l.id, l.art, l.start, l.status, l.bezug,
                    (SELECT COUNT(*) FROM aktionen a WHERE a.lauf_id = l.id AND a.zustand = 'abgeschlossen'),
                    (SELECT COALESCE(SUM(groesse), 0) FROM aktionen a WHERE a.lauf_id = l.id AND a.zustand = 'abgeschlossen'),
                    (SELECT COUNT(*) FROM aktionen a WHERE a.lauf_id = l.id AND a.zustand = 'fehler')
             FROM laeufe l ORDER BY l.id DESC",
        )?;
        let v = st
            .query_map([], |r| {
                Ok(LaufEintrag {
                    id: r.get(0)?,
                    art: r.get(1)?,
                    start: r.get(2)?,
                    status: r.get(3)?,
                    bezug: r.get(4)?,
                    anzahl: r.get::<_, i64>(5)? as u64,
                    bytes: r.get::<_, i64>(6)? as u64,
                    fehler: r.get::<_, i64>(7)? as u64,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(v)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn aktion_anlegen(
        &self,
        lauf: i64,
        nr: i64,
        art: &str,
        quelle: &[u8],
        ziel: &[u8],
        datei_id: Option<i64>,
        groesse: u64,
        mtime_ns: Option<i64>,
        hash: Option<&str>,
    ) -> rusqlite::Result<i64> {
        self.verbindung
            .prepare_cached(
                "INSERT INTO aktionen (lauf_id, nr, art, quelle, ziel, datei_id, groesse, mtime_ns, hash, zustand)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'geplant')",
            )?
            .execute(params![lauf, nr, art, quelle, ziel, datei_id, groesse as i64, mtime_ns, hash])?;
        Ok(self.verbindung.last_insert_rowid())
    }

    /// Zustand einer Aktion setzen (sofort festgeschrieben, außer in einer
    /// offenen Transaktion).
    pub fn aktion_zustand(
        &self,
        id: i64,
        zustand: &str,
        ziel: Option<&[u8]>,
        fehler: Option<&str>,
    ) -> rusqlite::Result<()> {
        self.verbindung
            .prepare_cached("UPDATE aktionen SET zustand = ?1, ziel = COALESCE(?2, ziel), fehler = ?3 WHERE id = ?4")?
            .execute(params![zustand, ziel, fehler, id])?;
        Ok(())
    }

    fn aktionen_abfrage(&self, bedingung: &str, p: impl rusqlite::Params) -> rusqlite::Result<Vec<AktionEintrag>> {
        let sql = format!(
            "SELECT id, lauf_id, nr, art, quelle, ziel, datei_id, groesse, mtime_ns, hash, zustand, fehler
             FROM aktionen WHERE {bedingung} ORDER BY lauf_id, nr"
        );
        let mut st = self.verbindung.prepare(&sql)?;
        let v = st
            .query_map(p, |r| {
                Ok(AktionEintrag {
                    id: r.get(0)?,
                    lauf_id: r.get(1)?,
                    nr: r.get(2)?,
                    art: r.get(3)?,
                    quelle: r.get(4)?,
                    ziel: r.get(5)?,
                    datei_id: r.get(6)?,
                    groesse: r.get::<_, i64>(7)? as u64,
                    mtime_ns: r.get(8)?,
                    hash: r.get(9)?,
                    zustand: r.get(10)?,
                    fehler: r.get(11)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(v)
    }

    pub fn aktionen_von(&self, lauf: i64) -> rusqlite::Result<Vec<AktionEintrag>> {
        self.aktionen_abfrage("lauf_id = ?1", [lauf])
    }

    /// Aktionen, die bei einem Absturz mitten in der Ausführung waren.
    pub fn offene_aktionen(&self) -> rusqlite::Result<Vec<AktionEintrag>> {
        self.aktionen_abfrage("zustand IN ('reserviert', 'kopiert')", [])
    }

    /// Abgebrochene Läufe mit noch offenen (geplanten) Aktionen [S9]:
    /// (Lauf, Anzahl offener Aktionen)
    pub fn offene_laeufe(&self) -> rusqlite::Result<Vec<(LaufEintrag, u64)>> {
        let offen: Vec<(i64, i64)> = {
            let mut st = self.verbindung.prepare(
                "SELECT l.id, COUNT(a.id) FROM laeufe l JOIN aktionen a ON a.lauf_id = l.id
                 WHERE l.status = 'abgebrochen' AND a.zustand = 'geplant' GROUP BY l.id ORDER BY l.id DESC",
            )?;
            let v = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
            v
        };
        let alle = self.laeufe()?;
        Ok(offen
            .into_iter()
            .filter_map(|(id, n)| alle.iter().find(|l| l.id == id).map(|l| (l.clone(), n as u64)))
            .collect())
    }

    /// Läufe, die beim Absturz noch liefen.
    pub fn laufende_laeufe(&self) -> rusqlite::Result<Vec<i64>> {
        let mut st = self.verbindung.prepare("SELECT id FROM laeufe WHERE status = 'laeuft'")?;
        let v = st.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<Vec<i64>>>()?;
        Ok(v)
    }

    pub fn anfangen(&self) -> rusqlite::Result<()> {
        self.verbindung.execute_batch("BEGIN")
    }

    pub fn festschreiben(&self) -> rusqlite::Result<()> {
        self.verbindung.execute_batch("COMMIT")
    }
}

/// Sekunden seit 1970.
pub fn jetzt() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

// ------------------------------------------------------- Sicherungen --

/// Wie viele automatische Sicherungen aufgehoben werden.
pub const SICHERUNGEN_BEHALTEN: usize = 3;

/// Ordner der Sicherungen (neben der Datenbank).
pub fn sicherungen_ordner(db: &Path) -> PathBuf {
    db.parent().unwrap_or(Path::new(".")).join("sicherung")
}

/// Vorhandene Sicherungen, neueste zuerst: (Datei, Zeit, Größe).
pub fn sicherungen(db: &Path) -> Vec<(PathBuf, std::time::SystemTime, u64)> {
    let mut v: Vec<_> = std::fs::read_dir(sicherungen_ordner(db))
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.file_name().to_string_lossy().ends_with(".db"))
                .filter_map(|e| {
                    let m = e.metadata().ok()?;
                    Some((e.path(), m.modified().ok()?, m.len()))
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort_by_key(|e| std::cmp::Reverse(e.1));
    v
}

/// Legt eine Sicherung an, wenn die letzte älter als einen Tag ist, und
/// entfernt alte. Liefert die neue Sicherung (oder None, wenn keine nötig).
pub fn sicherung_falls_noetig(db: &Path) -> rusqlite::Result<Option<PathBuf>> {
    if !db.exists() {
        return Ok(None);
    }
    let alt = sicherungen(db);
    let tag = std::time::Duration::from_secs(24 * 3600);
    if alt.first().is_some_and(|(_, t, _)| t.elapsed().map(|e| e < tag).unwrap_or(true)) {
        return Ok(None);
    }
    let ordner = sicherungen_ordner(db);
    let _ = std::fs::create_dir_all(&ordner);
    let ziel = ordner.join(format!("dateisortierer-{}.db", jetzt()));
    Datenbank::oeffnen(db)?.sichern(&ziel)?;
    for (p, _, _) in sicherungen(db).into_iter().skip(SICHERUNGEN_BEHALTEN) {
        let _ = std::fs::remove_file(p);
    }
    Ok(Some(ziel))
}

/// Sicherung zurückholen. Die aktuelle Datenbank wird vorher als
/// "...-vor-wiederherstellung.db" im Sicherungsordner abgelegt.
/// Darf nur aufgerufen werden, wenn keine Verbindung offen ist.
pub fn sicherung_zurueckholen(db: &Path, sicherung: &Path) -> std::io::Result<()> {
    let ordner = sicherungen_ordner(db);
    std::fs::create_dir_all(&ordner)?;
    if db.exists() {
        // beschädigte Datei evtl. nicht lesbar -> einfach kopieren
        let _ = std::fs::copy(db, ordner.join(format!("vor-wiederherstellung-{}.db.alt", jetzt())));
    }
    for endung in ["-wal", "-shm"] {
        let mut p = db.as_os_str().to_owned();
        p.push(endung);
        let _ = std::fs::remove_file(PathBuf::from(p));
    }
    std::fs::copy(sicherung, db)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pruefen_sichern_zurueckholen() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("db.sqlite");
        let db = Datenbank::oeffnen(&p).unwrap();
        db.einstellung_setzen("x", Some("1")).unwrap();
        assert_eq!(db.pruefen().unwrap(), None);
        drop(db);
        let s = sicherung_falls_noetig(&p).unwrap().unwrap();
        assert!(s.exists());
        assert!(sicherung_falls_noetig(&p).unwrap().is_none(), "höchstens eine pro Tag");
        let db = Datenbank::oeffnen(&p).unwrap();
        db.einstellung_setzen("x", Some("2")).unwrap();
        db.verkleinern().unwrap();
        drop(db);
        sicherung_zurueckholen(&p, &s).unwrap();
        let db = Datenbank::oeffnen(&p).unwrap();
        assert_eq!(db.einstellung("x").unwrap().as_deref(), Some("1"));
    }

    #[test]
    fn schema_und_grundfunktionen() {
        let t = tempfile::tempdir().unwrap();
        let db = Datenbank::oeffnen(&t.path().join("x.db")).unwrap();
        let s = db.scan_beginnen(&["/a".into()]).unwrap();
        let l = db.laufwerk_merken("uuid:1", b"/", "ext4", "", s).unwrap();
        assert_eq!(db.laufwerk_merken("uuid:1", b"/neu", "ext4", "", s).unwrap(), l);
        db.datei_neu(l, b"a/b.txt", 10, Some(5), s).unwrap();
        let e = db.datei_suchen(l, b"a/b.txt").unwrap().unwrap();
        assert_eq!(e.groesse, 10);
        db.scan_beenden(s, "fertig").unwrap();
        assert_eq!(db.letzter_scan().unwrap().unwrap().status, "fertig");
        // erneut öffnen: Schema bleibt
        drop(db);
        let db = Datenbank::oeffnen(&t.path().join("x.db")).unwrap();
        assert!(db.datei_suchen(l, b"a/b.txt").unwrap().is_some());
    }

    #[test]
    fn verschwundene_nur_unter_praefix() {
        let t = tempfile::tempdir().unwrap();
        let db = Datenbank::oeffnen(&t.path().join("x.db")).unwrap();
        let s1 = db.scan_beginnen(&[]).unwrap();
        let l = db.laufwerk_merken("k", b"/", "ext4", "", s1).unwrap();
        db.datei_neu(l, b"Fotos/a.jpg", 1, None, s1).unwrap();
        db.datei_neu(l, b"FotosAlt/b.jpg", 1, None, s1).unwrap();
        db.datei_neu(l, b"Musik/c.mp3", 1, None, s1).unwrap();
        let s2 = db.scan_beginnen(&[]).unwrap();
        let n = db.verschwundene_entfernen(l, b"Fotos", b"/", s2).unwrap();
        assert_eq!(n, 1, "nur Fotos/a.jpg, nicht FotosAlt/ oder Musik/");
    }
}
