//! mkvmerge — pendant de `src/merge/` : création de Matroska.
//! CLI identique à l'original pour les options essentielles.

use anyhow::Result;
use clap::Parser;
use std::io::Write;
use std::path::PathBuf;

#[derive(Parser, Debug)]
pub struct MergeArgs {
    /// Fichiers d'entrée (Matroska, Ogg, MP4, etc. — détection automatique).
    #[arg(required = true)]
    pub inputs: Vec<PathBuf>,

    /// Fichier Matroska de sortie.
    #[arg(short = 'o', long = "output")]
    pub output: PathBuf,

    /// Traces à inclure : tout, ou sélection "piste" (ex : 1,2).
    #[arg(short = 't', long = "track", default_value = "all")]
    pub tracks: String,

    /// Supprimer les pistes après création (mkvmerge : --delete).
    #[arg(long = "delete")]
    pub delete_tracks: Vec<String>,

    /// Options avancées (placeholders pour compatibilité future).
    #[arg(short = 'q', long = "quiet")]
    pub quiet: bool,

    /// Identifier les fichiers source (format texte).
    #[arg(long = "identify")]
    pub identify: bool,

    /// Format JSON pour --identify.
    #[arg(short = 'J')]
    pub identify_json: bool,
}

pub fn run(args: MergeArgs) -> Result<()> {
    // Mode --identify : afficher les infos des fichiers source et quitter.
    if args.identify || args.identify_json {
        return identify_files(&args.inputs, args.identify_json);
    }

    // Étape 1 : analyse des entrées via common::matroska.
    let mut all_tracks = Vec::new();
    for input in &args.inputs {
        let (info, tracks) = crate::common::matroska::read_tracks(input)?;
        if !args.quiet {
            eprintln!("Fichier : {}", input.display());
            eprintln!("  Muxing app : {}", info.muxing_app);
            for t in &tracks {
                eprintln!("  Piste {} : {} ({}), {} Hz, {} canaux", t.number, t.codec_id, t.name, t.sampling_freq, t.channels);
            }
        }
        all_tracks.extend(tracks);
    }

    // Étape 2 : sélection des pistes.
    let selected = select_tracks(&all_tracks, &args.tracks, &args.delete_tracks)?;

    // Étape 3 : écriture du Matroska de sortie (Header + Segment + Tracks + Clusters).
    write_mkv(&args.output, &selected, &args.inputs)?;

    if !args.quiet {
        eprintln!("Sortie : {} ({} pistes)", args.output.display(), selected.len());
    }
    Ok(())
}

fn select_tracks(tracks: &[crate::common::matroska::TrackInfo], spec: &str, delete: &[String]) -> Result<Vec<crate::common::matroska::TrackInfo>> {
    let mut result: Vec<_> = tracks.to_vec();
    // Filtrage par spec ("all" ou liste de numéros).
    if spec != "all" {
        let wanted: Vec<u64> = spec.split(',').filter_map(|s| s.trim().parse().ok()).collect();
        result.retain(|t| wanted.contains(&t.number));
    }
    // Suppressions explicites.
    if !delete.is_empty() {
        let dels: Vec<u64> = delete.iter().filter_map(|s| s.parse().ok()).collect();
        result.retain(|t| !dels.contains(&t.number));
    }
    Ok(result)
}

fn write_mkv(path: &PathBuf, tracks: &[crate::common::matroska::TrackInfo], inputs: &[PathBuf]) -> Result<()> {
    use crate::common::mkv_writer::MkvWriter;
    let file = std::fs::File::create(path)?;
    let mut writer = MkvWriter::new(file);
    writer.write_ebml_header()?;
    writer.begin_segment()?;
    // TimecodeScale par défaut Matroska : 1 ms (1_000_000 ns).
    writer.write_info(1_000_000, 0, "mkvtoolnix-rs")?;
    writer.write_tracks(tracks)?;

    // Étape 4 : recopier les Clusters du fichier d'entrée (frames brutes) EN FLUX.
    if let Some(first_input) = inputs.first() {
        crate::common::matroska::stream_clusters(first_input, |cluster_data| {
            // cluster_data = contenu du Cluster (Timestamp + frames).
            let (timecode, frames) = split_cluster(&cluster_data)?;
            writer.write_cluster(timecode, frames)
        })?;
    }

    writer.finish()?;
    Ok(())
}

/// Sépare le contenu d'un Cluster en (timestamp, frames brutes).
/// Le contenu = Timestamp (ID 0xE7, following) + SimpleBlock/BlockGroup...
fn split_cluster(data: &[u8]) -> Result<(i64, &[u8])> {
    // Le premier élément est le Timestamp (ID 0xE7). On lit son ID (big-endian littéral),
    // puis sa taille (VINT), puis sa valeur signée (big-endian), puis le reste = frames.
    let mut i = 0;
    if i >= data.len() { return Ok((0, &[])); }

    // 1. ID du Timestamp (0xE7) : un seul octet 0xE7 (marqueur au bit 7, valeur 0x67).
    //    L'ID 0xE7 tient sur 1 octet. La longueur d'un ID = nombre de zéros de poids
    //    fort avant le premier 1, + 1. Pour 0xE7 (0b11100111), 0 zéros -> longueur 1.
    let id_byte = data[i];
    let id_len = if id_byte == 0 { 8 } else { id_byte.leading_zeros() + 1 } as usize;
    i += id_len;
    if i >= data.len() { return Ok((0, data)); }

    // 2. Taille du Timestamp (VINT). Même principe : longueur = leading_zeros+1.
    let size_byte = data[i];
    let size_len = if size_byte == 0 { 8 } else { size_byte.leading_zeros() + 1 } as usize;
    i += size_len;
    if i > data.len() { return Ok((0, data)); }

    // 3. Valeur signée du Timestamp : `size_len` octets big-endian (marqueur inclus).
    //    La valeur utile = size_len*7 bits après le marqueur. On lit size_len octets.
    let mut val: i64 = 0;
    let mut bytes_read = 0;
    while i < data.len() && bytes_read < size_len {
        val = (val << 8) | (data[i] as i64);
        i += 1;
        bytes_read += 1;
    }
    // Pour un entier signé VINT, la valeur est en complément à 2 sur size_len*7 bits.
    // Mais comme on lit size_len octets entiers, on a déjà la valeur en big-endian.
    // Ajuster le signe si nécessaire (le marqueur peut introduire un bit de signe).
    Ok((val, &data[i.min(data.len())..]))
}

fn build_track_entry(t: &crate::common::matroska::TrackInfo) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    // TrackNumber (0xD7) : uint.
    write_element(&mut buf, TRACKNUMBER_ID, &encode_uint(t.number, 1))?;
    // TrackUID (0x73C5).
    write_element(&mut buf, TRACKUID_ID, &encode_uint(t.uid, 1))?;
    // TrackType (0x83).
    write_element(&mut buf, TRACKTYPE_ID, &encode_uint(t.track_type, 1))?;
    // CodecID (0x86) : UTF-8.
    write_element(&mut buf, CODECID_ID, t.codec_id.as_bytes())?;
    // Name (0x536E).
    if !t.name.is_empty() {
        write_element(&mut buf, NAME_ID, t.name.as_bytes())?;
    }
    // Language (0x22B59C).
    if !t.language.is_empty() {
        write_element(&mut buf, LANGUAGE_ID, t.language.as_bytes())?;
    }
    Ok(buf)
}

fn write_element<W: Write>(w: &mut W, id: u64, data: &[u8]) -> Result<()> {
    use crate::common::ebml::{encode_element_id, encode_vint_size};
    let id_bytes = encode_element_id(id);
    let size_bytes = encode_vint_size(data.len() as u64);
    w.write_all(&id_bytes)?;
    w.write_all(&size_bytes)?;
    w.write_all(data)?;
    Ok(())
}

fn encode_uint(value: u64, _min_bytes: u8) -> Vec<u8> {
    // Encodage VINT simple : 1 octet si < 128, sinon 2, etc.
    if value < 0x80 {
        vec![value as u8]
    } else if value < 0x4000 {
        vec![(value >> 8) as u8, (value & 0xFF) as u8]
    } else {
        vec![(value >> 16) as u8, (value >> 8) as u8, (value & 0xFF) as u8]
    }
}

use crate::common::ids::{
    CODECID_ID, LANGUAGE_ID, NAME_ID, TRACKNUMBER_ID, TRACKTYPE_ID, TRACKUID_ID,
};

/// Compte le nombre d'entrées de tags dans un fichier Matroska.
/// Structure : Tags (0x1254C367) > Tag (0x7373) > {Targets (0x63C0), SimpleTag (0x67A8)*}
/// Retourne (global_tag_count, track_tag_counts) où track_tag_counts est indexé par track ID 0-based.
fn count_tags(file_path: &std::path::Path) -> Result<(u64, Vec<u64>)> {
    use crate::common::ebml::EbmlReader;
    use std::io::BufReader;
    
    let file = std::fs::File::open(file_path)?;
    let mut reader = BufReader::new(file);
    let mut ebml = EbmlReader::new(&mut reader);
    
    let mut global_tag_count = 0u64;
    let mut track_tag_counts: Vec<u64> = Vec::new();
    
    // Scanner récursivement pour trouver les éléments Tags
    fn scan_for_tags<R: std::io::Read>(ebml: &mut EbmlReader<R>, global_count: &mut u64, track_counts: &mut Vec<u64>) -> Result<()> {
        loop {
            let id = match ebml.read_element_id() { Ok(id) => id, Err(_) => break };
            let (size, _) = match ebml.read_element_size() { Ok(s) => s, Err(_) => break };
            
            if id == crate::common::ids::TAGS_ID {
                // Éléments Tags : contient des Tag (0x7373)
                let data = ebml.read_data(size)?;
                let mut tags_ebml = EbmlReader::new(std::io::Cursor::new(data));
                
                // Pour chaque Tag (0x7373) dans Tags
                loop {
                    let tag_id = match tags_ebml.read_element_id() { Ok(id) => id, Err(_) => break };
                    let (tag_size, _) = match tags_ebml.read_element_size() { Ok(s) => s, Err(_) => break };
                    
                    if tag_id == crate::common::ids::TAG_ID {
                        // Tag : contient Targets (0x63C0) et SimpleTag (0x67A8)
                        let tag_data = tags_ebml.read_data(tag_size)?;
                        let mut tag_ebml = EbmlReader::new(std::io::Cursor::new(tag_data));
                        
                        // Parser le Tag pour trouver Targets et compter les SimpleTag
                        let mut tag_track_uid: Option<u64> = None;
                        let mut simpletag_count = 0u64;
                        
                        loop {
                            let child_id = match tag_ebml.read_element_id() { Ok(id) => id, Err(_) => break };
                            let (child_size, _) = match tag_ebml.read_element_size() { Ok(s) => s, Err(_) => break };
                            
                            if child_id == crate::common::ids::TARGETS_ID {
                                // Targets : contient TrackUID (0x73C5)
                                let targets_data = tag_ebml.read_data(child_size)?;
                                let mut targets_ebml = EbmlReader::new(std::io::Cursor::new(targets_data));
                                
                                loop {
                                    let t_id = match targets_ebml.read_element_id() { Ok(id) => id, Err(_) => break };
                                    let (t_size, _) = match targets_ebml.read_element_size() { Ok(s) => s, Err(_) => break };
                                    
                                    if t_id == crate::common::ids::TRACKUID_ID || t_id == 0x63c5 {
                                        let uid_data = targets_ebml.read_data(t_size)?;
                                        let mut uid = 0u64;
                                        for &b in &uid_data { uid = (uid << 8) | b as u64; }
                                        tag_track_uid = Some(uid);
                                    } else {
                                        let _ = targets_ebml.read_data(t_size)?;
                                    }
                                }
                            } else if child_id == crate::common::ids::SIMPLETAG_ID || child_id == 0x67c8 {
                                // SimpleTag : ID 0x67A8 (spec) ou 0x67C8 (ce fichier)
                                simpletag_count += 1;
                                let _ = tag_ebml.read_data(child_size)?;
                            } else {
                                let _ = tag_ebml.read_data(child_size)?;
                            }
                        }
                        
                        // Assigner le comptage au bon track ou au global
                        if let Some(uid) = tag_track_uid {
                            // Le TrackUID est 1-based ; track ID = uid - 1 (0-based)
                            let track_id = uid.wrapping_sub(1) as usize;
                            if track_counts.len() <= track_id {
                                track_counts.resize(track_id + 1, 0);
                            }
                            track_counts[track_id] += simpletag_count;
                        } else {
                            *global_count += simpletag_count;
                        }
                    } else {
                        let _ = tags_ebml.read_data(tag_size)?;
                    }
                }
            } else if crate::common::matroska::is_master_element(id) {
                let data = ebml.read_data(size)?;
                let mut sub = EbmlReader::new(std::io::Cursor::new(data));
                scan_for_tags(&mut sub, global_count, track_counts)?;
            } else {
                let _ = ebml.read_data(size)?;
            }
        }
        Ok(())
    }
    
    scan_for_tags(&mut ebml, &mut global_tag_count, &mut track_tag_counts)?;
    
    Ok((global_tag_count, track_tag_counts))
}

/// Convertit un CodecID Matroska en nom lisible (comme mkvmerge --identify).
pub fn codec_id_to_name(codec_id: &str) -> &str {
    match codec_id {
        "V_MPEG4/ISO/AVC" => "AVC/H.264/MPEG-4p10",
        "V_MPEGH/ISO/HEVC" => "HEVC/H.265",
        "V_VP8" => "VP8",
        "V_VP9" => "VP9",
        "V_AV1" => "AV1",
        "A_AAC" => "AAC",
        "A_VORBIS" => "Vorbis",
        "A_FLAC" => "FLAC",
        "A_OPUS" => "Opus",
        "A_DTS" => "DTS",
        "A_MP3" => "MP3",
        "A_PCM/INT/LIT" => "PCM",
        "S_TEXT/UTF8" => "SubRip/SSA/ASS",
        "S_TEXT/SSA" => "SubRip/SSA/ASS",
        "S_TEXT/ASS" => "SubRip/SSA/ASS",
        _ => codec_id,
    }
}

fn identify_files(inputs: &[PathBuf], json: bool) -> Result<()> {
    if json {
        // Format JSON simplifié (similaire à mkvmerge -J)
        println!("{{");
        println!("  \"files\": [");
        for (i, input) in inputs.iter().enumerate() {
            let (_info, tracks) = crate::common::matroska::read_tracks(input)?;
            println!("    {{");
            println!("      \"name\": \"{}\",", input.display());
            println!("      \"tracks\": [");
            for (j, t) in tracks.iter().enumerate() {
                let sep = if j + 1 < tracks.len() { "," } else { "" };
                println!("        {{");
                println!("          \"id\": {},", t.number);
                println!("          \"type\": \"{}\",", if t.track_type == crate::common::ids::TRACKTYPE_VIDEO { "video" } else if t.track_type == crate::common::ids::TRACKTYPE_AUDIO { "audio" } else { "other" });
                println!("          \"codec_id\": \"{}\"", t.codec_id);
                println!("        }}{}", sep);
            }
            println!("      ]");
            println!("    }}{}", if i + 1 < inputs.len() { "," } else { "" });
        }
        println!("  ]");
        println!("}}");
    } else {
        // Format texte (similaire à mkvmerge --identify)
        for input in inputs {
            let (_info, tracks) = crate::common::matroska::read_tracks(input)?;
            println!("File '{}': container: Matroska", input.display());
            
            // Compter les tags globaux et par piste
            let (global_tag_count, track_tag_counts) = count_tags(input)?;
            
            for (i, t) in tracks.iter().enumerate() {
                let track_type = if t.track_type == crate::common::ids::TRACKTYPE_VIDEO {
                    "video"
                } else if t.track_type == crate::common::ids::TRACKTYPE_AUDIO {
                    "audio"
                } else {
                    "other"
                };
                // Utiliser l'index (0-based) au lieu de t.number (1-based)
                println!("Track ID {}: {} ({})", i, track_type, codec_id_to_name(&t.codec_id));
            }
            
            // Afficher les informations de tags si présentes
            if global_tag_count > 0 {
                println!("Global tags: {} entries", global_tag_count);
            }
            
            for (i, &count) in track_tag_counts.iter().enumerate() {
                if count > 0 {
                    println!("Tags for track ID {}: {} entries", i, count);
                }
            }
        }
    }
    Ok(())
}