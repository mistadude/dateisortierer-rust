//! Deutsche Darstellung von Größen und Zeitpunkten [N9].

use std::time::SystemTime;

/// Größe lesbar, z. B. "1,5 GB".
pub fn groesse(bytes: u64) -> String {
    const EINHEITEN: [&str; 5] = ["Byte", "KB", "MB", "GB", "TB"];
    if bytes < 1024 {
        return format!("{bytes} Byte");
    }
    let mut wert = bytes as f64;
    let mut i = 0;
    while wert >= 1024.0 && i < EINHEITEN.len() - 1 {
        wert /= 1024.0;
        i += 1;
    }
    let text = if wert >= 100.0 { format!("{wert:.0}") } else { format!("{wert:.1}") };
    format!("{} {}", text.replace('.', ","), EINHEITEN[i])
}

/// Ganze Zahl mit Tausenderpunkten, z. B. "1.234.567".
pub fn zahl(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push('.');
        }
        out.push(c);
    }
    out
}

/// Zeitpunkt in Ortszeit, z. B. "17.03.2024 14:05".
pub fn zeitpunkt(t: Option<SystemTime>) -> String {
    match t {
        Some(t) => {
            let dt: chrono::DateTime<chrono::Local> = t.into();
            dt.format("%d.%m.%Y %H:%M").to_string()
        }
        None => "–".into(),
    }
}

/// Dauer lesbar, z. B. "2 min 05 s".
pub fn dauer(d: std::time::Duration) -> String {
    let s = d.as_secs();
    if s == 0 {
        "unter 1 s".into()
    } else if s < 60 {
        format!("{s} s")
    } else if s < 3600 {
        format!("{} min {:02} s", s / 60, s % 60)
    } else {
        format!("{} h {:02} min", s / 3600, (s % 3600) / 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn groessen() {
        assert_eq!(groesse(500), "500 Byte");
        assert_eq!(groesse(1536), "1,5 KB");
        assert_eq!(groesse(5 * 1024 * 1024 * 1024), "5,0 GB");
    }
    #[test]
    fn zahlen() {
        assert_eq!(zahl(1234567), "1.234.567");
        assert_eq!(zahl(999), "999");
    }
}
