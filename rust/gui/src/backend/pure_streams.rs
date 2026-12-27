//! Production de flux codec purs (à l'identique du vrai mkvextract).
//!
//! Formats produits selon le CodecID :
//! - `V_MPEG4/ISO/AVC`, `V_MPEGH/ISO/HEVC` -> flux Annex-B (start codes).
//! - `A_VORBIS`, `A_OPUS` -> conteneur Ogg.
//! - `A_EAC3`, `A_AAC` -> flux brut.
//! - `S_TEXT/UTF8` etc. -> SRT.

/// Type de piste déduit du CodecID.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamKind {
    VideoAnnexB,
    Ogg,
    Raw,
    Srt,
}

/// Détermine le type de flux à produire pour un CodecID donné.
pub fn stream_kind_for_codec(codec_id: &str) -> StreamKind {
    match codec_id {
        "V_MPEG4/ISO/AVC" | "V_MPEGH/ISO/HEVC" => StreamKind::VideoAnnexB,
        "A_VORBIS" | "A_OPUS" => StreamKind::Ogg,
        "A_EAC3" | "A_AAC" | "A_DTS" | "A_MP3" => StreamKind::Raw,
        "S_TEXT/UTF8" | "S_TEXT/ASS" | "S_SRT" | "S_TEXT/SSA" => StreamKind::Srt,
        _ => StreamKind::Raw,
    }
}

/// Convertit un timestamp Matroska (en unités de TimecodeScale) en millisecondes.
pub fn tscale_to_ms(timestamp: i64, timecode_scale_ns: u64) -> u64 {
    if timecode_scale_ns == 0 {
        return 0;
    }
    // timestamp peut être négatif (pre-roll) ; on sature à 0.
    if timestamp <= 0 {
        return 0;
    }
    let ns = (timestamp as u128) * (timecode_scale_ns as u128);
    (ns / 1_000_000) as u64
}

/// Formate un timestamp en millisecondes au format SRT `HH:MM:SS,mmm`.
pub fn format_srt_timestamp(ms: u64) -> String {
    let hours = ms / 3_600_000;
    let minutes = (ms % 3_600_000) / 60_000;
    let seconds = (ms % 60_000) / 1_000;
    let millis = ms % 1_000;
    format!("{:02}:{:02}:{:02},{:03}", hours, minutes, seconds, millis)
}