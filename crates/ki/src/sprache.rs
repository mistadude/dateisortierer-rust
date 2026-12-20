//! Stufe 3: Sprachmodell mit Bildverständnis (Qwen3.5, Apache 2.0) über
//! llama.cpp, nur Prozessor [F28, F29].
//!
//! Die Antwort wird auf die Themen begrenzt: Statt freien Text erzeugen zu
//! lassen, werden nur die Wahrscheinlichkeiten der erlaubten Antwortwörter
//! verglichen (gleiche Wirkung wie eine Grammatik, liefert zusätzlich die
//! Sicherheit). Deutsch und Englisch werden gleichermaßen verstanden.

use std::num::NonZeroU32;
use std::path::Path;
use std::sync::OnceLock;

use llama_cpp_2::context::params::LlamaContextParams;
use llama_cpp_2::context::LlamaContext;
use llama_cpp_2::llama_backend::LlamaBackend;
use llama_cpp_2::llama_batch::LlamaBatch;
use llama_cpp_2::model::params::LlamaModelParams;
use llama_cpp_2::model::LlamaModel;
use llama_cpp_2::mtmd::{MtmdBitmap, MtmdContext, MtmdContextParams, MtmdInputText};
use llama_cpp_2::token::LlamaToken;

use crate::thema::{Befund, Thema};

const KONTEXT: u32 = 2048;
const STAPEL: u32 = 512;
/// Höchstzahl Bild-Token: genug für die Einordnung, schnell auf dem Prozessor.
const BILD_TOKEN: i32 = 256;
/// Längere Bildseite vor der Übergabe an das Modell.
const BILD_PIXEL: u32 = 768;

fn backend() -> Result<&'static LlamaBackend, String> {
    static B: OnceLock<Result<LlamaBackend, String>> = OnceLock::new();
    B.get_or_init(|| {
        llama_cpp_2::send_logs_to_tracing(llama_cpp_2::LogOptions::default().with_logs_enabled(false));
        let mut b = LlamaBackend::init().map_err(|e| format!("KI-Bibliothek: {e}"))?;
        b.void_logs();
        Ok(b)
    })
    .as_ref()
    .map_err(Clone::clone)
}

pub struct Sprachmodell {
    modell: LlamaModel,
    projektor: Option<MtmdContext>,
    /// erstes Token je Antwortwort
    woerter: Vec<(Thema, LlamaToken)>,
    threads: i32,
}

fn fehler(e: impl std::fmt::Display) -> String {
    format!("Sprachmodell: {e}")
}

const SYSTEM: &str = "Du ordnest Dateien in Themen ein. You sort files into topics. Antworte mit genau einem Wort.";

const BILD_FRAGE: &str = "Zu welchem Thema gehört dieses Bild? Antworte mit genau einem Wort:\n\
screenshot = Bildschirmfoto/Screenshot vom Computer oder Handy, App, Webseite, Chat, Meme\n\
foto = selbst aufgenommenes Foto: Personen, Landschaft, Tiere, Essen, Gegenstände, Gebäude\n\
rechnung = Rechnung, Quittung, Kassenbon (auch englisch: invoice, receipt, bill)\n\
vertrag = Vertrag oder Vereinbarung (auch englisch: contract, agreement)\n\
unklar = nichts davon: Grafik, Zeichnung, Muster, Logo, Symbol oder nicht erkennbar";

const TEXT_FRAGE: &str = "Ist dieses Dokument eine Rechnung oder ein Vertrag? Antworte mit genau einem Wort:\n\
rechnung = Rechnung, Quittung, Kassenbon, Gutschrift (auch englisch: invoice, receipt, bill)\n\
vertrag = Vertrag, Vereinbarung, Vertragsbedingungen (auch englisch: contract, agreement, lease)\n\
unklar = etwas anderes (z. B. Brief, Anleitung, Bescheid, Angebot)\n\
Wichtig: Fordert das Dokument zur Zahlung eines Betrags auf, ist es eine rechnung – auch wenn es sich auf \
einen Vertrag bezieht. Ein vertrag regelt Rechte und Pflichten der Vertragsparteien und wird unterschrieben.";

fn chat(nutzer: &str) -> String {
    // Qwen-Chatformat; der leere Denkblock schaltet das "Nachdenken" ab
    format!(
        "<|im_start|>system\n{SYSTEM}<|im_end|>\n<|im_start|>user\n{nutzer}<|im_end|>\n<|im_start|>assistant\n<think>\n\n</think>\n\n"
    )
}

impl Sprachmodell {
    pub fn laden(modell: &Path, projektor: Option<&Path>) -> Result<Self, String> {
        if !plattform::prozessor_ki_tauglich() {
            return Err(
                "Der Prozessor unterstützt die nötigen Befehle (AVX2) nicht – das Sprachmodell kann hier nicht laufen."
                    .into(),
            );
        }
        let b = backend()?;
        let modell = LlamaModel::load_from_file(b, modell, &LlamaModelParams::default()).map_err(fehler)?;
        let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(1, 8) as i32;
        let projektor = match projektor {
            Some(p) => {
                let params = MtmdContextParams {
                    use_gpu: false,
                    print_timings: false,
                    n_threads: threads,
                    image_max_tokens: BILD_TOKEN,
                    ..MtmdContextParams::default()
                };
                let s = p.to_str().ok_or_else(|| fehler("Pfad des Projektors nicht lesbar"))?;
                Some(MtmdContext::init_from_file(s, &modell, &params).map_err(fehler)?)
            }
            None => None,
        };
        let vocab = modell.vocab();
        let mut woerter = Vec::new();
        for t in [Thema::Screenshot, Thema::Foto, Thema::Rechnung, Thema::Vertrag, Thema::Unklar] {
            let tok = vocab.tokenize(t.kennung().as_bytes(), false, false);
            let erstes = *tok.first().ok_or_else(|| fehler("Antwortwort nicht darstellbar"))?;
            if woerter.iter().any(|(_, x)| *x == erstes) {
                return Err(fehler("Modell wird nicht unterstützt (Antwortwörter nicht unterscheidbar)"));
            }
            woerter.push((t, erstes));
        }
        Ok(Sprachmodell { modell, projektor, woerter, threads })
    }

    pub fn kann_bilder(&self) -> bool {
        self.projektor.is_some()
    }

    fn kontext(&self) -> Result<LlamaContext<'_>, String> {
        let p = LlamaContextParams::default()
            .with_n_ctx(NonZeroU32::new(KONTEXT))
            .with_n_batch(STAPEL)
            .with_n_ubatch(STAPEL)
            .with_n_threads(self.threads)
            .with_n_threads_batch(self.threads);
        self.modell.new_context(backend()?, p).map_err(fehler)
    }

    /// Wahrscheinlichkeiten der erlaubten Antworten aus den letzten Logits.
    fn auswerten(&self, ctx: &LlamaContext<'_>, erlaubt: &[Thema], grund: &str) -> Befund {
        let logits = ctx.get_logits_ith(-1);
        let werte: Vec<(Thema, f32)> = self
            .woerter
            .iter()
            .filter(|(t, _)| erlaubt.contains(t))
            .map(|(t, tok)| (*t, logits.get(tok.0 as usize).copied().unwrap_or(f32::MIN)))
            .collect();
        let max = werte.iter().map(|(_, l)| *l).fold(f32::MIN, f32::max);
        let summe: f32 = werte.iter().map(|(_, l)| (l - max).exp()).sum();
        let (thema, l) = werte.iter().copied().max_by(|a, b| a.1.total_cmp(&b.1)).unwrap_or((Thema::Unklar, 0.0));
        let p = (l - max).exp() / summe.max(f32::MIN_POSITIVE);
        let pz = (p * 100.0).round() as u32;
        if thema == Thema::Unklar {
            Befund::unklar(3, format!("{grund}: keins der Themen ({pz} %)"))
        } else {
            Befund::neu(thema, p, 3, format!("{grund}: {} ({pz} %)", thema.name()))
        }
    }

    /// Bild einordnen.
    pub fn bild(&mut self, pfad: &Path) -> Result<Befund, String> {
        if self.projektor.is_none() {
            return Err(fehler("kein Bild-Projektor vorhanden"));
        }
        let bild = image::ImageReader::open(pfad)
            .map_err(fehler)?
            .with_guessed_format()
            .map_err(fehler)?
            .decode()
            .map_err(|e| format!("Bild nicht lesbar: {e}"))?;
        let bild = bild.thumbnail(BILD_PIXEL, BILD_PIXEL).to_rgb8();
        let bitmap = MtmdBitmap::from_image_data(bild.width(), bild.height(), bild.as_raw()).map_err(fehler)?;
        let text = chat(&format!("{}\n{BILD_FRAGE}", llama_cpp_2::mtmd::mtmd_default_marker()));
        let mut projektor = self.projektor.take().ok_or_else(|| fehler("kein Bild-Projektor vorhanden"))?;
        let r = (|| {
            let chunks = projektor
                .tokenize(MtmdInputText { text, add_special: false, parse_special: true }, &[&bitmap])
                .map_err(fehler)?;
            let mut ctx = self.kontext()?;
            chunks.eval_chunks(&mut projektor, &mut ctx, 0, 0, STAPEL as i32, true).map_err(fehler)?;
            Ok(self.auswerten(
                &ctx,
                &[Thema::Screenshot, Thema::Foto, Thema::Rechnung, Thema::Vertrag, Thema::Unklar],
                "Sprachmodell (Bild)",
            ))
        })();
        self.projektor = Some(projektor);
        r
    }

    /// Dokument-Text einordnen (nur Rechnung / Vertrag / unklar).
    pub fn text(&self, name: &str, auszug: &str) -> Result<Befund, String> {
        let nutzer = format!("Dateiname: {name}\nText (Auszug):\n\"\"\"\n{auszug}\n\"\"\"\n\n{TEXT_FRAGE}");
        let tokens = self.modell.vocab().tokenize(chat(&nutzer).as_bytes(), false, true);
        let max = (KONTEXT - 8) as usize;
        let tokens: Vec<LlamaToken> = if tokens.len() > max {
            // Mitte kürzen: Anfang (Auszug) und Ende (Frage) bleiben
            let mut t = tokens[..max / 2].to_vec();
            t.extend_from_slice(&tokens[tokens.len() - max / 2..]);
            t
        } else {
            tokens
        };
        let mut ctx = self.kontext()?;
        let n = tokens.len();
        let mut batch = LlamaBatch::new(STAPEL as usize, 1);
        for (start, teil) in tokens.chunks(STAPEL as usize).enumerate().map(|(i, c)| (i * STAPEL as usize, c)) {
            batch.clear();
            for (k, tok) in teil.iter().enumerate() {
                let pos = start + k;
                batch.add(*tok, pos as i32, &[0], pos + 1 == n).map_err(fehler)?;
            }
            ctx.decode(&mut batch).map_err(fehler)?;
        }
        Ok(self.auswerten(&ctx, &[Thema::Rechnung, Thema::Vertrag, Thema::Unklar], "Sprachmodell (Text)"))
    }
}
