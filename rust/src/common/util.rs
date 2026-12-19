//! Utilitaires divers — pendant de `common/util.h`, `common/file.h`, etc.

use std::path::Path;

/// Lit un fichier en mémoire (pour les fixtures/tests et les petits fichiers).
pub fn read_file_bytes(path: &Path) -> anyhow::Result<Vec<u8>> {
    Ok(std::fs::read(path)?)
}

/// Formate une taille en octets à la mkvmerge (octets / Mio / Gio).
pub fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["octets", "Kio", "Mio", "Gio", "Tio"];
    let mut size = bytes as f64;
    let mut unit = 0;
    while size >= 1024.0 && unit < UNITS.len() - 1 {
        size /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{} {}", bytes, UNITS[0])
    } else {
        format!("{:.2} {}", size, UNITS[unit])
    }
}

/// Formate une durée en nanosecondes à la mkvmerge (hh:mm:ss.nnnnnnnnn).
pub fn format_duration_ns(ns: u64) -> String {
    let secs = ns / 1_000_000_000;
    let nanos = ns % 1_000_000_000;
    format!("{}:{:02}:{:02}.{:09}", secs / 3600, (secs / 60) % 60, secs % 60, nanos)
}