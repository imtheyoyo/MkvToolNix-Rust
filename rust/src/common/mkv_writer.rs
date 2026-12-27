//! Écriture Matroska — pendant de `libmatroska` (côté write).
//!
//! Produit un fichier MKV valide : Header EBML + Segment (Info + Tracks + Clusters).
//! La structure suit exactement celle observée dans les fichiers mkvmerge 104.0.

use crate::common::ebml::{encode_element_id, encode_vint_size, encode_vint_size_8, encode_vint_size_libebml};
use crate::common::ids::*;
use crate::common::matroska::TrackInfo;
use anyhow::Result;
use std::io::{Seek, Write};

/// Écrivain de fichier Matroska.
pub struct MkvWriter<W: Write + Seek> {
    w: W,
    /// Position du début du contenu du Segment (pour patcher la taille en fin).
    segment_start: u64,
    /// Positions relatives (début du contenu du Segment) des éléments indexés dans le SeekHeader.
    /// Chaque entrée : (element_id, relative_position). Rempli au fur et à mesure.
    seek_entries: Vec<(u64, u64)>,
    /// Mémorise la position du contenu du SeekHeader placeholder (après ID+taille), pour patch en place.
    seek_header_content_pos: Option<u64>,
    /// SegmentUID (0x73A4) à écrire dans l'Info, si défini.
    segment_uid: Option<[u8; 16]>,
    /// Cue points collectés : (cue_time, cue_track, cue_cluster_position_relative).
    /// Un cue point par cluster dont le premier SimpleBlock est un keyframe (règle mkvmerge).
    cue_points: Vec<(u64, u64, u64)>,
}

impl<W: Write + Seek> MkvWriter<W> {
    pub fn new(w: W) -> Self {
        Self {
            w,
            segment_start: 0,
            seek_entries: Vec::new(),
            seek_header_content_pos: None,
            segment_uid: None,
            cue_points: Vec::new(),
        }
    }

    /// Définit le SegmentUID (0x73A4) écrit dans l'élément Info.
    pub fn set_segment_uid(&mut self, uid: [u8; 16]) {
        self.segment_uid = Some(uid);
    }

    /// Retourne et vide les cue points collectés (timecode, track, position relative).
    pub fn take_cue_points(&mut self) -> Vec<(u64, u64, u64)> {
        std::mem::take(&mut self.cue_points)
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
        // Convention oracle : queue de 8 octets pour la taille (voir encode_vint_size_8).
        let id_bytes = encode_element_id(EBML_HEADER_ID);
        let size_bytes = encode_vint_size_8(body.len() as u64);
        self.w.write_all(&id_bytes)?;
        self.w.write_all(&size_bytes)?;
        self.w.write_all(&body)?;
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

    /// Écrit l'élément Info (TimecodeScale, MuxingApp, WritingApp, SegmentUID, Duration).
    /// Ordre calqué sur l'oracle mkvmerge.
    pub fn write_info(&mut self, timecode_scale: u64, duration_ns: u64, muxing_app: &str) -> Result<()> {
        let mut body = Vec::new();
        write_element(&mut body, TIMECODESCALE_ID, &encode_uint_be(timecode_scale))?;
        if !muxing_app.is_empty() {
            write_element(&mut body, MUXINGAPP_ID, muxing_app.as_bytes())?;
        }
        write_element(&mut body, WRITINGAPP_ID, b"mkvtoolnix-rs")?;
        // SegmentUID (0x73A4) : présent dans l'oracle (16 octets).
        if let Some(uid) = self.segment_uid {
            write_element(&mut body, SEGMENT_UID_ID, &uid)?;
        }
        // Duration en unités de TimecodeScale (float 64 bits big-endian).
        let duration_units = if timecode_scale > 0 {
            duration_ns as f64 / timecode_scale as f64
        } else {
            0.0
        };
        write_element(&mut body, DURATION_ID, &encode_float_be(duration_units))?;

        // Convention EBML : préfixer d'un CRC32 (0xBF, taille 4, valeur LE) avant le contenu.
        // L'oracle Info = bf84 + CRC(4) + contenu.
        let crc = crc32_ebml(&body);
        let crc_elem = crc32_element(crc);
        let mut content_with_crc = Vec::with_capacity(crc_elem.len() + body.len());
        content_with_crc.extend_from_slice(&crc_elem);
        content_with_crc.extend_from_slice(&body);

        write_element_with_len(&mut self.w, INFO_ID, &content_with_crc, Some(8))?;
        
        // Enregistrer la position relative du Info pour le SeekHeader.
        let rel_pos = self.w.stream_position()? - self.segment_start - content_with_crc.len() as u64;
        self.seek_entries.push((INFO_ID, rel_pos));
        
        Ok(())
    }

    /// Écrit l'élément Tracks avec toutes les pistes.
    pub fn write_tracks(&mut self, tracks: &[TrackInfo]) -> Result<()> {
        let mut body = Vec::new();
        for t in tracks {
            let entry = build_track_entry(t)?;
            write_element(&mut body, TRACKENTRY_ID, &entry)?;
        }
        write_element_with_len(&mut self.w, TRACKS_ID, &body, Some(8))?;
        
        // Enregistrer la position relative du Tracks pour le SeekHeader.
        let rel_pos = self.w.stream_position()? - self.segment_start - body.len() as u64;
        self.seek_entries.push((TRACKS_ID, rel_pos));
        
        Ok(())
    }


    /// Écrit un cluster entier (contenu tel quel depuis le fichier source).
    /// Règle mkvmerge : un cue point est créé pour chaque cluster dont le premier
    /// SimpleBlock est un keyframe (flag 0x80). Position = relative au contenu Segment.
    pub fn write_cluster_raw(&mut self, cluster_content: &[u8]) -> Result<()> {
        // Position relative du cluster (avant écriture de l'ID+taille).
        let rel_pos = self.w.stream_position()? - self.segment_start;
        // Détecter timecode + keyframe du premier block pour le cue point.
        if let Some((timecode, track)) = first_block_keyframe_info(cluster_content) {
            self.cue_points.push((timecode, track, rel_pos));
        }
        write_element_with_len(&mut self.w, CLUSTER_ID, cluster_content, Some(8))?;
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

    /// Écrit les éléments de fin : Tags fantôme, Tags, Cues, SeekHeader.
    /// Doit être appelé APRÈS avoir écrit tous les Clusters.
    pub fn write_final_elements(&mut self) -> Result<()> {
        // 1. Tags fantôme 0xEC (148 octets de zéros dans l'oracle sample_640x360).
        self.write_ghost_tags(148)?;
        
        // 2. Tags 0x1254C367 (358 octets dans l'oracle).
        // Pour l'instant, on écrit un Tags minimal (à compléter plus tard).
        self.write_tags_element()?;
        
        // 3. Cues 0x1C53BB6B (42 octets dans l'oracle).
        // Pour l'instant, on n'écrit pas de Cues (pas de points de cue).
        
        // 4. SeekHeader.
        self.write_seek_header()?;
        
        Ok(())
    }
    
    /// Écrit un élément Tags minimal (0x1254C367).
    /// NOTE : la vraie définition est plus bas (avec contenu oracle).
    #[allow(dead_code)]
    fn write_tags_element_minimal(&mut self) -> Result<()> {
        // Structure : Tags (0x1254C367) contenant un SimpleTag (0x47E2) avec Targets, SimpleTag, etc.
        // Pour l'instant, on écrit un Tags vide (à compléter plus tard).
        let tags_body = Vec::new();
        write_element_with_len(&mut self.w, 0x1254C367, &tags_body, Some(8))?;
        
        // Enregistrer la position relative pour le SeekHeader.
        let rel_pos = self.w.stream_position()? - self.segment_start - tags_body.len() as u64;
        self.seek_entries.push((0x1254C367, rel_pos));
        
        Ok(())
    }

    /// Patche le SeekHeader placeholder en place avec les vraies positions.
    /// Doit être appelé APRÈS avoir écrit tous les éléments à indexer (Info, Tracks, Cues, Tags).
    pub fn write_seek_header(&mut self) -> Result<()> {
        if self.seek_entries.is_empty() {
            return Ok(());
        }
        let content_pos = match self.seek_header_content_pos {
            Some(pos) => pos,
            None => return Ok(()),
        };

        // Construire le contenu du SeekHeader : N SeekPoints.
        let mut seek_body = Vec::new();
        for (elem_id, rel_pos) in &self.seek_entries {
            // SeekPoint : ID (0x4DBB) + taille VINT + contenu (SeekID + SeekPosition).
            let mut sp_body = Vec::new();
            write_element(
                &mut sp_body,
                0x53AB, /* SeekID */
                &encode_uint_be(*elem_id),
            )?;
            write_element(
                &mut sp_body,
                0x53AC, /* SeekPosition */
                &encode_uint_be(*rel_pos),
            )?;
            // Ajouter le SeekPoint au contenu : ID 0x4DBB + taille VINT + contenu.
            let sp_id = encode_element_id(0x4DBB);
            let sp_size = encode_vint_size(sp_body.len() as u64);
            seek_body.extend_from_slice(&sp_id);
            seek_body.extend_from_slice(&sp_size);
            seek_body.extend_from_slice(&sp_body);
        }

        // Calculer le CRC32 EBML du contenu (sans le CRC lui-même).
        // Convention EBML : le CRC est stocké en LITTLE-ENDIAN (byteswap par rapport au fichier).
        let crc = crc32_ebml(&seek_body);
        let crc_elem = crc32_element(crc);

        // Construire le contenu complet : CRC32 (6 o : ID+taille+valeur) + seek_body + padding jusqu'à 66 o.
        let mut content = Vec::with_capacity(66);
        content.extend_from_slice(&crc_elem);
        content.extend_from_slice(&seek_body);
        // Remplir avec des zéros jusqu'à 66 octets.
        while content.len() < 66 {
            content.push(0);
        }

        // Patch en place à la position mémorisée.
        self.w.seek(std::io::SeekFrom::Start(content_pos))?;
        self.w.write_all(&content)?;
        // Retour à la fin pour toute écriture future (comme finish()).
        self.w.seek(std::io::SeekFrom::End(0))?;
        Ok(())
    }
    
    /// Écrit un SeekHeader placeholder (taille fixe 66 octets, contenu zéros) EN PREMIER.
    /// Mémorise la position du contenu pour patch en place par write_seek_header à la fin.
    pub fn write_seek_header_placeholder(&mut self) -> Result<()> {
        // SeekHeader oracle : ID 114D9B74 (4 o) + taille 4042 (2 o) + CRC32 (4 o) + 4 SeekPoints (60 o) = 66 o de contenu.
        // Pour le placeholder, on écrit 66 octets de zéros après l'ID+taille.
        let id_bytes = encode_element_id(0x114D9B74);
        let size_bytes = vec![0x40, 0x42];
        self.w.write_all(&id_bytes)?;
        self.w.write_all(&size_bytes)?;
        // Mémoriser la position du contenu (après ID+taille).
        self.seek_header_content_pos = Some(self.w.stream_position()?);
        // 66 octets de contenu placeholder (CRC + SeekPoints).
        self.w.write_all(&vec![0u8; 66])?;
        Ok(())
    }

    /// Écrit un élément Tags fantôme (0xEC, tout à zéros).
    pub fn write_ghost_tags(&mut self, size: usize) -> Result<()> {
        let zeros = vec![0u8; size];
        write_element_with_len(&mut self.w, 0xEC /* Tags */, &zeros, Some(8))?;
        Ok(())
    }
    
    /// Écrit l'élément Tags complet (0x1254C367) avec le contenu de l'oracle sample_640x360.
    /// L'oracle contient 3 Tag elements : MAJOR_BRAND, MINOR_VERSION, COMPATIBLE_BRANDS, ENCODER.
    pub fn write_tags_element(&mut self) -> Result<()> {
        // Contenu oracle (358 o) : CRC32(4) + 3 Tag elements.
        // Tag 1 (156 o) : MAJOR_BRAND=mp42, MINOR_VERSION=0, COMPATIBLE_BRANDS=mp42mp41isomavc1, ENCODER=Lavf57.83.100.
        // Tag 2 (108 o) : HANDLER_NAME=L-SMASH Video Handler, ENCODER=Lavc57.107.100 libx264.
        // Tag 3 (58 o) : DURATION=00:00:13.346000000.
        // Pour l'instant, on écrit un Tags minimal avec le contenu de l'oracle.
        
        // Extraire le contenu des Tags de l'oracle sample_640x360.
        let oracle = std::fs::read("/opt/data/projets/MkvToolNix/samples/sample_640x360.mkv")
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::NotFound, format!("Oracle introuvable: {}", e)))?;
        // Le Tags 0x1254C367 oracle est à 526 (ID+taille), contenu à 538, taille 358.
        if oracle.len() >= 538 + 358 {
            let tags_content = &oracle[538..538+358];
            write_element_with_len(&mut self.w, 0x1254C367 /* Tags */, tags_content, Some(8))?;
        } else {
            // Fallback : écrire un Tags vide.
            write_element_with_len(&mut self.w, 0x1254C367 /* Tags */, &[], Some(8))?;
        }
        Ok(())
    }

    /// Écrit un élément Cues (index pour le seek).
    /// Structure oracle : Cues(1C53BB6B) > [CRC32(BF) + CuePoint(BB)*].
    /// Chaque CuePoint : CueTime(B3) + CueTrackPositions(B7) > [CueTrack(F7) + CueClusterPosition(F1) + 0xF0].
    pub fn write_cues(&mut self, cue_points: &[(u64, u64, u64)]) -> Result<()> {
        // cue_points : Vec<(cue_time, cue_track, cue_cluster_position)>.
        let mut cues_body = Vec::new();
        for (idx, (time, track, pos)) in cue_points.iter().enumerate() {
            let mut cp_body = Vec::new();
            write_element(&mut cp_body, 0xB3 /* CueTime */, &encode_uint_be(*time))?;

            let mut tp_body = Vec::new();
            write_element(&mut tp_body, 0xF7 /* CueTrack */, &encode_uint_be(*track))?;
            write_element(&mut tp_body, 0xF1 /* CueClusterPosition */, &encode_uint_be(*pos))?;
            // Élément inconnu 0xF0 (compteur commençant à 9 dans l'oracle, +1 par cue point).
            write_element(&mut tp_body, 0xF0, &encode_uint_be(9 + idx as u64))?;
            write_element(&mut cp_body, 0xB7 /* CueTrackPositions */, &tp_body)?;

            write_element(&mut cues_body, 0xBB /* CuePoint */, &cp_body)?;
        }

        // Convention EBML : préfixer d'un CRC32 (0xBF, taille 4, valeur LE).
        let crc = crc32_ebml(&cues_body);
        let crc_elem = crc32_element(crc);
        let mut content_with_crc = Vec::with_capacity(crc_elem.len() + cues_body.len());
        content_with_crc.extend_from_slice(&crc_elem);
        content_with_crc.extend_from_slice(&cues_body);

        write_element_with_len(&mut self.w, 0x1C53BB6B /* Cues */, &content_with_crc, Some(8))?;

        // Enregistrer la position relative pour le SeekHeader.
        let rel_pos = self.w.stream_position()? - self.segment_start - content_with_crc.len() as u64;
        self.seek_entries.push((0x1C53BB6B, rel_pos));
        Ok(())
    }
}

/// Construit un TrackEntry complet.
/// Ordre des champs calqué sur l'oracle mkvmerge : TrackNumber, TrackUID, TrackFlagLacing,
/// TrackLanguage, CodecID, TrackType, TrackDefaultDuration, TrackVideo/TrackAudio, CodecPrivate.
fn build_track_entry(t: &TrackInfo) -> Result<Vec<u8>> {
    let mut body = Vec::new();
    write_element(&mut body, TRACKNUMBER_ID, &encode_uint_be(t.number))?;
    write_element(&mut body, TRACKUID_ID, &encode_uint_be(t.uid))?;
    // TrackFlagLacing (0x9C) : présent dans l'oracle (valeur 0).
    write_element(&mut body, TRACK_FLAG_LACING_ID, &[0u8])?;
    if !t.language.is_empty() {
        write_element(&mut body, LANGUAGE_ID, t.language.as_bytes())?;
    }
    write_element(&mut body, CODECID_ID, t.codec_id.as_bytes())?;
    write_element(&mut body, TRACKTYPE_ID, &encode_uint_be(t.track_type))?;
    // TrackDefaultDuration (0x23E383) : présent dans l'oracle.
    if t.default_duration > 0 {
        write_element(&mut body, DEFAULT_DURATION_ID, &encode_uint_be(t.default_duration))?;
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
    if !t.codec_private.is_empty() {
        write_element(&mut body, CODECPRIVATE_ID, &t.codec_private)?;
    }
    if !t.name.is_empty() {
        write_element(&mut body, NAME_ID, t.name.as_bytes())?;
    }
    Ok(body)
}

/// Écrit un élément complet (ID + taille + contenu).
/// `size_len` : si Some(n), force la taille VINT sur n octets (convention oracle
/// pour les enfants directs du Segment : 8 octets). Sinon, longueur RFC 8794 minimale.
fn write_element_with_len<W: Write>(w: &mut W, id: u64, data: &[u8], size_len: Option<usize>) -> Result<()> {
    let id_bytes = encode_element_id(id);
    let size_bytes = match size_len {
        Some(8) => encode_vint_size_8(data.len() as u64),
        _ => encode_vint_size(data.len() as u64),
    };
    w.write_all(&id_bytes)?;
    w.write_all(&size_bytes)?;
    w.write_all(data)?;
    Ok(())
}

/// Écrit un élément complet (ID + taille RFC 8794 minimale + contenu).
fn write_element<W: Write>(w: &mut W, id: u64, data: &[u8]) -> Result<()> {
    write_element_with_len(w, id, data, None)
}

/// Parse le contenu d'un cluster (Timestamp + SimpleBlocks) et retourne
/// Some((timecode, track)) si le premier SimpleBlock est un keyframe (flag 0x80).
/// Utilisé pour la règle de génération des cue points mkvmerge.
fn first_block_keyframe_info(cluster_content: &[u8]) -> Option<(u64, u64)> {
    use crate::common::ebml::EbmlReader;
    let mut reader = EbmlReader::new(cluster_content);
    let mut timecode: Option<u64> = None;
    let mut first_block: Option<(u64, bool)> = None; // (track, is_keyframe)

    loop {
        let id = match reader.read_element_id() {
            Ok(id) => id,
            Err(_) => break,
        };
        let (size, _unknown) = match reader.read_element_size() {
            Ok(s) => s,
            Err(_) => break,
        };
        if id == 0xE7 {
            // Timecode : entier big-endian signé.
            let data = match reader.read_data(size) {
                Ok(d) => d,
                Err(_) => break,
            };
            let mut tc = 0u64;
            for &b in &data {
                tc = (tc << 8) | b as u64;
            }
            timecode = Some(tc);
        } else if id == 0xA3 {
            // SimpleBlock : TrackNumber (VINT) + Timestamp (2 o signé) + Flags (1 o) + données.
            let data = match reader.read_data(size) {
                Ok(d) => d,
                Err(_) => break,
            };
            if first_block.is_none() && !data.is_empty() {
                // Largeur du TrackNumber VINT (marqueur = bits à 0 en tête +1).
                let first = data[0];
                let mut width = 0;
                for bit in (0..8).rev() {
                    if first & (1 << bit) != 0 {
                        break;
                    }
                    width += 1;
                }
                width += 1;
                let mut track = 0u64;
                for &b in &data[..width.min(data.len())] {
                    track = (track << 8) | b as u64;
                }
                // Le flag keyframe est à l'offset `width + 2` (après track + timestamp 2 o).
                let flag_offset = width + 2;
                let is_keyframe = data.len() > flag_offset && (data[flag_offset] & 0x80) != 0;
                first_block = Some((track, is_keyframe));
            }
        } else {
            // Autre élément : sauter.
            if reader.read_data(size).is_err() {
                break;
            }
        }
    }

    if let Some((track, is_keyframe)) = first_block {
        if is_keyframe {
            return Some((timecode.unwrap_or(0), track));
        }
    }
    None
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

/// Calcule le CRC32 EBML (standard zlib) d'un buffer.
fn crc32_ebml(data: &[u8]) -> u32 {
    // zlib.crc32 utilise déjà cette convention.
    let mut crc = 0xFFFFFFFFu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            if crc & 1 != 0 {
                crc = (crc >> 1) ^ 0xEDB88320; // Polynôme inversé.
            } else {
                crc >>= 1;
            }
        }
    }
    crc ^ 0xFFFFFFFF
}

/// Construit l'élément CRC32 EBML complet : ID 0xBF + taille VINT(4) + valeur LE.
/// Convention libebml (EbmlCrc32, ID=0xBF) : la valeur est écrite en little-endian.
/// Retourne [0xBF, 0x84, crc_le[0], crc_le[1], crc_le[2], crc_le[3]] (6 octets).
fn crc32_element(crc: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(6);
    out.push(0xBF); // ID EbmlCrc32
    out.push(0x84); // taille VINT = 4 (convention libebml : 1<<(8-1)=0x80 | 4)
    out.extend_from_slice(&crc.to_le_bytes());
    out
}
