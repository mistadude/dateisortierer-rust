//! Ruhezustand verhindern, solange ein langer Vorgang läuft (Version 0.8).
//!
//! Eine 10-TB-Platte zu durchsuchen dauert Stunden. Geht der Rechner
//! zwischendurch in den Ruhezustand, stockt der Vorgang. Ein `Wachhalter`
//! verhindert das, bis er freigegeben wird. Der Bildschirm darf sich
//! weiterhin abschalten.

/// Solange dieses Objekt lebt, geht der Rechner nicht in den Ruhezustand.
/// Unter Windows gilt das für den Thread, der es angelegt hat.
pub struct Wachhalter {
    #[cfg(not(windows))]
    kind: Option<std::process::Child>,
}

impl Wachhalter {
    pub fn neu(grund: &str) -> Wachhalter {
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS, ES_SYSTEM_REQUIRED};
            let _ = grund;
            // SAFETY: einfache Systemfunktion ohne Zeiger
            unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
            Wachhalter {}
        }
        #[cfg(not(windows))]
        {
            // systemd-inhibit hält eine Sperre, solange der Prozess läuft
            let kind = std::process::Command::new("systemd-inhibit")
                .args(["--what=sleep:idle", "--who=Dateisortierer", &format!("--why={grund}"), "--mode=block"])
                .args(["sleep", "infinity"])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .ok();
            Wachhalter { kind }
        }
    }
}

impl Drop for Wachhalter {
    fn drop(&mut self) {
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS};
            // SAFETY: siehe oben
            unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
        }
        #[cfg(not(windows))]
        if let Some(mut k) = self.kind.take() {
            let _ = k.kill();
            let _ = k.wait();
        }
    }
}
