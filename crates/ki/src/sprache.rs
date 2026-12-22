//! Sprachmodell (z. B. Qwen oder Gemma) über llama.cpp, nur Prozessor
//! (Version 0.9).
//!
//! Das Modell wählt der Nutzer selbst: eine GGUF-Datei in einem eigenen
//! Unterordner von `modelle`, für Bilder zusätzlich die mmproj-Datei. Vor
//! der Auswahl läuft ein Selbsttest in einem eigenen Hilfsprozess – stürzt
//! llama.cpp an einer Datei ab, läuft das Programm weiter.
//!
//! Das Modell macht nur Vorschläge (Themen, „aufheben?“); es verschiebt nie
//! selbst etwas.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// Argument für den Hilfsprozess „Selbsttest“.
pub const TEST_ARGUMENT: &str = "--ki-selbsttest";
const MARKE: &str = "\u{1e}DS-TEST\u{1e}";
const TEST_ZEITLIMIT: Duration = Duration::from_secs(600);

static HILFSPROGRAMM: OnceLock<PathBuf> = OnceLock::new();

pub fn hilfsprogramm_setzen(exe: PathBuf) {
    let _ = HILFSPROGRAMM.set(exe);
}

/// Ist das Sprachmodell in diesem Programm eingebaut?
pub const EINGEBAUT: bool = cfg!(feature = "sprachmodell");

/// Art der Gesprächs-Vorlage, aus der Vorlage im Modell erkannt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Vorlage {
    /// Qwen und andere mit ChatML; `denkt`: leeren Denkblock vorgeben
    ChatMl { denkt: bool },
    Gemma3,
    Gemma4,
}

impl Vorlage {
    pub fn erkennen(vorlage: &str) -> Vorlage {
        if vorlage.contains("<|turn>") {
            Vorlage::Gemma4
        } else if vorlage.contains("<start_of_turn>") {
            Vorlage::Gemma3
        } else {
            Vorlage::ChatMl { denkt: vorlage.contains("<think>") }
        }
    }

    pub fn bauen(self, system: &str, nutzer: &str) -> String {
        match self {
            Vorlage::ChatMl { denkt } => {
                let d = if denkt { "<think>\n\n</think>\n\n" } else { "" };
                format!("<|im_start|>system\n{system}<|im_end|>\n<|im_start|>user\n{nutzer}<|im_end|>\n<|im_start|>assistant\n{d}")
            }
            Vorlage::Gemma3 => {
                format!("<start_of_turn>user\n{system}\n\n{nutzer}<end_of_turn>\n<start_of_turn>model\n")
            }
            Vorlage::Gemma4 => format!("<|turn>system\n{system}<turn|>\n<|turn>user\n{nutzer}<turn|>\n<|turn>model\n"),
        }
    }
}

/// Selbsttest im eigenen Prozess (Aufruf durch den Hilfsprozess und Tests).
pub fn selbsttest_direkt(modell: &Path, projektor: Option<&Path>) -> Result<String, String> {
    let start = Instant::now();
    let mut m = Sprachmodell::laden(modell, projektor)?;
    let laden = start.elapsed();
    let start = Instant::now();
    let antwort = m.antworten(
        "Du antwortest kurz auf Deutsch.",
        "Worum geht es in diesem Text? Antworte mit einem Wort.\n\nText: Rechnung für Reifenwechsel und Inspektion Ihres Fahrzeugs.",
        None,
        12,
    )?;
    if antwort.trim().is_empty() {
        return Err("Das Modell liefert keine Antwort.".into());
    }
    let mut bilder = "ohne Bildverständnis (keine mmproj-Datei)".to_string();
    if m.kann_bilder() {
        let rot = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(224, 224, image::Rgb([220, 20, 20])));
        m.antworten("Du antwortest kurz auf Deutsch.", "Welche Farbe hat das Bild?", Some(&rot), 8)?;
        bilder = "mit Bildverständnis".to_string();
    }
    Ok(format!(
        "Funktioniert, {bilder}. Laden {:.0} s, Testantwort {:.0} s („{}“).",
        laden.as_secs_f64(),
        start.elapsed().as_secs_f64(),
        antwort.trim()
    ))
}

/// Für `main`: Wurde das Programm als Hilfsprozess gestartet?
pub fn hilfsprozess_argumente(args: &[OsString]) -> Option<i32> {
    if args.len() < 3 || args[1] != TEST_ARGUMENT {
        return None;
    }
    let r = selbsttest_direkt(Path::new(&args[2]), args.get(3).map(Path::new));
    let (code, text) = match r {
        Ok(t) => (0, format!("OK|{t}")),
        Err(t) => (1, format!("FEHLER|{t}")),
    };
    println!("{MARKE}{text}");
    Some(code)
}

/// Selbsttest in einem eigenen Prozess [Wunsch: Modellwahl mit Prüfung].
pub fn selbsttest(modell: &Path, projektor: Option<&Path>) -> Result<String, String> {
    let Some(exe) = HILFSPROGRAMM.get() else { return selbsttest_direkt(modell, projektor) };
    let mut cmd = Command::new(exe);
    cmd.arg(TEST_ARGUMENT).arg(modell).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    if let Some(p) = projektor {
        cmd.arg(p);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let mut kind = cmd.spawn().map_err(|e| format!("Selbsttest nicht startbar: {e}"))?;
    let mut ausgabe = kind.stdout.take().ok_or("Selbsttest ohne Ausgabe")?;
    let leser = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = std::io::Read::read_to_string(&mut ausgabe, &mut s);
        s
    });
    let start = Instant::now();
    while kind.try_wait().map_err(|e| e.to_string())?.is_none() {
        if start.elapsed() > TEST_ZEITLIMIT {
            let _ = kind.kill();
            let _ = kind.wait();
            return Err("Zeitlimit überschritten – das Modell ist für diesen Rechner zu langsam.".into());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let s = leser.join().unwrap_or_default();
    match s.split_once(MARKE).map(|x| x.1.trim()) {
        Some(t) => match t.split_once('|') {
            Some(("OK", text)) => Ok(text.to_string()),
            Some((_, text)) => Err(text.to_string()),
            None => Err("Unerwartete Antwort des Selbsttests.".into()),
        },
        None => Err("Das Modell hat den Test zum Absturz gebracht – vermutlich wird dieser Modelltyp noch nicht unterstützt oder die Datei ist beschädigt.".into()),
    }
}

#[cfg(not(feature = "sprachmodell"))]
mod laufzeit {
    use std::path::Path;

    /// Platzhalter, wenn ohne Sprachmodell gebaut wurde.
    pub struct Sprachmodell;

    impl Sprachmodell {
        pub fn laden(_: &Path, _: Option<&Path>) -> Result<Self, String> {
            Err("Dieses Programm wurde ohne Sprachmodell gebaut.".into())
        }
        pub fn kann_bilder(&self) -> bool {
            false
        }
        pub fn antworten(
            &mut self,
            _: &str,
            _: &str,
            _: Option<&image::DynamicImage>,
            _: usize,
        ) -> Result<String, String> {
            Err("ohne Sprachmodell".into())
        }
    }
}

#[cfg(feature = "sprachmodell")]
mod laufzeit {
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
    use llama_cpp_2::sampling::LlamaSampler;
    use llama_cpp_2::token::LlamaToken;

    use super::Vorlage;

    const KONTEXT: u32 = 4096;
    const STAPEL: u32 = 512;
    const BILD_TOKEN: i32 = 256;
    const BILD_PIXEL: u32 = 768;

    fn fehler(e: impl std::fmt::Display) -> String {
        format!("Sprachmodell: {e}")
    }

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
        vorlage: Vorlage,
        threads: i32,
    }

    impl Sprachmodell {
        pub fn laden(modell: &Path, projektor: Option<&Path>) -> Result<Self, String> {
            if !plattform::prozessor_ki_tauglich() {
                return Err("Der Prozessor unterstützt die nötigen Befehle (AVX2) nicht – das Sprachmodell kann hier nicht laufen.".into());
            }
            let b = backend()?;
            let modell = LlamaModel::load_from_file(b, modell, &LlamaModelParams::default()).map_err(|e| {
                format!("Die Modelldatei lässt sich nicht laden – beschädigt oder dieser Modelltyp wird nicht unterstützt ({e}).")
            })?;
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
                    let s = p.to_str().ok_or_else(|| fehler("Pfad der mmproj-Datei nicht lesbar"))?;
                    Some(MtmdContext::init_from_file(s, &modell, &params).map_err(fehler)?)
                }
                None => None,
            };
            let vorlage = modell.chat_template(None).ok().and_then(|t| t.to_string().ok()).unwrap_or_default();
            Ok(Sprachmodell { modell, projektor, vorlage: Vorlage::erkennen(&vorlage), threads })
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

        /// Freie Antwort mit höchstens `max` Wortstücken (immer das
        /// wahrscheinlichste, damit das Ergebnis wiederholbar ist).
        pub fn antworten(
            &mut self,
            system: &str,
            nutzer: &str,
            bild: Option<&image::DynamicImage>,
            max: usize,
        ) -> Result<String, String> {
            let mut projektor = self.projektor.take();
            let r = self.erzeugen(projektor.as_mut(), system, nutzer, bild, max);
            self.projektor = projektor;
            r
        }

        fn erzeugen(
            &self,
            projektor: Option<&mut MtmdContext>,
            system: &str,
            nutzer: &str,
            bild: Option<&image::DynamicImage>,
            max: usize,
        ) -> Result<String, String> {
            let vocab = self.modell.vocab();
            let mut ctx = self.kontext()?;
            let mut batch = LlamaBatch::new(STAPEL as usize, 1);
            // Position des nächsten Wortstücks und Index der letzten Ausgabe
            let (mut pos, mut index) = match (bild, projektor) {
                (Some(b), Some(p)) => {
                    let rgb = b.thumbnail(BILD_PIXEL, BILD_PIXEL).to_rgb8();
                    let bitmap = MtmdBitmap::from_image_data(rgb.width(), rgb.height(), rgb.as_raw()).map_err(fehler)?;
                    let text = self
                        .vorlage
                        .bauen(system, &format!("{}\n{nutzer}", llama_cpp_2::mtmd::mtmd_default_marker()));
                    let teile = p
                        .tokenize(MtmdInputText { text, add_special: true, parse_special: true }, &[&bitmap])
                        .map_err(fehler)?;
                    let n = teile.eval_chunks(p, &mut ctx, 0, 0, STAPEL as i32, true).map_err(fehler)?;
                    (n, -1)
                }
                (Some(_), None) => return Err(fehler("dieses Modell kann keine Bilder ansehen (mmproj-Datei fehlt)")),
                (None, _) => {
                    let mut t = vocab.tokenize(self.vorlage.bauen(system, nutzer).as_bytes(), true, true);
                    let grenze = KONTEXT as usize - max - 8;
                    if t.len() > grenze {
                        // Mitte kürzen: Anfang (Auftrag) und Ende bleiben
                        let mut k = t[..grenze / 2].to_vec();
                        k.extend_from_slice(&t[t.len() - grenze / 2..]);
                        t = k;
                    }
                    let n = t.len();
                    let mut letzter = 0;
                    for (start, teil) in t.chunks(STAPEL as usize).enumerate().map(|(i, c)| (i * STAPEL as usize, c)) {
                        batch.clear();
                        for (k, tok) in teil.iter().enumerate() {
                            batch.add(*tok, (start + k) as i32, &[0], start + k + 1 == n).map_err(fehler)?;
                        }
                        ctx.decode(&mut batch).map_err(fehler)?;
                        letzter = teil.len() as i32 - 1;
                    }
                    (n as i32, letzter)
                }
            };
            let mut wahl = LlamaSampler::greedy();
            let mut aus: Vec<u8> = Vec::new();
            for _ in 0..max {
                let token: LlamaToken = wahl.sample(&ctx, index);
                if vocab.is_eog(token) {
                    break;
                }
                aus.extend(vocab.token_to_piece(token, false, None));
                batch.clear();
                batch.add(token, pos, &[0], true).map_err(fehler)?;
                ctx.decode(&mut batch).map_err(fehler)?;
                pos += 1;
                index = 0;
            }
            Ok(String::from_utf8_lossy(&aus).into_owned())
        }
    }
}

pub use laufzeit::Sprachmodell;

/// Erste sinnvolle Zeile einer Antwort, ohne Satzzeichen am Rand.
pub fn saeubern(antwort: &str) -> String {
    let ohne_denken = antwort.rsplit("</think>").next().unwrap_or(antwort);
    let zeile = ohne_denken.lines().map(str::trim).find(|z| !z.is_empty()).unwrap_or("");
    zeile.trim_matches(|c: char| !c.is_alphanumeric()).to_string()
}
