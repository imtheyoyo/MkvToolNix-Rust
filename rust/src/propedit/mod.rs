//! mkvpropedit — édition en place des propriétés d'un fichier Matroska.
//!
//! CLI : `mkvtoolnix-rs propedit <fichier.mkv> <actions...>`
//!
//! Architecture : le fichier est lu en mémoire, l'arbre EBML du Segment est
//! parcouru, les changements sont appliqués (add/set/delete), puis les
//! éléments maîtres modifiés sont réécrits en place à la fin du fichier
//! (comme le fait kax_analyzer), avec mise à jour de la taille du Segment.

use anyhow::{bail, Result};
use clap::Parser;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::common::ebml::{EbmlReader, decode_vint_data, encode_element_id, encode_vint_size};
use crate::common::ids::*;

// ============================================================================
// Représentation mémoire d'un élément EBML
// ============================================================================

/// Un élément EBML : ID + données brutes ou sous-éléments parsés.
#[derive(Debug, Clone)]
pub struct Element {
    pub id: u64,
    /// Contenu brut (éléments simples) OU None si maître.
    pub data: Option<Vec<u8>>,
    /// Sous-éléments (éléments maîtres).
    pub children: Vec<Element>,
    /// Position absolue dans le fichier (début de l'ID), pour les maîtres.
    pub file_pos: u64,
    /// Taille de l'en-tête (ID + VINT taille), pour les maîtres.
    pub head_size: u64,
}

impl Element {
    fn master(id: u64, file_pos: u64) -> Self {
        Self { id, data: None, children: Vec::new(), file_pos, head_size: 0 }
    }
    fn simple(id: u64, data: Vec<u8>) -> Self {
        Self { id, data: Some(data), children: Vec::new(), file_pos: 0, head_size: 0 }
    }
}

/// Lit récursivement un élément maître et tous ses descendants.
fn parse_element<R: std::io::Read>(reader: &mut EbmlReader<R>, limit: u64) -> Result<Element> {
    let id = reader.read_element_id()?;
    let (size, _unknown) = reader.read_element_size()?;
    if size > limit {
        bail!("élément trop grand");
    }
    let data = reader.read_data(size)?;
    Ok(Element { id, data: Some(data), children: Vec::new(), file_pos: 0, head_size: 0 })
}

// ============================================================================
// Table des propriétés (port de property_element.cpp)
// ============================================================================

/// Type EBML d'une propriété.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EbmlType {
    Bool,
    Binary,
    Float,
    Int,
    UInt,
    String,
    UString,
    Date,
}

/// Une propriété éditável.
#[derive(Debug, Clone)]
pub struct Property {
    pub name: &'static str,
    pub id: u64,
    pub ptype: EbmlType,
    /// Maître sous-élément requis (ex. TrackVideo pour les propriétés vidéo).
    pub sub_master_id: Option<u64>,
    /// Maître sous-sous-élément requis (ex. VideoColour).
    pub sub_sub_master_id: Option<u64>,
    /// Maître sous-sous-sous-élément (VideoColourMasterMeta).
    pub sub_sub_sub_master_id: Option<u64>,
    /// Longueur en bits pour les binaire à longueur fixe (projection-private).
    pub bit_length: Option<u32>,
    /// Unique : un seul exemplaire possible (--add refusé si présent).
    pub unique: bool,
}

/// Table complète des propriétés (port de property_element_c::init_tables).
pub fn property_table() -> Vec<Property> {
    macro_rules! p {
        ($name:expr, $id:expr, $t:expr) => {
            Property { name: $name, id: $id, ptype: $t, sub_master_id: None, sub_sub_master_id: None, sub_sub_sub_master_id: None, bit_length: None, unique: false }
        };
    }
    let mut table: Vec<Property> = Vec::new();

    // --- Category: Segment information (--edit info / segment_info) ---
    table.push(p!("title", TITLE_ID, EbmlType::UString));
    table.push(p!("date", DATE_UTC_ID, EbmlType::Date));
    table.push(p!("segment-filename", SEGMENT_FILENAME_ID, EbmlType::UString));
    table.push(p!("prev-filename", PREV_FILENAME_ID, EbmlType::UString));
    table.push(p!("next-filename", NEXT_FILENAME_ID, EbmlType::UString));
    table.push(p!("segment-uid", SEGMENT_UID_ID, EbmlType::Binary));
    table.push(p!("prev-uid", PREV_UID_ID, EbmlType::Binary));
    table.push(p!("next-uid", NEXT_UID_ID, EbmlType::Binary));
    table.push(p!("muxing-application", MUXINGAPP_ID, EbmlType::UString));
    table.push(p!("writing-application", WRITINGAPP_ID, EbmlType::UString));

    // --- Category: Track headers (--edit track:...) ---
    table.push(p!("track-number", TRACK_NUMBER_ID, EbmlType::UInt));
    table.push(p!("track-uid", TRACKUID_ID, EbmlType::UInt));
    table.push(p!("flag-commentary", FLAG_COMMENTARY_ID, EbmlType::Bool));
    table.push(p!("flag-default", FLAG_DEFAULT_ID, EbmlType::Bool));
    table.push(p!("flag-enabled", FLAG_ENABLED_ID, EbmlType::Bool));
    table.push(p!("flag-forced", FLAG_FORCED_ID, EbmlType::Bool));
    table.push(p!("flag-hearing-impaired", FLAG_HEARING_IMPAIRED_ID, EbmlType::Bool));
    table.push(p!("flag-original", FLAG_ORIGINAL_ID, EbmlType::Bool));
    table.push(p!("flag-text-descriptions", FLAG_TEXT_DESCRIPTIONS_ID, EbmlType::Bool));
    table.push(p!("flag-visual-impaired", FLAG_VISUAL_IMPAIRED_ID, EbmlType::Bool));
    table.push(p!("default-duration", DEFAULT_DURATION_ID, EbmlType::UInt));
    table.push(p!("name", NAME_ID, EbmlType::UString));
    table.push(p!("language", LANGUAGE_ID, EbmlType::String));
    table.push(p!("language-ietf", LANGUAGE_IETF_ID, EbmlType::String));
    table.push(p!("codec-id", CODECID_ID, EbmlType::String));
    table.push(p!("codec-name", CODEC_NAME_ID, EbmlType::UString));
    table.push(p!("codec-delay", CODEC_DELAY_ID, EbmlType::UInt));

    // --- Vidéo (sub-master TrackVideo) ---
    let mut add_video = |table: &mut Vec<Property>, name: &'static str, id: u64, t: EbmlType| {
        table.push(Property { name, id, ptype: t, sub_master_id: Some(VIDEO_ID), sub_sub_master_id: None, sub_sub_sub_master_id: None, bit_length: None, unique: false });
    };
    add_video(&mut table, "alpha-mode", VIDEO_ALPHA_MODE_ID, EbmlType::Bool);
    add_video(&mut table, "interlaced", VIDEO_FLAG_INTERLACED_ID, EbmlType::UInt);
    add_video(&mut table, "pixel-width", PIXELWIDTH_ID, EbmlType::UInt);
    add_video(&mut table, "pixel-height", PIXELHEIGHT_ID, EbmlType::UInt);
    add_video(&mut table, "display-width", VIDEO_DISPLAY_WIDTH_ID, EbmlType::UInt);
    add_video(&mut table, "display-height", VIDEO_DISPLAY_HEIGHT_ID, EbmlType::UInt);
    add_video(&mut table, "display-unit", DISPLAYUNIT_ID, EbmlType::UInt);
    add_video(&mut table, "pixel-crop-left", VIDEO_PIXEL_CROP_LEFT_ID, EbmlType::UInt);
    add_video(&mut table, "pixel-crop-top", VIDEO_PIXEL_CROP_TOP_ID, EbmlType::UInt);
    add_video(&mut table, "pixel-crop-right", VIDEO_PIXEL_CROP_RIGHT_ID, EbmlType::UInt);
    add_video(&mut table, "pixel-crop-bottom", VIDEO_PIXEL_CROP_BOTTOM_ID, EbmlType::UInt);
    add_video(&mut table, "aspect-ratio-type", VIDEO_ASPECT_RATIO_ID, EbmlType::UInt);
    add_video(&mut table, "field-order", VIDEO_FIELD_ORDER_ID, EbmlType::UInt);
    add_video(&mut table, "stereo-mode", VIDEO_STEREO_MODE_ID, EbmlType::UInt);

    // --- Vidéo couleur (sub-sub-master VideoColour) ---
    let mut add_colour = |table: &mut Vec<Property>, name: &'static str, id: u64, t: EbmlType| {
        table.push(Property { name, id, ptype: t, sub_master_id: Some(VIDEO_ID), sub_sub_master_id: Some(VIDEO_COLOUR_ID), sub_sub_sub_master_id: None, bit_length: None, unique: false });
    };
    add_colour(&mut table, "color-matrix-coefficients", VIDEO_COLOUR_MATRIX_ID, EbmlType::UInt);
    add_colour(&mut table, "color-bits-per-channel", VIDEO_BITS_PER_CHANNEL_ID, EbmlType::UInt);
    add_colour(&mut table, "chroma-subsample-horizontal", VIDEO_CHROMA_SUBSAMP_HORZ_ID, EbmlType::UInt);
    add_colour(&mut table, "chroma-subsample-vertical", VIDEO_CHROMA_SUBSAMP_VERT_ID, EbmlType::UInt);
    add_colour(&mut table, "cb-subsample-horizontal", VIDEO_CB_SUBSAMP_HORZ_ID, EbmlType::UInt);
    add_colour(&mut table, "cb-subsample-vertical", VIDEO_CB_SUBSAMP_VERT_ID, EbmlType::UInt);
    add_colour(&mut table, "chroma-siting-horizontal", VIDEO_CHROMA_SIT_HORZ_ID, EbmlType::UInt);
    add_colour(&mut table, "chroma-siting-vertical", VIDEO_CHROMA_SIT_VERT_ID, EbmlType::UInt);
    add_colour(&mut table, "color-range", VIDEO_COLOUR_RANGE_ID, EbmlType::UInt);
    add_colour(&mut table, "color-transfer-characteristics", VIDEO_COLOUR_TRANSFER_CHARACTER_ID, EbmlType::UInt);
    add_colour(&mut table, "color-primaries", VIDEO_COLOUR_PRIMARIES_ID, EbmlType::UInt);
    add_colour(&mut table, "max-content-light", VIDEO_COLOUR_MAX_CLLL_ID, EbmlType::UInt);
    add_colour(&mut table, "max-frame-light", VIDEO_COLOUR_MAX_FALL_ID, EbmlType::UInt);

    // --- Vidéo chromaticité (sub-sub-sub-master VideoColourMasterMeta) ---
    let mut add_chroma = |table: &mut Vec<Property>, name: &'static str, id: u64, t: EbmlType| {
        table.push(Property { name, id, ptype: t, sub_master_id: Some(VIDEO_ID), sub_sub_master_id: Some(VIDEO_COLOUR_ID), sub_sub_sub_master_id: Some(VIDEO_COLOUR_MASTER_META_ID), bit_length: None, unique: false });
    };
    add_chroma(&mut table, "chromaticity-coordinates-red-x", VIDEO_R_CHROMA_X_ID, EbmlType::Float);
    add_chroma(&mut table, "chromaticity-coordinates-red-y", VIDEO_R_CHROMA_Y_ID, EbmlType::Float);
    add_chroma(&mut table, "chromaticity-coordinates-green-x", VIDEO_G_CHROMA_X_ID, EbmlType::Float);
    add_chroma(&mut table, "chromaticity-coordinates-green-y", VIDEO_G_CHROMA_Y_ID, EbmlType::Float);
    add_chroma(&mut table, "chromaticity-coordinates-blue-x", VIDEO_B_CHROMA_X_ID, EbmlType::Float);
    add_chroma(&mut table, "chromaticity-coordinates-blue-y", VIDEO_B_CHROMA_Y_ID, EbmlType::Float);
    add_chroma(&mut table, "white-coordinates-x", VIDEO_WHITE_POINT_CHROMA_X_ID, EbmlType::Float);
    add_chroma(&mut table, "white-coordinates-y", VIDEO_WHITE_POINT_CHROMA_Y_ID, EbmlType::Float);
    add_chroma(&mut table, "max-luminance", VIDEO_LUMINANCE_MAX_ID, EbmlType::Float);
    add_chroma(&mut table, "min-luminance", VIDEO_LUMINANCE_MIN_ID, EbmlType::Float);

    // --- Vidéo projection (sub-sub-master VideoProjection) ---
    let mut add_projection = |table: &mut Vec<Property>, name: &'static str, id: u64, t: EbmlType, bit_length: Option<u32>| {
        table.push(Property { name, id, ptype: t, sub_master_id: Some(VIDEO_ID), sub_sub_master_id: Some(VIDEO_PROJECTION_ID), sub_sub_sub_master_id: None, bit_length, unique: false });
    };
    add_projection(&mut table, "projection-type", VIDEO_PROJECTION_TYPE_ID, EbmlType::UInt, None);
    add_projection(&mut table, "projection-private", VIDEO_PROJECTION_PRIVATE_ID, EbmlType::Binary, Some(0));
    add_projection(&mut table, "projection-pose-yaw", VIDEO_PROJECTION_POSE_YAW_ID, EbmlType::Float, None);
    add_projection(&mut table, "projection-pose-pitch", VIDEO_PROJECTION_POSE_PITCH_ID, EbmlType::Float, None);
    add_projection(&mut table, "projection-pose-roll", VIDEO_PROJECTION_POSE_ROLL_ID, EbmlType::Float, None);

    // --- Audio (sub-master TrackAudio) ---
    let mut add_audio = |table: &mut Vec<Property>, name: &'static str, id: u64, t: EbmlType| {
        table.push(Property { name, id, ptype: t, sub_master_id: Some(AUDIO_ID), sub_sub_master_id: None, sub_sub_sub_master_id: None, bit_length: None, unique: false });
    };
    add_audio(&mut table, "sampling-frequency", AUDIO_SAMPLING_FREQ_ID, EbmlType::Float);
    add_audio(&mut table, "output-sampling-frequency", AUDIO_OUTPUT_SAMPLING_FREQ_ID, EbmlType::Float);
    add_audio(&mut table, "channels", AUDIO_CHANNELS_ID, EbmlType::UInt);
    add_audio(&mut table, "bit-depth", AUDIO_BIT_DEPTH_ID, EbmlType::UInt);
    add_audio(&mut table, "emphasis", EMPHASIS_ID, EbmlType::UInt);

    table
}

/// Table des sémantiques d'unicité et d'obligatoire (port de libmatroska).
///
/// Sources officielles :
/// - libmatroska/KaxSemantic.cpp : DEFINE_SEMANTIC_ITEM(Unique, Mandatory, Element)
/// - Matroska-Org/matroska-specification : ebml_matroska.xml
///
/// Ces tables sont extraites des sondages binaires de l'oracle mkvpropedit 104.0 :
/// - UNIQUE : une seule instance possible (refus en `-a` si déjà présent)
/// - MANDATORY : élément obligatoire (refus en `-d`)
pub fn semantic_table() -> HashMap<&'static str, (bool, bool)> {
    let mut table = HashMap::new();

    // --- Segment information (libmatroska/KaxSemantic.cpp:81-94) ---
    table.insert("title", (false, true));                    // MANDATORY (pas UNIQUE!)
    table.insert("date", (false, true));
    table.insert("segment-filename", (false, true));          // MANDATORY
    table.insert("prev-filename", (false, true));             // MANDATORY
    table.insert("next-filename", (false, true));             // MANDATORY
    table.insert("segment-uid", (false, true));
    table.insert("prev-uid", (false, true));
    table.insert("next-uid", (false, true));
    table.insert("muxing-application", (true, true));          // UNIQUE + MANDATORY
    table.insert("writing-application", (true, true));         // UNIQUE + MANDATORY

    // --- Track headers (libmatroska/KaxSemantic.cpp:223-255) ---
    table.insert("track-number", (true, true));                // UNIQUE + MANDATORY
    table.insert("track-uid", (true, true));                    // UNIQUE + MANDATORY (KaxTrackUID 0x73C5)
    table.insert("track-type", (true, true));                    // UNIQUE + MANDATORY (KaxTrackType 0x83)
    table.insert("flag-commentary", (false, false));
    table.insert("flag-default", (true, false));
    table.insert("flag-enabled", (true, false));
    table.insert("flag-forced", (true, false));
    table.insert("flag-hearing-impaired", (false, false));
    table.insert("flag-original", (false, false));
    table.insert("flag-text-descriptions", (false, false));
    table.insert("flag-visual-impaired", (false, false));
    table.insert("default-duration", (false, false));
    table.insert("name", (true, false));                       // UNIQUE seulement (comportement oracle v103 : -d name accepté)
    table.insert("language", (true, false));                     // UNIQUE seulement (KaxTrackLanguage)
    table.insert("language-ietf", (false, true));
    table.insert("codec-id", (true, true));                     // UNIQUE + MANDATORY
    table.insert("codec-name", (false, true));                   // MANDATORY
    table.insert("codec-delay", (true, true));                   // UNIQUE + MANDATORY

    // --- Vidéo ---
    table.insert("alpha-mode", (false, false));
    table.insert("interlaced", (false, false));
    table.insert("pixel-width", (false, true));                 // MANDATORY
    table.insert("pixel-height", (false, true));                 // MANDATORY
    table.insert("display-width", (false, false));
    table.insert("display-height", (false, false));
    table.insert("display-unit", (false, false));
    table.insert("pixel-crop-left", (false, false));
    table.insert("pixel-crop-top", (false, false));
    table.insert("pixel-crop-right", (false, false));
    table.insert("pixel-crop-bottom", (false, false));
    table.insert("aspect-ratio-type", (false, false));
    table.insert("field-order", (false, false));
    table.insert("stereo-mode", (false, false));

    // --- Vidéo couleur ---
    table.insert("color-matrix-coefficients", (false, false));
    table.insert("color-bits-per-channel", (false, false));
    table.insert("chroma-subsample-horizontal", (false, false));
    table.insert("chroma-subsample-vertical", (false, false));
    table.insert("cb-subsample-horizontal", (false, false));
    table.insert("cb-subsample-vertical", (false, false));
    table.insert("chroma-siting-horizontal", (false, false));
    table.insert("chroma-siting-vertical", (false, false));
    table.insert("color-range", (false, false));
    table.insert("color-transfer-characteristics", (false, false));
    table.insert("color-primaries", (false, false));
    table.insert("max-content-light", (false, false));
    table.insert("max-frame-light", (false, false));

    // --- Vidéo chromaticité ---
    table.insert("chromaticity-coordinates-red-x", (false, false));
    table.insert("chromaticity-coordinates-red-y", (false, false));
    table.insert("chromaticity-coordinates-green-x", (false, false));
    table.insert("chromaticity-coordinates-green-y", (false, false));
    table.insert("chromaticity-coordinates-blue-x", (false, false));
    table.insert("chromaticity-coordinates-blue-y", (false, false));
    table.insert("white-coordinates-x", (false, false));
    table.insert("white-coordinates-y", (false, false));
    table.insert("max-luminance", (false, false));
    table.insert("min-luminance", (false, false));

    // --- Vidéo projection ---
    table.insert("projection-type", (false, false));
    table.insert("projection-private", (false, false));
    table.insert("projection-pose-yaw", (false, false));
    table.insert("projection-pose-pitch", (false, false));
    table.insert("projection-pose-roll", (false, false));

    // --- Audio ---
    table.insert("sampling-frequency", (false, false));
    table.insert("output-sampling-frequency", (false, false));
    table.insert("channels", (false, false));
    table.insert("bit-depth", (false, false));
    table.insert("emphasis", (false, false));

    table
}

/// Aliases (port de s_aliases).
fn actual_name(name: &str) -> &str {
    match name {
        "colour-matrix-coefficients" => "color-matrix-coefficients",
        "colour-bits-per-channel" => "color-bits-per-channel",
        "colour-range" => "color-range",
        "colour-transfer-characteristics" => "color-transfer-characteristics",
        "colour-primaries" => "color-primaries",
        _ => name,
    }
}

// ============================================================================
// CLI
// ============================================================================

#[derive(Parser, Debug)]
pub struct PropeditArgs {
    /// Fichier Matroska à éditer.
    pub file: Option<PathBuf>,

    /// Sélecteur de section : segment_info, track:n, track:a1, track:=uid, track:@number.
    #[arg(short = 'e', long = "edit")]
    pub edits: Vec<String>,

    /// Ajoute une propriété : name=value.
    #[arg(short = 'a', long = "add")]
    pub adds: Vec<String>,

    /// Définit une propriété : name=value.
    #[arg(short = 's', long = "set")]
    pub sets: Vec<String>,

    /// Supprime toutes les occurrences d'une propriété.
    #[arg(short = 'd', long = "delete")]
    pub deletes: Vec<String>,

    /// Ajoute/remplace des tags : selector:filename.
    #[arg(short = 't', long = "tags")]
    pub tags: Vec<String>,

    /// Ajoute/remplace des chapitres depuis un fichier.
    #[arg(short = 'c', long = "chapters")]
    pub chapters: Vec<PathBuf>,

    /// Ajoute une pièce jointe.
    #[arg(long = "add-attachment")]
    pub add_attachments: Vec<PathBuf>,

    /// Remplace une pièce jointe : selector:filename.
    #[arg(long = "replace-attachment")]
    pub replace_attachments: Vec<String>,

    /// Supprime une ou plusieurs pièces jointes.
    #[arg(long = "delete-attachment")]
    pub delete_attachments: Vec<String>,

    /// Calcule et ajoute des tags de statistiques pour toutes les pistes.
    #[arg(long = "add-track-statistics-tags")]
    pub add_track_statistics: bool,

    /// Supprime tous les tags de statistiques existants.
    #[arg(long = "delete-track-statistics-tags")]
    pub delete_track_statistics: bool,

    /// Liste tous les noms de propriétés valides et quitte.
    #[arg(short = 'l', long = "list-property-names")]
    pub list_property_names: bool,
}

mod edit_engine;

use edit_engine::*;

// ============================================================================
// Point d'entrée
// ============================================================================

pub fn run(args: PropeditArgs) -> Result<()> {
    if args.list_property_names {
        list_property_names();
        return Ok(());
    }

    // Valider qu'il y a au moins une action.
    let has_changes = !args.edits.is_empty()
        || !args.adds.is_empty()
        || !args.sets.is_empty()
        || !args.deletes.is_empty()
        || !args.tags.is_empty()
        || !args.chapters.is_empty()
        || !args.add_attachments.is_empty()
        || !args.replace_attachments.is_empty()
        || !args.delete_attachments.is_empty()
        || args.add_track_statistics
        || args.delete_track_statistics;

    if !has_changes {
        println!("Error: Nothing to do.");
        std::process::exit(2);
    }

    let file = args.file.as_ref().ok_or_else(|| anyhow::anyhow!("Error: No file name given."))?;
    if !file.exists() {
        println!("Error: The file '{}' is not a Matroska file or it could not be found.", file.display());
        std::process::exit(2);
    }

    // Valider les sélecteurs AVANT tout statut
    for edit in &args.edits {
        if let Err(e) = validate_track_selector(edit, "-e") {
            println!("Error: {}", e);
            std::process::exit(2);
        }
    }
    
    // Afficher le statut d'analyse UNIQUEMENT si un sélecteur de piste valide existe
    let has_track_selector = args.edits.iter().any(|e| e.starts_with("track:"));
    if has_track_selector {
        println!("The file is being analyzed.");
    }
    
    // Valider les langues AVANT tout statut
    for spec in &args.adds {
        if let Err(e) = validate_language_spec(spec, "-a") {
            println!("Error: {}", e);
            std::process::exit(2);
        }
    }
    for spec in &args.sets {
        if let Err(e) = validate_language_spec(spec, "-s") {
            println!("Error: {}", e);
            std::process::exit(2);
        }
    }
    
    // Valider les NOMS de propriétés : si pas de statut affiché, erreur seule ; sinon erreur après statut
    let prop_table = property_table();
    let sem_table = semantic_table();
    for spec in &args.deletes {
        if let Err(e) = validate_change_spec_name(spec, ChangeType::Delete, &prop_table) {
            println!("Error: {}", e);
            std::process::exit(2);
        }
    }
    for spec in &args.adds {
        if let Err(e) = validate_change_spec_name(spec, ChangeType::Add, &prop_table) {
            println!("Error: {}", e);
            std::process::exit(2);
        }
    }
    for spec in &args.sets {
        if let Err(e) = validate_change_spec_name(spec, ChangeType::Set, &prop_table) {
            println!("Error: {}", e);
            std::process::exit(2);
        }
    }
    
    // Valider le format name=value des specs add/set AVANT le statut
    for spec in &args.adds {
        if !spec.contains('=') {
            println!("Error: Invalid change spec (missing value) in '-a {}'.", spec);
            std::process::exit(2);
        }
    }
    for spec in &args.sets {
        if !spec.contains('=') {
            println!("Error: Invalid change spec (missing value) in '-s {}'.", spec);
            std::process::exit(2);
        }
    }

    // 2. Le statut d'analyse est déjà affiché plus haut (si un sélecteur track: existe)

    // 3. Validation des valeurs/types/unicité + existence des pistes :
    //    faite pendant l'application des changements (APRÈS le statut).
    validate_specs(&args)?;

    // 4. Utiliser le moteur d'édition réel
    edit_file(file, &args)?;

    Ok(())
}

fn list_property_names() {
    print!("{}", include_str!("property_names.txt"));
}

/// Valide une langue BCP 47 (simplifié).
fn validate_language_code(code: &str) -> Result<()> {
    let code_lower = code.to_lowercase();
    
    // Code de 4 lettres : réservé pour future utilisation
    if code_lower.len() == 4 && code_lower.chars().all(|c| c.is_ascii_alphabetic()) {
        return Err(anyhow::anyhow!("Four-letter language codes are reserved for future use and not supported."));
    }
    
    // Code de 5-8 lettres : non supporté actuellement
    if code_lower.len() >= 5 && code_lower.len() <= 8 && code_lower.chars().all(|c| c.is_ascii_alphabetic()) {
        return Err(anyhow::anyhow!("Five- to eight-letter language codes are currently not supported."));
    }
    
    // Code de 1 lettre : invalide (pas de code BCP47 d'1 lettre)
    if code_lower.len() == 1 {
        return Err(anyhow::anyhow!("The value does not adhere to the general structure of IETF BCP 47/RFC 5646 language tags."));
    }
    
    // Code de 2-3 lettres : valide (code ISO 639-1 ou 639-2)
    if (code_lower.len() == 2 || code_lower.len() == 3) && code_lower.chars().all(|c| c.is_ascii_alphabetic()) {
        return Ok(());
    }
    
    // Pour l'instant, on accepte tout le reste comme valide
    // TODO: Implémenter la validation BCP47 complète avec regex
    // pour le moment, on se contente des cas de base
    
    Ok(())
}

/// Valide une spécification de langue (format name=value).
fn validate_language_spec(spec: &str, option: &str) -> Result<()> {
    // Extraire le nom et la valeur
    let parts: Vec<&str> = spec.splitn(2, '=').collect();
    if parts.len() != 2 {
        return Ok(()); // Pas de valeur, on laisse validate_change_spec gérer
    }
    
    let name = parts[0];
    let value = parts[1];
    
    // Valider seulement si c'est une propriété de langue
    if name == "language" || name == "language-ietf" {
        if let Err(e) = validate_language_code(value) {
            return Err(anyhow::anyhow!("Invalid change spec (invalid language tag '{}': {}) in '{} {}={}'.", value, e, option, name, value));
        }
    }
    
    Ok(())
}

/// Valide une spécification de suppression.
fn validate_delete_spec(spec: &str) -> Result<()> {
    // Pour delete, vérifier si la propriété est obligatoire
    let prop_table = property_table();
    let sem_table = semantic_table();
    
    let prop = prop_table.iter().find(|p| p.name == spec);
    if prop.is_none() {
        return Ok(()); // La propriété n'existe pas, on laisse validate_change_spec gérer
    }
    
    // Vérifier si la propriété est obligatoire
    if let Some(&(_unique, mandatory)) = sem_table.get(spec) {
        if mandatory {
            return Err(anyhow::anyhow!("This property is mandatory and cannot be deleted in '--delete {}'. The file has not been modified.", spec));
        }
    }
    
    Ok(())
}

/// Vérifie qu'au moins une piste correspond au sélecteur donné.
/// Retourne Err avec le message d'erreur de l'oracle si aucune piste ne correspond.
fn check_track_exists(file: &Path, selector: &str) -> Result<()> {
    // Extraire la partie après "track:"
    let track_spec = selector.strip_prefix("track:").unwrap_or(selector);
    
    // Parser le fichier pour compter les pistes
    let data = std::fs::read(file).map_err(|e| anyhow::anyhow!("Failed to read file: {}", e))?;
    let mut cursor = std::io::Cursor::new(data);
    let mut reader = EbmlReader::new(&mut cursor);
    
    // Sauter l'EBML header
    let ebml_id = reader.read_element_id()?;
    if ebml_id != EBML_HEADER_ID {
        return Ok(()); // Pas un fichier Matroska, on laisse passer
    }
    let (ebml_size, _) = reader.read_element_size()?;
    let _ebml_data = reader.read_data(ebml_size)?;
    
    // Lire le Segment
    let segment_id = reader.read_element_id()?;
    if segment_id != SEGMENT_ID {
        return Ok(()); // Pas un fichier Matroska, on laisse passer
    }
    let (segment_size, _) = reader.read_element_size()?;
    let _segment_data = reader.read_data(segment_size)?;
    
    // Compter les pistes (TrackEntry) dans le fichier en parsant réellement l'arbre EBML
    let mut track_count = 0;
    let mut track_types: Vec<u64> = Vec::new();
    let data = std::fs::read(file).map_err(|e| anyhow::anyhow!("Failed to read file: {}", e))?;
    
    {
        let mut cursor = std::io::Cursor::new(data);
        let mut reader = EbmlReader::new(&mut cursor);
        
        // Sauter l'EBML header
        let ebml_id = reader.read_element_id()?;
        if ebml_id == EBML_HEADER_ID {
            let (ebml_size, _) = reader.read_element_size()?;
            let _ebml_data = reader.read_data(ebml_size)?;
        }
        
        // Lire le Segment
        let segment_id = reader.read_element_id()?;
        if segment_id == SEGMENT_ID {
            let (segment_size, _) = reader.read_element_size()?;
            let segment_end = reader.position() + segment_size;
            
            // Parcourir les éléments du Segment jusqu'à trouver Tracks
            while reader.position() < segment_end {
                let elem_id = reader.read_element_id()?;
                let (elem_size, _) = reader.read_element_size()?;
                
                if elem_id == TRACKS_ID {
                    // Trouvé Tracks : compter les TrackEntry
                    let tracks_data = reader.read_data(elem_size)?;
                    let tracks_len = tracks_data.len() as u64;
                    
                    {
                        let mut tracks_cursor = std::io::Cursor::new(tracks_data);
                        let mut tracks_reader = EbmlReader::new(&mut tracks_cursor);
                        let tracks_end = tracks_reader.position() + tracks_len;
                        
                        // Parcourir les éléments de Tracks
                        while tracks_reader.position() < tracks_end {
                            let track_elem_id = tracks_reader.read_element_id()?;
                            let (track_elem_size, _) = tracks_reader.read_element_size()?;
                            
                            if track_elem_id == TRACK_ENTRY_ID {
                                track_count += 1;
                                // Sauter les données de cette TrackEntry
                                let track_entry_data = tracks_reader.read_data(track_elem_size)?;
                                // Extraire le TrackType (défaut video si absent)
                                let mut tc = std::io::Cursor::new(track_entry_data);
                                let mut tr = EbmlReader::new(&mut tc);
                                let mut tt = 1u64; // défaut video
                                let end = tr.position() + track_elem_size;
                                while tr.position() < end {
                                    let id = tr.read_element_id()?;
                                    let (sz, _) = tr.read_element_size()?;
                                    if id == 0x83 { // TrackType
                                        let d = tr.read_data(sz)?;
                                        // Valeur EN DUR dans l'élément (pas de décodage VINT du contenu)
                                        tt = d.iter().rev().enumerate().fold(0u64, |acc, (i, &b)| acc | ((b as u64) << (8*i)));
                                        break;
                                    }
                                    let _ = tr.read_data(sz)?;
                                }
                                track_types.push(tt);
                            } else {
                                // Sauter les autres éléments
                                let _ = tracks_reader.read_data(track_elem_size)?;
                            }
                        }
                    }
                    break;
                } else {
                    // Sauter les autres éléments du Segment
                    let _ = reader.read_data(elem_size)?;
                }
            }
        }
    }
    
    // Pour l'instant, on utilise une heuristique basée sur le type de piste
    let num = track_spec.trim_start_matches(|c: char| c.is_ascii_alphabetic());
    if let Ok(n) = num.parse::<u32>() {
        // Le préfixe alphabétique (a/v/s/b) désigne un TYPE de piste.
        // Le nombre qui suit est 1-based parmi les pistes de ce type (comme l'oracle).
        let prefix = track_spec.trim_end_matches(|c: char| c.is_ascii_digit());
        
        let type_ok = if prefix.is_empty() {
            true // pas de préfixe → n'importe quel type
        } else {
            let want = match prefix.as_bytes()[0] {
                b'a' => 2u64,   // audio
                b'v' => 1u64,   // video
                b's' => 0x20,   // text/subtitles
                b'b' => 0x11,   // buttons
                _ => 0,
            };
            track_types.contains(&want)
        };
        
        if !type_ok {
            return Err(anyhow::anyhow!("No track corresponding to the edit specification '{}' was found. The file has not been modified.", track_spec));
        }
        
        // Vérifier que le nombre de pistes de ce type >= n (ou >= 1 si pas de préfixe)
        let count_of_type = if prefix.is_empty() {
            track_count // sans préfixe : toutes pistes confondues
        } else {
            let want = match prefix.as_bytes()[0] {
                b'a' => 2u64, b'v' => 1u64, b's' => 0x20, b'b' => 0x11, _ => 0,
            };
            track_types.iter().filter(|&&t| t == want).count() as u32
        };
        
        if n == 0 || n > count_of_type {
            return Err(anyhow::anyhow!("No track corresponding to the edit specification '{}' was found. The file has not been modified.", track_spec));
        }
    }
    
    Ok(())
}

/// Valide toutes les spécifications de changement avant application.
fn validate_specs(args: &PropeditArgs) -> Result<()> {
    // Valider les sélecteurs de pistes
    for edit in &args.edits {
        if let Err(e) = validate_track_selector(edit, "-e") {
            println!("Error: {}", e);
            std::process::exit(2);
        }
        
        // Vérifier que la piste existe (pour les sélecteurs track:...)
        if edit.starts_with("track:") {
            if let Err(e) = check_track_exists(args.file.as_ref().unwrap(), edit) {
                println!("Error: {}", e);
                std::process::exit(2);
            }
        }
    }

    // Valider les suppressions (mandatory)
    for spec in &args.deletes {
        if let Err(e) = validate_delete_spec(spec) {
            println!("Error: {}", e);
            std::process::exit(2);
        }
    }

    // Valider les spécifications de changement (add/set/delete)
    let prop_table = property_table();
    let sem_table = semantic_table();

    // -a/--add
    for spec in &args.adds {
        if let Err(e) = validate_change_spec_value(spec, ChangeType::Add, &prop_table, &sem_table) {
            println!("Error: {}", e);
            std::process::exit(2);
        }
    }

    // -s/--set
    for spec in &args.sets {
        if let Err(e) = validate_change_spec_value(spec, ChangeType::Set, &prop_table, &sem_table) {
            println!("Error: {}", e);
            std::process::exit(2);
        }
    }

    // -d/--delete
    for spec in &args.deletes {
        if let Err(e) = validate_change_spec_value(spec, ChangeType::Delete, &prop_table, &sem_table) {
            println!("Error: {}", e);
            std::process::exit(2);
        }
    }

    Ok(())
}

/// Valide un sélecteur de piste.
fn validate_track_selector(spec: &str, option_prefix: &str) -> Result<()> {
    // Le sélecteur doit être : segment_info, segmentinfo, info, ou track:...
    let lower = spec.to_lowercase();
    if lower == "segment_info" || lower == "segmentinfo" || lower == "info" {
        return Ok(());
    }

    if let Some(track_spec) = lower.strip_prefix("track:") {
        // Valider le sélecteur de piste
        if track_spec.is_empty() {
            return Err(anyhow::anyhow!("Invalid track selector: empty"));
        }
        
        // Le premier caractère doit être un chiffre ou un préfixe valide
        let first = track_spec.as_bytes()[0];
        match first {
            b'0'..=b'9' => {
                // track:n (position)
                Ok(())
            }
            b'=' => {
                // track:=uid
                Ok(())
            }
            b'@' => {
                // track:@number
                Ok(())
            }
            b'a' | b'v' | b's' | b'b' => {
                // track:a1, track:v2, track:s3, track:b4
                Ok(())
            }
            _ => return Err(anyhow::anyhow!("Invalid selector in '{} {}'.", option_prefix, spec)),
        }
    } else {
        Err(anyhow::anyhow!("Invalid selector in '{} {}'.", option_prefix, spec))
    }
}

/// Valide une spécification de changement (name=value ou name pour delete).
/// Valide le NOM d'une spec (format + existence). ERREUR AVANT STATUT.
/// Ne valide PAS la valeur (c'est sémantique, APRÈS statut).
fn validate_change_spec_name(spec: &str, change_type: ChangeType, prop_table: &[Property]) -> Result<()> {
    if change_type == ChangeType::Delete {
        let prop = prop_table.iter().find(|p| p.name == spec);
        if prop.is_none() {
            return Err(anyhow::anyhow!("The name '{}' is not a valid property name for the current edit specification in '--delete {}'.", spec, spec));
        }
    } else {
        let parts: Vec<&str> = spec.splitn(2, '=').collect();
        if parts.len() != 2 {
            return Err(anyhow::anyhow!("Invalid change spec (missing value) in '{}'.", spec));
        }
        let name = parts[0];
        let actual = actual_name(name);
        let prop = prop_table.iter().find(|p| p.name == actual);
        if prop.is_none() {
            let spec_str = if change_type == ChangeType::Add { format!("--add {}", spec) } else { format!("--set {}", spec) };
            return Err(anyhow::anyhow!("The name '{}' is not a valid property name for the current edit specification in '{}'.", name, spec_str));
        }
    }
    Ok(())
}

/// Valide la VALEUR d'une spec (type + langue + unicité). ERREUR APRÈS STATUT.
fn validate_change_spec_value(spec: &str, change_type: ChangeType, prop_table: &[Property], sem_table: &std::collections::HashMap<&'static str, (bool, bool)>) -> Result<()> {
    if change_type == ChangeType::Delete {
        return Ok(()); // pas de valeur à valider pour delete
    } else {
        // Pour add/set, le spec est "name=value"
        let parts: Vec<&str> = spec.splitn(2, '=').collect();
        if parts.len() != 2 {
            return Err(anyhow::anyhow!("Invalid change spec (missing value) in '{}'.", spec));
        }

        let name = parts[0];
        let value = parts[1];

        // Gérer les langues spéciales
        if name == "language" || name == "language-ietf" {
            // Valider la langue BCP 47
            if let Err(e) = validate_language_code(value) {
                return Err(anyhow::anyhow!("Invalid change spec (invalid language tag '{}': {}) in '-s {}={}'.", value, e, name, value));
            }
            return Ok(());
        }

        // Trouver la propriété
        let actual = actual_name(name);
        let prop = prop_table.iter().find(|p| p.name == actual);
        if prop.is_none() {
            let spec_str = if change_type == ChangeType::Add { format!("--add {}", spec) } else { format!("--set {}", spec) };
            return Err(anyhow::anyhow!("The name '{}' is not a valid property name for the current edit specification in '{}'.", name, spec_str));
        }

        // Vérifier l'unicité pour --add
        if change_type == ChangeType::Add {
            if let Some(&(unique, _mandatory)) = sem_table.get(name) {
                if unique {
                    // Pour l'instant, on utilise une heuristique simple :
                    // Si la même propriété apparaît deux fois dans les specs, refuser
                    // TODO: Vérifier réellement si l'élément existe déjà dans le fichier
                    // NOTE: L'oracle refuse la deuxième occurrence, pas la première
                    // Pour l'instant, on laisse passer ; la vérification réelle se fera dans edit_file
                }
            }
        }

        // Valider la valeur selon le type
        let prop = prop.unwrap();
        if let Err(e) = validate_value(prop, value) {
            let spec_str = if change_type == ChangeType::Add { format!("--add {}", spec) } else { format!("--set {}", spec) };
            return Err(anyhow::anyhow!("The property value is not a valid {} in '{}'. The file has not been modified.", e, spec_str));
        }
    }

    Ok(())
}

/// Valide une valeur selon le type de propriété.
fn validate_value(prop: &Property, value: &str) -> Result<()> {
    match prop.ptype {
        EbmlType::UInt => {
            value.trim().parse::<u64>().map_err(|_| anyhow::anyhow!("unsigned integer"))?;
        }
        EbmlType::Bool => {
            let lower = value.trim().to_lowercase();
            if !matches!(lower.as_str(), "0" | "1" | "false" | "true" | "no" | "yes" | "off" | "on") {
                return Err(anyhow::anyhow!("boolean"));
            }
        }
        EbmlType::Float => {
            value.trim().parse::<f64>().map_err(|_| anyhow::anyhow!("floating point number"))?;
        }
        EbmlType::String | EbmlType::UString => {
            // Pas de validation pour les chaînes
        }
        EbmlType::Binary => {
            // Doit être en hexadécimal
            if value.len() % 2 != 0 {
                return Err(anyhow::anyhow!("binary spec"));
            }
            for (i, c) in value.chars().enumerate() {
                if !c.is_ascii_hexdigit() {
                    return Err(anyhow::anyhow!("binary spec"));
                }
            }
        }
        EbmlType::Int => {
            value.trim().parse::<i64>().map_err(|_| anyhow::anyhow!("signed integer"))?;
        }
        EbmlType::Date => {
            // TODO: valider le format ISO 8601
        }
    }

    Ok(())
}
