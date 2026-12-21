#!/usr/bin/env python3
"""Ortsdatenbank für die Reise-Erkennung erzeugen (läuft im GitHub-Bau).

Quelle: GeoNames (https://www.geonames.org), Lizenz CC BY 4.0.
- cities15000: alle Orte mit mindestens 15 000 Einwohnern
- alternateNamesV2: deutsche Ortsnamen (z. B. "Rom" statt "Rome")
- Ländernamen auf Deutsch über pycountry

Ausgabe: orte.tsv mit Zeilen "Breite<TAB>Länge<TAB>Name<TAB>Land".
Aufruf: python3 orte_holen.py ZIELDATEI
"""
import csv
import gettext
import io
import sys
import urllib.request
import zipfile

import pycountry

BASIS = "https://download.geonames.org/export/dump/"


def laden(name):
    print("lade", name, flush=True)
    with urllib.request.urlopen(BASIS + name, timeout=600) as r:
        return zipfile.ZipFile(io.BytesIO(r.read()))


def main():
    ziel = sys.argv[1]
    z = laden("cities15000.zip")
    orte = {}
    with z.open("cities15000.txt") as f:
        for zeile in io.TextIOWrapper(f, encoding="utf-8"):
            t = zeile.rstrip("\n").split("\t")
            orte[t[0]] = [float(t[4]), float(t[5]), t[1], t[8]]
    print(len(orte), "Orte")

    # deutsche Namen (bevorzugte zuerst, keine Kurz-/Umgangsnamen)
    de = {}
    z = laden("alternateNamesV2.zip")
    with z.open("alternateNamesV2.txt") as f:
        for zeile in io.TextIOWrapper(f, encoding="utf-8"):
            t = zeile.rstrip("\n").split("\t")
            if len(t) < 8 or t[2] != "de" or t[1] not in orte:
                continue
            if t[6] == "1" or t[7] == "1":  # isShortName, isColloquial
                continue
            if t[1] not in de or t[4] == "1":
                de[t[1]] = t[3]
    print(len(de), "deutsche Namen")

    try:
        uebers = gettext.translation("iso3166-1", pycountry.LOCALES_DIR, languages=["de"])
    except OSError:
        uebers = gettext.NullTranslations()
    laender = {}
    for land in pycountry.countries:
        name = getattr(land, "common_name", None) or land.name
        laender[land.alpha_2] = uebers.gettext(name)

    n = 0
    with open(ziel, "w", encoding="utf-8", newline="\n") as aus:
        for gid, (br, la, name, cc) in orte.items():
            name = de.get(gid, name).replace("\t", " ")
            land = laender.get(cc, cc)
            aus.write(f"{br:.3f}\t{la:.3f}\t{name}\t{land}\n")
            n += 1
    print(n, "Zeilen geschrieben nach", ziel)


if __name__ == "__main__":
    main()
