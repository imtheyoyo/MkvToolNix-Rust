//! Couche Matroska — pendant de `libmatroska` + `src/common/` :
//! lecture/écriture des segments, pistes, clusters.

use super::ebml::EbmlReader;
use super::ids::*;
use anyhow::{bail, Result};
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

/// Type du callback de progression (0-100).
pub type ProgressFn<'a> = &'a dyn Fn(u64);

/// Lit les pistes d'un fichier Matroska via le segment `Tracks`.
/// Retourne (SegmentInfo, Vec<TrackInfo>).
pub fn read_tracks(path: &Path) -> Result<(SegmentInfo, Vec<TrackInfo>)> {
    read_tracks_with_progress(path, &mut |_| {})
}

/// Comme read_tracks mais reporte la progression (0-100) pendant le scan des Clusters.
pub fn read_tracks_with_progress(
    path: &Path,
    on_progress: &mut dyn FnMut(u64),
) -> Result<(SegmentInfo, Vec<TrackInfo>)> {
    let file_size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    on_progress(0);
    let mut reader = open_reader(path)?;
    // Le scan descend dans le Segment (maître) en flux, sans l'allouer :
    // `end` = fin du fichier, ou u64::MAX si la taille est inconnue.
    let end = if file_size > 0 { file_size } else { u64::MAX };
    let mut info = SegmentInfo::default();
    let mut tracks = Vec::new();
    let mut clusters_seen = 0u64;
    read_tracks_recursive_bounded(
        &mut reader,
        &mut info,
        &mut tracks,
        end,
        file_size,
        on_progress,
        &mut clusters_seen,
    )?;
    on_progress(100);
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
pub fn stream_clusters<F>(path: &Path, f: F) -> Result<()>
where
    F: FnMut(Vec<u8>) -> Result<()>,
{
    stream_clusters_with_pos(path, f, |_| {})
}

/// Comme stream_clusters mais expose la progression (0-100) via un callback supplémentaire.
pub fn stream_clusters_with_pos<F, G>(path: &Path, mut f: F, mut on_progress: G) -> Result<()>
where
    F: FnMut(Vec<u8>) -> Result<()>,
    G: FnMut(u64),
{
    let file_size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let mut reader = open_reader(path)?;
    on_progress(0);

    let ebml_id = match reader.read_element_id() {
        Ok(id) => id,
        Err(_) => return Ok(()),
    };
    if ebml_id != EBML_HEADER_ID {
        bail!("En-tête EBML introuvable");
    }
    let (ebml_size, ebml_unknown) = reader.read_element_size()?;
    if ebml_unknown {
        bail!("En-tête EBML à taille inconnue non supporté");
    }
    reader.skip(ebml_size)?;

    let segment_id = match reader.read_element_id() {
        Ok(id) => id,
        Err(_) => return Ok(()),
    };
    if segment_id != SEGMENT_ID {
        bail!("Segment Matroska introuvable");
    }
    let (_segment_size, _segment_unknown) = reader.read_element_size()?;

    loop {
        let id = match reader.read_element_id() {
            Ok(id) => id,
            Err(error) if error.downcast_ref::<std::io::Error>().is_some_and(|e| e.kind() == std::io::ErrorKind::UnexpectedEof) => break,
            Err(error) => return Err(error),
        };
        let (size, unknown) = reader.read_element_size()?;
        if id == CLUSTER_ID {
            // Cluster à taille inconnue : s'étend jusqu'à la fin du fichier.
            // On lit le contenu restant une seule fois, puis on s'arrête.
            let data = if unknown {
                let pos = reader.position();
                reader.read_data(file_size.saturating_sub(pos))?
            } else {
                reader.read_data(size)?
            };
            f(data)?;
            let position = reader.position().min(file_size);
            on_progress(if file_size == 0 { 0 } else { position.saturating_mul(100) / file_size });
        } else {
            reader.skip(size)?;
        }
    }
    on_progress(100);
    Ok(())
}

/// Parcourt le Segment en flux : collecte Info/Tracks en descendant dans les
/// éléments maîtres (EBML, Segment, Info, Tracks…) SANS les allouer, et saute
/// les Clusters (buffer borné de 64 Ko, jamais chargés en RAM). La récursion
/// est bornée par `end`, la position de fin absolue du parent — on ne
/// descend jamais au-delà de la taille déclarée du maître.
fn read_tracks_recursive_bounded<R: std::io::Read + std::io::Seek>(
    reader: &mut EbmlReader<R>,
    info: &mut SegmentInfo,
    tracks: &mut Vec<TrackInfo>,
    end: u64,
    file_size: u64,
    on_progress: &mut dyn FnMut(u64),
    clusters_seen: &mut u64,
) -> Result<()> {
    while reader.position() < end {
        let id = match reader.read_element_id() {
            Ok(id) => id,
            Err(_) => break, // EOF
        };
        let (size, unknown) = reader.read_element_size()?;
        if unknown {
            // Taille inconnue : on lit jusqu'à `end` (fin du fichier ou du
            // parent) sans jamais aller au-delà, puis on termine ce niveau.
            if !is_master_element(id) {
                break;
            }
            read_tracks_recursive_bounded(
                reader,
                info,
                tracks,
                end,
                file_size,
                on_progress,
                clusters_seen,
            )?;
            return Ok(());
        }
        let content_end = reader.position().saturating_add(size).min(end);
        match id {
            CLUSTER_ID => {
                // Ne pas charger le contenu : saut borné + progression.
                reader.skip(size)?;
                *clusters_seen += 1;
                if file_size > 0 && *clusters_seen % 64 == 0 {
                    let pos = reader.position().min(file_size);
                    on_progress(pos.saturating_mul(100) / file_size);
                }
            }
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
            // Élément maître (EBML, Segment, Info, Tracks…) : récursion en
            // flux bornée par content_end — ne jamais skip() son contenu,
            // sinon Info/Tracks (dans le Segment) seraient sautés.
            _ if is_master_element(id) => {
                read_tracks_recursive_bounded(
                    reader,
                    info,
                    tracks,
                    content_end,
                    file_size,
                    on_progress,
                    clusters_seen,
                )?;
                // Ramener le curseur exactement à la fin déclarée (en cas de
                // contenu mal formé, la boucle interne peut s'arrêter tôt).
                let remaining = content_end.saturating_sub(reader.position());
                if remaining > 0 {
                    reader.skip(remaining)?;
                }
            }
            _ => {
                // Élément simple : ignorer sans allouer `size` (les Clusters
                // d'un gros fichier peuvent peser des centaines de Mo).
                reader.skip(size)?;
            }
        }
    }
    Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::ebml::{encode_element_id, encode_vint_size};

    fn element(id: u64, data: &[u8]) -> Vec<u8> {
        let mut out = encode_element_id(id);
        out.extend(encode_vint_size(data.len() as u64));
        out.extend_from_slice(data);
        out
    }

    fn uint_el(id: u64, v: u64) -> Vec<u8> {
        let bytes = v.to_be_bytes();
        let first = bytes.iter().position(|&b| b != 0).unwrap_or(bytes.len() - 1);
        element(id, &bytes[first..])
    }

    fn str_el(id: u64, s: &str) -> Vec<u8> {
        element(id, s.as_bytes())
    }

    fn f64_el(id: u64, v: f64) -> Vec<u8> {
        element(id, &v.to_be_bytes())
    }

    fn write_tmp_file(name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir()
            .join(format!("mkvtoolnix-{name}-{}-{nonce}.mkv", std::process::id()));
        std::fs::write(&path, bytes).unwrap();
        path
    }

    /// Régression : `read_tracks` doit trouver Info et Tracks DANS le Segment
    /// (maître) sans l'allouer — un `skip()` des maîtres renvoyait 0 piste.
    #[test]
    fn read_tracks_finds_info_and_tracks_inside_segment() {
        let mut info = Vec::new();
        info.extend(uint_el(TIMECODESCALE_ID, 1_000_000));
        info.extend(f64_el(DURATION_ID, 13_346.0));
        info.extend(str_el(MUXINGAPP_ID, "TestApp"));

        let mut video = Vec::new();
        video.extend(uint_el(PIXELWIDTH_ID, 640));
        video.extend(uint_el(PIXELHEIGHT_ID, 360));

        let mut entry = Vec::new();
        entry.extend(uint_el(TRACKNUMBER_ID, 1));
        entry.extend(uint_el(TRACKUID_ID, 1));
        entry.extend(uint_el(TRACKTYPE_ID, 1));
        entry.extend(str_el(CODECID_ID, "V_MPEG4/ISO/AVC"));
        entry.extend(uint_el(DEFAULT_DURATION_ID, 33_366_666));
        entry.extend(element(VIDEO_ID, &video));

        let mut segment = Vec::new();
        segment.extend(element(INFO_ID, &info));
        segment.extend(element(TRACKS_ID, &element(TRACKENTRY_ID, &entry)));
        segment.extend(element(CLUSTER_ID, &[0xE7, 0x81, 0x00]));

        let mut file = element(EBML_HEADER_ID, &[]);
        file.extend(element(SEGMENT_ID, &segment));
        let path = write_tmp_file("read-tracks", &file);

        let (info, tracks) = read_tracks_with_progress(&path, &mut |_| {}).unwrap();
        let _ = std::fs::remove_file(&path);

        assert_eq!(info.timecode_scale, 1_000_000);
        // Duration brute = 13346 unités de TimecodeScale (conversion en ns
        // faite par les appelants : 13346 * 1_000_000 = 13_346_000 ns).
        assert_eq!(info.duration, 13_346);
        assert_eq!(info.muxing_app, "TestApp");
        assert_eq!(tracks.len(), 1);
        let t = &tracks[0];
        assert_eq!(t.number, 1);
        assert_eq!(t.uid, 1);
        assert_eq!(t.track_type, 1);
        assert_eq!(t.codec_id, "V_MPEG4/ISO/AVC");
        assert_eq!(t.pixel_width, 640);
        assert_eq!(t.pixel_height, 360);
        assert_eq!(t.default_duration, 33_366_666);
    }

    #[test]
    fn read_tracks_on_huge_cluster_stays_bounded() {
        // Fichier synthétique : Segment dont un Cluster pèse 8 Mo.
        // read_tracks ne doit PAS allouer la taille du Cluster (skip borné).
        let cluster_payload = vec![0xAA; 8 * 1024 * 1024];
        let mut file = element(EBML_HEADER_ID, &[]);
        file.extend(element(SEGMENT_ID, &element(CLUSTER_ID, &cluster_payload)));

        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("mkvtoolnix-huge-{}-{nonce}.mkv", std::process::id()));
        std::fs::write(&path, &file).unwrap();

        let mut progress = Vec::new();
        let result = read_tracks_with_progress(&path, &mut |pct| progress.push(pct));
        let _ = std::fs::remove_file(&path);

        result.unwrap();
        assert!(progress.first() == Some(&0));
        assert!(progress.last() == Some(&100));
        assert!(progress.windows(2).all(|pair| pair[0] <= pair[1]));
    }

    #[test]
    fn stream_clusters_reports_absolute_progress() {
        // Deux Clusters de taille connue : progression 0 → 100 monotone.
        let mut file = element(EBML_HEADER_ID, &[]);
        let mut segment = Vec::new();
        segment.extend(element(CLUSTER_ID, &[0xE7, 0x81, 0x00]));
        segment.extend(element(CLUSTER_ID, &[0xE7, 0x81, 0x01]));
        file.extend(element(SEGMENT_ID, &segment));

        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("mkvtoolnix-progress-{}-{nonce}.mkv", std::process::id()));
        std::fs::write(&path, &file).unwrap();

        let mut clusters = Vec::new();
        let mut progress = Vec::new();
        let result = stream_clusters_with_pos(
            &path,
            |data| {
                clusters.push(data);
                Ok(())
            },
            |pct| progress.push(pct),
        );
        let _ = std::fs::remove_file(&path);

        result.unwrap();
        assert_eq!(clusters.len(), 2);
        assert!(progress.first() == Some(&0));
        assert!(progress.last() == Some(&100));
        assert!(progress.windows(2).all(|pair| pair[0] <= pair[1]));
    }
}