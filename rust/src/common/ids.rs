//! Identifiants EBML/Matroska (pendant de `common/element_id.h` et Matroska spec).
//! Les IDs sont des entiers sur 8 octets maximum, stockés tels quels.

// --- Racines ---
pub const EBML_HEADER_ID: u64 = 0x1A45DFA3;
pub const MATROSKA_ID: u64 = 0x18538067;

// --- Structure ---
/// ID Segment (0x18538067 en big-endian littéral, comme l'écrit mkvmerge).
pub const SEGMENT_ID: u64 = 0x18538067;
pub const TRACKENTRY_ID: u64 = 0xAE;
pub const CLUSTER_ID: u64 = 0x1F43B675;
pub const CHAPTERATOM_ID: u64 = 0x45A3;

// --- Chapters ---
// IDs réels d'après libmatroska / element_info.cpp (MKV v4) :
//   Chapters=0x1043A770, EditionEntry=0x45B9, ChapterAtom=0xB6,
//   ChapterUID=0x73C4, ChapterTimeStart=0x91, ChapterDisplay=0x80,
//   ChapterString=0x85, ChapterLanguage=0x437C, EditionUID=0x45BC.
pub const CHAPTERS_ID: u64 = 0x1043A770;
pub const EDITION_ENTRY_ID: u64 = 0x45B9;
pub const CHAPTER_ATOM_ID: u64 = 0xB6;
pub const CHAPTER_DISPLAY_ID: u64 = 0x80;
pub const CHAPTER_STRING_ID: u64 = 0x85;
pub const CHAPTER_LANGUAGE_ID: u64 = 0x437C;
pub const CHAPTER_UID_ID: u64 = 0x73C4;
pub const EDITION_UID_ID: u64 = 0x45BC;
pub const CHAPTER_TIME_START_ID: u64 = 0x91;
pub const CHAPTER_TIME_END_ID: u64 = 0x92;
pub const CHAPTER_HIDDEN_ID: u64 = 0x98;
pub const CHAPTER_ENABLED_ID: u64 = 0x4598;
pub const CHAPTER_TRANSMITTED_ID: u64 = 0x45A2;

// --- Tags ---
pub const TAGS_ID: u64 = 0x1254C367;
pub const TAG_ID: u64 = 0x7373;
pub const TARGETS_ID: u64 = 0x63C0;
pub const SIMPLETAG_ID: u64 = 0x67A8;
pub const TAG_NAME_ID: u64 = 0x45A9;
pub const TAG_LANGUAGE_ID: u64 = 0x47A5;
pub const TAG_DEFAULT_LANGUAGE_ID: u64 = 0x22B59C;
pub const TAG_STRING_ID: u64 = 0x4487;
pub const TAG_BINARY_ID: u64 = 0x4485;
pub const TAG_TAGS_ID: u64 = 0x44A4; // Nested tags? No, that's not right.

// --- Attachments ---
pub const ATTACHMENTS_ID: u64 = 0x1941A469;
pub const ATTACHED_FILE_ID: u64 = 0x61A7;
pub const FILE_DESCRIPTION_ID: u64 = 0x467E;
pub const FILE_NAME_ID: u64 = 0x466E;
pub const FILE_MIME_TYPE_ID: u64 = 0x4660;
pub const FILE_DATA_ID: u64 = 0x465C;
pub const FILE_DATA_URL_ID: u64 = 0x465AE;

// --- Cues ---
pub const CUES_ID: u64 = 0x1C53BB6B;
pub const CUE_POINT_ID: u64 = 0xBB;
pub const CUE_TIME_ID: u64 = 0xB3;
pub const CUE_TRACK_POSITIONS_ID: u64 = 0xB7;
pub const CUE_TRACK_ID: u64 = 0xF7;
pub const CUE_CLUSTER_POSITION_ID: u64 = 0xF1;
pub const CUE_BLOCK_NUMBER_ID: u64 = 0x5378;
pub const CUE_CODEC_STATE_ID: u64 = 0xEA;
pub const CUE_DURATION_ID: u64 = 0xB2;
pub const CUE_RELATIVE_POSITIONS_ID: u64 = 0x53B5;
/// ID CueRelativePosition (alias) : 0x53B5.
pub const CUE_RELATIVE_POSITION_ID: u64 = 0xF0;
/// ID Timestamp (Timecode du Cluster) : 0xE7.
pub const TIMECODE_ID: u64 = 0xE7;
/// ID SimpleBlock (frame vidéo/audio) : 0xA3.
pub const SIMPLEBLOCK_ID: u64 = 0xA3;
/// ID BlockGroup : 0xA0.
pub const BLOCKGROUP_ID: u64 = 0xA0;
/// ID Block : 0xA1.
pub const BLOCK_ID: u64 = 0xA1;

// --- Informations globales ---
pub const INFO_ID: u64 = 0x1549A966;
pub const TIMECODESCALE_ID: u64 = 0x2AD7B1;
pub const DURATION_ID: u64 = 0x4489;
/// ID BlockDuration : 0x9B (1 octet).
pub const BLOCK_DURATION_ID: u64 = 0x9B;
pub const DATE_UTC_ID: u64 = 0x4461;
pub const MUXINGAPP_ID: u64 = 0x5741;
pub const WRITINGAPP_ID: u64 = 0x5742;

// --- Piste ---
pub const TRACKS_ID: u64 = 0x1654AE6B;
/// ID TrackNumber (spec Matroska officielle, RFC 9559) : 0xD7.
pub const TRACK_NUMBER_ID: u64 = 0xD7;
/// ID TrackUID : 0x73C5.
pub const TRACKUID_ID: u64 = 0x73C5;
/// Alias conservé (utilisé par d'autres modules).
pub const TRACKNUMBER_ID: u64 = 0xD7;
/// Alias de TRACKENTRY_ID (0xAE) : TrackEntry.
pub const TRACK_ENTRY_ID: u64 = 0xAE;
pub const TRACKTYPE_ID: u64 = 0x83;
pub const CODECID_ID: u64 = 0x86;
pub const CODECPRIVATE_ID: u64 = 0x63A2;
pub const CODECSETTINGS_ID: u64 = 0x6386;
pub const NAME_ID: u64 = 0x536E;
pub const LANGUAGE_ID: u64 = 0x22B59C;
pub const LANGUAGE_IETF_ID: u64 = 0x22B59D;
pub const DEFAULT_DURATION_ID: u64 = 0x23E383;
pub const DEFAULT_DECODABLE_FLAGS_ID: u64 = 0x9A;

// --- Propriétés de piste (mkvpropedit, IDs d'après la spec officielle RFC 9559) ---
pub const FLAG_ENABLED_ID: u64 = 0xB9;
pub const FLAG_DEFAULT_ID: u64 = 0x88;
pub const FLAG_FORCED_ID: u64 = 0x55AA;
pub const FLAG_HEARING_IMPAIRED_ID: u64 = 0x55AB;
pub const FLAG_VISUAL_IMPAIRED_ID: u64 = 0x55AC;
pub const FLAG_TEXT_DESCRIPTIONS_ID: u64 = 0x55AD;
pub const FLAG_ORIGINAL_ID: u64 = 0x55AE;
pub const FLAG_COMMENTARY_ID: u64 = 0x55AF;
pub const FLAG_LACING_ID: u64 = 0x9C;
pub const CODEC_NAME_ID: u64 = 0x258688;
pub const CODEC_DELAY_ID: u64 = 0x56AA;
pub const TITLE_ID: u64 = 0x7BA9;
pub const SEGMENT_FILENAME_ID: u64 = 0x7384;
pub const PREV_FILENAME_ID: u64 = 0x3C83AB;
pub const NEXT_FILENAME_ID: u64 = 0x3E83BB;
/// SegmentUUID (binaire 128 bits) : 0x73A4.
pub const SEGMENT_UID_ID: u64 = 0x73A4;
/// PrevUUID (binaire 128 bits) : 0x3CB923.
pub const PREV_UID_ID: u64 = 0x3CB923;
/// NextUUID (binaire 128 bits) : 0x3EB923.
pub const NEXT_UID_ID: u64 = 0x3EB923;

// --- Video ---
pub const VIDEO_ID: u64 = 0xE0;
pub const PIXELWIDTH_ID: u64 = 0xB0;
pub const PIXELHEIGHT_ID: u64 = 0xBA;
pub const DISPLAYWIDTH_ID: u64 = 0x54B3;
pub const DISPLAYHEIGHT_ID: u64 = 0x54BB;
pub const DISPLAYUNIT_ID: u64 = 0x54B2;
pub const ASPECTRATIO_TYPE_ID: u64 = 0x54B4;

// --- Éléments vidéo (mkvpropedit) ---
/// VideoColour (sous-élément de TrackVideo) : 0x55B0.
pub const VIDEO_COLOUR_ID: u64 = 0x55B0;
pub const VIDEO_ALPHA_MODE_ID: u64 = 0x53C0;
pub const VIDEO_FLAG_INTERLACED_ID: u64 = 0x9A;
pub const VIDEO_DISPLAY_WIDTH_ID: u64 = 0x54B0;
pub const VIDEO_DISPLAY_HEIGHT_ID: u64 = 0x54BA;
pub const VIDEO_PIXEL_CROP_BOTTOM_ID: u64 = 0x54AA;
pub const VIDEO_PIXEL_CROP_TOP_ID: u64 = 0x54BB;
pub const VIDEO_PIXEL_CROP_LEFT_ID: u64 = 0x54CC;
pub const VIDEO_PIXEL_CROP_RIGHT_ID: u64 = 0x54DD;
pub const VIDEO_ASPECT_RATIO_ID: u64 = 0x54B3;
pub const VIDEO_FIELD_ORDER_ID: u64 = 0x9D;
pub const VIDEO_STEREO_MODE_ID: u64 = 0x53B8;
pub const VIDEO_COLOUR_MATRIX_ID: u64 = 0x55B1;
pub const VIDEO_BITS_PER_CHANNEL_ID: u64 = 0x55B2;
pub const VIDEO_CHROMA_SUBSAMP_HORZ_ID: u64 = 0x55B3;
pub const VIDEO_CHROMA_SUBSAMP_VERT_ID: u64 = 0x55B4;
pub const VIDEO_CB_SUBSAMP_HORZ_ID: u64 = 0x55B5;
pub const VIDEO_CB_SUBSAMP_VERT_ID: u64 = 0x55B6;
pub const VIDEO_CHROMA_SIT_HORZ_ID: u64 = 0x55B7;
pub const VIDEO_CHROMA_SIT_VERT_ID: u64 = 0x55B8;
pub const VIDEO_COLOUR_RANGE_ID: u64 = 0x55B9;
pub const VIDEO_COLOUR_TRANSFER_CHARACTER_ID: u64 = 0x55BA;
pub const VIDEO_COLOUR_PRIMARIES_ID: u64 = 0x55BB;
pub const VIDEO_COLOUR_MAX_CLLL_ID: u64 = 0x55BC;
pub const VIDEO_COLOUR_MAX_FALL_ID: u64 = 0x55BD;
pub const VIDEO_COLOUR_MASTER_META_ID: u64 = 0x55D0;
pub const VIDEO_R_CHROMA_X_ID: u64 = 0x55D1;
pub const VIDEO_R_CHROMA_Y_ID: u64 = 0x55D2;
pub const VIDEO_G_CHROMA_X_ID: u64 = 0x55D3;
pub const VIDEO_G_CHROMA_Y_ID: u64 = 0x55D4;
pub const VIDEO_B_CHROMA_X_ID: u64 = 0x55D5;
pub const VIDEO_B_CHROMA_Y_ID: u64 = 0x55D6;
pub const VIDEO_WHITE_POINT_CHROMA_X_ID: u64 = 0x55D7;
pub const VIDEO_WHITE_POINT_CHROMA_Y_ID: u64 = 0x55D8;
pub const VIDEO_LUMINANCE_MAX_ID: u64 = 0x55D9;
pub const VIDEO_LUMINANCE_MIN_ID: u64 = 0x55DA;
pub const VIDEO_PROJECTION_ID: u64 = 0x7670;
pub const VIDEO_PROJECTION_TYPE_ID: u64 = 0x7671;
pub const VIDEO_PROJECTION_PRIVATE_ID: u64 = 0x7672;
pub const VIDEO_PROJECTION_POSE_YAW_ID: u64 = 0x7673;
pub const VIDEO_PROJECTION_POSE_PITCH_ID: u64 = 0x7674;
pub const VIDEO_PROJECTION_POSE_ROLL_ID: u64 = 0x7675;

// --- Audio (mkvpropedit) ---
pub const AUDIO_ID: u64 = 0xE1;
pub const AUDIO_SAMPLING_FREQ_ID: u64 = 0xB5;
pub const AUDIO_OUTPUT_SAMPLING_FREQ_ID: u64 = 0x78B5;
pub const AUDIO_CHANNELS_ID: u64 = 0x9F;
pub const AUDIO_BIT_DEPTH_ID: u64 = 0x6264;
pub const EMPHASIS_ID: u64 = 0x52F1;
/// Alias conservé (utilisé par mkv_writer/matroska).
pub const SAMPLINGFREQ_ID: u64 = 0xB5;
/// Alias conservé (utilisé par mkv_writer/matroska).
pub const OUTPUTSAMPLING_ID: u64 = 0x78B5;
/// Alias conservé (utilisé par mkv_writer/matroska).
pub const CHANNELS_ID: u64 = 0x9F;
/// Alias conservé (utilisé par matroska).
pub const CHANNELPOSITIONS_ID: u64 = 0x7D7B;
/// Alias conservé (utilisé par matroska).
pub const BITRATE_ID: u64 = 0x9C; // hors Audio, mais utilisé

// --- Chaînes de sous-titres ---
pub const CODECSID_STRING: &str = "V_TEXT";

// --- Types ---
pub const TRACKTYPE_VIDEO: u64 = 1;
pub const TRACKTYPE_AUDIO: u64 = 2;
pub const TRACKTYPE_COMPLEX: u64 = 3;
pub const TRACKTYPE_LOGO: u64 = 0x10;
pub const TRACKTYPE_BUTTONS: u64 = 0x11;
pub const TRACKTYPE_CONTROL: u64 = 0x12;
pub const TRACKTYPE_TEXT: u64 = 0x20; // V_TEXT / S_TEXT / etc.
pub const TRACKTYPE_SUBTITLES: u64 = 0x11; // Alias pour les sous-titres

/// CodecIDs les plus fréquents (pendant de `common/codecid.h` allégé).
pub fn tracktype_from_codec_id(codec_id: &str) -> u64 {
    match codec_id {
        "V_MPEG4/ISO/AVC" | "V_MPEGH/ISO/HEVC" | "V_MPEG4/ISO/ASP" | "V_VP8" | "V_VP9" | "V_AV1" => TRACKTYPE_VIDEO,
        "A_AAC" | "A_VORBIS" | "A_FLAC" | "A_OPUS" | "A_DTS" | "A_MP3" | "A_PCM/INT/LIT" => TRACKTYPE_AUDIO,
        "S_TEXT/UTF8" | "S_TEXT/SSA" | "S_TEXT/ASS" | "S_TEXT/S_TEXT" => TRACKTYPE_TEXT,
        _ => TRACKTYPE_COMPLEX,
    }
}