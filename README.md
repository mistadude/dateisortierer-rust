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
| 0.7 | KI-Update: Bildmodell + Texterkennung statt Sprachmodell, Rückfrage mit Vorschaubildern, hell/dunkel | **zum Test** |
| M7 | Auslieferung Windows + Linux, Anleitung | offen |

## Herunterladen

Fertige Programme: Seite **Releases** (rechts auf der Startseite des
Repositorys). Hinweise zum Start: `LIESMICH.txt`.

## Projektdokumente

- [docs/ANFORDERUNGEN.txt](docs/ANFORDERUNGEN.txt) – Anforderungen (Version 1.4, freigegeben)
- [docs/MESSUNGEN.txt](docs/MESSUNGEN.txt) – Leistungsmessungen
- [docs/ARCHITEKTUR.txt](docs/ARCHITEKTUR.txt) – Architektur
- [docs/KI_MODELLANALYSE.txt](docs/KI_MODELLANALYSE.txt) – Auswahl der KI-Modelle
- [docs/SAMMELLISTE.txt](docs/SAMMELLISTE.txt) – kleine Verbesserungen für die nächsten Meilensteine

## Aufbau des Codes

```
crates/kern        Fachlogik ohne Oberfläche (Scannen, Hashen, Duplikate, Berichte)
crates/plattform   Windows/Linux-Besonderheiten (Laufwerkserkennung, Pfade)
crates/datenbank   SQLite-Datenbank (fest eingebaut)
crates/ki          KI-Themen: Regeln, Bildmodell (SigLIP 2, Candle), Texterkennung (ocrs), Rückfrage
crates/app         Programmstart und grafische Oberfläche (egui)
werkzeuge/testdaten  Erzeugt Testordner mit Duplikaten, Umlauten usw.
werkzeuge/messung    Leistungsmessung mit vielen Dateien
werkzeuge/ki         Modelle laden (modelle_holen.py) und KI-Testdateien erzeugen (GitHub-Bau)
```

Bauen und testen (nur für Entwickler): `cargo test --workspace`,
`cargo run -p app`. GitHub baut bei jedem Hochladen automatisch
(siehe `.github/workflows/bauen.yml`).
