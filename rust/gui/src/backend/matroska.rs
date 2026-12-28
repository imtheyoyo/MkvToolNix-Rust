//! Couche Matroska — pendant de `libmatroska` + `src/common/` :
//! lecture/écriture des segments, pistes, clusters.

use super::ebml::EbmlReader;
use super::ids::*;
use anyhow::Result;
use std::fs::File;
use std::io::BufReader;
use std::path::Path;

/// Une piste Matroska telle qu'exposée par mkvmerge/mkvinfo.
#[derive(Debug, Clone)]
pub struct TrackInfo {
    pub number: u64,
    pub uid: u64,
    pub track_type: u64,
    pub codec_id: String,
    /// CodecPrivate (ID 0x63A2) : données privées du codec (SPS/PPS pour H.264/H.265, etc.).
    pub codec_private: Vec<u8>,
    pub name: String,
    pub language: String,
    /// Video
    pub pixel_width: u64,
    pub pixel_height: u64,
    /// Audio
    pub sampling_freq: f64,
    pub channels: u64,
    pub bitrate: u64,
    /// Divers
    pub default_duration: u64,
    pub default_decodable: bool,
}

/// Information globale (Info).
#[derive(Debug, Clone, Default)]
pub struct SegmentInfo {
    pub timecode_scale: u64,
    /// Durée en nanosecondes (Element Duration = float 64 bits Matroska).
    pub duration: u64,
    pub date_utc: Vec<u8>,
    pub muxing_app: String,
    pub writing_app: String,
    /// SegmentUID (0x73A4), 16 octets, si présent dans le fichier source.
    pub segment_uid: Option<[u8; 16]>,
}

/// Ouvre un fichier Matroska et retourne un lecteur EBML.
pub fn open_reader(path: &Path) -> Result<EbmlReader<BufReader<File>>> {
    let file = File::open(path)?;
    Ok(EbmlReader::new(BufReader::new(file)))
}

/// Lit les pistes d'un fichier Matroska via le segment `Tracks`.
/// Retourne (SegmentInfo, Vec<TrackInfo>).
pub fn read_tracks(path: &Path) -> Result<(SegmentInfo, Vec<TrackInfo>)> {
    let mut reader = open_reader(path)?;
    let mut info = SegmentInfo::default();
    let mut tracks = Vec::new();
    read_tracks_recursive(&mut reader, &mut info, &mut tracks)?;
    Ok((info, tracks))
}

/// Lit tous les Clusters d'un fichier Matroska (charge utile brute : Timestamp + frames).
///
/// Retourne la liste des contenus de Cluster (tels que stockés entre l'ID Cluster
/// et sa taille). Suffisant pour recopier les frames d'un fichier source vers une
/// sortie, en préservant l'ordre et les timestamps.
///
/// **ATTENTION** : cette fonction charge TOUS les clusters en RAM. Pour les gros
/// fichiers (> 1 Go), préférer `stream_clusters` qui traite un cluster à la fois.
pub fn read_clusters(path: &Path) -> Result<Vec<Vec<u8>>> {
    let mut clusters = Vec::new();
    stream_clusters(path, |data| {
        clusters.push(data);
        Ok(())
    })?;
    Ok(clusters)
}

/// Parcourt un fichier Matroska en flux et appelle `f` pour chaque Cluster
/// (charge utile brute). N'accumule jamais tous les clusters en RAM : adapté
/// aux gros fichiers (plusieurs Go).
pub fn stream_clusters<F>(path: &Path, mut f: F) -> Result<()>
where
    F: FnMut(Vec<u8>) -> Result<()>,
{
    let mut reader = open_reader(path)?;
    stream_clusters_recursive(&mut reader, &mut f)
}

/// Comme stream_clusters mais expose la progression (0-100) via un callback supplémentaire.
pub fn stream_clusters_with_pos<F, G>(path: &Path, mut f: F, mut on_progress: G) -> Result<()>
where
    F: FnMut(Vec<u8>) -> Result<()>,
    G: FnMut(u64),
{
    let mut reader = open_reader(path)?;
    let file_size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    stream_clusters_recursive_pos(&mut reader, &mut f, &mut on_progress, file_size)
}

fn stream_clusters_recursive_pos<R: std::io::Read + std::io::Seek, F, G>(reader: &mut EbmlReader<R>, f: &mut F, on_progress: &mut G, file_size: u64) -> Result<()>
where
    F: FnMut(Vec<u8>) -> Result<()>,
    G: FnMut(u64),
{
    loop {
        let id = match reader.read_element_id() {
            Ok(id) => id,
            Err(_) => return Ok(()),
        };
        let (size, _unknown) = reader.read_element_size()?;
        if id == CLUSTER_ID {
            // Progression : position APRÈS lecture du cluster comme le vrai
            // tracks.cpp:499 (getFilePointer() après read_next_cluster — le pointeur
            // est alors en fin de contenu du cluster).
            let pos = if file_size > 0 {
                let read_pos = reader.position();
                read_pos * 100 / file_size
            } else {
                0
            };
            on_progress(pos);
            let data = reader.read_data(size)?;
            f(data)?;
        } else if is_master_element(id) {
            // Récursion dans les maîtres (Segment, Tracks, etc.) pour trouver les Clusters.
            let data = reader.read_data(size)?;
            let mut sub = EbmlReader::new(std::io::Cursor::new(data));
            stream_clusters_recursive_pos(&mut sub, f, on_progress, file_size)?;
        } else {
            // Élément simple : ignorer.
            let _ = reader.read_data(size)?;
        }
    }
}

fn stream_clusters_recursive<R: std::io::Read, F>(reader: &mut EbmlReader<R>, f: &mut F) -> Result<()>
where
    F: FnMut(Vec<u8>) -> Result<()>,
{
    loop {
        let id = match reader.read_element_id() {
            Ok(id) => id,
            Err(_) => return Ok(()),
        };
        let (size, _unknown) = reader.read_element_size()?;
        if id == CLUSTER_ID {
            // Charge utile du Cluster : transférée à `f` puis libérée (streaming).
            let data = reader.read_data(size)?;
            f(data)?;
        } else if is_master_element(id) {
            // Récursion dans les maîtres (Segment, Tracks, etc.) pour trouver les Clusters.
            let data = reader.read_data(size)?;
            let mut sub = EbmlReader::new(std::io::Cursor::new(data));
            stream_clusters_recursive(&mut sub, f)?;
        } else {
            // Élément simple : ignorer.
            let _ = reader.read_data(size)?;
        }
    }
}

fn read_tracks_recursive<R: std::io::Read>(
    reader: &mut EbmlReader<R>,
    info: &mut SegmentInfo,
    tracks: &mut Vec<TrackInfo>,
) -> Result<()> {
    // Lit des éléments jusqu'à la fin du flux parent (ou EOF).
    loop {
        let id = match reader.read_element_id() {
            Ok(id) => id,
            Err(_) => return Ok(()), // EOF
        };
        let (size, _unknown) = reader.read_element_size()?;
        match id {
            TRACKENTRY_ID => {
                let data = reader.read_data(size)?;
                tracks.push(parse_track_entry(&data)?);
            }
            TIMECODESCALE_ID => info.timecode_scale = parse_uint(&reader.read_data(size)?),
            DURATION_ID => {
                // Matroska Duration = float 64 bits big-endian, en nanosecondes.
                let data = reader.read_data(size)?;
                info.duration = parse_float(&data) as u64;
            }
            MUXINGAPP_ID => info.muxing_app = String::from_utf8_lossy(&reader.read_data(size)?).into_owned(),
            WRITINGAPP_ID => info.writing_app = String::from_utf8_lossy(&reader.read_data(size)?).into_owned(),
            SEGMENT_UID_ID => {
                let data = reader.read_data(size)?;
                if data.len() == 16 {
                    let mut arr = [0u8; 16];
                    arr.copy_from_slice(&data);
                    info.segment_uid = Some(arr);
                }
            }
            // Élément maîtresse : récursion (Info, Tracks, TrackEntry contenu dans Audio/Video...).
            _ if is_master_element(id) => {
                let data = reader.read_data(size)?;
                let mut sub = EbmlReader::new(std::io::Cursor::new(data));
                read_tracks_recursive(&mut sub, info, tracks)?;
            }
            _ => {
                // Ignorer sans allouer `size` : les Clusters d'un gros fichier
                // peuvent peser des centaines de Mo (OOM / plantage Windows).
                reader.skip(size)?;
            }
        }
    }
}

pub fn is_master_element(id: u64) -> bool {
    matches!(
        id,
        EBML_HEADER_ID
            | MATROSKA_ID
            | INFO_ID
            | TRACKS_ID
            | TRACKENTRY_ID
            | VIDEO_ID
            | AUDIO_ID
            | CHAPTER_ATOM_ID
            | CHAPTER_DISPLAY_ID
            | super::ids::ATTACHMENTS_ID
            | super::ids::TAGS_ID
            | super::ids::TAG_ID
            | super::ids::TARGETS_ID
            | super::ids::CUES_ID
    )
}

/// Parse un élément TrackEntry brut.
fn parse_track_entry(data: &[u8]) -> Result<TrackInfo> {
    let mut t = TrackInfo {
        number: 0,
        uid: 0,
        track_type: 0,
        codec_id: String::new(),
        codec_private: Vec::new(),
        name: String::new(),
        language: String::new(),
        pixel_width: 0,
        pixel_height: 0,
        sampling_freq: 0.0,
        channels: 0,
        bitrate: 0,
        default_duration: 0,
        default_decodable: true,
    };
    let mut cursor = std::io::Cursor::new(data);
    let mut reader = EbmlReader::new(&mut cursor);
    parse_track_entry_into(&mut reader, &mut t)?;
    Ok(t)
}

fn parse_track_entry_into<R: std::io::Read>(reader: &mut EbmlReader<R>, t: &mut TrackInfo) -> Result<()> {
    loop {
        let id = match reader.read_element_id() {
            Ok(id) => id,
            Err(_) => break,
        };
        let (size, _) = reader.read_element_size()?;
        match id {
            TRACKNUMBER_ID => t.number = parse_uint(&reader.read_data(size)?),
            TRACKUID_ID => t.uid = parse_uint(&reader.read_data(size)?),
            TRACKTYPE_ID => t.track_type = parse_uint(&reader.read_data(size)?),
            CODECID_ID => t.codec_id = String::from_utf8_lossy(&reader.read_data(size)?).into_owned(),
            CODECPRIVATE_ID => t.codec_private = reader.read_data(size)?,
            NAME_ID => t.name = String::from_utf8_lossy(&reader.read_data(size)?).into_owned(),
            LANGUAGE_ID => t.language = String::from_utf8_lossy(&reader.read_data(size)?).into_owned(),
            PIXELWIDTH_ID => t.pixel_width = parse_uint(&reader.read_data(size)?),
            PIXELHEIGHT_ID => t.pixel_height = parse_uint(&reader.read_data(size)?),
            SAMPLINGFREQ_ID => t.sampling_freq = parse_float(&reader.read_data(size)?),
            CHANNELS_ID => t.channels = parse_uint(&reader.read_data(size)?),
            BITRATE_ID => t.bitrate = parse_uint(&reader.read_data(size)?),
            DEFAULT_DURATION_ID => t.default_duration = parse_uint(&reader.read_data(size)?),
            DEFAULT_DECODABLE_FLAGS_ID => t.default_decodable = parse_uint(&reader.read_data(size)?) != 0,
            // Video (0xE0) et Audio (0xE1) sont des maîtres : récursion.
            _ if is_master_element(id) => {
                let sub_data = reader.read_data(size)?;
                let mut sub = EbmlReader::new(std::io::Cursor::new(sub_data));
                parse_track_entry_into(&mut sub, t)?;
            }
            _ => {
                reader.read_data(size)?;
            }
        }
    }
    Ok(())
}

fn parse_uint(data: &[u8]) -> u64 {
    let mut v = 0u64;
    for &b in data {
        v = (v << 8) | b as u64;
    }
    v
}

fn parse_float(data: &[u8]) -> f64 {
    // RFC 8794 §7 : les Float Elements Matroska sont en BIG-endian.
    match data.len() {
        4 => {
            let bits = u32::from_be_bytes(data.try_into().unwrap());
            f32::from_bits(bits) as f64
        }
        8 => {
            let bits = u64::from_be_bytes(data.try_into().unwrap());
            f64::from_bits(bits)
        }
        _ => 0.0,
    }
}