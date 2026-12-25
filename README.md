# Dateisortierer

Lokales Programm für Windows und Linux, das Dateien auf internen und
USB-Festplatten erfasst, Duplikate zuverlässig erkennt und Dateien sortiert –
ohne dass Daten verloren gehen. Optional mit lokaler KI zur Themen-Sortierung.

## Stand

| Meilenstein | Inhalt | Status |
|---|---|---|
| M1 | Oberfläche + Scannen + Duplikatbericht (nur lesen) | erledigt (Linux getestet) |
| M2 | Datenbank, Fortsetzen, erneuter Scan nur geänderter Dateien | erledigt |
| M3 | Plan, Journal, Quarantäne, sicheres Verschieben | erledigt |
| M4 | Sortieren nach Typ und Datum (inkl. EXIF), Quarantäne-Ort, Datenbank-Ort, Quarantäne-Journal | erledigt |
| M5 | Restpunkte: eigene Ausschlüsse, bevorzugte Ordner, Restzeit, getrennte Laufwerke, Pfadlängen, Messung | erledigt |
| M6 | KI-Themen: Screenshots, eigene Fotos, Rechnungen, Verträge (DE/EN) | erledigt |
| 0.7 | KI-Update: Bildmodell + Texterkennung statt Sprachmodell, Rückfrage mit Vorschaubildern, hell/dunkel | erledigt |
| 0.8 / M7 | Alltags-Themen + eigene Themen, Reisen/Ereignisse, Metadaten, ähnliche Fotos, Standort-Prüfung, Robustheit, Auslieferung (Lizenzen, Anleitung, Testmatrix) | erledigt |
| 0.9 | Neues Design, KI-Vorschläge mit Foto-Übersicht, HEIC, wählbares Sprachmodell | erledigt |
| 0.9.1 | System- und Programmordner beim Sortieren und bei der KI gesperrt, wieder alle Tests im Bau | **zum Test** |
| 1.0 | nach den Handtests (docs/TESTMATRIX.txt) | offen |

## Herunterladen

Fertige Programme: Seite **Releases** (rechts auf der Startseite des
Repositorys). Erster Start: `ANLEITUNG.txt`, Nachschlagen: `LIESMICH.txt`.

## Projektdokumente

- [docs/ANFORDERUNGEN.txt](docs/ANFORDERUNGEN.txt) – Anforderungen (Version 1.5, freigegeben)
- [docs/MESSUNGEN.txt](docs/MESSUNGEN.txt) – Leistungsmessungen
- [docs/ARCHITEKTUR.txt](docs/ARCHITEKTUR.txt) – Architektur
- [docs/KI_MODELLANALYSE.txt](docs/KI_MODELLANALYSE.txt) – Auswahl der KI-Modelle
- [docs/TESTMATRIX.txt](docs/TESTMATRIX.txt) – Checkliste für die Handtests vor 1.0
- [docs/SAMMELLISTE.txt](docs/SAMMELLISTE.txt) – kleine Verbesserungen für die nächsten Meilensteine

## Aufbau des Codes

```
crates/kern        Fachlogik ohne Oberfläche (Scannen, Hashen, Duplikate, Sortieren, Metadaten, ähnliche Fotos, Standort)
crates/plattform   Windows/Linux-Besonderheiten (Laufwerke, Pfade, Protokoll, Ruhezustand)
crates/datenbank   SQLite-Datenbank (fest eingebaut)
crates/ki          KI-Themen: Regeln, Bildmodell (SigLIP 2, Candle), Texterkennung (ocrs), Rückfrage, Reisen/Ereignisse, Ortsdatenbank
crates/app         Programmstart und grafische Oberfläche (egui, eine Datei je Ansicht, Tests mit egui_kittest)
werkzeuge/testdaten  Erzeugt Testordner mit Duplikaten, Umlauten usw. (nur für Entwickler, nicht im Paket)
werkzeuge/messung    Leistungsmessung mit vielen Dateien
werkzeuge/ki         Modelle laden (modelle_holen.py), Ortsdatenbank (orte_holen.py), KI-Testdateien (GitHub-Bau)
werkzeuge/paket      LIZENZEN.txt aus cargo metadata erzeugen
```

Bauen und testen (nur für Entwickler): `cargo test --workspace`,
`cargo run -p app`. GitHub baut bei jedem Hochladen automatisch
(siehe `.github/workflows/bauen.yml`).
