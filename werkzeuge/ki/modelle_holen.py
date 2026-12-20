#!/usr/bin/env python3
"""Lädt die KI-Modelle für den Dateisortierer und schreibt modelle.json.

Wird vom GitHub-Bau benutzt (Ordner wird zwischengespeichert). Aufruf:
    python3 modelle_holen.py <zielordner>

Benötigt: pip install safetensors numpy blake3
Alle Modelle: Lizenz Apache 2.0.
"""
import json
import os
import subprocess
import sys
import urllib.request

HF = "https://huggingface.co"

SPRACHMODELLE = [
    {
        "id": "qwen3.5-0.8b",
        "name": "Qwen3.5 0.8B",
        "repo": "unsloth/Qwen3.5-0.8B-GGUF",
        "ordner": "qwen3.5-0.8b",
        "tempo": "schnell",
        "beschreibung": "Kleines Sprachmodell mit Bildverständnis. Schnell, erkennt eindeutige Fälle gut.",
    },
    {
        "id": "qwen3.5-2b",
        "name": "Qwen3.5 2B",
        "repo": "unsloth/Qwen3.5-2B-GGUF",
        "ordner": "qwen3.5-2b",
        "tempo": "gründlich",
        "beschreibung": "Größeres Sprachmodell mit Bildverständnis. Langsamer, erkennt schwierige Fälle besser.",
    },
]

BILDMODELL = {
    "id": "siglip2-base",
    "name": "SigLIP 2 Base",
    "repo": "google/siglip2-base-patch16-224",
    "ordner": "siglip2-base",
}


def dateien(repo):
    with urllib.request.urlopen(f"{HF}/api/models/{repo}") as r:
        return [s["rfilename"] for s in json.load(r)["siblings"]]


def laden(repo, datei, ziel):
    if os.path.exists(ziel) and os.path.getsize(ziel) > 0:
        print("vorhanden:", ziel)
        return
    os.makedirs(os.path.dirname(ziel), exist_ok=True)
    print("lade", repo, datei)
    subprocess.run(
        ["curl", "-L", "--fail", "--retry", "5", "--retry-delay", "5", "-sS", "-o", ziel + ".teil",
         f"{HF}/{repo}/resolve/main/{datei}"],
        check=True,
    )
    os.replace(ziel + ".teil", ziel)


def pruefsumme(pfad):
    import blake3
    h = blake3.blake3()
    with open(pfad, "rb") as f:
        while True:
            b = f.read(1 << 22)
            if not b:
                break
            h.update(b)
    return h.hexdigest()


def eintrag_datei(basis, rolle, rel):
    p = os.path.join(basis, rel)
    return {"rolle": rolle, "pfad": rel, "blake3": pruefsumme(p), "groesse": os.path.getsize(p)}


def waehle(liste, muster):
    for m in muster:
        for d in liste:
            if d.split("/")[-1] == m:
                return d
    raise SystemExit(f"keine passende Datei gefunden: {muster} in {liste}")


def main():
    basis = os.path.abspath(sys.argv[1])
    os.makedirs(basis, exist_ok=True)
    modelle = []

    # Bildmodell (Stufe 2): Gewichte in 16 Bit umwandeln (halbe Größe)
    b = BILDMODELL
    o = os.path.join(basis, b["ordner"])
    f16 = os.path.join(o, "model.safetensors")
    if not os.path.exists(f16):
        roh = os.path.join(o, "model-f32.safetensors")
        laden(b["repo"], "model.safetensors", roh)
        from safetensors.numpy import load_file, save_file
        import numpy as np
        t = load_file(roh)
        t = {k: (v.astype(np.float16) if v.dtype == np.float32 else v) for k, v in t.items()}
        save_file(t, f16)
        os.remove(roh)
    laden(b["repo"], "config.json", os.path.join(o, "config.json"))
    laden(b["repo"], "tokenizer.json", os.path.join(o, "tokenizer.json"))
    groesse = sum(os.path.getsize(os.path.join(o, x)) for x in os.listdir(o))
    modelle.append({
        "id": b["id"], "name": b["name"], "art": "bild",
        "beschreibung": "Bildmodell für die schnelle Vorprüfung aller Fotos (fest).",
        "tempo": "schnell", "ram_mb": 600, "lizenz": "Apache-2.0",
        "dateien": [
            eintrag_datei(basis, "gewichte", f"{b['ordner']}/model.safetensors"),
            eintrag_datei(basis, "tokenizer", f"{b['ordner']}/tokenizer.json"),
            eintrag_datei(basis, "konfiguration", f"{b['ordner']}/config.json"),
        ],
    })
    print("Bildmodell:", groesse // (1 << 20), "MB")

    # Sprachmodelle (Stufe 3)
    for s in SPRACHMODELLE:
        liste = dateien(s["repo"])
        name = s["repo"].split("/")[1].replace("-GGUF", "")
        modell = waehle(liste, [f"{name}-Q4_K_M.gguf", f"{name}-UD-Q4_K_XL.gguf"])
        projektor = waehle(liste, ["mmproj-F16.gguf", "mmproj-BF16.gguf"])
        rel_m = f"{s['ordner']}/{modell.split('/')[-1]}"
        rel_p = f"{s['ordner']}/{projektor.split('/')[-1]}"
        laden(s["repo"], modell, os.path.join(basis, rel_m))
        laden(s["repo"], projektor, os.path.join(basis, rel_p))
        dm = eintrag_datei(basis, "modell", rel_m)
        dp = eintrag_datei(basis, "projektor", rel_p)
        ram = (dm["groesse"] + dp["groesse"]) // (1 << 20) + 500
        modelle.append({
            "id": s["id"], "name": s["name"], "art": "sprache", "beschreibung": s["beschreibung"],
            "tempo": s["tempo"], "ram_mb": ram, "lizenz": "Apache-2.0", "dateien": [dm, dp],
        })
        print(s["name"], ram, "MB")

    with open(os.path.join(basis, "modelle.json"), "w", encoding="utf-8") as f:
        json.dump({"modelle": modelle}, f, ensure_ascii=False, indent=2)
    with open(os.path.join(basis, "LIZENZEN.txt"), "w", encoding="utf-8") as f:
        f.write(
            "KI-Modelle im Ordner \"modelle\" – alle unter der Apache License 2.0:\n\n"
            "- SigLIP 2 Base (google/siglip2-base-patch16-224), Google, umgewandelt in 16 Bit\n"
            "- Qwen3.5 0.8B und Qwen3.5 2B (Qwen/Alibaba Cloud), GGUF-Fassung von unsloth\n\n"
            "Lizenztext: https://www.apache.org/licenses/LICENSE-2.0\n"
        )
    print("fertig:", basis)


if __name__ == "__main__":
    main()
