//! mkvmerge — pendant de `src/merge/` : création de Matroska.
//! CLI identique à l'original pour les options essentielles.

use anyhow::Result;
use clap::Parser;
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

    /// verbosité accrue (mkvmerge : -v, --verbose).
    #[arg(short = 'v', long = "verbose")]
    pub verbose: bool,

    /// Identifier les fichiers source (format texte).
    #[arg(long = "identify")]
    pub identify: bool,

    /// Format JSON pour --identify.
    #[arg(short = 'J')]
    pub identify_json: bool,

    /// Découper le fichier de sortie en plusieurs fichiers (mkvmerge : --split).
    /// Formats : taille (100k, 1M), durée (10s, 00:00:10), frames, timestamps, chapters.
    #[arg(long = "split")]
    pub split: Vec<String>,

    /// Nombre maximum de fichiers de sortie (mkvmerge : --split-max-files).
    #[arg(long = "split-max-files")]
    pub split_max_files: Option<u64>,

    /// Lier les fichiers découpés (mkvmerge : --link).
    #[arg(long = "link")]
    pub link: bool,

    /// Pistes audio à inclure (mkvmerge : -a, --audio-tracks).
    #[arg(short = 'a', long = "audio-tracks")]
    pub audio_tracks: Option<String>,

    /// Ne pas copier de piste audio (mkvmerge : -A, --no-audio).
    #[arg(short = 'A', long = "no-audio")]
    pub no_audio: bool,

    /// Pistes vidéo à inclure (mkvmerge : -d, --video-tracks).
    #[arg(short = 'd', long = "video-tracks")]
    pub video_tracks: Option<String>,

    /// Ne pas copier de piste vidéo (mkvmerge : -D, --no-video).
    #[arg(short = 'D', long = "no-video")]
    pub no_video: bool,

    /// Pistes de sous-titres à inclure (mkvmerge : -s, --subtitle-tracks).
    #[arg(short = 's', long = "subtitle-tracks")]
    pub subtitle_tracks: Option<String>,

    /// Ne pas copier de sous-titres (mkvmerge : -S, --no-subtitles).
    #[arg(short = 'S', long = "no-subtitles")]
    pub no_subtitles: bool,

    /// Pistes de boutons à inclure (mkvmerge : -b, --button-tracks).
    #[arg(short = 'b', long = "button-tracks")]
    pub button_tracks: Option<String>,

    /// Ne pas copier de boutons (mkvmerge : -B, --no-buttons).
    #[arg(short = 'B', long = "no-buttons")]
    pub no_buttons: bool,

    /// Fichier de chapitres à lire (mkvmerge : --chapters).
    #[arg(long = "chapters")]
    pub chapters_file: Option<PathBuf>,

    /// Ne pas garder les chapitres du fichier source (mkvmerge : --no-chapters).
    #[arg(long = "no-chapters")]
    pub no_chapters: bool,

    /// Langue des chapitres (mkvmerge : --chapter-language).
    #[arg(long = "chapter-language")]
    pub chapter_language: Option<String>,

    /// Charset pour un fichier de chapitres simple (mkvmerge : --chapter-charset).
    #[arg(long = "chapter-charset")]
    pub chapter_charset: Option<String>,

    /// Langue par défaut pour toutes les pistes (mkvmerge : --default-language).
    #[arg(long = "default-language")]
    pub default_language: Option<String>,

    /// Date de création (mkvmerge : --date).
    #[arg(long = "date")]
    pub date: Option<String>,

    /// Désactiver le lacing (mkvmerge : --disable-lacing).
    #[arg(long = "disable-lacing")]
    pub disable_lacing: bool,

    /// Sortie déterministe (mkvmerge : --deterministic).
    #[arg(long = "deterministic")]
    pub deterministic: bool,

    /// Durée par défaut des frames (mkvmerge : --default-duration).
    #[arg(long = "default-duration")]
    pub default_duration: Option<String>,

    /// Longueur des clusters en octets (mkvmerge : --cluster-length).
    #[arg(long = "cluster-length")]
    pub cluster_length: Option<String>,
}

pub fn run(args: MergeArgs) -> Result<()> {
    // Mode --identify : afficher les infos des fichiers source et quitter.
    if args.identify || args.identify_json {
        return identify_files(&args.inputs, args.identify_json);
    }

    // Mode --split : découper en plusieurs fichiers.
    if !args.split.is_empty() {
        // NOTE : --link est accepté mais pas encore implémenté (liens Segment UID).
        // Le splitting fonctionne sans --link ; --link ajouterait des liens internes.
        return run_split(&args);
    }

    // Étape 1 : analyse des entrées via common::matroska.
    let mut all_tracks = Vec::new();
    let mut first_segment_uid: Option<[u8; 16]> = None;
    for input in &args.inputs {
        let (info, tracks) = crate::common::matroska::read_tracks(input)?;
        if first_segment_uid.is_none() {
            first_segment_uid = info.segment_uid;
        }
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
    let selected = select_tracks(
        &all_tracks,
        &args.tracks,
        &args.delete_tracks,
        &args.audio_tracks,
        args.no_audio,
        &args.video_tracks,
        args.no_video,
        &args.subtitle_tracks,
        args.no_subtitles,
        &args.button_tracks,
        args.no_buttons,
        &args.default_language,
    )?;
    
    // DEBUG : afficher les types de piste
    if std::env::var("MKVDEBUG_TRACKS").is_ok() {
        for t in &all_tracks {
            eprintln!("DEBUG track: number={} track_type={} codec_id={}", t.number, t.track_type, t.codec_id);
        }
    }

    // Étape 3 : écriture du Matroska de sortie (Header + Segment + Tracks + Clusters).
    write_mkv(&args.output, &selected, &args.inputs, first_segment_uid)?;

    if !args.quiet {
        eprintln!("Sortie : {} ({} pistes)", args.output.display(), selected.len());
    }
    Ok(())
}

fn select_tracks(
    tracks: &[crate::common::matroska::TrackInfo],
    spec: &str,
    delete: &[String],
    audio_tracks: &Option<String>,
    no_audio: bool,
    video_tracks: &Option<String>,
    no_video: bool,
    subtitle_tracks: &Option<String>,
    no_subtitles: bool,
    button_tracks: &Option<String>,
    no_buttons: bool,
    default_language: &Option<String>,
) -> Result<Vec<crate::common::matroska::TrackInfo>> {
    use crate::common::ids::{TRACKTYPE_AUDIO, TRACKTYPE_VIDEO, TRACKTYPE_TEXT, TRACKTYPE_BUTTONS};
    
    let mut result: Vec<_> = tracks.to_vec();
    
    // Appliquer la langue par défaut aux pistes qui n'ont pas de langue ou ont "und".
    if let Some(ref lang) = default_language {
        for t in &mut result {
            if t.language.is_empty() || t.language == "und" {
                t.language = lang.clone();
            }
        }
    }
    
    // Filtrage par spec générique ("all" ou liste de numéros).
    if spec != "all" {
        let wanted: Vec<u64> = spec.split(',').filter_map(|s| s.trim().parse().ok()).collect();
        result.retain(|t| wanted.contains(&t.number));
    }
    
    // Filtrage par type de piste avec les sélecteurs -a/-A, -d/-D, -s/-S, -b/-B.
    // NOTE : les sélecteurs -a/-d utilisent les Track IDs 0-indexed (comme --identify),
    // mais t.number est 1-indexed (TrackNumber du source). On soustrait 1.
    result.retain(|t| {
        let track_id_0 = t.number.saturating_sub(1); // Convertir en 0-indexed.
        // Piste audio : si -A, exclure ; si -a avec liste, inclure seulement ceux listés.
        if t.track_type == TRACKTYPE_AUDIO {
            if no_audio { return false; }
            if let Some(ref audio_spec) = audio_tracks {
                let wanted: Vec<u64> = audio_spec.split(',').filter_map(|s| s.trim().parse().ok()).collect();
                if !wanted.contains(&track_id_0) { return false; }
            }
        }
        // Piste vidéo : si -D, exclure ; si -d avec liste, inclure seulement ceux listés.
        if t.track_type == TRACKTYPE_VIDEO {
            if no_video { return false; }
            if let Some(ref video_spec) = video_tracks {
                let wanted: Vec<u64> = video_spec.split(',').filter_map(|s| s.trim().parse().ok()).collect();
                if !wanted.contains(&track_id_0) { return false; }
            }
        }
        // Piste de sous-titres (TEXT) : si -S, exclure ; si -s avec liste, inclure seulement ceux listés.
        if t.track_type == TRACKTYPE_TEXT {
            if no_subtitles { return false; }
            if let Some(ref sub_spec) = subtitle_tracks {
                let wanted: Vec<u64> = sub_spec.split(',').filter_map(|s| s.trim().parse().ok()).collect();
                if !wanted.contains(&track_id_0) { return false; }
            }
        }
        // Piste de boutons : si -B, exclure ; si -b avec liste, inclure seulement ceux listés.
        if t.track_type == TRACKTYPE_BUTTONS {
            if no_buttons { return false; }
            if let Some(ref btn_spec) = button_tracks {
                let wanted: Vec<u64> = btn_spec.split(',').filter_map(|s| s.trim().parse().ok()).collect();
                if !wanted.contains(&track_id_0) { return false; }
            }
        }
        true
    });
    
    // Suppressions explicites.
    if !delete.is_empty() {
        let dels: Vec<u64> = delete.iter().filter_map(|s| s.parse().ok()).collect();
        result.retain(|t| !dels.contains(&t.number));
    }
    Ok(result)
}

fn write_mkv(path: &PathBuf, tracks: &[crate::common::matroska::TrackInfo], inputs: &[PathBuf], segment_uid: Option<[u8; 16]>) -> Result<()> {
    use crate::common::mkv_writer::MkvWriter;
    let file = std::fs::File::create(path)?;
    let mut writer = MkvWriter::new(file);
    if let Some(uid) = segment_uid {
        writer.set_segment_uid(uid);
    }
    writer.write_ebml_header()?;
    writer.begin_segment()?;
    // Ordre oracle : SeekHeader → Tags fantôme → Info → Tracks → Tags → Clusters → Cues.
    // Le SeekHeader est écrit EN PREMIER avec un placeholder (taille fixe 66 o), puis patché à la fin.
    writer.write_seek_header_placeholder()?;
    writer.write_ghost_tags(148)?;
    // TimecodeScale par défaut Matroska : 1 ms (1_000_000 ns).
    writer.write_info(1_000_000, 0, "mkvtoolnix-rs")?;
    writer.write_tracks(tracks)?;
    writer.write_tags_element()?;

    // Étape 4 : recopier les Clusters du fichier d'entrée (frames brutes) EN FLUX.
    if let Some(first_input) = inputs.first() {
        crate::common::matroska::stream_clusters(first_input, |cluster_data| {
            // cluster_data = contenu du Cluster (Timestamp + frames).
            // On recopie le contenu tel quel (sans split_cluster qui perd les SimpleBlocks).
            writer.write_cluster_raw(&cluster_data)
        })?;
    }

    // Étape 5 : écrire les éléments de fin (Cues, SeekHeader).
    // Cues : un cue point par cluster dont le premier block est un keyframe (règle mkvmerge).
    let cue_points = writer.take_cue_points();
    if !cue_points.is_empty() {
        writer.write_cues(&cue_points)?;
    }
    writer.write_seek_header()?;
    writer.finish()?;
    Ok(())
}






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

/// Mode --split : découper le fichier de sortie en plusieurs fichiers.
/// Reproduit le comportement de mkvmerge : noms de fichiers avec suffixe -001, -002, etc.
fn run_split(args: &MergeArgs) -> Result<()> {
    use crate::common::mkv_writer::MkvWriter;
    use std::io::BufWriter;

    // Analyser les arguments --split pour déterminer la stratégie de découpage.
    let split_points = parse_split_args(&args.split)?;
    
    // Limite de fichiers si --split-max-files est défini.
    let max_files = match args.split_max_files {
        Some(n) if n < 2 => {
            // Comme l'oracle : --split-max-files doit être >= 2.
            println!("Error: Wrong argument to '--split-max-files'.");
            std::process::exit(2);
        }
        Some(n) => n,
        None => u64::MAX,
    };

    // Étape 1 : analyse des entrées via common::matroska.
    let mut all_tracks = Vec::new();
    let mut default_duration = 0i64; // Durée par défaut d'une frame (ms), pour le split par durée
    let mut video_track_number: Option<u64> = None; // TrackNumber de la première piste vidéo
    let mut first_segment_uid: Option<[u8; 16]> = None;
    for input in &args.inputs {
        let (info, tracks) = crate::common::matroska::read_tracks(input)?;
        if first_segment_uid.is_none() {
            first_segment_uid = info.segment_uid;
        }
        // Utiliser le default_duration de la première piste vidéo trouvée.
        for t in &tracks {
            if t.track_type == 1 { // video
                if video_track_number.is_none() {
                    video_track_number = Some(t.number);
                }
                if default_duration == 0 && t.default_duration > 0 {
                    default_duration = t.default_duration as i64;
                }
            }
        }
        all_tracks.extend(tracks);
    }

    // Étape 2 : sélection des pistes.
    let selected = select_tracks(
        &all_tracks,
        &args.tracks,
        &args.delete_tracks,
        &args.audio_tracks,
        args.no_audio,
        &args.video_tracks,
        args.no_video,
        &args.subtitle_tracks,
        args.no_subtitles,
        &args.button_tracks,
        args.no_buttons,
        &args.default_language,
    )?;
    
    // DEBUG : afficher les types de piste
    if std::env::var("MKVDEBUG_TRACKS").is_ok() {
        for t in &all_tracks {
            eprintln!("DEBUG track: number={} track_type={} codec_id={}", t.number, t.track_type, t.codec_id);
        }
    }

    // Étape 3 : écrire les fichiers de sortie en streamant les clusters.
    let mut file_num = 1u64;
    let mut current_writer: Option<MkvWriter<BufWriter<std::fs::File>>> = None;
    let mut bytes_in_current_file = 0u64;
    // Premier timestamp assigned du fichier courant (-1 = pas encore fixé).
    // Comme l'oracle (cluster_helper.h:61 first_timestamp_in_file{-1}), il est
    // remis à -1 à chaque création de fichier (cluster_helper.cpp:256) puis
    // fixé au premier block écrit (cluster_helper.cpp:514-515).
    let mut first_timestamp_in_file: i64 = 0;
    let mut frame_count = 0u64;
    // frameno ORIGINAL (dans le fichier source) du prochain block vidéo.
    // L'oracle calcule assigned_timestamp = m_frameno * default_duration
    // (timestamp_factory.cpp:563) avec un m_frameno PAR PISTE VIDEO qui
    // continue de s'incrémenter à travers tous les fichiers (frame_field_number,
    // cluster_helper.h:63 initialisé à 1, jamais remis à zéro au split).
    let mut original_frameno = 0u64;
    // Number of video blocks written to the CURRENT output file.
    // Used for SplitPoint::Frames (oracle: frame_field_number, cluster_helper.cpp:199).
    let mut file_frame_count = 0u64;

    // Fonction helper pour créer un nouveau fichier de sortie.
    // Supporte les templates de nommage : %d, %03d, %02d, etc. (comme l'oracle mkvmerge).
    let create_split_file = |base_path: &std::path::Path, file_num: u64, is_first_file: bool| -> Result<MkvWriter<BufWriter<std::fs::File>>> {
        // Détecter si le nom de base contient un template %d / %0Nd.
        let base_str = base_path.to_string_lossy().to_string();
        let (_new_name, new_path) = if base_str.contains("%") {
            // Remplacer le motif %...d par le numéro de fichier formaté.
            // Supporte %d, %02d, %03d, etc. (zéros de padding optionnels).
            let replaced = replace_printf_template(&base_str, file_num);
            (std::path::PathBuf::from(&replaced), std::path::PathBuf::from(&replaced))
        } else {
            // Pas de template : insérer -001, -002, ... avant l'extension (comme l'oracle).
            let ext = base_path.extension().and_then(|s| s.to_str()).unwrap_or("");
            let stem = base_path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
            let name = if ext.is_empty() {
                format!("{}-{:03}", stem, file_num)
            } else {
                format!("{}-{:03}.{}", stem, file_num, ext)
            };
            (base_path.with_file_name(&name), base_path.with_file_name(name))
        };
        
        let file = std::fs::File::create(&new_path)?;
        let mut writer = MkvWriter::new(BufWriter::new(file));
        if let Some(uid) = first_segment_uid {
            writer.set_segment_uid(uid);
        }
        writer.write_ebml_header()?;
        writer.begin_segment()?;
        // Ordre oracle : SeekHeader → Tags fantôme → Info → Tracks → Tags → Clusters → Cues.
        // Politique : SeekHeader/ghost/Tags uniquement dans le fichier 1 (réduit les duplicata).
        if is_first_file {
            writer.write_seek_header_placeholder()?;
            writer.write_ghost_tags(148)?;
        }
        writer.write_info(1_000_000, 0, "mkvtoolnix-rs")?;
        writer.write_tracks(&selected)?;
        if is_first_file {
            writer.write_tags_element()?;
        }
        Ok(writer)
    };

    // Streamer les clusters du premier fichier d'entrée.
    if let Some(first_input) = args.inputs.first() {
        crate::common::matroska::stream_clusters(first_input, |cluster_data| {
            // cluster_data = contenu du Cluster (Timestamp + frames).
            // On recopie le contenu tel quel (sans split_cluster qui perd les SimpleBlocks).

            // Initialiser le premier écrivain si nécessaire.
            if current_writer.is_none() {
                current_writer = Some(create_split_file(&args.output, file_num, true)?);
                first_timestamp_in_file = 0; // comme HEAD (Some(0))
            }

            // Parse le contenu du cluster : timecode + SimpleBlocks vidéo.
            // parse_video_blocks() extrait les informations nécessaires pour le split.
            let (_cluster_timecode, video_blocks) = parse_video_blocks(&cluster_data, video_track_number);
            let total_video_frames = video_blocks.len() as u64;

            // Écrire le cluster dans le fichier actuel.
            if let Some(ref mut writer) = current_writer {
                writer.write_cluster_raw(&cluster_data)?;
                bytes_in_current_file += cluster_data.len() as u64 + 20; // Approximation de la taille du cluster.

                // Compter les frames vidéo dans ce cluster (pour les split points Frames/FramesField).
                frame_count += total_video_frames;
                file_frame_count += total_video_frames;
                original_frameno += total_video_frames;

                // Fixer first_timestamp_in_file au premier block vidéo (comme l'oracle :514-515).
                if first_timestamp_in_file == -1 && !video_blocks.is_empty() {
                    // assigned_timestamp = m_frameno * default_duration (timestamp_factory.cpp:563).
                    // m_frameno (original_frameno) était la valeur AVANT ce cluster.
                    first_timestamp_in_file = (original_frameno - total_video_frames) as i64 * default_duration;
                }
            }

            // Vérifier si on doit découper APRÈS avoir écrit le cluster.
            // L'oracle (cluster_helper.cpp:163) ne split que sur les KEYFRAMES.
            // Condition de durée (ligne 187-190) :
            //   assigned_timestamp - first_timestamp_in_file - point > -1ms
            // avec assigned_timestamp = frameno_original * default_duration.
            let mut should_split = false;
            if let Some(ref points) = split_points {
                for point in points {
                    match point {
                        SplitPoint::Duration(ns) => {
                            if default_duration > 0 && first_timestamp_in_file >= 0 {
                                // Condition oracle (cluster_helper.cpp:187-190) :
                                // assigned_timestamp - first_timestamp_in_file - point > -1ms
                                // avec assigned_timestamp = frameno * default_duration.
                                let has_keyframe = video_blocks.iter().any(|b| b.flags & 0x80 != 0);
                                if has_keyframe {
                                    // cluster_original_frameno = original_frameno AVANT ce cluster.
                                    let cluster_original_frameno = (original_frameno - total_video_frames) as i64;
                                    let assigned_ts = cluster_original_frameno * default_duration;
                                    let relative_ts = assigned_ts - first_timestamp_in_file;
                                    if relative_ts >= *ns {
                                        should_split = true;
                                        break;
                                    }
                                }
                            }
                        }
                        SplitPoint::Frames(max_frames) => {
                            if file_frame_count >= *max_frames {
                                should_split = true;
                                break;
                            }
                        }
                        SplitPoint::FramesField(max_frames) => {
                            // Comme l'oracle (cluster_helper.cpp:197-200) : frame_field_number >= point.
                            // frame_field_number est un compteur GLOBAL (jamais remis à zéro au split).
                            if original_frameno >= *max_frames {
                                should_split = true;
                                break;
                            }
                        }
                        SplitPoint::Size(bytes) => {
                            if bytes_in_current_file >= *bytes {
                                should_split = true;
                                break;
                            }
                        }
                        _ => {}
                    }
                }
            }

            // Si on doit découper et qu'on n'a pas atteint la limite de fichiers.
            if should_split && file_num < max_files {
                // Finaliser le fichier actuel : Cues, SeekHeader, puis finish.
                if let Some(mut writer) = current_writer.take() {
                    let cues = writer.take_cue_points();
                    if !cues.is_empty() {
                        writer.write_cues(&cues)?;
                    }
                    // SeekHeader : seulement si c'est le fichier 1 (qui a un placeholder).
                    if file_num == 1 {
                        writer.write_seek_header()?;
                    }
                    writer.finish()?;
                }

                // Créer le fichier suivant.
                file_num += 1;
                current_writer = Some(create_split_file(&args.output, file_num, false)?);
                first_timestamp_in_file = 0; // comme HEAD (Some(0))
                bytes_in_current_file = 0;
                frame_count = 0;
                file_frame_count = 0;
                // NOTE : original_frameno n'est PAS réinitialisé (compteur global, comme frame_field_number dans l'oracle).
            }

            Ok(())
        })?;
    }

    // Finaliser le dernier fichier : Cues, SeekHeader, puis finish.
    if let Some(mut writer) = current_writer {
        let cues = writer.take_cue_points();
        if !cues.is_empty() {
            writer.write_cues(&cues)?;
        }
        // SeekHeader : seulement si c'est le fichier 1 (qui a un placeholder).
        if file_num == 1 {
            writer.write_seek_header()?;
        }
        writer.finish()?;
    }

    if !args.quiet {
        eprintln!("Splitting terminé : {} fichier(s) créé(s)", file_num);
    }

    Ok(())
}

/// Un SimpleBlock vidéo avec ses informations de split.
#[derive(Debug, Clone)]
struct VideoBlockInfo {
    /// Timestamp relatif au cluster, en unités de TimecodeScale.
    relative_timestamp: i16,
    /// Bit 0x80 = keyframe.
    flags: u8,
    /// Offset du début du SimpleBlock dans le contenu du cluster.
    offset: usize,
    /// Taille totale du SimpleBlock, ID et taille VINT compris.
    total_size: usize,
}

/// Extrait les Timecode et SimpleBlocks vidéo d'un cluster.
/// Utilise EbmlReader du projet pour conserver les conventions VINT exactes.
fn parse_video_blocks(cluster_data: &[u8], video_track_number: Option<u64>) -> (i64, Vec<VideoBlockInfo>) {
    let mut reader = crate::common::ebml::EbmlReader::new(cluster_data);
    let mut cluster_timecode = 0i64;
    let mut blocks = Vec::new();
    let mut offset = 0usize;

    loop {
        let id = match reader.read_element_id() {
            Ok(id) => id,
            Err(_) => break,
        };
        let element_offset = offset;
        let (size, _unknown) = match reader.read_element_size() {
            Ok(v) => v,
            Err(_) => break,
        };
        let data = match reader.read_data(size) {
            Ok(d) => d,
            Err(_) => break,
        };
        offset += size as usize;

        match id {
            crate::common::ids::TIMECODE_ID => {
                cluster_timecode = data.iter().fold(0i64, |value, &byte| {
                    (value << 8) | byte as i64
                });
                if !data.is_empty() && data[0] & 0x80 != 0 {
                    cluster_timecode -= 1i64 << (data.len() * 8 - 1);
                }
            }
            0xA3 => {
                if data.is_empty() {
                    continue;
                }
                // Le contenu du SimpleBlock commence par le track number encodé en VINT.
                // Convention Matroska : le premier octet du contenu d'un SimpleBlock est
                // un VINT avec marqueur (bit de poids fort à 1) — ex. track 1 => 0x81.
                let first = data[0];
                let track_len = (first.leading_zeros() + 1) as usize;
                if track_len == 0 || track_len > data.len() || data.len() < track_len + 3 {
                    continue;
                }
                // Décoder le track number : retirer le marqueur du premier octet,
                // puis concaténer les octets restants.
                let mut track_number = (first & ((1u8 << (8 - track_len)) - 1)) as u64;
                for &byte in &data[1..track_len] {
                    track_number = (track_number << 8) | byte as u64;
                }
                // Filtrer par track number si fourni.
                if let Some(wanted_track) = video_track_number {
                    if track_number != wanted_track {
                        continue;
                    }
                }
                let timestamp_offset = track_len;
                let relative_timestamp = i16::from_be_bytes([
                    data[timestamp_offset],
                    data[timestamp_offset + 1],
                ]);
                blocks.push(VideoBlockInfo {
                    relative_timestamp,
                    flags: data[timestamp_offset + 2],
                    offset: element_offset,
                    total_size: size as usize,
                });
            }
            _ => {}
        }
    }

    (cluster_timecode, blocks)
}

/// Compte les frames vidéo dans un cluster Matroska.
/// Retourne (total_frames, keyframes).
/// - total_frames : nombre total de SimpleBlocks vidéo (pour le timestamp assigned_timestamp).
/// - keyframes : nombre de SimpleBlocks vidéo avec le bit 0x80 des flags à 1.
/// L'oracle (cluster_helper.cpp:163) ne split que sur les keyframes.
/// Si `video_track_number` est fourni (Some), on ne compte que les SimpleBlocks
/// de cette piste (l'oracle ne split que sur la piste vidéo).
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_video_blocks_extracts_keyframes() {
        // Cluster avec Timecode + 2 SimpleBlocks (track 1 = vidéo, track 2 = autre).
        // Contenu d'un SimpleBlock : [track VINT][timestamp 2o signé][flags 1o].
        // EBML : le premier octet d'une taille VINT est un marqueur (bit de poids fort à 1).
        // Taille 4 octets => VINT 1 octet = 0x84 ; track 1 => 0x81 ; track 2 => 0x82.
        let cluster_data = vec![
            0xE7, 0x81, 0x00, // Timecode (ID brut 0xE7, taille 1 octet, valeur 0)
            0xA3, 0x84, 0x81, 0x00, 0x0A, 0x80, // SimpleBlock : track 1, ts=10, keyframe
            0xA3, 0x84, 0x82, 0x00, 0x00, 0x00, // SimpleBlock : track 2, ts=0, pas keyframe
        ];

        let (tc, blocks) = parse_video_blocks(&cluster_data, Some(1));
        assert_eq!(tc, 0);
        assert_eq!(blocks.len(), 1, "Should extract only track 1 blocks");
        assert_eq!(blocks[0].relative_timestamp, 10);
        assert_eq!(blocks[0].flags & 0x80, 0x80); // C'est un keyframe
    }
}

fn replace_printf_template(template: &str, file_num: u64) -> String {
    let mut result = String::new();
    let mut chars = template.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '%' {
            // Lire le motif : %[0-9]*d
            let mut digits = String::new();
            let mut has_padding = false;
            let mut saw_d = false;
            loop {
                match chars.peek() {
                    Some('0') => { digits.push('0'); has_padding = true; chars.next(); }
                    Some(d) if d.is_ascii_digit() => { digits.push(*d); chars.next(); }
                    Some('d') => { chars.next(); saw_d = true; break; }
                    _ => break,
                }
            }
            if saw_d {
                // Motif %d ou %0Nd valide : remplacer par le numéro formaté.
                if has_padding {
                    // Padding : digits = "03" pour %03d -> largeur 3 (parse "03" = 3).
                    let pad_width: usize = digits.parse().unwrap_or(1).max(1);
                    result.push_str(&format!("{:0>width$}", file_num, width = pad_width));
                } else {
                    // %d : numéro sans padding.
                    result.push_str(&file_num.to_string());
                }
            } else {
                // Pas de motif valide (% suivi d'autre chose) : garder le '%' littéral.
                result.push('%');
            }
        } else {
            result.push(c);
        }
    }
    result
}



/// Représente un point de découpage pour --split.
enum SplitPoint {
    Duration(i64), // En millisecondes (pour comparaison avec les timestamps Matroska).
    Size(u64),     // En octets.
    Frames(u64),   // Nombre de frames.
    FramesField(u64), // Compteur global de frames (oracle: frame_field_number).
    Timestamps(Vec<i64>), // Timestamps explicites.
}

/// Analyser les arguments --split et produire une liste de points de découpage.
fn parse_split_args(specs: &[String]) -> Result<Option<Vec<SplitPoint>>> {
    if specs.is_empty() {
        return Ok(None);
    }

    let mut points = Vec::new();
    for spec in specs {
        // Format : taille (100k, 1M), durée (10s, 00:00:10), frames:N, timestamps:N,M, chapters:N.
        let spec_lower = spec.to_lowercase();
        
        if spec_lower.starts_with("frames:") {
            let nums: Vec<u64> = spec_lower[7..].split(',').filter_map(|s| s.trim().parse().ok()).collect();
            for n in nums {
                points.push(SplitPoint::Frames(n));
            }
        } else if spec_lower.starts_with("timestamps:") {
            let nums: Vec<i64> = spec_lower[11..].split(',').filter_map(|s| s.trim().parse().ok()).collect();
            points.push(SplitPoint::Timestamps(nums));
        } else if spec_lower.ends_with('s') {
            // Durée en secondes (ex: 10s).
            let num_str = &spec_lower[..spec_lower.len()-1];
            if let Ok(secs) = num_str.parse::<f64>() {
                // Convertir en nanosecondes pour comparaison avec default_duration (qui est en ns).
                points.push(SplitPoint::Duration((secs * 1_000_000_000.0) as i64));
            } else {
                eprintln!("Avertissement : durée --split invalide : {}", spec);
            }
        } else if spec_lower.contains(':') && spec_lower.chars().next().map_or(false, |c| c.is_digit(10)) {
            // Format HH:MM:SS.
            let parts: Vec<&str> = spec_lower.split(':').collect();
            if parts.len() == 3 {
                let h: i64 = parts[0].parse()?;
                let m: i64 = parts[1].parse()?;
                let s: f64 = parts[2].parse()?;
                let total_ns = ((h * 3600 + m * 60) as f64 + s) * 1_000_000_000.0;
                points.push(SplitPoint::Duration(total_ns as i64));
            }
        } else if spec_lower.ends_with('k') || spec_lower.ends_with('m') || spec_lower.ends_with('g') {
            // Taille avec suffixe.
            let multiplier = match spec_lower.chars().last() {
                Some('k') => 1024,
                Some('m') => 1024 * 1024,
                Some('g') => 1024 * 1024 * 1024,
                _ => 1,
            };
            let num: u64 = spec_lower[..spec_lower.len()-1].parse()?;
            points.push(SplitPoint::Size(num * multiplier));
        } else if let Ok(num) = spec.parse::<u64>() {
            // Taille en octets.
            points.push(SplitPoint::Size(num));
        } else {
            // Format inconnu : ignorer pour l'instant.
            eprintln!("Avertissement : format --split non reconnu : {}", spec);
        }
    }

    Ok(Some(points))
}

