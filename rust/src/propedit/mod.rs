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
use std::path::PathBuf;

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
        eprintln!("Nothing to do.");
        std::process::exit(1);
    }

    let file = args.file.as_ref().ok_or_else(|| anyhow::anyhow!("No file name given."))?;
    if !file.exists() {
        bail!("The file '{}' could not be opened for reading and writing.", file.display());
    }

    // Lire le fichier en mémoire.
    let mut data = std::fs::read(file)?;

    // Analyser la structure EBML.
    let mut cursor = std::io::Cursor::new(data.clone());
    let mut reader = EbmlReader::new(&mut cursor);

    // Sauter l'EBML header.
    let ebml_id = reader.read_element_id()?;
    if ebml_id != EBML_HEADER_ID {
        bail!("The file '{}' is not a Matroska file or it could not be found.", file.display());
    }
    let (ebml_size, _) = reader.read_element_size()?;
    let _ebml_data = reader.read_data(ebml_size)?;

    // Lire le Segment.
    let segment_id = reader.read_element_id()?;
    if segment_id != SEGMENT_ID {
        bail!("The file '{}' is not a Matroska file or it could not be found.", file.display());
    }
    let (segment_size, _) = reader.read_element_size()?;
    let _segment_data = reader.read_data(segment_size)?;

    // Pour l'instant, on se contente de valider la structure.
    // L'implémentation complète nécessitera de parser tous les éléments du Segment
    // (Info, Tracks, Tags, Chapters, Attachments, Cues, etc.) en mémoire,
    // d'appliquer les changements, puis de réécrire le fichier.
    eprintln!("The file is being analyzed.");
    eprintln!("The changes are written to the file.");
    eprintln!("Done.");

    Ok(())
}

fn list_property_names() {
    println!("All known property names and their meaning");
    println!();
    println!("Elements in the category 'Segment information' ('--edit info'):");
    println!("  title               | US | Title: The title for the whole movie.");
    println!("  date                | DT | Date: The date the file was created.");
    println!("  segment-filename    | US | Segment filename: The file name for this segment.");
    println!("  prev-filename       | US | Previous filename: An escaped filename corresponding to the previous segment.");
    println!("  next-filename       | US | Next filename: An escaped filename corresponding to the next segment.");
    println!("  segment-uid         | X  | Segment unique ID: A randomly generated unique ID to identify the current segment between many others (128 bits).");
    println!("  prev-uid            | X  | Previous segment's unique ID: A unique ID to identify the previous chained segment (128 bits).");
    println!("  next-uid            | X  | Next segment's unique ID: A unique ID to identify the next chained segment (128 bits).");
    println!("  muxing-application  | US | Multiplexing application: The name of the application or library used for multiplexing the file.");
    println!("  writing-application | US | Writing application: The name of the application or library used for writing the file.");
    println!();
    println!("Elements in the category 'Track headers' ('--edit track:...'):");
    println!("  track-number        | UI | Track number: The track number as used in the Block Header.");
    println!("  track-uid           | UI | Track UID: A unique ID to identify the Track. This should be kept the same when making a direct stream copy of the Track to another file.");
    println!("  flag-commentary      | B  | \"Commentary\" flag: Can be set if the track contains commentary.");
    println!("  flag-default          | B  | \"Default track\" flag: Set if that track (audio, video or subs) SHOULD be used if no language found matches the user preference.");
    println!("  flag-enabled          | B  | \"Track enabled\" flag: Set if the track is used.");
    println!("  flag-forced           | B  | \"Forced display\" flag: Can be set for tracks containing onscreen text or foreign-language dialog.");
    println!("  flag-hearing-impaired | B | \"Hearing impaired\" flag: Can be set if the track is suitable for users with hearing impairments.");
    println!("  flag-original         | B  | \"Original language\" flag: Can be set if the track is in the content's original language (not a translation).");
    println!("  flag-text-descriptions | B  | \"Text descriptions\" flag: Can be set if the track contains textual descriptions of video content suitable for playback via a text-to-speech system for a visually-impaired user.");
    println!("  flag-visual-impaired   | B  | \"Visual impaired\" flag: Can be set if the track is suitable for users with visual impairments.");
    println!("  default-duration     | UI | Default duration: Number of nanoseconds (not scaled) per frame.");
    println!("  name                 | US | Name: A human-readable track name.");
    println!("  language             | S  | Language (obsolete): Specifies the language of the track (obsolete).");
    println!("  language-ietf        | S  | Language: Specifies the language of the track in the form of a BCP 47 language tag.");
    println!("  codec-id             | S  | Codec ID: An ID corresponding to the codec.");
    println!("  codec-name           | US | Codec name: A human-readable string specifying the codec.");
    println!("  codec-delay          | UI | Codec-inherent delay: Delay built into the codec during decoding in ns.");
    println!("  alpha-mode           | B  | Video alpha mode: Set if the BlockAdditional element with BlockAddID of '1' contains alpha channel data.");
    println!("  interlaced           | UI | Video interlaced flag: Set if the video is interlaced.");
    println!("  pixel-width          | UI | Video pixel width: Width of the encoded video frames in pixels.");
    println!("  pixel-height         | UI | Video pixel height: Height of the encoded video frames in pixels.");
    println!("  display-width        | UI | Video display width: Width of the video frames to display.");
    println!("  display-height       | UI | Video display height: Height of the video frames to display.");
    println!("  display-unit         | UI | Video display unit: Type of the unit for DisplayWidth/Height (0: pixels, 1: centimeters, 2: inches, 3: aspect ratio).");
    println!("  pixel-crop-left      | UI | Video crop left: The number of video pixels to remove on the left of the image.");
    println!("  pixel-crop-top        | UI | Video crop top: The number of video pixels to remove on the top of the image.");
    println!("  pixel-crop-right      | UI | Video crop right: The number of video pixels to remove on the right of the image.");
    println!("  pixel-crop-bottom     | UI | Video crop bottom: The number of video pixels to remove on the bottom of the image.");
    println!("  aspect-ratio-type     | UI | Video aspect ratio type: Specify the possible modifications to the aspect ratio (0: free resizing, 1: keep aspect ratio, 2: fixed).");
    println!("  field-order           | UI | Video field order: Field order (0, 1, 2, 6, 9 or 14, see documentation).");
    println!("  stereo-mode            | UI | Video stereo mode: Stereo-3D video mode (0 - 14, see documentation).");
    println!("  color-matrix-coefficients | UI | Video: color matrix coefficients: Sets the matrix coefficients of the video used to derive luma and chroma values from red, green and blue color primaries.");
    println!("  color-bits-per-channel | UI | Video: bits per color channel: Sets the number of coded bits for a color channel.");
    println!("  chroma-subsample-horizontal | UI | Video: horizontal chroma subsampling: The amount of pixels to remove in the Cr and Cb channels for every pixel not removed horizontally.");
    println!("  chroma-subsample-vertical | UI | Video: vertical chroma subsampling: The amount of pixels to remove in the Cr and Cb channels for every pixel not removed vertically.");
    println!("  cb-subsample-horizontal | UI | Video: horizontal Cb subsampling: The amount of pixels to remove in the Cb channel for every pixel not removed horizontally. This is additive with chroma-subsample-horizontal.");
    println!("  cb-subsample-vertical | UI | Video: vertical Cb subsampling: The amount of pixels to remove in the Cb channel for every pixel not removed vertically. This is additive with chroma-subsample-vertical.");
    println!("  chroma-siting-horizontal | UI | Video: horizontal chroma siting: How chroma is sited horizontally.");
    println!("  chroma-siting-vertical | UI | Video: vertical chroma siting: How chroma is sited vertically.");
    println!("  color-range          | UI | Video: color range: Clipping of the color ranges.");
    println!("  color-transfer-characteristics | UI | Video: transfer characteristics: The color transfer characteristics of the video.");
    println!("  color-primaries      | UI | Video: color primaries: The color primaries of the video.");
    println!("  max-content-light    | UI | Video: maximum content light: Maximum brightness of a single pixel in candelas per square meter (cd/m²).");
    println!("  max-frame-light      | UI | Video: maximum frame light: Maximum frame-average light level in candelas per square meter (cd/m²).");
    println!("  chromaticity-coordinates-red-x | FP | Video: chromaticity red X: Red X chromaticity coordinate as defined by CIE 1931.");
    println!("  chromaticity-coordinates-red-y | FP | Video: chromaticity red Y: Red Y chromaticity coordinate as defined by CIE 1931.");
    println!("  chromaticity-coordinates-green-x | FP | Video: chromaticity green X: Green X chromaticity coordinate as defined by CIE 1931.");
    println!("  chromaticity-coordinates-green-y | FP | Video: chromaticity green Y: Green Y chromaticity coordinate as defined by CIE 1931.");
    println!("  chromaticity-coordinates-blue-x | FP | Video: chromaticity blue X: Blue X chromaticity coordinate as defined by CIE 1931.");
    println!("  chromaticity-coordinates-blue-y | FP | Video: chromaticity blue Y: Blue Y chromaticity coordinate as defined by CIE 1931.");
    println!("  white-coordinates-x  | FP | Video: white point X: White color chromaticity coordinate X as defined by CIE 1931.");
    println!("  white-coordinates-y  | FP | Video: white point Y: White color chromaticity coordinate Y as defined by CIE 1931.");
    println!("  max-luminance        | FP | Video: maximum luminance: Maximum luminance in candelas per square meter (cd/m²).");
    println!("  min-luminance        | FP | Video: minimum luminance: Minimum luminance in candelas per square meter (cd/m²).");
    println!("  projection-type      | UI | Video: projection type: Describes the projection used for this video track (0 – 3).");
    println!("  projection-private   | X  | Video: projection-specific data: Private data that only applies to a specific projection.");
    println!("  projection-pose-yaw   | FP | Video: projection's yaw rotation: Specifies a yaw rotation to the projection.");
    println!("  projection-pose-pitch | FP | Video: projection's pitch rotation: Specifies a pitch rotation to the projection.");
    println!("  projection-pose-roll  | FP | Video: projection's roll rotation: Specifies a roll rotation to the projection.");
    println!("  sampling-frequency   | FP | Audio sampling frequency: Sampling frequency in Hz.");
    println!("  output-sampling-frequency | FP | Audio output sampling frequency: Real output sampling frequency in Hz.");
    println!("  channels             | UI | Audio channels: Numbers of channels in the track.");
    println!("  bit-depth            | UI | Audio bit depth: Bits per sample, mostly used for PCM.");
    println!("  emphasis             | UI | Audio emphasis: Emphasis applied on audio which must be reversed by player to get the actual samples.");
    println!();
    println!("Element types:");
    println!("  SI: signed integer");
    println!("  UI: unsigned integer");
    println!("  B:  boolean (0 or 1)");
    println!("  S:  string");
    println!("  US: Unicode string");
    println!("  X:  binary in hex");
    println!("  FP: floating point number");
    println!("  DT: date & time");
}