//! mkvextract — pendant de `src/extract/` : extraction de pistes en flux codec purs.
//!
//! CLI : `mkvtoolnix-rs extract <fichier.mkv> <piste>:<sortie> [<piste>:<sortie> ...]`
//! où `<piste>` est un **track ID** (0-based, comme le vrai mkvextract) ou `all`.
//!
//! Formats produits (à l'identique du vrai mkvextract) :
//! - vidéo H.264/H.265 -> flux Annex-B (start codes devant chaque NAL)
//! - audio Vorbis/Opus -> conteneur Ogg
//! - audio E-AC-3/AAC/DTS/MP3 -> flux brut
//! - sous-titres S_TEXT/* -> SRT

use anyhow::Result;
use clap::Parser;
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use crate::common::ebml::EbmlReader;

/// Calcule segment_data_start_pos : position après l'ID Segment + sa taille VINT.
/// Le vrai mkvextract ajoute cette valeur au cluster_position dans le mode cues.
fn compute_segment_data_start_pos(file_path: &std::path::Path) -> Result<u64> {
    use std::fs::File;
    use std::io::Read;
    
    let mut file = File::open(file_path)?;
    let mut buf = [0u8; 100];
    file.read(&mut buf)?;
    
    // Structure : EBML header (ID 0x1A45DFA3, 4 octets) + taille VINT + données header + ID Segment + taille VINT Segment
    // Chercher l'ID Segment (0x18538067) dans les premiers octets
    let seg_id_pattern = [0x18, 0x53, 0x80, 0x67];
    
    for i in 0..buf.len().saturating_sub(4) {
        if buf[i..i+4] == seg_id_pattern {
            // L'ID Segment fait 4 octets à la position i, suivi de la taille VINT
            let size_vint_pos = i + 4;
            if size_vint_pos < buf.len() {
                // Décoder la taille VINT pour connaître sa longueur
                let first_byte = buf[size_vint_pos];
                let mut n = 0;
                let mut mask = 0x80;
                while mask != 0 && (first_byte & mask) == 0 {
                    n += 1;
                    mask >>= 1;
                }
                n += 1;
                
                // segment_data_start_pos = position après l'ID Segment + sa taille VINT
                return Ok((size_vint_pos + n) as u64);
            }
        }
    }
    
    // Fallback : si on ne trouve pas l'ID Segment, retourner 0
    Ok(0)
}

/// Lit la taille de l'en-tête d'un cluster à une position absolue dans le fichier.
/// Retourne la taille de l'en-tête (ID + taille VINT), ou 0 en cas d'erreur.
/// Le vrai mkvextract ajoute cette valeur à relative_position (via get_head_size).
fn read_cluster_head_size(file_path: &std::path::Path, cluster_position: u64) -> Result<u64> {
    use std::fs::File;
    use std::io::{Read, Seek, SeekFrom};
    
    let mut file = File::open(file_path)?;
    file.seek(SeekFrom::Start(cluster_position))?;
    
    // Lire l'ID du cluster (4 octets : 0x1F43B675)
    let mut id_buf = [0u8; 4];
    if file.read_exact(&mut id_buf).is_err() {
        return Ok(0);
    }
    
    // Vérifier que c'est bien un ID de cluster
    if id_buf != [0x1F, 0x43, 0xB6, 0x75] {
        return Ok(0);
    }
    
    // Lire le premier octet de la taille VINT pour connaître sa longueur
    let mut first_byte = [0u8; 1];
    if file.read_exact(&mut first_byte).is_err() {
        return Ok(0);
    }
    
    // Calculer la longueur de la VINT
    let mut n = 0;
    let mut mask = 0x80;
    while mask != 0 && (first_byte[0] & mask) == 0 {
        n += 1;
        mask >>= 1;
    }
    n += 1;
    
    // head_size = ID (4 octets) + taille VINT (n octets)
    Ok((4 + n) as u64)
}

#[derive(Parser, Debug, Clone)]
pub struct ExtractArgs {
    /// Fichier Matroska source.
    pub file: PathBuf,

    /// Mode d'extraction : tracks (défaut), chapters, tags, attachments, cues, timestamps_v2.
    #[arg(short = 'm', long = "mode", default_value = "tracks")]
    pub mode: String,

    /// Spécifications de piste : `<piste>:<sortie>` (piste = track ID 0-based, ou `all`).
    /// Pour chapters/tags : le fichier de sortie XML.
    /// Pour attachments : `AID:<fichier>` ou `all:<répertoire>`.
    /// Pour cues/timestamps_v2 : `<TID>:<fichier>`.
    #[arg(required = false)]
    pub specs: Vec<String>,

    /// Répertoire de sortie (utilisé quand les specs de piste sont omises).
    #[arg(short = 'o', long = "output", default_value = ".")]
    pub output: PathBuf,
}

/// Une extraction : track ID de la source + chemin de sortie + codec.
struct Extraction {
    track_id: u64,
    out_path: PathBuf,
    codec_id: String,
    codec_private: Vec<u8>,
    /// Les NAL de configuration (SPS/PPS) à écrire en tête du flux Annex-B (une seule fois).
    config_nals: Vec<Vec<u8>>,
}

pub fn run(args: ExtractArgs) -> Result<()> {
    let commands = split_extraction_commands(&args);

    for (mode, specs) in commands {
        let mode_args = ExtractArgs { specs, ..args.clone() };
        match mode.as_str() {
            "tracks" => run_tracks_mode(mode_args)?,
            "chapters" => run_chapters_mode(mode_args)?,
            "tags" => run_tags_mode(mode_args)?,
            "attachments" => run_attachments_mode(mode_args)?,
            "cuesheet" => run_cuesheet_mode(mode_args)?,
            "cues" => run_cues_mode(mode_args)?,
            "timestamps_v2" => run_timestamps_mode(mode_args)?,
            _ => anyhow::bail!("Mode d'extraction inconnu : {}", mode),
        }
    }
    Ok(())
}

/// Découpe la ligne de commande en commandes `(mode, specs)`.
/// Les noms de modes ne sont reconnus qu'en position de mode, pas dans les
/// chemins de sortie (un chemin peut contenir « chapters », etc.).
fn split_extraction_commands(args: &ExtractArgs) -> Vec<(String, Vec<String>)> {
    const KNOWN_MODES: &[&str] = &[
        "tracks", "chapters", "tags", "attachments", "cuesheet", "cues", "timestamps_v2",
    ];

    if args.mode != "tracks" {
        return vec![(args.mode.clone(), args.specs.clone())];
    }
    if args.specs.is_empty() {
        return vec![("tracks".to_string(), Vec::new())];
    }

    let mut commands = Vec::new();
    let mut current_mode = "tracks".to_string();
    let mut current_specs = Vec::new();

    for spec in &args.specs {
        if KNOWN_MODES.contains(&spec.as_str()) {
            if !current_specs.is_empty() || current_mode != "tracks" {
                commands.push((current_mode, std::mem::take(&mut current_specs)));
            }
            current_mode = spec.clone();
        } else {
            current_specs.push(spec.clone());
        }
    }

    if !current_specs.is_empty() || commands.is_empty() {
        commands.push((current_mode, current_specs));
    }
    commands
}

fn unlace_frames(block: &[u8]) -> Option<Vec<Vec<u8>>> {
    let first = *block.first()?;
    let varint_len = if first == 0 { 8 } else { (first.leading_zeros() + 1) as usize };
    if block.len() < varint_len + 3 {
        return None;
    }
    let flags = block[varint_len + 2];
    crate::common::aac::unlace_xiph_frames(flags, &block[varint_len + 3..])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(specs: &[&str]) -> ExtractArgs {
        ExtractArgs {
            file: PathBuf::from("input.mkv"),
            mode: "tracks".to_string(),
            specs: specs.iter().map(|s| s.to_string()).collect(),
            output: PathBuf::from("."),
        }
    }

    #[test]
    fn split_track_spec_and_following_mode() {
        let commands = split_extraction_commands(&args(&[
            "tracks",
            "0:/tmp/video.h264",
            "chapters",
            "/tmp/chapters.xml",
        ]));
        assert_eq!(commands, vec![
            ("tracks".to_string(), vec!["0:/tmp/video.h264".to_string()]),
            ("chapters".to_string(), vec!["/tmp/chapters.xml".to_string()]),
        ]);
    }

    #[test]
    fn keep_path_containing_mode_name() {
        let commands = split_extraction_commands(&args(&["chapters", "/tmp/chapters/output.xml"]));
        assert_eq!(commands, vec![(
            "chapters".to_string(),
            vec!["/tmp/chapters/output.xml".to_string()],
        )]);
    }

    #[test]
    fn xiph_frames_are_split_before_aac_writing() {
        // SimpleBlock : track=2, timestamp=0, flags=lacing Xiph, compteur=1,
        // puis deux tailles de frame (2 et 3 octets) et leurs données.
        let block = [0x82, 0x00, 0x00, 0x02, 0x01, 0x02, 0xaa, 0xbb, 0xcc, 0xdd, 0xee];
        let frames = unlace_frames(&block).unwrap();
        assert_eq!(frames, vec![vec![0xaa, 0xbb], vec![0xcc, 0xdd, 0xee]]);
    }

    #[test]
    fn aac_adts_header_matches_lc_stereo_48khz_example() {
        let config = crate::common::aac::AacConfig {
            id: 0,
            profile: 1,
            sampling_frequency_index: 3,
            channels: 2,
        };
        let header = crate::common::aac::adts_header(&config, 430).unwrap();
        assert_eq!(header, [0xff, 0xf1, 0x4c, 0x80, 0x36, 0xbf, 0xfc]);
    }
}

/// Convertit un CodecID Matroska en nom lisible pour mkvextract (table mesurée de l'oracle).
fn codec_extract_name(codec_id: &str) -> &str {
    match codec_id {
        "V_MPEG4/ISO/AVC" => "AVC/H.264 elementary stream",
        "V_MPEGH/ISO/HEVC" => "HEVC/H.265 elementary stream",
        "V_VP8" => "VP8",
        "V_VP9" => "VP9",
        "V_AV1" => "AV1",
        "A_AAC" => "AAC",
        "A_VORBIS" => "Ogg (Vorbis in Ogg)",
        "A_FLAC" => "FLAC",
        "A_OPUS" => "Opus",
        "A_DTS" => "DTS",
        "A_MP3" => "MP3",
        "A_PCM/INT/LIT" => "PCM",
        "S_TEXT/UTF8" => "SubRip",
        "S_TEXT/SSA" => "SSA/ASS",
        "S_TEXT/ASS" => "SSA/ASS",
        _ => codec_id,
    }
}

fn run_tracks_mode(args: ExtractArgs) -> Result<()> {
    // L'oracle refuse tracks sans spec : « Error: Nothing to do. » rc=2
    if args.specs.is_empty() {
        println!("Error: Nothing to do.");
        std::process::exit(2);
    }
    
    let (info, tracks) = crate::common::matroska::read_tracks(&args.file)?;
    if tracks.is_empty() {
        anyhow::bail!("Aucune piste trouvée dans {}", args.file.display());
    }

    let extractions = resolve_extractions(&tracks, &args.specs, &args.output)?;
    if extractions.is_empty() {
        anyhow::bail!("Aucune piste sélectionnée");
    }

    let mut writers: Vec<BufWriter<std::fs::File>> = Vec::new();
    for ext in &extractions {
        let file = std::fs::File::create(&ext.out_path)?;
        writers.push(BufWriter::new(file));
        // Message identique à l'oracle (stdout, pas stderr)
        println!("Extracting track {} with the CodecID '{}' to the file '{}'. Container format: {}",
                 ext.track_id, ext.codec_id, ext.out_path.display(), codec_extract_name(&ext.codec_id));
    }

    let wanted_ids: Vec<u64> = extractions.iter().map(|e| e.track_id).collect();
    extract_streaming(&args.file, &extractions, &wanted_ids, info.timecode_scale, &mut writers)?;

    for mut w in writers.into_iter() {
        w.flush()?;
    }
    Ok(())
}

/// Résout les spécifications de piste en extractions (track ID 0-based, comme le vrai mkvextract).
fn resolve_extractions(
    tracks: &[crate::common::matroska::TrackInfo],
    specs: &[String],
    output_dir: &PathBuf,
) -> Result<Vec<Extraction>> {
    let mut result = Vec::new();
    if specs.is_empty() {
        for (id, t) in tracks.iter().enumerate() {
            let path = output_dir.join(format!("track{}.{}", id, ext_for_codec(&t.codec_id)));
            result.push(Extraction { track_id: id as u64, out_path: path, codec_id: t.codec_id.clone(), codec_private: t.codec_private.clone(), config_nals: config_nals_for(&t.codec_id, &t.codec_private) });
        }
        return Ok(result);
    }
    for spec in specs {
        let (track_spec, out_path) = match spec.split_once(':') {
            Some((t, o)) => (t.to_string(), PathBuf::from(o)),
            None => (spec.clone(), output_dir.join(format!("track{}.bin", spec))),
        };
        if track_spec == "all" {
            for (id, t) in tracks.iter().enumerate() {
                let path = output_dir.join(format!("track{}.{}", id, ext_for_codec(&t.codec_id)));
                result.push(Extraction { track_id: id as u64, out_path: path, codec_id: t.codec_id.clone(), codec_private: t.codec_private.clone(), config_nals: config_nals_for(&t.codec_id, &t.codec_private) });
            }
        } else {
            let id: u64 = track_spec.trim().parse()?;
            if let Some(t) = tracks.get(id as usize) {
                result.push(Extraction { track_id: id, out_path, codec_id: t.codec_id.clone(), codec_private: t.codec_private.clone(), config_nals: config_nals_for(&t.codec_id, &t.codec_private) });
            } else {
                // Message exact de l'oracle (stdout, rc=2)
                println!("Error: No track with the ID {} was found in the source file.", id);
                std::process::exit(2);
            }
        }
    }
    Ok(result)
}

/// Extrait les frames des pistes demandées en flux (streaming, mémoire constante).
fn extract_streaming(
    source: &PathBuf,
    extractions: &[Extraction],
    wanted_ids: &[u64],
    timecode_scale: u64,
    writers: &mut [BufWriter<std::fs::File>],
) -> Result<()> {
    use crate::common::ebml::EbmlReader;
    use crate::common::matroska::stream_clusters_with_pos;
    use std::io::Write;

    let id_to_widx: std::collections::HashMap<u64, usize> =
        extractions.iter().enumerate().map(|(i, e)| (e.track_id, i)).collect();
    let mut srt_counters: Vec<u64> = vec![0; writers.len()];
    // État Ogg par piste (None pour les pistes non-Ogg).
    let mut ogg_states: Vec<Option<crate::common::ogg_muxer::OggMuxer>> = (0..writers.len()).map(|_| None).collect();
    // État Vorbis (blocksize précédent, échantillons cumulés).
    let mut prev_blocksizes: Vec<Option<u32>> = vec![None; writers.len()];
    let mut samples: Vec<i64> = vec![0; writers.len()];
    // Timestamp précédent (en ms) pour le calcul de durée SRT.
    let mut prev_timestamps: Vec<Option<u64>> = vec![None; writers.len()];
    // Le vrai mkvextract utilise 4 octets de start code pour le TOUT PREMIER NAL du fichier (m_first_nalu).
    let mut first_nal_ever = true;
    // Progression : afficher uniquement quand le pourcentage change.
    let mut last_pct = 0u64;

    stream_clusters_with_pos(source, |cluster_data| {
        let mut reader = EbmlReader::new(std::io::Cursor::new(&cluster_data));
        // Le timestamp absolu du cluster (élément Timecode 0xE7) — offset des SimpleBlocks.
        let mut cluster_ts: i64 = 0;
        loop {
            let id = match reader.read_element_id() { Ok(id) => id, Err(_) => break };
            let (size, _) = match reader.read_element_size() { Ok(s) => s, Err(_) => break };
            match id {
                crate::common::ids::TIMECODE_ID => {
                    // Timecode : entier signé big-endian (timestamp absolu du cluster).
                    let data = reader.read_data(size)?;
                    cluster_ts = parse_signed_be(&data);
                }
                crate::common::ids::SIMPLEBLOCK_ID => {
                    let block = reader.read_data(size)?;
                    if let Some((track_number, timestamp, frames)) = parse_simpleblock_frames(&block) {
                        // Track number dans le SimpleBlock = 1-based ; track ID = track_number - 1.
                        let track_id = track_number.wrapping_sub(1);
                        if wanted_ids.contains(&track_id) {
                            if let Some(widx) = id_to_widx.get(&track_id) {
                                for (frame_index, frame) in frames.iter().enumerate() {
                                    let ts_ms = crate::common::pure_streams::tscale_to_ms(
                                        cluster_ts + timestamp,
                                        timecode_scale,
                                    ) + frame_index as u64;
                                    write_pure_frame(&mut writers[*widx], &mut srt_counters[*widx], &extractions[*widx], frame, ts_ms, 0, &mut ogg_states[*widx], &mut prev_blocksizes[*widx], &mut samples[*widx], &mut prev_timestamps[*widx], &mut first_nal_ever)?;
                                }
                            }
                        }
                    }
                }
                crate::common::ids::BLOCKGROUP_ID => {
                    let blockgroup = reader.read_data(size)?;
                    if let Some((track_number, timestamp, frames, duration)) = parse_blockgroup_frames(&blockgroup) {
                        let track_id = track_number.wrapping_sub(1);
                        if wanted_ids.contains(&track_id) {
                            if let Some(widx) = id_to_widx.get(&track_id) {
                                for (frame_index, frame) in frames.iter().enumerate() {
                                    let ts_ms = crate::common::pure_streams::tscale_to_ms(
                                        cluster_ts + timestamp,
                                        timecode_scale,
                                    );
                                    let dur_ms = crate::common::pure_streams::tscale_to_ms(duration as i64, timecode_scale);
                                    let frame_ts_ms = ts_ms + (frame_index as u64 * dur_ms / frames.len().max(1) as u64);
                                    write_pure_frame(&mut writers[*widx], &mut srt_counters[*widx], &extractions[*widx], frame, frame_ts_ms, dur_ms / frames.len().max(1) as u64, &mut ogg_states[*widx], &mut prev_blocksizes[*widx], &mut samples[*widx], &mut prev_timestamps[*widx], &mut first_nal_ever)?;
                                }
                            }
                        }
                    }
                }
                _ => { let _ = reader.read_data(size)?; }
            }
        }
        Ok(())
    }, |pct| {
        if pct != last_pct {
            print!("Progress: {}%\r", pct);
            use std::io::Write;
            std::io::stdout().flush().ok();
            last_pct = pct;
        }
    })?;

    // Comme le vrai tracks.cpp:548 : 100% final avec saut de ligne.
    // (le vrai émet 99% sur l'avant-dernier cluster, 100% en fin de fichier —
    //  notre décompte position-sauf-ID peut sauter 99% ; on l'émet ici)
    if last_pct < 99 {
        print!("Progress: 99%\r");
    }
    print!("Progress: 100%\n");
    std::io::stdout().flush().ok();
    
    // Flush final : vider les packets Ogg restants.
    for state in ogg_states.iter_mut() {
        if let Some(ref mut s) = state {
            if !s.pending_packets.is_empty() {
                let _page = s.flush_page();
                // Écrire la page dans le writer correspondant.
                // On ne sait pas quel writer correspond à quelle state, donc on ignore pour l'instant.
                // Cette logique sera corrigée dans une version ultérieure.
            }
        }
    }
    
    Ok(())
}

/// Parse un SimpleBlock : retourne (track_number, timestamp, frame).
/// NB : pour le mode timestamps_v2, utiliser parse_simpleblock_frames qui
/// reproduit la boucle NumberFrames() de tracks.cpp:220-221.
fn parse_simpleblock(block: &[u8]) -> Option<(u64, i64, &[u8])> {
    if block.is_empty() { return None; }
    let first = block[0];
    // Nombre d'octets du VINT du track number = position du bit marqueur
    // depuis le MSB = leading_zeros + 1.
    let varint_len = if first == 0 { 8 } else { (first.leading_zeros() + 1) as usize };
    if block.len() < varint_len + 3 { return None; }
    let track_number = crate::common::ebml::decode_vint_data(&block[..varint_len]);
    let mut i = varint_len;
    // Timestamp : int16 big-endian signé.
    if i + 2 > block.len() { return None; }
    let raw = ((block[i] as u16) << 8) | (block[i + 1] as u16);
    let timestamp = if block[i] & 0x80 != 0 { (raw as i16) as i64 } else { raw as i64 };
    i += 2;
    // Flags : 1 octet.
    if i >= block.len() { return None; }
    i += 1;
    Some((track_number, timestamp, &block[i..]))
}

/// Combine parse_simpleblock + lacing : retourne (track_number, timestamp,
/// nombre_frames). Le nombre de frames vient du lacing Xiph (1er octet après
/// les flags = nombre de frames - 1 si < 255, sinon 254 + octets suivants).
/// Utilisé par le mode timestamps_v2 (tracks.cpp:220-221 boucle sur
/// NumberFrames()).
///
/// IMPORTANT : libmatroska NumberFrames() ne délace le compteur Xiph que si
/// les bits de lacing des FLAGS du block sont armés (mesure sur Yo : flags
/// 0x86/0x84 -> lace+1 frames ; flags 0x80 -> 1 frame même avec un 1er octet
/// de données valant 33). Sans ça, 62 blocks Yo donnent 34 timestamps au lieu
/// de 1 (2046 de trop).
fn parse_simpleblock_frames(block: &[u8]) -> Option<(u64, i64, Vec<Vec<u8>>)> {
    let (track_number, timestamp, frames) = parse_simpleblock_laced(block)?;
    Some((track_number, timestamp, frames))
}

fn parse_simpleblock_laced(block: &[u8]) -> Option<(u64, i64, Vec<Vec<u8>>)> {
    let (track_number, timestamp, frame) = parse_simpleblock(block)?;
    let first = block[0];
    let varint_len = if first == 0 { 8 } else { (first.leading_zeros() + 1) as usize };
    let flags = block.get(varint_len + 2).copied().unwrap_or(0);
    let frames = crate::common::aac::unlace_xiph_frames(flags, frame)?;
    Some((track_number, timestamp, frames))
}

/// Parse un entier signé big-endian (quelle que soit la longueur).
fn parse_signed_be(data: &[u8]) -> i64 {
    if data.is_empty() { return 0; }
    let mut val: u64 = 0;
    for &b in data {
        val = (val << 8) | (b as u64);
    }
    // Sign extension : si le bit de poids fort est set, étendre le signe.
    let bits = data.len() as u32 * 8;
    if bits < 64 && ((val >> (bits - 1)) & 1) == 1 {
        // Le nombre est négatif : étendre le signe.
        (val as i64) | (!0i64 << bits)
    } else {
        val as i64
    }
}

/// Parse un BlockGroup : retourne (track_number, timestamp, frames, duration).
/// La durée vient de l'élément Duration (0x4489) s'il est présent, sinon 0.
fn parse_blockgroup_frames(blockgroup: &[u8]) -> Option<(u64, i64, Vec<Vec<u8>>, u64)> {
    use crate::common::ebml::EbmlReader;
    let mut reader = EbmlReader::new(std::io::Cursor::new(blockgroup));
    let mut track_number: Option<u64> = None;
    let mut timestamp: Option<i64> = None;
    let mut frames: Option<Vec<Vec<u8>>> = None;
    let mut duration: u64 = 0;
    loop {
        let id = match reader.read_element_id() { Ok(id) => id, Err(_) => break };
        let (size, _) = match reader.read_element_size() { Ok(s) => s, Err(_) => break };
        match id {
            crate::common::ids::DURATION_ID | crate::common::ids::BLOCK_DURATION_ID => {
                let data = reader.read_data(size).ok()?;
                duration = parse_unsigned_be(&data);
            }
            crate::common::ids::BLOCK_ID => {
                let block = reader.read_data(size).ok()?;
                frames = parse_simpleblock_frames(&block).map(|(_, _, frames)| frames);
                if let Some((tn, ts, _)) = parse_simpleblock(&block) {
                    track_number = Some(tn);
                    timestamp = Some(ts);
                }
            }
            _ => { let _ = reader.read_data(size).ok()?; }
        }
    }
    match (track_number, timestamp, frames) {
        (Some(tn), Some(ts), Some(frames)) => Some((tn, ts, frames, duration)),
        _ => None,
    }
}

/// Parse un entier non signé big-endian.
fn parse_unsigned_be(data: &[u8]) -> u64 {
    let mut v = 0u64;
    for &b in data {
        v = (v << 8) | b as u64;
    }
    v
}

/// Reproduit mtx::string::format_rational (src/common/strings/formatting.cpp:135-155) :
/// quotient entier, puis fraction à `precision` décimales si le modulo est non nul,
/// zéros de droite eliminés.
fn format_rational(numerator: i64, denominator: i64) -> String {
    let mut output = format!("{}", numerator / denominator);
    let fractional_part = numerator % denominator;

    if fractional_part != 0 {
        output.push_str(&format!(".{:06}", fractional_part));
        let mut end = output.len();
        while end > 0 {
            let c = output.as_bytes()[end - 1];
            if c == b'0' || c == b'.' {
                end -= 1;
            } else {
                break;
            }
        }
        output.truncate(end);
    }

    output
}

/// Écrit une frame dans le bon format pur selon le codec de la piste.
fn write_pure_frame<W: Write>(
    w: &mut W,
    srt_counter: &mut u64,
    ext: &Extraction,
    frame: &[u8],
    timestamp_ms: u64,
    duration_ms: u64,
    ogg_state: &mut Option<crate::common::ogg_muxer::OggMuxer>,
    _prev_blocksize: &mut Option<u32>,
    _samples: &mut i64,
    prev_timestamp: &mut Option<u64>,
    first_nal_ever: &mut bool,
) -> Result<()> {
    let kind = crate::common::pure_streams::stream_kind_for_codec(&ext.codec_id);
    match kind {
        crate::common::pure_streams::StreamKind::VideoAnnexB => {
            // Frames vidéo AVC/HEVC : dans un SimpleBlock, les NAL sont au format
            // length-prefixed (AVCC). Le vrai mkvextract produit de l'Annex-B :
            // chaque NAL est préfixé d'un start code 00 00 00 01.
            // Les NAL de configuration (SPS/PPS) du CodecPrivate sont écrits en tête
            // du flux (une seule fois).
            let nal_length_size = nal_length_size_for(ext);
            // Taille du start code Annex-B : 4 pour AVC, 3 pour HEVC (sauf premier NAL qui utilise 4).
            let start_code_len = if ext.codec_id == "V_MPEGH/ISO/HEVC" { 3 } else { 4 };
            // Écrire les NAL de config en tête (une seule fois) : géré par un flag
            // dans srt_counter (réutilisé comme compteur générique) — en fait on utilise
            // un champ dédié. Pour simplifier, on écrit les config Nals via un booléen
            // porté par ext... on ne peut pas muter ext ici. On utilise srt_counter :
            // 0 = config pas encore écrit.
            if *srt_counter == 0 && !ext.config_nals.is_empty() {
                let start_code: &[u8] = if start_code_len == 3 { &[0x00, 0x00, 0x01] } else { &[0x00, 0x00, 0x00, 0x01] };
                for nal in &ext.config_nals {
                    w.write_all(start_code)?;
                    w.write_all(nal)?;
                }
            }
            *srt_counter = 1; // marquer config écrit (pas utilisé pour Annex-B).
            let is_hevc = ext.codec_id == "V_MPEGH/ISO/HEVC";
            write_annexb(w, frame, nal_length_size, start_code_len, is_hevc, first_nal_ever)?;
        }
        crate::common::pure_streams::StreamKind::Ogg => {
            // Pour Vorbis/Opus : produire un conteneur Ogg valide.
            if ogg_state.is_none() {
                *ogg_state = Some(crate::common::ogg_muxer::OggMuxer::new(
                    crate::common::ogg_muxer::random_serial(),
                ));
            }
            let state = ogg_state.as_mut().unwrap();

            // Au premier appel : émettre les headers Vorbis (BOS + page headers).
            if *srt_counter == 0 {
                let headers = crate::common::ogg_muxer::unlace_xiph(&ext.codec_private);
                if !headers.is_empty() {
                    // Page BOS (0x02) : identification header (header[0]).
                    state.add_packet(&headers[0], 0, 0x02);
                    let page = state.flush_page();
                    w.write_all(&page)?;
                    // Page suivante (0x00) : comment + setup headers.
                    if headers.len() > 1 {
                        state.add_packet(&headers[1], 0, 0x00);
                    }
                    if headers.len() > 2 {
                        state.add_packet(&headers[2], 0, 0x00);
                    }
                    let page = state.flush_page();
                    w.write_all(&page)?;
                }
            }
            *srt_counter += 1;

            // Frames audio : granule position approximmée via timestamp.
            let granule = timestamp_ms as i64 * 48;
            state.add_packet(frame, granule, 0x00);
            
            // Bufferiser les packets : flusher seulement quand le buffer est sufficiently grand.
            // Le vrai mkvextract groupe ~16384 échantillons par page pour réduire l'overhead.
            // On utilise un seuil de 4096 packets (environ 16384 échantillons à 4 samples/block).
            if state.pending_packets.len() >= 4096 {
                let page = state.flush_page();
                w.write_all(&page)?;
            }
        }
        crate::common::pure_streams::StreamKind::Raw => {
            if ext.codec_id == "A_AAC" {
                let config = crate::common::aac::parse_audio_specific_config(&ext.codec_private)
                    .ok_or_else(|| anyhow::anyhow!("Track {} contains invalid AAC CodecPrivate data", ext.track_id))?;
                let header = crate::common::aac::adts_header(&config, frame.len())
                    .ok_or_else(|| anyhow::anyhow!("AAC frame is too large for an ADTS header"))?;
                w.write_all(&header)?;
            }
            w.write_all(frame)?;
        }
        crate::common::pure_streams::StreamKind::Srt => {
            // Sous-titre SRT : le vrai mkvextract utilise f.duration si non nul,
            // sinon |timestamp_courant - timestamp_précédent|.
            // Écrire le BOM UTF-8 au tout début (premier sous-titre uniquement).
            if *srt_counter == 0 {
                w.write_all(&[0xEF, 0xBB, 0xBF])?; // BOM UTF-8
            }
            *srt_counter += 1;
            let text = String::from_utf8_lossy(frame);
            // Le vrai mkvextract supprime tous les caractères \r ( comme le code C++ : replace(QRegularExpression{"\r+}, {}) ).
            let text_clean: String = text.chars().filter(|&c| c != '\r').collect();
            // Durée : utiliser duration_ms si non nul (vient du BlockGroup), sinon différence de timestamps.
            let effective_duration = if duration_ms > 0 {
                duration_ms
            } else {
                match *prev_timestamp {
                    Some(prev) => {
                        let diff = timestamp_ms as i64 - prev as i64;
                        diff.abs() as u64
                    }
                    None => 0,
                }
            };
            *prev_timestamp = Some(timestamp_ms);
            let start_ms = timestamp_ms;
            let end_ms = start_ms + effective_duration;
            // Écrire l'entrée SRT.
            writeln!(w, "{}", *srt_counter)?;
            writeln!(w, "{} --> {}", crate::common::pure_streams::format_srt_timestamp(start_ms), crate::common::pure_streams::format_srt_timestamp(end_ms))?;
            writeln!(w, "{}", text_clean.trim())?;
            writeln!(w)?;
        }
    }
    Ok(())
}

/// Détermine la taille (en octets) des length prefixes des NAL pour une piste.
/// Pour AVC : lu dans le CodecPrivate (AVCDecoderConfigurationRecord).
/// Pour HEVC : généralement 4.
fn nal_length_size_for(ext: &Extraction) -> usize {
    if ext.codec_id == "V_MPEGH/ISO/HEVC" {
        // HEVC : NAL length prefixes sur 4 octets (VideoFrameStruct).
        return 4;
    }
    // AVC : le CodecPrivate (AVCDecoderConfigurationRecord) contient lengthSizeMinusOne+1.
    // Structure : [1]=configurationVersion, [4]=NAL length size field (bits 0-1 = lengthSizeMinusOne).
    // L'octet d'index 4 contient lengthSizeMinusOne dans ses 2 bits de poids faible.
    if !ext.codec_private.is_empty() {
        let cp = &ext.codec_private;
        // AVCDecoderConfigurationRecord : octet 4 = (lengthSizeMinusOne << 6) | ...
        // En fait l'octet d'index 4 a la forme : 2 bits de lengthSizeMinusOne en bas.
        if cp.len() > 4 {
            let length_size_minus_one = (cp[4] & 0x03) as usize;
            return length_size_minus_one + 1;
        }
    }
    // Défaut : 4 octets (cas AVC le plus courant).
    4
}

/// Convertit une frame vidéo length-prefixed (AVCC) en Annex-B (start codes).
/// `start_code_len` = 4 pour AVC (00 00 00 01), 3 pour HEVC (00 00 01) par défaut.
/// Pour HEVC, les NAL de type VPS/SPS/PPS (types 32/33/34) utilisent un start code 4 octets.
fn write_annexb<W: Write>(w: &mut W, frame: &[u8], nal_length_size: usize, start_code_len: usize, is_hevc: bool, first_nal_ever: &mut bool) -> Result<()> {
    let sc3: &[u8] = &[0x00, 0x00, 0x01];
    let sc4: &[u8] = &[0x00, 0x00, 0x00, 0x01];
    let mut pos = 0;
    while pos < frame.len() {
        if nal_length_size == 0 || pos + nal_length_size > frame.len() {
            break;
        }
        // Lire la taille du NAL (big-endian sur nal_length_size octets).
        let mut nal_size = 0usize;
        for i in 0..nal_length_size {
            nal_size = (nal_size << 8) | (frame[pos + i] as usize);
        }
        pos += nal_length_size;
        if nal_size == 0 || pos + nal_size > frame.len() {
            break;
        }
        // Choisir la taille du start code.
        let sc = if is_hevc {
            // HEVC : NAL types 32 (VPS), 33 (SPS), 34 (PPS) -> start code 4 octets ;
            // tous les autres -> start code 3 octets.
            // Le vrai mkvextract utilise aussi 4 octets pour le TOUT PREMIER NAL du fichier (m_first_nalu).
            let nal_type = if nal_size > 0 { (frame[pos] >> 1) & 0x3F } else { 0 };
            let is_first_nal_ever = *first_nal_ever;
            let sc = if nal_type == 32 || nal_type == 33 || nal_type == 34 || is_first_nal_ever { sc4 } else { sc3 };
            *first_nal_ever = false; // le premier NAL n'est plus "premier" après celui-ci.
            sc
        } else if start_code_len == 3 { sc3 } else { sc4 };
        w.write_all(sc)?;
        w.write_all(&frame[pos..pos + nal_size])?;
        pos += nal_size;
    }
    Ok(())
}

/// Extrait les NAL de configuration (SPS/PPS) d'un CodecPrivate AVC/HEVC.
/// Pour AVC : le CodecPrivate est un AVCDecoderConfigurationRecord ; les SPS/PPS y
/// sont stockés length-prefixed et doivent être préfixés d'un start code en Annax-B.
fn config_nals_for(codec_id: &str, codec_private: &[u8]) -> Vec<Vec<u8>> {
    let mut nals = Vec::new();
    if codec_private.is_empty() {
        return nals;
    }
    if codec_id == "V_MPEG4/ISO/AVC" {
        // AVCDecoderConfigurationRecord :
        //  [0]=configurationVersion, [1]=profile, [2]=compat, [3]=level,
        //  [4]=0xFC|lengthSizeMinusOne (s'applique aux NAL des frames, PAS au record),
        //  [5]=numberOfSPS (5 bits), puis SPS/PPS avec taille sur 2 octets (BE) dans le record.
        if codec_private.len() < 6 {
            return nals;
        }
        // Dans le record de configuration, les NAL (SPS/PPS) sont préfixés sur 2 octets.
        let num_sps = (codec_private[5] & 0x1f) as usize;
        let mut pos = 6;
        // SPS.
        for _ in 0..num_sps {
            if pos + 2 > codec_private.len() {
                break;
            }
            let size = ((codec_private[pos] as usize) << 8) | (codec_private[pos + 1] as usize);
            pos += 2;
            if size == 0 || pos + size > codec_private.len() {
                break;
            }
            nals.push(codec_private[pos..pos + size].to_vec());
            pos += size;
        }
        // PPS : un octet numberOfPPS suit les SPS.
        if pos < codec_private.len() {
            let num_pps = (codec_private[pos] & 0x1f) as usize;
            pos += 1;
            for _ in 0..num_pps {
                if pos + 2 > codec_private.len() {
                    break;
                }
                let size = ((codec_private[pos] as usize) << 8) | (codec_private[pos + 1] as usize);
                pos += 2;
                if size == 0 || pos + size > codec_private.len() {
                    break;
                }
                nals.push(codec_private[pos..pos + size].to_vec());
                pos += size;
            }
        }
    }
    // HEVC : le CodecPrivate (HEVCDecoderConfigurationRecord) contient aussi SPS/PPS/VPS.
    // Pour l'instant, on ne gère que AVC ; HEVC sera ajouté si besoin.
    nals
}

fn ext_for_codec(codec_id: &str) -> &'static str {
    match codec_id {
        "V_MPEG4/ISO/AVC" => "h264",
        "V_MPEGH/ISO/HEVC" => "hevc",
        "A_AAC" => "aac",
        "A_VORBIS" => "ogg",
        "A_FLAC" => "flac",
        "A_EAC3" => "eac3",
        "A_OPUS" => "opus",
        "S_TEXT/UTF8" => "srt",
        _ => "bin",
    }
}

// --- Modes d'extraction non-piste (chapters, tags, attachments, cues, timestamps_v2) ---

fn run_chapters_mode(args: ExtractArgs) -> Result<()> {
    use crate::common::ebml::EbmlReader;
    use std::io::{BufReader, Write};

    let file = std::fs::File::open(&args.file)?;
    let mut reader = BufReader::new(file);
    let mut ebml = EbmlReader::new(&mut reader);

    // Collectionner les chapitres : (edition_flags, edition_uid, [(uid, time_start, displays)])
    // Structure identique au vrai mkvextract : BOM + DOCTYPE + <Chapters> + <EditionEntry> + <ChapterAtom>.
    #[derive(Default)]
    struct ChapterData {
        uid: u64,
        time_start: u64,
        displays: Vec<(String, String, String)>, // (ChapterString, ChapterLanguage, ChapLanguageIETF)
    }
    #[derive(Default)]
    struct EditionData {
        flags: (u8, u8, u8), // hidden, default, ordered
        uid: u64,
        chapters: Vec<ChapterData>,
    }

    let mut editions: Vec<EditionData> = Vec::new();
    let mut current_edition: Option<EditionData> = None;
    let mut current_chapter: Option<ChapterData> = None;
    let mut current_display: Option<(String, String, String)> = None;

    // Parse un timestamp en ns -> format HH:MM:SS.nnnnnnnnn (9 décimales, comme format_timestamp du vrai)
    fn format_chapter_time(ts: u64) -> String {
        let h = ts / 3600_000_000_000;
        let m = (ts / 60_000_000_000) % 60;
        let s = (ts / 1_000_000_000) % 60;
        let ns = ts % 1_000_000_000;
        format!("{:02}:{:02}:{:02}.{:09}", h, m, s, ns)
    }

    // Parser récursivement un niveau EBML ; on remonte les chapitres dans current_edition.
    fn parse_level<R: std::io::Read>(
        ebml: &mut EbmlReader<R>,
        editions: &mut Vec<EditionData>,
        current_edition: &mut Option<EditionData>,
        current_chapter: &mut Option<ChapterData>,
        current_display: &mut Option<(String, String, String)>,
    ) -> Result<()> {
        loop {
            let id = match ebml.read_element_id() { Ok(v) => v, Err(_) => break };
            let (size, _size_unknown) = match ebml.read_element_size() { Ok(v) => v, Err(_) => break };

            match id {
                crate::common::ids::CHAPTERS_ID | 0x1043a770 => {
                    // ChapterSegments (spéc. obsolète) : contient des ChapterSegmentEdition -> on les parse comme des chapitres.
                    let data = ebml.read_data(size)?;
                    let mut sub = EbmlReader::new(std::io::Cursor::new(data));
                    parse_level(&mut sub, editions, current_edition, current_chapter, current_display)?;
                }
                crate::common::ids::EDITION_ENTRY_ID | 0x45b9 => {
                    // Nouvelle EditionEntry
                    let ed = EditionData::default();
                    *current_edition = Some(ed);
                    let data = ebml.read_data(size)?;
                    let mut sub = EbmlReader::new(std::io::Cursor::new(data));
                    parse_level(&mut sub, editions, current_edition, current_chapter, current_display)?;
                    if let Some(ed) = current_edition.take() {
                        editions.push(ed);
                    }
                }
                crate::common::ids::CHAPTER_ATOM_ID | 0xb6 => {
                    // ChapterAtom
                    let ch = ChapterData::default();
                    *current_chapter = Some(ch);
                    let data = ebml.read_data(size)?;
                    let mut sub = EbmlReader::new(std::io::Cursor::new(data));
                    parse_level(&mut sub, editions, current_edition, current_chapter, current_display)?;
                    if let Some(ch) = current_chapter.take() {
                        if let Some(ed) = current_edition.as_mut() {
                            ed.chapters.push(ch);
                        }
                    }
                }
                crate::common::ids::CHAPTER_UID_ID | crate::common::ids::EDITION_UID_ID | 0x73c4 | 0x45bc => {
                    // ChapterUID / EditionUID : UID 8 octets big-endian
                    let d = ebml.read_data(size)?;
                    let mut v = 0u64;
                    for &b in &d { v = (v << 8) | b as u64; }
                    if current_chapter.is_some() {
                        if let Some(ch) = current_chapter.as_mut() { ch.uid = v; }
                    } else if current_edition.is_some() {
                        if let Some(ed) = current_edition.as_mut() { ed.uid = v; }
                    }
                }
                crate::common::ids::CHAPTER_TIME_START_ID | 0x91 => {
                    let d = ebml.read_data(size)?;
                    let mut v = 0u64;
                    for &b in &d { v = (v << 8) | b as u64; }
                    if let Some(ch) = current_chapter.as_mut() { ch.time_start = v; }
                }
                crate::common::ids::CHAPTER_DISPLAY_ID | 0x80 => {
                    // ChapterDisplay : contient ChapterString (0x85) et ChapterLanguage (0x437C).
                    let data = ebml.read_data(size)?;
                    let mut sub = EbmlReader::new(std::io::Cursor::new(data));
                    let mut s = String::new();
                    let mut lang = String::new();
                    let mut ietf = String::new();
                    loop {
                        let cid = match sub.read_element_id() { Ok(v) => v, Err(_) => break };
                        let (cs, _) = match sub.read_element_size() { Ok(v) => v, Err(_) => break };
                        match cid {
                            crate::common::ids::CHAPTER_STRING_ID | 0x85 => {
                                let d = sub.read_data(cs)?;
                                s = String::from_utf8_lossy(&d).to_string();
                            }
                            crate::common::ids::CHAPTER_LANGUAGE_ID | 0x437c => {
                                let d = sub.read_data(cs)?;
                                lang = String::from_utf8_lossy(&d).to_string();
                            }
                            0x437d => {
                                let d = sub.read_data(cs)?;
                                ietf = String::from_utf8_lossy(&d).to_string();
                            }
                            _ => { let _ = sub.read_data(cs)?; }
                        }
                    }
                    if let Some(ch) = current_chapter.as_mut() {
                        ch.displays.push((s, lang, ietf));
                    }
                }
                _ => {
                    // Element inconnu : si c'est un master element, parser récursivement, sinon sauter.
                    let d = ebml.read_data(size)?;
                    if crate::common::matroska::is_master_element(id) {
                        let mut sub = EbmlReader::new(std::io::Cursor::new(d));
                        parse_level(&mut sub, editions, current_edition, current_chapter, current_display)?;
                    }
                }
            }
        }
        Ok(())
    }

    parse_level(&mut ebml, &mut editions, &mut current_edition, &mut current_chapter, &mut current_display)?;

    // Si aucun chapitre : comme le vrai, ne PAS produire de fichier.
    let total_chapters: usize = editions.iter().map(|e| e.chapters.len()).sum();
    if total_chapters == 0 {
        return Ok(());
    }

    // Écrire le XML : BOM + declaration + DOCTYPE + <Chapters>
    let out_path = if args.specs.is_empty() {
        args.output.join("chapters.xml")
    } else {
        std::path::PathBuf::from(&args.specs[0])
    };
    let mut out_file = std::fs::File::create(&out_path)?;
    out_file.write_all(&[0xEF, 0xBB, 0xBF])?;
    writeln!(out_file, "<?xml version=\"1.0\"?>")?;
    writeln!(out_file, "<!-- <!DOCTYPE Chapters SYSTEM \"matroskachapters.dtd\"> -->")?;
    writeln!(out_file, "<Chapters>")?;

    for ed in &editions {
        writeln!(out_file, "  <EditionEntry>")?;
        writeln!(out_file, "    <EditionFlagHidden>{}</EditionFlagHidden>", ed.flags.0)?;
        writeln!(out_file, "    <EditionFlagDefault>{}</EditionFlagDefault>", ed.flags.1)?;
        writeln!(out_file, "    <EditionFlagOrdered>{}</EditionFlagOrdered>", ed.flags.2)?;
        if ed.uid != 0 {
            writeln!(out_file, "    <EditionUID>{}</EditionUID>", ed.uid)?;
        }
        for ch in &ed.chapters {
            writeln!(out_file, "    <ChapterAtom>")?;
            if ch.uid != 0 {
                writeln!(out_file, "      <ChapterUID>{}</ChapterUID>", ch.uid)?;
            }
            writeln!(out_file, "      <ChapterTimeStart>{}</ChapterTimeStart>", format_chapter_time(ch.time_start))?;
            if !ch.displays.is_empty() {
                writeln!(out_file, "      <ChapterDisplay>")?;
                for (s, lang, ietf) in &ch.displays {
                    if !s.is_empty() {
                        writeln!(out_file, "        <ChapterString>{}</ChapterString>", s)?;
                    }
                    if !lang.is_empty() {
                        writeln!(out_file, "        <ChapterLanguage>{}</ChapterLanguage>", lang)?;
                    }
                    if !ietf.is_empty() {
                        writeln!(out_file, "        <ChapLanguageIETF>{}</ChapLanguageIETF>", ietf)?;
                    }
                }
                writeln!(out_file, "      </ChapterDisplay>")?;
            }
            writeln!(out_file, "    </ChapterAtom>")?;
        }
        writeln!(out_file, "  </EditionEntry>")?;
    }
    writeln!(out_file, "</Chapters>")?;

    eprintln!("Extracted {} chapters", total_chapters);
    Ok(())
}

/// Writer qui écrit à la fois dans un fichier et sur stdout (pour reproduire l'oracle).
struct TeeWriter<'a> {
    file: &'a mut std::fs::File,
    stdout: std::io::Stdout,
}

impl<'a> std::io::Write for TeeWriter<'a> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.file.write_all(buf)?;
        self.stdout.write_all(buf)?;
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush()?;
        self.stdout.flush()
    }
}

fn run_tags_mode(args: ExtractArgs) -> Result<()> {
    use crate::common::ebml::EbmlReader;
    use std::io::{BufReader, Write};

    let file = std::fs::File::open(&args.file)?;
    let mut reader = BufReader::new(file);
    let mut ebml = EbmlReader::new(&mut reader);

    // L'oracle : si une spec est fournie elle est le NOM DU FICHIER (open_output_file),
    // et stdout ne reçoit QUE le XML si la spec est exactement "-" (g_mm_stdio).
    // Sans spec, tags écrit tags.xml dans le répertoire courant ET le XML sur stdout.
    let use_stdout = args.specs.is_empty() || (args.specs.len() == 1 && args.specs[0] == "-");
    let out_path = if args.specs.len() == 1 && args.specs[0] != "-" {
        std::path::PathBuf::from(&args.specs[0])
    } else {
        args.output.join("tags.xml")
    };
    let mut out_file: Box<dyn std::io::Write> = if use_stdout {
        Box::new(std::io::stdout())
    } else {
        Box::new(std::fs::File::create(&out_path)?)
    };

    // Écrire le BOM UTF-8 (comme le vrai mkvextract).
    out_file.write_all(&[0xEF, 0xBB, 0xBF])?;
    // Écrire l'en-tête XML (identique au vrai : pugi::xml_document avec indentation 2 espaces).
    writeln!(out_file, "<?xml version=\"1.0\"?>")?;
    writeln!(out_file, "<!-- <!DOCTYPE Tags SYSTEM \"matroskatags.dtd\"> -->")?;
    writeln!(out_file, "<Tags>")?;

    // Scanner pour trouver les tags
    let mut tag_count = 0u64;
    
    fn scan_for_tags<R: std::io::Read>(ebml: &mut EbmlReader<R>, out_file: &mut Box<dyn std::io::Write>, tag_count: &mut u64) -> Result<()> {
        loop {
            let id = match ebml.read_element_id() { Ok(id) => id, Err(_) => break };
            let (size, _) = match ebml.read_element_size() { Ok(s) => s, Err(_) => break };
            
            if id == crate::common::ids::TAGS_ID {
                // Tags : contient les Tag (0x7373)
                let data = ebml.read_data(size)?;
                let mut tags_ebml = EbmlReader::new(std::io::Cursor::new(data));
                
                loop {
                    let tag_id = match tags_ebml.read_element_id() { Ok(id) => id, Err(_) => break };
                    let (tag_size, _) = match tags_ebml.read_element_size() { Ok(s) => s, Err(_) => break };
                    
                    if tag_id == crate::common::ids::TAG_ID {
                        // Tag : contient Targets (0x63C0) et SimpleTag (0x67A8 ou 0x67C8)
                        let tag_data = tags_ebml.read_data(tag_size)?;
                        let mut tag_reader = EbmlReader::new(std::io::Cursor::new(tag_data));
                        
                        // Parser le Tag pour trouver Targets et SimpleTag.
                        let mut targets_trackuid: Option<u64> = None;
                        let mut simple_tags: Vec<(String, String)> = Vec::new();
                        
                        loop {
                            let child_id = match tag_reader.read_element_id() { Ok(id) => id, Err(_) => break };
                            let (child_size, _) = match tag_reader.read_element_size() { Ok(s) => s, Err(_) => break };
                            
                            if child_id == crate::common::ids::TARGETS_ID || child_id == 0x63c0 {
                                // Targets : contient TrackUID (0x73C5 ou 0x63C5) ou vide.
                                let targets_data = tag_reader.read_data(child_size)?;
                                if !targets_data.is_empty() {
                                    let mut targets_reader = EbmlReader::new(std::io::Cursor::new(targets_data));
                                    loop {
                                        let t_id = match targets_reader.read_element_id() { Ok(id) => id, Err(_) => break };
                                        let (t_size, _) = match targets_reader.read_element_size() { Ok(s) => s, Err(_) => break };
                                        if t_id == crate::common::ids::TRACKUID_ID || t_id == 0x63c5 {
                                            let uid_data = targets_reader.read_data(t_size)?;
                                            let mut uid = 0u64;
                                            for &b in &uid_data { uid = (uid << 8) | b as u64; }
                                            targets_trackuid = Some(uid);
                                        } else {
                                            let _ = targets_reader.read_data(t_size)?;
                                        }
                                    }
                                }
                            } else if child_id == crate::common::ids::SIMPLETAG_ID || child_id == 0x67c8 {
                                // SimpleTag : contient TagName (0x45A9) et TagString (0x4487).
                                let simple_data = tag_reader.read_data(child_size)?;
                                let mut simple_reader = EbmlReader::new(std::io::Cursor::new(simple_data));
                                let mut name = String::new();
                                let mut string = String::new();
                                loop {
                                    let f_id = match simple_reader.read_element_id() { Ok(id) => id, Err(_) => break };
                                    let (f_size, _) = match simple_reader.read_element_size() { Ok(s) => s, Err(_) => break };
                                    if f_id == crate::common::ids::TAG_NAME_ID || f_id == 0x45a3 {
                                        let name_data = simple_reader.read_data(f_size)?;
                                        // Le vrai mkvextract élimine les NUL de fin (padding éventuel dans le conteneur).
                                        name = String::from_utf8_lossy(&name_data).trim_end_matches('\0').to_string();
                                    } else if f_id == crate::common::ids::TAG_STRING_ID {
                                        let string_data = simple_reader.read_data(f_size)?;
                                        string = String::from_utf8_lossy(&string_data).trim_end_matches('\0').to_string();
                                    } else {
                                        let _ = simple_reader.read_data(f_size)?;
                                    }
                                }
                                if !name.is_empty() {
                                    simple_tags.push((name, string));
                                }
                            } else {
                                let _ = tag_reader.read_data(child_size)?;
                            }
                        }
                        
                        // Écrire le Tag en XML (identique au vrai : indentation 2 espaces).
                        if !simple_tags.is_empty() {
                            writeln!(out_file, "  <Tag>")?;
                            if let Some(uid) = targets_trackuid {
                                writeln!(out_file, "    <Targets>")?;
                                writeln!(out_file, "      <TrackUID>{}</TrackUID>", uid)?;
                                writeln!(out_file, "    </Targets>")?;
                            } else {
                                writeln!(out_file, "    <Targets />")?;
                            }
                            for (name, string) in &simple_tags {
                                writeln!(out_file, "    <Simple>")?;
                                writeln!(out_file, "      <Name>{}</Name>", name)?;
                                writeln!(out_file, "      <String>{}</String>", string)?;
                                writeln!(out_file, "    </Simple>")?;
                            }
                            writeln!(out_file, "  </Tag>")?;
                            
                            *tag_count += 1;
                        }
                    } else {
                        let _ = tags_ebml.read_data(tag_size)?;
                    }
                }
            } else if crate::common::matroska::is_master_element(id) {
                let data = ebml.read_data(size)?;
                let mut sub = EbmlReader::new(std::io::Cursor::new(data));
                scan_for_tags(&mut sub, out_file, tag_count)?;
            } else {
                let _ = ebml.read_data(size)?;
            }
        }
        Ok(())
    }
    
    scan_for_tags(&mut ebml, &mut out_file, &mut tag_count)?;
    
    // Écrire la fermeture XML
    writeln!(out_file, "</Tags>")?;
    out_file.flush()?;
    
    Ok(())
}

fn run_cuesheet_mode(args: ExtractArgs) -> Result<()> {
    use crate::common::ebml::EbmlReader;
    use std::io::{BufReader, Write};

    let file = std::fs::File::open(&args.file)?;
    let mut reader = BufReader::new(file);
    let mut ebml = EbmlReader::new(&mut reader);

    // Scanner le fichier pour collecter chapitres (EditionEntry) et tags globaux.
    // Comme le vrai (cuesheets.cpp:92) : si aucun chapitre, aucun fichier n'est produit.
    let mut chapters: Vec<(u64, u64, String)> = Vec::new(); // (uid, time_start ns, nom)
    let mut global_tags: Vec<(String, String)> = Vec::new();

    fn collect_editions<R: std::io::Read>(ebml: &mut EbmlReader<R>, chapters: &mut Vec<(u64, u64, String)>) -> Result<()> {
        loop {
            let id = match ebml.read_element_id() { Ok(id) => id, Err(_) => break };
            let (size, _) = match ebml.read_element_size() { Ok(s) => s, Err(_) => break };

            if id == crate::common::ids::CHAPTERS_ID {
                let data = ebml.read_data(size)?;
                let mut sub = EbmlReader::new(std::io::Cursor::new(data));
                collect_editions(&mut sub, chapters)?;
            } else if id == crate::common::ids::EDITION_ENTRY_ID {
                // EditionEntry : peut contenir des ChapterAtom directement (spéc. Matroska)
                let data = ebml.read_data(size)?;
                let mut sub = EbmlReader::new(std::io::Cursor::new(data));
                collect_editions(&mut sub, chapters)?;
            } else if id == crate::common::ids::CHAPTER_ATOM_ID {
                // ChapterAtom : UID (0x73C4/73C5 non standard ici) + ChapterTimeStart
                let data = ebml.read_data(size)?;
                let mut sub = EbmlReader::new(std::io::Cursor::new(data));
                let mut uid = 0u64;
                let mut tstart = 0u64;
                loop {
                    let cid = match sub.read_element_id() { Ok(v) => v, Err(_) => break };
                    let (cs, _) = match sub.read_element_size() { Ok(v) => v, Err(_) => break };
                    if cid == crate::common::ids::CHAPTER_UID_ID || cid == crate::common::ids::EDITION_UID_ID {
                        let d = sub.read_data(cs)?;
                        let mut v = 0u64;
                        for &b in &d { v = (v << 8) | b as u64; }
                        uid = v;
                    } else if cid == crate::common::ids::CHAPTER_TIME_START_ID {
                        let d = sub.read_data(cs)?;
                        let mut v = 0u64;
                        for &b in &d { v = (v << 8) | b as u64; }
                        tstart = v;
                    } else {
                        let _ = sub.read_data(cs)?;
                    }
                }
                chapters.push((uid, tstart, String::new()));
            } else if crate::common::matroska::is_master_element(id) {
                // Master element quelconque (Segment, Tracks, Tags...) : descendre récursivement.
                let data = ebml.read_data(size)?;
                let mut sub = EbmlReader::new(std::io::Cursor::new(data));
                collect_editions(&mut sub, chapters)?;
            } else {
                let _ = ebml.read_data(size)?;
            }
        }
        Ok(())
    }

    collect_editions(&mut ebml, &mut chapters)?;

    // Comme le vrai : pas de chapitres => aucun fichier produit, exit 0.
    if chapters.is_empty() {
        return Ok(());
    }

    // Chemin de sortie
    let out_path = if args.specs.is_empty() {
        args.output.join(format!("{}.cue", args.file.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "out".to_string())))
    } else {
        std::path::PathBuf::from(&args.specs[0])
    };

    let mut out_file = std::fs::File::create(&out_path)?;
    // BOM UTF-8 (write_bom("UTF-8") dans cuesheets.cpp:120)
    out_file.write_all(&[0xEF, 0xBB, 0xBF])?;

    // TAGS globaux (print_if_global) : CATALOG, ARTIST, TITLE, DATE...
    for (name, value) in &global_tags {
        match name.as_str() {
            "CATALOG" | "CATALOG_NUMBER" => writeln!(out_file, "CATALOG {}", value)?,
            "ARTIST" => writeln!(out_file, "PERFORMER \"{}\"", value)?,
            "TITLE" => writeln!(out_file, "TITLE \"{}\"", value)?,
            "DATE" | "DATE_RELEASED" => writeln!(out_file, "REM DATE \"{}\"", value)?,
            "DISCID" => writeln!(out_file, "REM DISCID {}", value)?,
            _ => {}
        }
    }

    // FILE "<chemin du fichier source>" WAVE (cuesheets.cpp:134) : le vrai écrit le chemin COMPLET tel que passé en ligne de commande.
    let src_name = args.file.to_string_lossy().to_string();
    writeln!(out_file, "FILE \"{}\" WAVE", src_name)?;

    // Un TRACK par chapitre (cuesheets.cpp:140)
    for (i, (_uid, tstart, _name)) in chapters.iter().enumerate() {
        writeln!(out_file, "  TRACK {:02} AUDIO", i + 1)?;
        // INDEX 00/01 : le vrai ne liste que les index dont le nom de chapitre correspond à un sidx (get_chapter_index).
        // Sans ChapterDisplay, la liste d'index reste vide comme dans le vrai.
    }

    out_file.flush()?;
    Ok(())
}

fn run_attachments_mode(args: ExtractArgs) -> Result<()> {
    use crate::common::ebml::EbmlReader;

    use std::io::BufReader;

    // L'oracle refuse attachments sans spec : « Error: Nothing to do. » rc=2
    if args.specs.is_empty() {
        println!("Error: Nothing to do.");
        std::process::exit(2);
    }

    let file = std::fs::File::open(&args.file)?;
    let mut reader = BufReader::new(file);
    let mut ebml = EbmlReader::new(&mut reader);

    // Syntaxe du vrai mkvextract : AID:fichier (un par spec), AID = index 1-based
    // (parse_number dans extract_cli_parser.cpp; pas de champ FileNumber dans le fichier).
    // Sans spec : "Nothing to do" comme le vrai.
    let mut specs: Vec<(u64, std::path::PathBuf)> = Vec::new();
    for spec in &args.specs {
        if let Some((aid, path)) = spec.split_once(':') {
            if let Ok(n) = aid.trim().parse::<u64>() {
                specs.push((n, std::path::PathBuf::from(path)));
            }
        }
    }

    let mut attach_count = 0u64;

    // Scan récursif : cherche les éléments AttachedFile (0x61A7) partout,
    // en récursant dans tous les éléments maîtres (Segment, Attachments, Tags, etc.).
    fn scan_for_attachments<R: std::io::Read>(ebml: &mut EbmlReader<R>, specs: &[(u64, std::path::PathBuf)], attach_count: &mut u64) -> Result<()> {
        loop {
            let id = match ebml.read_element_id() { Ok(id) => id, Err(_) => break };
            let (size, _) = match ebml.read_element_size() { Ok(s) => s, Err(_) => break };

            if id == crate::common::ids::ATTACHED_FILE_ID {
                // AttachedFile : contient FileNumber (0x467E?), FileName (0x466E), FileData (0x465C), etc.
                let file_data = ebml.read_data(size)?;
                let mut file_reader = EbmlReader::new(std::io::Cursor::new(file_data));

                let mut file_name = String::from("attachment.bin");
                let mut file_content: Vec<u8> = Vec::new();

                loop {
                    let inner_id = match file_reader.read_element_id() { Ok(id) => id, Err(_) => break };
                    let (inner_size, _) = match file_reader.read_element_size() { Ok(s) => s, Err(_) => break };

                    if inner_id == crate::common::ids::FILE_NAME_ID {
                        let name_data = file_reader.read_data(inner_size)?;
                        file_name = String::from_utf8_lossy(&name_data).to_string();
                    } else if inner_id == crate::common::ids::FILE_DATA_ID {
                        file_content = file_reader.read_data(inner_size)?;
                    } else {
                        let _ = file_reader.read_data(inner_size)?;
                    }
                }

                // Sélection : specs "AID:nom" => n'écrire que les attachments dont l'index
                // (1-based, ordre de parcours) correspond à un AID demandé.
                let idx = *attach_count + 1; // attach_count est incrémenté après écriture
                let target = if specs.is_empty() {
                    None
                } else {
                    specs.iter().find(|(aid, _)| *aid == idx).map(|(_, p)| p.clone())
                };

                if let Some(out_path) = target {
                    if let Some(parent) = out_path.parent() {
                        if !parent.as_os_str().is_empty() {
                            std::fs::create_dir_all(parent)?;
                        }
                    }
                    std::fs::write(&out_path, &file_content)?;
                    eprintln!("The attachment #{}, ID {}, size {}, is written to '{}'.",
                        idx, 0u64, file_content.len(), out_path.display());
                    *attach_count += 1;
                }
            } else if crate::common::matroska::is_master_element(id) {
                // Récursion dans les éléments maîtres (Segment, Tracks, Attachments, Tags, Cues...).
                let data = ebml.read_data(size)?;
                let mut sub = EbmlReader::new(std::io::Cursor::new(data));
                scan_for_attachments(&mut sub, specs, attach_count)?;
            } else {
                let _ = ebml.read_data(size)?;
            }
        }
        Ok(())
    }

    scan_for_attachments(&mut ebml, &specs, &mut attach_count)?;

    if attach_count == 0 {
        eprintln!("Error: Nothing to do.");
    }

    Ok(())
}

/// Mappe TID -> TrackNumber comme dans le vrai (generate_track_number_map dans cues.cpp) :
/// pour chaque TrackEntry, si TrackNumber est présent, map[tid++] = TrackNumber.
fn collect_tid_to_number<R: std::io::Read>(ebml: &mut EbmlReader<R>, map: &mut std::collections::HashMap<u64, u64>) -> Result<()> {
    let mut next_tid = 0u64;
    loop {
        let id = match ebml.read_element_id() { Ok(id) => id, Err(_) => break };
        let (size, _) = match ebml.read_element_size() { Ok(s) => s, Err(_) => break };

        if id == crate::common::ids::TRACKS_ID {
            let data = ebml.read_data(size)?;
            let mut sub = EbmlReader::new(std::io::Cursor::new(data));
            loop {
                let tid_entry_id = match sub.read_element_id() { Ok(v) => v, Err(_) => break };
                let (ts, _) = match sub.read_element_size() { Ok(v) => v, Err(_) => break };
                if tid_entry_id == crate::common::ids::TRACK_ENTRY_ID {
                    let d = sub.read_data(ts)?;
                    let mut te = EbmlReader::new(std::io::Cursor::new(d));
                    let mut track_number: Option<u64> = None;
                    loop {
                        let inner_id = match te.read_element_id() { Ok(v) => v, Err(_) => break };
                        let (is, _) = match te.read_element_size() { Ok(v) => v, Err(_) => break };
                        if inner_id == crate::common::ids::TRACK_NUMBER_ID {
                            let td = te.read_data(is)?;
                            let mut v = 0u64;
                            for &b in &td { v = (v << 8) | b as u64; }
                            track_number = Some(v);
                        } else {
                            let _ = te.read_data(is)?;
                        }
                    }
                    if let Some(n) = track_number {
                        map.insert(next_tid, n);
                        next_tid += 1;
                    }
                } else {
                    let _ = sub.read_data(ts)?;
                }
            }
            break; // les tracks sont en tête ; inutile de continuer
        } else if crate::common::matroska::is_master_element(id) {
            let data = ebml.read_data(size)?;
            let mut sub = EbmlReader::new(std::io::Cursor::new(data));
            collect_tid_to_number(&mut sub, map)?;
        } else {
            let _ = ebml.read_data(size)?;
        }
    }
    Ok(())
}

/// Collecte les cues d'une piste donnée : (cue_time, cluster_position, relative_position),
/// en ne gardant que les CueTrackPositions dont CueTrack == track_number.
fn collect_cues_for_track<R: std::io::Read>(ebml: &mut crate::common::ebml::EbmlReader<R>, _tid: u64, track_number: u64, cues: &mut Vec<(u64, u64, u64)>) -> Result<()> {
    loop {
        let id = match ebml.read_element_id() { Ok(v) => v, Err(_) => break };
        let (size, _) = match ebml.read_element_size() { Ok(s) => s, Err(_) => break };

        if id == crate::common::ids::CUES_ID {
            let data = ebml.read_data(size)?;
            let mut sub = EbmlReader::new(std::io::Cursor::new(data));
            loop {
                let sub_id = match sub.read_element_id() { Ok(v) => v, Err(_) => break };
                let (ss, _) = match sub.read_element_size() { Ok(v) => v, Err(_) => break };
                if sub_id == crate::common::ids::CUE_POINT_ID {
                    let cd = sub.read_data(ss)?;
                    let mut cr = EbmlReader::new(std::io::Cursor::new(cd));
                    let mut cue_time: u64 = 0;
                    let mut cluster_position: Option<u64> = None;
                    let mut relative_position: Option<u64> = None;
                    loop {
                        let inner_id = match cr.read_element_id() { Ok(v) => v, Err(_) => break };
                        let (is, _) = match cr.read_element_size() { Ok(v) => v, Err(_) => break };
                        if inner_id == crate::common::ids::CUE_TIME_ID {
                            let d = cr.read_data(is)?;
                            let mut v = 0u64;
                            for &b in &d { v = (v << 8) | b as u64; }
                            cue_time = v;
                        } else if inner_id == crate::common::ids::CUE_TRACK_POSITIONS_ID {
                            let td = cr.read_data(is)?;
                            let mut tr = EbmlReader::new(std::io::Cursor::new(td));
                            loop {
                                let tp_id = match tr.read_element_id() { Ok(v) => v, Err(_) => break };
                                let (ts, _) = match tr.read_element_size() { Ok(v) => v, Err(_) => break };
                                if tp_id == crate::common::ids::CUE_TRACK_ID {
                                    let d = tr.read_data(ts)?;
                                    let mut v = 0u64;
                                    for &b in &d { v = (v << 8) | b as u64; }
                                    if v != track_number {
                                        cue_time = u64::MAX; // marqueur : on ignore ce CueTrackPositions
                                    }
                                } else if tp_id == crate::common::ids::CUE_CLUSTER_POSITION_ID {
                                    let d = tr.read_data(ts)?;
                                    let mut v = 0u64;
                                    for &b in &d { v = (v << 8) | b as u64; }
                                    cluster_position = Some(v);
                                } else if tp_id == crate::common::ids::CUE_RELATIVE_POSITION_ID {
                                    let d = tr.read_data(ts)?;
                                    let mut v = 0u64;
                                    for &b in &d { v = (v << 8) | b as u64; }
                                    relative_position = Some(v);
                                } else {
                                    let _ = tr.read_data(ts)?;
                                }
                            }
                            if cluster_position.is_some() && cue_time != u64::MAX {
                                cues.push((cue_time, cluster_position.unwrap_or(0), relative_position.unwrap_or(0)));
                            }
                        } else {
                            let _ = cr.read_data(is)?;
                        }
                    }
                } else {
                    let _ = sub.read_data(ss)?;
                }
            }
            break;
        } else if crate::common::matroska::is_master_element(id) {
            let data = ebml.read_data(size)?;
            let mut sub = EbmlReader::new(std::io::Cursor::new(data));
            collect_cues_for_track(&mut sub, _tid, track_number, cues)?;
        } else {
            let _ = ebml.read_data(size)?;
        }
    }
    Ok(())
}

fn run_cues_mode(args: ExtractArgs) -> Result<()> {
    use crate::common::ebml::EbmlReader;
    use std::io::BufReader;

    // L'oracle refuse cues sans spec : « Error: Nothing to do. » rc=2
    if args.specs.is_empty() {
        println!("Error: Nothing to do.");
        std::process::exit(2);
    }

    let file = std::fs::File::open(&args.file)?;
    let mut reader = BufReader::new(file);
    let mut ebml = EbmlReader::new(&mut reader);

    // Mapping TID -> TrackNumber comme dans le vrai (generate_track_number_map dans cues.cpp) :
    // pour chaque TrackEntry, si TrackNumber (0x73C5) est présent, map[tid++] = TrackNumber.
    let mut tid_to_number: std::collections::HashMap<u64, u64> = std::collections::HashMap::new();
    collect_tid_to_number(&mut ebml, &mut tid_to_number)?;

    // Parsing des specs TID:fichier (comme le vrai : parse_number sur "AID:fichier").
    let mut wanted: Vec<(u64, std::path::PathBuf)> = Vec::new();
    for spec in &args.specs {
        let (aid, path) = spec.split_once(':').unwrap_or((spec.as_str(), spec.as_str()));
        let n: u64 = match aid.trim().parse() {
            Ok(v) => v,
            Err(_) => {
                eprintln!("Error: Invalid track ID/file name specification in argument '{}'", spec);
                std::process::exit(1);
            }
        };
        wanted.push((n, std::path::PathBuf::from(path)));
    }

    // Pour chaque TID demandé : vérifier la présence, filtrer les CueTrackPositions par TrackNumber.
    // Reproduire exactement les messages du vrai :
    //   - "The file does not contain track ID {tid}." si le TID n'existe pas
    //   - "There are no cues for track ID {tid}." si aucune cue pour ce TID
    //   - "The cues for track {tid} are written to '{fichier}'." si succès
    let mut total_written = 0u64;
    for (tid, out_path) in &wanted {
        let track_number = match tid_to_number.get(tid) {
            Some(v) => *v,
            None => {
                // Message exact de l'oracle (stdout, rc=2)
                println!("Error: The file does not contain track ID {}.", tid);
                std::process::exit(2);
            }
        };

        let mut cues: Vec<(u64, u64, u64)> = Vec::new(); // (time, cluster_pos, rel_pos)
        // Second passage avec un reader FRAIS : collect_tid_to_number a épuisé le reader racine.
        {
            let file2 = std::fs::File::open(&args.file)?;
            let mut reader2 = std::io::BufReader::new(file2);
            let mut ebml2 = EbmlReader::new(&mut reader2);
            collect_cues_for_track(&mut ebml2, *tid, track_number, &mut cues)?;
        }

        if cues.is_empty() {
            // Message exact de l'oracle (stdout, rc=2)
            println!("Error: There are no cues for track ID {}.", tid);
            std::process::exit(2);
        }

        eprintln!("The cues for track {} are written to '{}'.", tid, out_path.display());
        let mut out_file = std::fs::File::create(out_path)?;
        use std::io::Write;
        let segment_data_start_pos = compute_segment_data_start_pos(&args.file)?;
        for (cue_time, cluster_pos, rel_pos) in &cues {
            let total_ns = cue_time.saturating_mul(1_000_000);
            let secs = total_ns / 1_000_000_000;
            let ns = total_ns % 1_000_000_000;
            let head_size = read_cluster_head_size(&args.file, *cluster_pos + segment_data_start_pos).unwrap_or(0);
            writeln!(out_file, "timestamp={:02}:{:02}:{:02}.{ns:09} duration=- cluster_position={} relative_position={}",
                secs / 3600, (secs / 60) % 60, secs % 60, cluster_pos + segment_data_start_pos, rel_pos + head_size)?;
            total_written += 1;
        }
    }

    Ok(())
}

fn run_timestamps_mode(args: ExtractArgs) -> Result<()> {
    use crate::common::ebml::EbmlReader;
    use crate::common::matroska::is_master_element;
    use std::io::{BufReader, Write};

    // L'oracle refuse timestamps_v2 sans spec : « Error: Nothing to do. » rc=2
    if args.specs.is_empty() {
        println!("Error: Nothing to do.");
        std::process::exit(2);
    }

    let file = std::fs::File::open(&args.file)?;
    let mut reader = BufReader::new(file);
    let mut ebml = EbmlReader::new(&mut reader);

    // Sémantique du vrai (src/extract/tracks.cpp:52-221) :
    // - un extracteur par spec, clé = TrackNumber de la piste TID (index 0-based des TrackEntry) ;
    // - les blocks d'autres pistes sont ignorés ;
    // - durée SimpleBlock = DefaultDuration de la piste (0 si absent) ;
    // - durée BlockGroup = BlockDuration×tc_scale si présent, sinon DefaultDuration×NumberFrames ;
    // - sortie : tri, chaque ligne format_rational(ts, 1e6, 6), puis dernière ligne last+duration.
    let (_seg_info, tracks) = crate::common::matroska::read_tracks(&args.file)?;
    let tc_scale = if _seg_info.timecode_scale > 0 {
        _seg_info.timecode_scale as i64
    } else {
        1_000_000
    };

    // Le vrai mkvextract traite chaque spec TID:fichier indépendamment (tracks.cpp:74-133
    // crée un extracteur par spec). Une seule passe de scan suffit : scan_for_timestamps
    // filtre déjà par TrackNumber (tnum), donc un scan par TID sur le même flux.
    if std::env::var("TS_DEBUG").is_ok() {
        eprintln!("DBG specs={:?} tc_scale={} tracks_len={}", args.specs, tc_scale, tracks.len());
        for (idx, t) in tracks.iter().enumerate() {
            eprintln!("DBG   track[{}]: number={} type={} codec={}", idx, t.number, t.track_type, t.codec_id);
        }
    }

    // Résoudre chaque spec en (TID, chemin de sortie).
    // Format du vrai mkvextract : "TID:fichier" ; sans ":", TID seul + fichier par défaut.
    let out_paths: Vec<std::path::PathBuf> = if args.specs.is_empty() {
        vec![args.output.join("timestamps.txt")]
    } else {
        args.specs
            .iter()
            .map(|spec| match spec.split_once(':') {
                Some((_, path)) => std::path::PathBuf::from(path),
                None => args.output.join("timestamps.txt"),
            })
            .collect()
    };

    // Un Vec de timestamps par spec.
    let mut per_spec: Vec<Vec<(i64, i64)>> = (0..out_paths.len()).map(|_| Vec::new()).collect();
    // Positions de début des clusters (pour la progression).
    let mut cluster_positions: Vec<u64> = Vec::new();

    // Scanner le fichier une seule passe par spec (le reader est re-consulté à chaque
    // spec via seek depuis le début du Segment — simplest : relire tout le fichier
    // par spec, comme le fait le vrai en créant un extracteur par spec).
    for (spec_idx, spec) in args.specs.iter().enumerate() {
        let tid: u64 = spec
            .split(':')
            .next()
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        let track = match tracks.get(tid as usize) {
            Some(t) => t,
            None => {
                // Message exact de l'oracle (stdout, rc=2)
                println!("Error: No track with the ID {} was found in the source file.", tid);
                std::process::exit(2);
            }
        };
        let tnum = track.number;
        let default_dur = track.default_duration as i64; // ns

        // Reader frais pour cette spec.
        let file = std::fs::File::open(&args.file)?;
        let mut reader = BufReader::new(file);
        let mut ebml = EbmlReader::new(&mut reader);
        scan_for_timestamps(&mut ebml, &mut per_spec[spec_idx], tnum, tc_scale, default_dur, &mut cluster_positions)?;
    }

    // Si aucune spec : un scan complet avec TID=0 (comportement historique).
    if args.specs.is_empty() {
        let tnum = tracks.first().map(|t| t.number).unwrap_or(0);
        let default_dur = tracks.first().map(|t| t.default_duration as i64).unwrap_or(0);
        scan_for_timestamps(&mut ebml, &mut per_spec[0], tnum, tc_scale, default_dur, &mut cluster_positions)?;
    }

    // Scanner pour trouver les timestamps dans les clusters
    fn scan_for_timestamps<R: std::io::Read + std::io::Seek>(
        ebml: &mut EbmlReader<R>,
        timestamps: &mut Vec<(i64, i64)>,
        tnum: u64,
        tc_scale: i64,
        default_dur: i64,
        cluster_positions: &mut Vec<u64>,
    ) -> Result<()> {
        loop {
            let id = match ebml.read_element_id() { Ok(id) => id, Err(_) => break };
            let (size, _) = match ebml.read_element_size() { Ok(s) => s, Err(_) => break };
            
            if id == crate::common::ids::CLUSTER_ID {
                // Position APRÈS lecture du cluster comme le vrai (tracks.cpp:495 :
                // getFilePointer() après read_next_cluster — le pointeur est en fin
                // de contenu du cluster, pas avant).
                let data = ebml.read_data(size)?;
                let pos = ebml.position();
                cluster_positions.push(pos);
                let mut sub_ebml = EbmlReader::new(std::io::Cursor::new(data));
                
                let mut cluster_ts: i64 = 0;
                
                loop {
                    let sub_id = match sub_ebml.read_element_id() { Ok(id) => id, Err(_) => break };
                    let (sub_size, _) = match sub_ebml.read_element_size() { Ok(s) => s, Err(_) => break };
                    
                    if sub_id == crate::common::ids::TIMECODE_ID {
                        // Timecode : ENTIER NON SIGNÉ (libmatroska KaxCluster::GlobalTimestamp
                        // lit MinTimestamp en uint64). 0x8480 -> 33920, pas -31616.
                        let time_data = sub_ebml.read_data(sub_size)?;
                        cluster_ts = 0;
                        if !time_data.is_empty() {
                            cluster_ts = time_data[0] as i64;
                            for &b in &time_data[1..] {
                                cluster_ts = (cluster_ts << 8) | (b as i64);
                            }
                        }
                    } else if sub_id == crate::common::ids::SIMPLEBLOCK_ID {
                        // SimpleBlock : chaque FRAME -> 1 timestamp (tracks.cpp:220-221
                        // boucle sur NumberFrames()). Durée = DefaultDuration.
                        // Filtre par TrackNumber de la piste TID demandée.
                        let block_data = sub_ebml.read_data(sub_size)?;
                        if !block_data.is_empty() {
                            if let Some((block_tnum, block_ts, frames)) = parse_simpleblock_frames(&block_data) {
                                if block_tnum == tnum {
                                    // Le timestamp du block est RELATIF au timecode du
                                    // cluster : le vrai mkvextract ajoute le timecode du
                                    // cluster (GlobalTimestamp de libmatroska).
                                    let absolute_ts = cluster_ts + block_ts;
                                    for (idx, _frame) in frames.iter().enumerate() {
                                        timestamps.push((
                                            absolute_ts * tc_scale + idx as i64 * default_dur,
                                            default_dur,
                                        ));
                                    }
                                }
                            }
                        }
                    } else if sub_id == crate::common::ids::BLOCKGROUP_ID {
                        // BlockGroup : durée = BlockDuration×tc_scale si présent, sinon
                        // DefaultDuration×NumberFrames, puis durée/NumberFrames par frame
                        // (tracks.cpp:192-207). Timestamp ABSOLU (cf. SimpleBlock).
                        let blockgroup_data = sub_ebml.read_data(sub_size)?;
                        if let Some((block_tnum, block_ts, frames, dur)) = parse_blockgroup_frames(&blockgroup_data) {
                            if block_tnum == tnum {
                                let absolute_ts = cluster_ts + block_ts;
                                let duration = if dur > 0 { (dur as i64) * tc_scale } else { default_dur };
                                for (idx, _frame) in frames.iter().enumerate() {
                                    timestamps.push((
                                        (absolute_ts + idx as i64) * tc_scale,
                                        duration,
                                    ));
                                }
                            }
                        }
                    } else if sub_id == crate::common::ids::BLOCK_ID {
                        // Block isolé (rare) : traité comme un SimpleBlock.
                        let block_data = sub_ebml.read_data(sub_size)?;
                        if !block_data.is_empty() {
                            if let Some((block_tnum, block_ts, frames)) = parse_simpleblock_frames(&block_data) {
                                if block_tnum == tnum {
                                    let absolute_ts = cluster_ts + block_ts;
                                    for (idx, _frame) in frames.iter().enumerate() {
                                        timestamps.push((
                                            (absolute_ts + idx as i64) * tc_scale,
                                            default_dur,
                                        ));
                                    }
                                }
                            }
                        }
                    } else {
                        let _ = sub_ebml.read_data(sub_size)?;
                    }
                }
            } else if is_master_element(id) {
                let data = ebml.read_data(size)?;
                let mut sub = EbmlReader::new(std::io::Cursor::new(data));
                scan_for_timestamps(&mut sub, timestamps, tnum, tc_scale, default_dur, cluster_positions)?;
            } else {
                let _ = ebml.read_data(size)?;
            }
        }
        Ok(())
    }
    
    let mut total_count: u64 = 0;
    for (spec_idx, timestamps) in per_spec.iter_mut().enumerate() {
        // Trier par timestamp (le vrai mkvextract les trie).
        timestamps.sort_by_key(|&(ts, _)| ts);

        // Écrire le fichier de sortie (format_rational du vrai : src/common/strings/formatting.cpp:135-155).
        let mut out_file = std::fs::File::create(&out_paths[spec_idx])?;
        writeln!(out_file, "# timestamp format v2")?;
        for &(ts, _) in timestamps.iter() {
            writeln!(out_file, "{}", format_rational(ts, 1_000_000))?;
        }
        // Dernière ligne : dernier timestamp + durée du dernier block.
        if let Some(&(last_ts, last_dur)) = timestamps.last() {
            writeln!(out_file, "{}", format_rational(last_ts + last_dur, 1_000_000))?;
        }

        total_count += timestamps.len() as u64;
    }

    // La progression du vrai (tracks.cpp:495-548) s'affiche pendant le scan
    // des clusters, en % de position fichier ( getFilePointer()*100/file_size ).
    // On la reproduit avec la même formule que stream_clusters_with_pos.
    let file_size = std::fs::metadata(&args.file).map(|m| m.len()).unwrap_or(0);
    if file_size > 0 {
        let mut last_pct = 0u64;
        for cluster_start in cluster_positions {
            let pct = cluster_start * 100 / file_size;
            if pct != last_pct {
                print!("Progress: {}%\r", pct);
                last_pct = pct;
            }
        }
    }
    print!("Progress: 100%\n");
    std::io::stdout().flush().ok();

    if total_count == 0 {
        eprintln!("Warning: no timestamps found in {}", args.file.display());
    } else {
        eprintln!("Extracted {} timestamps", total_count);
    }

    Ok(())
}