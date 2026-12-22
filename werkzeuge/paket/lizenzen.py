#!/usr/bin/env python3
"""LIZENZEN.txt für das Programmpaket erzeugen.

Liest mit `cargo metadata` alle Bausteine, die in das Programm
(`dateisortierer`) eingebaut werden, und schreibt Name, Version,
Lizenz und Quelle. Dazu kommen Daten (GeoNames) und die KI-Modelle.
Aufruf: python3 lizenzen.py ZIELDATEI
"""
import json
import subprocess
import sys

KOPF = """Dateisortierer – Lizenzen der verwendeten Bausteine
===================================================

Der Dateisortierer selbst steht unter der MIT-Lizenz.

Er enthält die folgenden Programmbibliotheken (Rust-Crates). Die
vollständigen Lizenztexte stehen jeweils in der genannten Quelle;
die gängigen Texte (MIT, Apache-2.0, BSD) finden sich unter
https://spdx.org/licenses/ .

Eingebaute Daten
----------------
Ortsnamen (Reisen und Ereignisse): GeoNames, https://www.geonames.org
Lizenz: Creative Commons Namensnennung 4.0 (CC BY 4.0).

KI-Modelle (separater Ordner "modelle", eigene LIZENZEN.txt dort)
-----------------------------------------------------------------
- SigLIP 2 (google/siglip2-base-patch16-224): Apache-2.0
- ocrs Texterkennung (robertknight/ocrs-models): MIT / Apache-2.0
- Sprachmodelle legt der Nutzer selbst ab; es gilt deren Lizenz.

Eingebaute C++-Bibliothek
-------------------------
llama.cpp und ggml (https://github.com/ggml-org/llama.cpp): MIT

HEIC (iPhone-Fotos)
-------------------
Gelesen mit dem Baustein "heifer" (MIT / Apache-2.0). Das zugrunde
liegende Verfahren HEVC ist patentbehaftet; vor einer gewerblichen
Weitergabe des Programms sollte das geprüft werden.

Programmbibliotheken
--------------------
"""


def main():
    ziel = sys.argv[1]
    meta = json.loads(
        subprocess.check_output(["cargo", "metadata", "--format-version", "1", "--locked"])
    )
    pakete = {p["id"]: p for p in meta["packages"]}
    knoten = {n["id"]: n for n in meta["resolve"]["nodes"]}
    start = next(p["id"] for p in meta["packages"] if p["name"] == "app")
    gesehen, offen = set(), [start]
    while offen:
        i = offen.pop()
        if i in gesehen:
            continue
        gesehen.add(i)
        for d in knoten[i]["deps"]:
            # nur normale Abhängigkeiten (keine Test- oder Bauwerkzeuge)
            if any(k["kind"] is None for k in d["dep_kinds"]):
                offen.append(d["pkg"])
    eigene = {p["id"] for p in meta["packages"] if p["source"] is None}
    zeilen = []
    for i in gesehen - eigene:
        p = pakete[i]
        quelle = p.get("repository") or p.get("homepage") or f"https://crates.io/crates/{p['name']}"
        lizenz = p.get("license") or ("siehe " + p["license_file"] if p.get("license_file") else "siehe Quelle")
        zeilen.append(f"{p['name']} {p['version']}\n    Lizenz: {lizenz}\n    Quelle: {quelle}\n")
    zeilen.sort(key=str.lower)
    with open(ziel, "w", encoding="utf-8", newline="\r\n") as f:
        f.write(KOPF)
        f.write("\n".join(zeilen))
    print(len(zeilen), "Bausteine in", ziel)


if __name__ == "__main__":
    main()
