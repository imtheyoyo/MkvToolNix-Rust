//! Muxer Ogg minimal pour produire un flux Ogg/Vorbis ou Ogg/Opus.
//!
//! Le vrai mkvextract utilise libogg (ogg_stream_init avec un serial ALÉATOIRE),
//! donc la sortie n'est jamais byte-identique entre exécutions. On produit un Ogg
//! fonctionnellement correct : pages valides, CRC correct, granule positions exactes.

/// CRC-32 avec le polynôme Ogg (table-driven, identique à libogg/RustAudio/ogg).
/// Polynôme 0x04c11db7, init 0, pas de réflexion, shift gauche (MSB-first).
pub fn ogg_crc(data: &[u8]) -> u32 {
    let mut ret: u32 = 0;
    for &byte in data {
        ret = (ret << 8) ^ CRC_TABLE[(byte as u32 ^ (ret >> 24)) as usize];
    }
    ret
}

/// Table de CRC Ogg (256 entrées), construite au démarrage.
static CRC_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut r: u32 = (i as u32) << 24;
        let mut j = 0;
        while j < 8 {
            let msb = (r >> 31) & 1;
            let mask = if msb == 1 { 0x04c11db7u32 } else { 0 };
            r = (r << 1) ^ mask;
            j += 1;
        }
        table[i] = r;
        i += 1;
    }
    table
};

/// Muxer Ogg : construit des pages à partir de packets.
pub struct OggMuxer {
    serial: u32,
    page_seq: u32,
    granule: i64,
    /// Buffer des packets en attente (pas encore flushés en page).
    pub pending_packets: Vec<Vec<u8>>,
    /// Granule position du prochain packet à flusher.
    pending_granule: i64,
    /// header_type du prochain packet (0x02 pour BOS, 0x00 sinon).
    pending_header_type: u8,
    /// Nombre de packets déjà écrits (pour le BOS).
    packet_count: u64,
}

impl OggMuxer {
    pub fn new(serial: u32) -> Self {
        OggMuxer {
            serial,
            page_seq: 0,
            granule: 0,
            pending_packets: Vec::new(),
            pending_granule: 0,
            pending_header_type: 0x02, // BOS par défaut
            packet_count: 0,
        }
        }

    /// Ajoute un packet audio avec son granule position.
    pub fn add_packet(&mut self, data: &[u8], granule: i64, _header_type: u8) {
        if self.packet_count == 0 {
            // Premier packet : BOS.
            self.pending_header_type = 0x02;
        }
        self.pending_packets.push(data.to_vec());
        self.pending_granule = granule;
        self.packet_count += 1;
    }

    /// Flush tous les packets en attente en une page.
    pub fn flush_page(&mut self) -> Vec<u8> {
        if self.pending_packets.is_empty() {
            return Vec::new();
        }
        // Prendre possession des packets pour éviter les conflits d'emprunt.
        let packets = std::mem::take(&mut self.pending_packets);
        let segments: Vec<&[u8]> = packets.iter().map(|p| p.as_slice()).collect();
        let header_type = self.pending_header_type;
        let granule = self.pending_granule;
        self.pending_header_type = 0x00; // Les pages suivantes ne sont pas BOS.
        self.build_page(&segments, header_type, granule)
    }

    /// Construit une page Ogg.
    fn build_page(&mut self, segments: &[&[u8]], header_type: u8, granule: i64) -> Vec<u8> {
        // Table de segments (lacing values).
        let mut seg_table: Vec<u8> = Vec::with_capacity(segments.len());
        for seg in segments {
            let mut remaining = seg.len();
            while remaining >= 255 {
                seg_table.push(255);
                remaining -= 255;
            }
            seg_table.push(remaining as u8);
        }

        let body_len: usize = segments.iter().map(|s| s.len()).sum();
        let header_size = 27 + seg_table.len();

        let mut page = Vec::with_capacity(header_size + body_len);
        page.extend_from_slice(b"OggS");
        page.push(0); // version
        page.push(header_type);
        page.extend_from_slice(&granule.to_le_bytes()); // granule (8 octets LE signé)
        page.extend_from_slice(&self.serial.to_le_bytes());
        page.extend_from_slice(&self.page_seq.to_le_bytes());
        page.extend_from_slice(&[0, 0, 0, 0]); // CRC placeholder
        page.push(seg_table.len() as u8);
        page.extend_from_slice(&seg_table);
        for seg in segments {
            page.extend_from_slice(seg);
        }

        // CRC.
        let crc = ogg_crc(&page);
        page[22..26].copy_from_slice(&crc.to_le_bytes());

        self.page_seq += 1;
        page
    }
}

/// Génère un serial number aléatoire (comme le fait le vrai mkvextract).
pub fn random_serial() -> u32 {
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u32)
        .unwrap_or(0);
    let pid = std::process::id();
    let mut h = t.wrapping_mul(2654435761) ^ pid.wrapping_mul(2246822519);
    h ^= h >> 16;
    h &= 0x7fff_ffff;
    h
}

/// Délace un buffer au format Xiph (lacing Ogg) : [N-1][lacing values block0..N-2][last block].
/// Retourne les N blocks. Identique à `unlace_memory_xiph` du mkvextract C++.
pub fn unlace_xiph(buffer: &[u8]) -> Vec<Vec<u8>> {
    if buffer.is_empty() {
        return Vec::new();
    }
    let num_blocks = buffer[0] as usize + 1;
    let mut sizes: Vec<usize> = Vec::new();
    let mut ptr = 1usize;
    let end = buffer.len();
    let mut last_size = end;

    for _ in 0..num_blocks - 1 {
        let mut size = 0usize;
        while ptr < end && buffer[ptr] == 255 {
            size += 255;
            ptr += 1;
        }
        if ptr >= end {
            break;
        }
        size += buffer[ptr] as usize;
        ptr += 1;
        sizes.push(size);
        last_size -= size;
    }
    sizes.push(last_size - ptr);

    let mut blocks = Vec::new();
    let mut offset = ptr;
    for &size in &sizes {
        if offset + size > end {
            break;
        }
        blocks.push(buffer[offset..offset + size].to_vec());
        offset += size;
    }
    blocks
}