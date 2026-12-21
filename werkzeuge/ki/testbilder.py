#!/usr/bin/env python3
"""Erzeugt Testdateien für den KI-Test im GitHub-Bau.

Der Name jeder Datei beginnt mit dem erwarteten Thema:
screenshot_, foto_, rechnung_, vertrag_, unklar_

Aufruf: python3 testbilder.py <zielordner>
Benötigt: Pillow, reportlab; Fotos werden aus dem COCO-Datensatz geladen
(CC-BY 4.0), falls erreichbar.
"""
import os
import random
import subprocess
import sys

from PIL import Image, ImageDraw, ImageFilter, ImageFont

ZIEL = os.path.abspath(sys.argv[1])
os.makedirs(ZIEL, exist_ok=True)
random.seed(4)


def schrift(groesse, fett=False):
    for p in [
        f"/usr/share/fonts/truetype/dejavu/DejaVuSans{'-Bold' if fett else ''}.ttf",
        f"C:/Windows/Fonts/arial{'bd' if fett else ''}.ttf",
    ]:
        if os.path.exists(p):
            return ImageFont.truetype(p, groesse)
    return ImageFont.load_default(size=groesse)


def coco(nummer, name):
    url = f"http://images.cocodataset.org/val2017/{nummer:012d}.jpg"
    ziel = os.path.join(ZIEL, name)
    r = subprocess.run(["curl", "-L", "--fail", "-sS", "-o", ziel, url])
    if r.returncode != 0 and os.path.exists(ziel):
        os.remove(ziel)
    return r.returncode == 0


def seite(zeilen, titel, breite=1240, hoehe=1754):
    """Eine A4-Dokumentseite als Bild."""
    img = Image.new("RGB", (breite, hoehe), "white")
    d = ImageDraw.Draw(img)
    d.text((100, 100), titel, fill="black", font=schrift(56, True))
    y = 220
    for z in zeilen:
        if z.startswith("##"):
            d.text((100, y), z[2:].strip(), fill="black", font=schrift(30, True))
        elif z == "---":
            d.line((100, y + 15, breite - 100, y + 15), fill="black", width=2)
        else:
            d.text((100, y), z, fill="black", font=schrift(28))
        y += 50
    return img


def foto_von(img, winkel=4):
    """Wie mit dem Handy abfotografiert: Tisch, schräg, leicht unscharf."""
    hg = Image.new("RGB", (img.width + 400, img.height + 400), (120, 90, 60))
    gedreht = img.rotate(winkel, expand=True, fillcolor=(120, 90, 60))
    hg.paste(gedreht, (150, 150))
    hg = hg.filter(ImageFilter.GaussianBlur(1.2))
    hg.thumbnail((1600, 1600))
    return hg


RECHNUNG_DE = [
    "Elektro Müller GmbH · Hauptstraße 5 · 80331 München",
    "",
    "Herrn Max Mustermann, Lindenweg 3, 12345 Musterstadt",
    "",
    "Rechnungsnummer: RE-2024-0815",
    "Rechnungsdatum: 12.03.2024",
    "Kundennummer: 4711",
    "---",
    "##Pos.  Beschreibung                    Menge    Preis",
    "1      Steckdose montiert              3        45,00 EUR",
    "2      Arbeitszeit Elektriker          2 Std.   130,00 EUR",
    "---",
    "Nettobetrag                                     175,00 EUR",
    "MwSt. 19 %                                       33,25 EUR",
    "##Gesamtbetrag                                  208,25 EUR",
    "",
    "Zahlbar bis 26.03.2024 ohne Abzug.",
    "Bankverbindung: IBAN DE12 3456 7890 1234 5678 90",
    "USt-IdNr.: DE123456789",
]

INVOICE_EN = [
    "ACME Software Ltd · 10 King Street · London",
    "",
    "Bill to: Jane Doe, 22 Baker Street, London",
    "",
    "Invoice number: INV-10442",
    "Invoice date: 2024-05-02",
    "---",
    "##Item                          Qty     Amount",
    "Annual licence                  1       £ 240.00",
    "Support package                 1       £ 60.00",
    "---",
    "Subtotal                                £ 300.00",
    "VAT 20%                                 £ 60.00",
    "##Amount due                            £ 360.00",
    "",
    "Payment due within 14 days.",
]

VERTRAG_DE = [
    "zwischen Frau Erika Beispiel (Vermieterin)",
    "und Herrn Max Mustermann (Mieter)",
    "",
    "##§ 1 Mietsache",
    "Vermietet wird die Wohnung im 2. OG, Lindenweg 3, Musterstadt.",
    "##§ 2 Mietzeit",
    "Das Mietverhältnis beginnt am 01.04.2024 und läuft auf unbestimmte Zeit.",
    "##§ 3 Miete",
    "Die monatliche Miete beträgt 750,00 EUR zuzüglich Nebenkosten.",
    "##§ 4 Kündigung",
    "Die Kündigungsfrist richtet sich nach den gesetzlichen Vorschriften.",
    "",
    "",
    "Ort, Datum                           Unterschrift Vermieterin",
    "",
    "Ort, Datum                           Unterschrift Mieter",
]

AGREEMENT_EN = [
    "This Agreement is made on 1 June 2024 between",
    "ACME Ltd (hereinafter the \"Provider\") and",
    "Example GmbH (hereinafter the \"Client\").",
    "",
    "##1. Services",
    "The Provider shall deliver the services described in Annex A.",
    "##2. Term and Termination",
    "This Agreement remains in force for 12 months. Either party may",
    "terminate with three months' notice.",
    "##3. Governing Law",
    "This Agreement is governed by the laws of England and Wales.",
    "",
    "IN WITNESS WHEREOF the parties have signed this Agreement.",
    "",
    "Signature Provider                    Signature Client",
]


def screenshot_fenster():
    img = Image.new("RGB", (1920, 1080), (30, 60, 110))
    d = ImageDraw.Draw(img)
    # Taskleiste
    d.rectangle((0, 1032, 1920, 1080), fill=(32, 32, 32))
    for i in range(8):
        d.rectangle((60 + i * 56, 1040, 92 + i * 56, 1072), fill=(90 + i * 15, 120, 200))
    d.text((1780, 1046), "14:32", fill="white", font=schrift(20))
    # Fenster
    d.rectangle((160, 80, 1700, 960), fill="white", outline=(160, 160, 160))
    d.rectangle((160, 80, 1700, 120), fill=(235, 235, 235))
    d.text((180, 88), "Einstellungen – System", fill="black", font=schrift(20))
    for i, x in enumerate([1600, 1640, 1670]):
        d.text((x, 86), ["_", "□", "×"][i], fill="black", font=schrift(22))
    d.rectangle((160, 120, 460, 960), fill=(245, 245, 248))
    for i, t in enumerate(["System", "Bluetooth und Geräte", "Netzwerk und Internet", "Personalisierung",
                           "Apps", "Konten", "Zeit und Sprache", "Datenschutz", "Windows Update"]):
        d.text((190, 150 + i * 48), t, fill="black", font=schrift(22))
    d.text((500, 150), "Anzeige", fill="black", font=schrift(40, True))
    for i, t in enumerate(["Helligkeit", "Nachtmodus", "Skalierung 125 %", "Bildschirmauflösung 1920 × 1080",
                           "Ausrichtung Querformat", "Mehrere Bildschirme"]):
        y = 240 + i * 90
        d.rounded_rectangle((500, y, 1660, y + 70), 8, fill=(250, 250, 250), outline=(220, 220, 220))
        d.text((530, y + 20), t, fill="black", font=schrift(24))
        d.rounded_rectangle((1540, y + 20, 1620, y + 50), 15, fill=(0, 103, 192))
    img.save(os.path.join(ZIEL, "screenshot_einstellungen.png"))


def screenshot_chat():
    img = Image.new("RGB", (1080, 2340), (236, 229, 221))
    d = ImageDraw.Draw(img)
    d.rectangle((0, 0, 1080, 90), fill=(0, 0, 0))
    d.text((40, 25), "09:41", fill="white", font=schrift(36))
    d.rectangle((0, 90, 1080, 260), fill=(7, 94, 84))
    d.text((180, 140), "Anna", fill="white", font=schrift(48, True))
    y = 320
    for i, t in enumerate(["Hallo! Kommst du heute Abend?", "Ja klar, um 8?", "Perfekt, bis dann :)",
                           "Soll ich was mitbringen?", "Vielleicht Getränke", "Mach ich!"]):
        rechts = i % 2 == 1
        w = 40 + len(t) * 24
        x = 1040 - w if rechts else 40
        d.rounded_rectangle((x, y, x + w, y + 100), 20, fill=(220, 248, 198) if rechts else "white")
        d.text((x + 20, y + 28), t, fill="black", font=schrift(36))
        y += 150
    d.rectangle((0, 2200, 1080, 2340), fill=(240, 240, 240))
    d.rounded_rectangle((30, 2225, 900, 2310), 40, fill="white")
    d.text((70, 2248), "Nachricht", fill=(150, 150, 150), font=schrift(36))
    img.save(os.path.join(ZIEL, "screenshot_chat.png"))


def meme(grundbild):
    img = Image.open(grundbild).convert("RGB")
    d = ImageDraw.Draw(img)
    f = schrift(max(28, img.width // 14), True)
    for text, y in [("WENN DER CODE", 10), ("BEIM ERSTEN MAL LÄUFT", img.height - img.width // 12 - 20)]:
        w = d.textlength(text, font=f)
        x = (img.width - w) / 2
        for dx in (-3, 0, 3):
            for dy in (-3, 0, 3):
                d.text((x + dx, y + dy), text, fill="black", font=f)
        d.text((x, y), text, fill="white", font=f)
    img.save(os.path.join(ZIEL, "screenshot_meme.jpg"), quality=90)


def pdf(name, titel, zeilen):
    from reportlab.lib.pagesizes import A4
    from reportlab.pdfgen import canvas
    c = canvas.Canvas(os.path.join(ZIEL, name), pagesize=A4)
    y = 800
    c.setFont("Helvetica-Bold", 18)
    c.drawString(60, y, titel)
    y -= 40
    for z in zeilen:
        if z == "---":
            c.line(60, y + 6, 535, y + 6)
        else:
            c.setFont("Helvetica-Bold" if z.startswith("##") else "Helvetica", 11)
            c.drawString(60, y, z.lstrip("#").strip())
        y -= 18
    c.save()


def main():
    fotos = [(39769, "foto_katzen.jpg"), (285, "foto_baer.jpg"), (632, "foto_zimmer.jpg"),
             (1000, "foto_tennis_gruppe.jpg"), (1268, "foto_strand.jpg")]
    geladen = [n for nr, n in fotos if coco(nr, n)]
    print("Fotos geladen:", geladen)
    screenshot_fenster()
    screenshot_chat()
    if "foto_katzen.jpg" in geladen:
        meme(os.path.join(ZIEL, "foto_katzen.jpg"))
    foto_von(seite(RECHNUNG_DE, "RECHNUNG")).save(os.path.join(ZIEL, "rechnung_handyfoto.jpg"), quality=88)
    seite(INVOICE_EN, "INVOICE").save(os.path.join(ZIEL, "rechnung_invoice_scan.png"))
    seite(VERTRAG_DE, "MIETVERTRAG").save(os.path.join(ZIEL, "vertrag_mietvertrag_scan.png"))
    foto_von(seite(AGREEMENT_EN, "SERVICE AGREEMENT"), -3).save(os.path.join(ZIEL, "vertrag_agreement_foto.jpg"), quality=88)
    # Muster ohne Thema
    img = Image.new("RGB", (800, 800), "white")
    d = ImageDraw.Draw(img)
    for _ in range(60):
        x, y = random.randint(0, 760), random.randint(0, 760)
        d.ellipse((x, y, x + random.randint(20, 120), y + random.randint(20, 120)),
                  fill=tuple(random.randint(0, 255) for _ in range(3)))
    img.save(os.path.join(ZIEL, "unklar_muster.png"))
    # Dokumente
    pdf("rechnung_elektro.pdf", "RECHNUNG", RECHNUNG_DE)
    pdf("rechnung_invoice.pdf", "INVOICE", INVOICE_EN)
    pdf("vertrag_mietvertrag.pdf", "MIETVERTRAG", VERTRAG_DE)
    pdf("vertrag_agreement.pdf", "SERVICE AGREEMENT", AGREEMENT_EN)
    pdf("unklar_anleitung.pdf", "Bedienungsanleitung Kaffeemaschine",
        ["Vor dem ersten Gebrauch den Wassertank ausspülen.", "Bohnen einfüllen und Mahlgrad einstellen.",
         "Die Maschine regelmäßig entkalken.", "Bei Störungen den Kundendienst kontaktieren."])
    # eingescanntes PDF ohne Text (nur ein Bild je Seite) -> Texterkennung
    from reportlab.lib.pagesizes import A4
    from reportlab.pdfgen import canvas
    scan = os.path.join(ZIEL, "_scan_tmp.jpg")
    seite(VERTRAG_DE, "MIETVERTRAG").convert("L").save(scan, quality=85)
    c = canvas.Canvas(os.path.join(ZIEL, "vertrag_scan_ohne_text.pdf"), pagesize=A4)
    c.drawImage(scan, 0, 0, width=A4[0], height=A4[1])
    c.save()
    os.remove(scan)
    # gemischt: Rechnung zu einem Vertrag -> Sprachmodell entscheidet
    with open(os.path.join(ZIEL, "rechnung_wartungsvertrag.txt"), "w", encoding="utf-8") as f:
        f.write("Rechnung zum Wartungsvertrag Nr. 2023-17\nRechnungsnummer 5531\n"
                "Leistungszeitraum gemäß Vertrag: 01.01.2024 bis 31.03.2024 (Laufzeit 12 Monate, "
                "Kündigung durch Vertragspartner jederzeit zum Quartalsende)\nWartungspauschale 300,00 EUR\n"
                "zzgl. MwSt 57,00 EUR\nBetrag: 357,00 EUR\n")
    with open(os.path.join(ZIEL, "unklar_brief.txt"), "w", encoding="utf-8") as f:
        f.write("Liebe Oma,\nvielen Dank für das schöne Geschenk zu meinem Geburtstag! Wir haben im Garten "
                "gefeiert und das Wetter war herrlich. Ich hoffe, wir sehen uns bald wieder.\nDein Max\n")
    print(sorted(os.listdir(ZIEL)))


if __name__ == "__main__":
    main()
