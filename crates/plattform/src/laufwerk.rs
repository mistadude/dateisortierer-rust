//! Laufwerke erkennen [F20, N12, N15a].
//!
//! Ein Laufwerk wird über eine EINDEUTIGE Kennung wiedererkannt, nicht über
//! Laufwerksbuchstabe oder Einhängepunkt:
//!   Windows: Volume-Seriennummer   ("vol:1A2B3C4D")
//!   Linux:   Dateisystem-UUID       ("uuid:1234-ABCD"), sonst Ersatzkennung

use std::io;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaufwerkInfo {
    /// Eindeutige Kennung, bleibt gleich, auch wenn sich E: in F: ändert.
    pub kennung: String,
    /// Aktuelle Wurzel: z. B. "E:\" oder "/media/user/USB".
    pub wurzel: PathBuf,
    /// z. B. "NTFS", "exFAT", "FAT32", "ext4", "ntfs3", "vfat".
    pub dateisystem: String,
    /// Name des Laufwerks, falls vorhanden.
    pub bezeichnung: String,
    /// Nur lesbar eingebunden? [N15a]
    pub nur_lesbar: bool,
}

impl LaufwerkInfo {
    /// FAT32/exFAT: Zeitstempel in 2-Sekunden-Schritten bzw. ohne Zeitzone
    /// -> Toleranz beim Vergleich nötig [F5].
    pub fn fat_artig(&self) -> bool {
        let fs = self.dateisystem.to_lowercase();
        fs.contains("fat") || fs == "msdos"
    }
}

// ---------------------------------------------------------------- Linux ---

#[cfg(unix)]
mod imp {
    use super::*;
    use std::os::unix::fs::MetadataExt;

    /// Gerätenummer einer Datei (gleiche Nummer = gleiches Dateisystem).
    pub fn geraet(meta: &std::fs::Metadata) -> u64 {
        meta.dev()
    }

    fn major_minor(dev: u64) -> (u64, u64) {
        let major = ((dev >> 8) & 0xfff) | ((dev >> 32) & !0xfff);
        let minor = (dev & 0xff) | ((dev >> 12) & !0xff);
        (major, minor)
    }

    /// Escapes in /proc/self/mountinfo auflösen (z. B. "\040" = Leerzeichen).
    fn entschluesseln(s: &str) -> String {
        let b = s.as_bytes();
        let mut out = Vec::with_capacity(b.len());
        let mut i = 0;
        while i < b.len() {
            if b[i] == b'\\' && i + 3 < b.len() && b[i + 1..i + 4].iter().all(|c| (b'0'..=b'7').contains(c)) {
                let v = (b[i + 1] - b'0') * 64 + (b[i + 2] - b'0') * 8 + (b[i + 3] - b'0');
                out.push(v);
                i += 4;
            } else {
                out.push(b[i]);
                i += 1;
            }
        }
        String::from_utf8_lossy(&out).into_owned()
    }

    struct Eintrag {
        geraet: (u64, u64),
        einhaengepunkt: PathBuf,
        optionen: String,
        dateisystem: String,
        quelle: String,
    }

    fn mountinfo() -> io::Result<Vec<Eintrag>> {
        let text = std::fs::read_to_string("/proc/self/mountinfo")?;
        let mut v = Vec::new();
        for zeile in text.lines() {
            let (links, rechts) = match zeile.split_once(" - ") {
                Some(x) => x,
                None => continue,
            };
            let l: Vec<&str> = links.split(' ').collect();
            let r: Vec<&str> = rechts.split(' ').collect();
            if l.len() < 6 || r.len() < 2 {
                continue;
            }
            let (ma, mi) = match l[2].split_once(':') {
                Some((a, b)) => (a.parse().unwrap_or(0), b.parse().unwrap_or(0)),
                None => continue,
            };
            v.push(Eintrag {
                geraet: (ma, mi),
                einhaengepunkt: PathBuf::from(entschluesseln(l[4])),
                optionen: l[5].to_string(),
                dateisystem: r[0].to_string(),
                quelle: entschluesseln(r[1]),
            });
        }
        Ok(v)
    }

    /// UUID eines Blockgeräts über /dev/disk/by-uuid suchen.
    fn uuid_von(quelle: &str) -> Option<String> {
        let ziel = std::fs::canonicalize(quelle).ok()?;
        for e in std::fs::read_dir("/dev/disk/by-uuid").ok()?.flatten() {
            if std::fs::canonicalize(e.path()).ok().as_deref() == Some(ziel.as_path()) {
                return Some(e.file_name().to_string_lossy().into_owned());
            }
        }
        None
    }

    fn bezeichnung_von(quelle: &str) -> String {
        let Ok(ziel) = std::fs::canonicalize(quelle) else { return String::new() };
        if let Ok(rd) = std::fs::read_dir("/dev/disk/by-label") {
            for e in rd.flatten() {
                if std::fs::canonicalize(e.path()).ok().as_deref() == Some(ziel.as_path()) {
                    return entschluesseln(&e.file_name().to_string_lossy().replace("\\x20", " "));
                }
            }
        }
        String::new()
    }

    /// Laufwerk, auf dem `pfad` liegt (`meta` = Metadaten dieses Pfads).
    pub fn laufwerk_von(pfad: &Path, meta: &std::fs::Metadata) -> io::Result<LaufwerkInfo> {
        let dev = major_minor(meta.dev());
        let eintraege = mountinfo()?;
        // passenden Eintrag mit dem längsten Einhängepunkt wählen
        let e = eintraege
            .iter()
            .filter(|e| e.geraet == dev && pfad.starts_with(&e.einhaengepunkt))
            .max_by_key(|e| e.einhaengepunkt.as_os_str().len())
            .or_else(|| {
                eintraege
                    .iter()
                    .filter(|e| pfad.starts_with(&e.einhaengepunkt))
                    .max_by_key(|e| e.einhaengepunkt.as_os_str().len())
            })
            .ok_or_else(|| io::Error::other("Einhängepunkt nicht gefunden"))?;
        let kennung = match uuid_von(&e.quelle) {
            Some(u) => format!("uuid:{u}"),
            None => format!("mount:{}:{}", e.dateisystem, e.einhaengepunkt.display()),
        };
        Ok(LaufwerkInfo {
            kennung,
            wurzel: e.einhaengepunkt.clone(),
            dateisystem: e.dateisystem.clone(),
            bezeichnung: bezeichnung_von(&e.quelle),
            nur_lesbar: e.optionen.split(',').any(|o| o == "ro"),
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn escapes() {
            assert_eq!(entschluesseln("/media/user/Meine\\040Platte"), "/media/user/Meine Platte");
        }
        #[test]
        fn eigenes_laufwerk_erkennen() {
            let p = std::env::temp_dir();
            let m = std::fs::metadata(&p).unwrap();
            let l = laufwerk_von(&p, &m).unwrap();
            assert!(p.starts_with(&l.wurzel));
            assert!(!l.kennung.is_empty());
        }
    }
}

// -------------------------------------------------------------- Windows ---

#[cfg(windows)]
mod imp {
    use super::*;
    use std::ffi::OsString;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use windows_sys::Win32::Storage::FileSystem::{GetVolumeInformationW, GetVolumePathNameW};

    const FILE_READ_ONLY_VOLUME: u32 = 0x0008_0000;

    fn breit(p: &Path) -> Vec<u16> {
        p.as_os_str().encode_wide().chain(std::iter::once(0)).collect()
    }

    fn aus_puffer(b: &[u16]) -> String {
        let n = b.iter().position(|&c| c == 0).unwrap_or(b.len());
        OsString::from_wide(&b[..n]).to_string_lossy().into_owned()
    }

    /// Unter Windows wird das Laufwerk je Quellordner bestimmt.
    pub fn geraet(_meta: &std::fs::Metadata) -> u64 {
        0
    }

    pub fn laufwerk_von(pfad: &Path, _meta: &std::fs::Metadata) -> io::Result<LaufwerkInfo> {
        let p = breit(pfad);
        let mut wurzel = vec![0u16; 1024];
        // SAFETY: Puffer gültig und mit korrekter Länge übergeben.
        let ok = unsafe { GetVolumePathNameW(p.as_ptr(), wurzel.as_mut_ptr(), wurzel.len() as u32) };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        let wurzel_text = aus_puffer(&wurzel);
        let w = breit(Path::new(&wurzel_text));
        let mut name = vec![0u16; 261];
        let mut fs = vec![0u16; 261];
        let mut seriennr: u32 = 0;
        let mut max_len: u32 = 0;
        let mut flags: u32 = 0;
        // SAFETY: alle Zeiger zeigen auf gültige, ausreichend große Puffer.
        let ok = unsafe {
            GetVolumeInformationW(
                w.as_ptr(),
                name.as_mut_ptr(),
                name.len() as u32,
                &mut seriennr,
                &mut max_len,
                &mut flags,
                fs.as_mut_ptr(),
                fs.len() as u32,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(LaufwerkInfo {
            kennung: format!("vol:{seriennr:08X}"),
            wurzel: PathBuf::from(wurzel_text),
            dateisystem: aus_puffer(&fs),
            bezeichnung: aus_puffer(&name),
            nur_lesbar: flags & FILE_READ_ONLY_VOLUME != 0,
        })
    }
}

pub use imp::{geraet, laufwerk_von};
