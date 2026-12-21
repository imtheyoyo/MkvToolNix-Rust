//! Écriture Matroska — pendant de `libmatroska` (côté write).
//!
//! Produit un fichier MKV valide : Header EBML + Segment (Info + Tracks + Clusters).
//! La structure suit exactement celle observée dans les fichiers mkvmerge 104.0.

use crate::common::ebml::{encode_element_id, encode_vint_size};
use crate::common::ids::*;
use crate::common::matroska::TrackInfo;
use anyhow::Result;
use std::io::{Seek, Write};

/// Écrivain de fichier Matroska.
pub struct MkvWriter<W: Write + Seek> {
    w: W,
    /// Position du début du contenu du Segment (pour patcher la taille en fin).
    segment_start: u64,
}

impl<W: Write + Seek> MkvWriter<W> {
    pub fn new(w: W) -> Self {
        Self { w, segment_start: 0 }
    }

    /// Écrit le Header EBML complet (DocType matroska).
    pub fn write_ebml_header(&mut self) -> Result<()> {
        // Contenu du Header EBML : EBMLVersion, EBMLReadVersion, EBMLMaxIDLength,
        // EBMLMaxSizeLength, DocType, DocTypeVersion, DocTypeReadVersion.
        let mut body = Vec::new();
        write_element(&mut body, 0x4286, &[1])?; // EBMLVersion = 1
        write_element(&mut body, 0x42F7, &[1])?; // EBMLReadVersion = 1
        write_element(&mut body, 0x42F2, &[4])?; // EBMLMaxIDLength = 4
        write_element(&mut body, 0x42F3, &[8])?; // EBMLMaxSizeLength = 8
        write_element(&mut body, 0x4282, b"matroska")?; // DocType
        write_element(&mut body, 0x4287, &[4])?; // DocTypeVersion = 4
        write_element(&mut body, 0x4285, &[2])?; // DocTypeReadVersion = 2

        // Élément racine EBML header (0x1A45DFA3) contenant le body.
        write_element(&mut self.w, EBML_HEADER_ID, &body)?;
        Ok(())
    }

    /// Écrit le début du Segment en mode « buffer d'abord » : on mémorise la
    /// position et on écrira la taille réelle en `finish` (patch in-place).
    pub fn begin_segment(&mut self) -> Result<()> {
        // On écrit d'abord un ID Segment + 8 octets de placeholder (taille 0).
        let id = encode_element_id(SEGMENT_ID);
        self.w.write_all(&id)?;
        self.w.write_all(&[0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00])?;
        self.w.flush()?;
        // Position du début du CONTENU (après les 8 octets de taille).
        self.segment_start = self.w.stream_position()?;
        Ok(())
    }

    /// Écrit l'élément Info (TimecodeScale, MuxingApp, WritingApp, Duration, Date).
    pub fn write_info(&mut self, timecode_scale: u64, duration_ns: u64, muxing_app: &str) -> Result<()> {
        let mut body = Vec::new();
        write_element(&mut body, TIMECODESCALE_ID, &encode_uint_be(timecode_scale))?;
        if !muxing_app.is_empty() {
            write_element(&mut body, MUXINGAPP_ID, muxing_app.as_bytes())?;
        }
        write_element(&mut body, WRITINGAPP_ID, b"mkvtoolnix-rs")?;
        // Duration en unités de TimecodeScale (float 64 bits big-endian).
        let duration_units = if timecode_scale > 0 {
            duration_ns as f64 / timecode_scale as f64
        } else {
            0.0
        };
        write_element(&mut body, DURATION_ID, &encode_float_be(duration_units))?;

        write_element(&mut self.w, INFO_ID, &body)?;
        Ok(())
    }

    /// Écrit l'élément Tracks avec toutes les pistes.
    pub fn write_tracks(&mut self, tracks: &[TrackInfo]) -> Result<()> {
        let mut body = Vec::new();
        for t in tracks {
            let entry = build_track_entry(t)?;
            write_element(&mut body, TRACKENTRY_ID, &entry)?;
        }
        write_element(&mut self.w, TRACKS_ID, &body)?;
        Ok(())
    }

    /// Écrit un Cluster complet (Timecode + données de frames brutes).
    ///
    /// `timecode` = timestamp relatif du cluster (en unités de TimecodeScale).
    /// `block_data` = charge utile du cluster (SimpleBlock/BlockGroup sérialisés).
    pub fn write_cluster(&mut self, timecode: i64, block_data: &[u8]) -> Result<()> {
        // Timestamp (ID 0xE7) : entier signé 1-8 octets big-endian (timestamp absolu).
        let tc_data = encode_signed_be(timecode);
        let mut tc_element = Vec::with_capacity(tc_data.len() + 2);
        tc_element.extend_from_slice(&encode_element_id(TIMECODE_ID));
        tc_element.extend_from_slice(&encode_vint_size(tc_data.len() as u64));
        tc_element.extend_from_slice(&tc_data);

        // Cluster (ID 0x1F43B675) : master englobant Timecode + frames.
        let mut cluster_body = Vec::with_capacity(tc_element.len() + block_data.len());
        cluster_body.extend_from_slice(&tc_element);
        cluster_body.extend_from_slice(block_data);

        write_element(&mut self.w, CLUSTER_ID, &cluster_body)?;
        Ok(())
    }

    /// Écrit un cluster entier (contenu tel quel depuis le fichier source).
    pub fn write_cluster_raw(&mut self, cluster_content: &[u8]) -> Result<()> {
        write_element(&mut self.w, CLUSTER_ID, cluster_content)?;
        Ok(())
    }

    /// Finalise : patche la taille réelle du Segment (8 octets, big-endian,
    /// marqueur au bit 56) à sa position, puis vide le buffer.
    pub fn finish(&mut self) -> Result<()> {
        self.w.flush()?;
        // Position actuelle = fin du contenu du Segment.
        let end = self.w.stream_position()?;
        let segment_content_size = end - self.segment_start;
        // Encoder la taille en VINT 8 octets : valeur = segment_content_size,
        // marqueur au bit 56 (premier bit 1 en partant de MSB sur 8 octets = 0x01...).
        // La taille réelle tient dans les 56 bits après le marqueur.
        let mut size_bytes = [0u8; 8];
        // Marqueur : bit 56 => dans size_bytes[0], bit 0 (poids faible) = 0x01.
        size_bytes[0] = 0x01;
        // Valeur : segment_content_size en big-endian dans les 7 octets restants.
        let v = segment_content_size;
        size_bytes[1] = (v >> 48) as u8;
        size_bytes[2] = (v >> 40) as u8;
        size_bytes[3] = (v >> 32) as u8;
        size_bytes[4] = (v >> 24) as u8;
        size_bytes[5] = (v >> 16) as u8;
        size_bytes[6] = (v >> 8) as u8;
        size_bytes[7] = (v & 0xFF) as u8;
        // Retour en arrière pour patcher la taille placeholder (juste après l'ID Segment).
        // La taille occupe les 8 octets suivant l'ID (4 octets) : donc position ID + 4.
        let placeholder_pos = self.segment_start - 8;
        self.w.seek(std::io::SeekFrom::Start(placeholder_pos))?;
        self.w.write_all(&size_bytes)?;
        // Retour à la fin pour toute écriture future.
        self.w.seek(std::io::SeekFrom::End(0))?;
        self.w.flush()?;
        Ok(())
    }
}

/// Construit un TrackEntry complet.
fn build_track_entry(t: &TrackInfo) -> Result<Vec<u8>> {
    let mut body = Vec::new();
    write_element(&mut body, TRACKNUMBER_ID, &encode_uint_be(t.number))?;
    write_element(&mut body, TRACKUID_ID, &encode_uint_be(t.uid))?;
    write_element(&mut body, TRACKTYPE_ID, &encode_uint_be(t.track_type))?;
    write_element(&mut body, CODECID_ID, t.codec_id.as_bytes())?;
    if !t.codec_private.is_empty() {
        write_element(&mut body, CODECPRIVATE_ID, &t.codec_private)?;
    }
    if !t.name.is_empty() {
        write_element(&mut body, NAME_ID, t.name.as_bytes())?;
    }
    if !t.language.is_empty() {
        write_element(&mut body, LANGUAGE_ID, t.language.as_bytes())?;
    }
    // Sous-élément Video ou Audio selon le type.
    if t.track_type == TRACKTYPE_VIDEO {
        let mut av = Vec::new();
        write_element(&mut av, PIXELWIDTH_ID, &encode_uint_be(t.pixel_width))?;
        write_element(&mut av, PIXELHEIGHT_ID, &encode_uint_be(t.pixel_height))?;
        write_element(&mut body, VIDEO_ID, &av)?;
    } else if t.track_type == TRACKTYPE_AUDIO {
        let mut av = Vec::new();
        write_element(&mut av, SAMPLINGFREQ_ID, &encode_float_be(t.sampling_freq))?;
        write_element(&mut av, CHANNELS_ID, &encode_uint_be(t.channels))?;
        write_element(&mut body, AUDIO_ID, &av)?;
    }
    Ok(body)
}

/// Écrit un élément complet (ID + taille + contenu).
fn write_element<W: Write>(w: &mut W, id: u64, data: &[u8]) -> Result<()> {
    let id_bytes = encode_element_id(id);
    let size_bytes = encode_vint_size(data.len() as u64);
    w.write_all(&id_bytes)?;
    w.write_all(&size_bytes)?;
    w.write_all(data)?;
    Ok(())
}

/// Encode un entier non signé en big-endian, longueur minimale (1 à 8 octets).
fn encode_uint_be(value: u64) -> Vec<u8> {
    let full = value.to_be_bytes();
    let mut start = 0;
    while start < 7 && full[start] == 0 {
        start += 1;
    }
    full[start..].to_vec()
}

/// Encode un float 64 bits en big-endian (8 octets).
fn encode_float_be(value: f64) -> Vec<u8> {
    value.to_be_bytes().to_vec()
}

/// Encode un entier signé en big-endian, longueur minimale (1 à 8 octets).
/// Pour un entier signé, on garde au moins 1 octet ; on tronque les octets de
/// poids fort redondants (soit 0x00, soit 0xFF pour un négatif).
fn encode_signed_be(value: i64) -> Vec<u8> {
    let full = value.to_be_bytes();
    let mut start = 0;
    // Tronquer les octets de poids fort inutiles : un octet est inutile s'il vaut
    // 0x00 (valeur positive) ou 0xFF (négatif) ET que l'octet suivant a le même signe.
    while start < 7 {
        let cur = full[start];
        let next = full[start + 1];
        // Inutile si cur est 0x00/0xFF et que next a le même signe (bit 7).
        if (cur == 0x00 || cur == 0xFF) && ((next & 0x80) == (cur & 0x80)) {
            start += 1;
        } else {
            break;
        }
    }
    full[start..].to_vec()
}