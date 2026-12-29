//! Lecteur/écrivain EBML — pendant de `libebml` (libmatroska par-dessus).
//!
//! Format EBML (RFC 8794 §4) : un document est une séquence d'éléments.
//! Chaque élément = ID (VINT) + taille (VINT) + contenu.
//!
//! VINT : le premier octet commence par k zéros de poids fort puis un bit 1
//! (le « marqueur ») ; k+1 = nombre total d'octets de la VINT. La VINT_DATA
//! (bits restants, big-endian, marqueur RETIRÉ) donne la valeur.
//!
//! Attention, sémantiques différentes selon l'usage :
//!   - pour un ID : la valeur VINT_DATA EST l'ID (marqueur non compté).
//!     Ex. 0x1A45DFA3 s'écrit littéralement [0x1A, 0x45, 0xDF, 0xA3].
//!   - pour une taille : la valeur encodée (VINT_DATA) = taille réelle.
//!     Ex. taille 0 -> [0x80] (7 bits de données nuls), taille 128 -> [0x40, 0x80].

use anyhow::{bail, Result};
use std::io::{Read, Seek};

/// Un élément EBML brut lu depuis le flux.
#[derive(Debug, Clone)]

/// Lecteur d'éléments EBML depuis n'importe quel `Read`.
pub struct EbmlReader<R: Read> {
    inner: R,
}

impl<R: Read + Seek> EbmlReader<R> {
    /// Retourne la position actuelle du curseur.
    #[allow(dead_code)]
    pub fn position(&mut self) -> u64 {
        self.inner.stream_position().unwrap_or(0)
    }
}

impl<R: Read> EbmlReader<R> {
    pub fn new(inner: R) -> Self {
        Self { inner }
    }

    /// Lit un ID d'élément (VINT_DATA = ID).
    ///
    /// Pour un ID, la valeur VINT_DATA EST l'ID : on concatène simplement les
    /// octets en big-endian (le marqueur n'est PAS retiré de la valeur).
    pub fn read_element_id(&mut self) -> Result<u64> {
        let (bytes, _total) = self.read_vint_bytes()?;
        if bytes.iter().all(|&b| b == 0) {
            bail!("ID EBML invalide : VINT nulle");
        }
        Ok(decode_vint_raw(&bytes))
    }

    /// Lit la taille d'un élément ; retourne (taille réelle, taille_inconnue).
    ///
    /// RFC 8794 §4 : la VINT_DATA (bits après le marqueur) = taille réelle.
    pub fn read_element_size(&mut self) -> Result<(u64, bool)> {
        let (bytes, total) = self.read_vint_bytes()?;
        // Tous les bits de données à 1 => taille inconnue.
        // Le masque doit porter sur les 7n bits de DATA, pas sur 8n-1 bits.
        let mask = if total >= 10 { u64::MAX } else { (1u64 << (7 * total)) - 1 };
        let size = decode_vint_data(&bytes);
        let size_unknown = (size & mask) == mask;
        Ok((size, size_unknown))
    }

    /// Lit `size` octets de contenu.
    pub fn read_data(&mut self, size: u64) -> Result<Vec<u8>> {
        let size = usize::try_from(size)
            .map_err(|_| anyhow::anyhow!("Élément EBML trop grand pour cette plateforme"))?;
        let mut buf = vec![0u8; size];
        self.inner.read_exact(&mut buf)?;
        Ok(buf)
    }

    /// Saute `size` octets avec un buffer de taille bornée (jamais `size` en RAM).
    pub fn skip(&mut self, mut size: u64) -> Result<()> {
        const CHUNK: usize = 64 * 1024;
        let mut buf = [0u8; CHUNK];
        while size > 0 {
            let n = usize::try_from(size.min(CHUNK as u64)).unwrap();
            self.inner.read_exact(&mut buf[..n])?;
            size -= n as u64;
        }
        Ok(())
    }

    /// Lit une VINT complète depuis le flux : octets bruts + nombre total d'octets.
    fn read_vint_bytes(&mut self) -> Result<(Vec<u8>, usize)> {
        let first = self.read_u8()?;
        if first == 0 {
            bail!("VINT EBML invalide : premier octet nul");
        }
        // k = nombre de zéros de poids fort du premier octet ; total = k + 1.
        // Attention : leading_zeros() compte depuis le bit 7 (MSB), pas depuis le bit 0.
        // Pour 0xBF (0b10111111), il y a 1 zéro de poids fort -> k=1, total=2. C'est correct.
        let k = first.leading_zeros();
        let total = k as usize + 1;
        let mut bytes = vec![0u8; total];
        bytes[0] = first;
        if total > 1 {
            self.inner.read_exact(&mut bytes[1..])?;
        }
        Ok((bytes, total))
    }

    fn read_u8(&mut self) -> Result<u8> {
        let mut b = [0u8; 1];
        self.inner.read_exact(&mut b)?;
        Ok(b[0])
    }
}

/// Décode une VINT brute : concatène les octets en big-endian (marqueur NON retiré).
fn decode_vint_raw(bytes: &[u8]) -> u64 {
    let mut v = 0u64;
    for &b in bytes {
        v = (v << 8) | b as u64;
    }
    v
}

/// Décode la VINT_DATA : bits après le marqueur, big-endian, marqueur retiré.
/// Les VINT de plus de 9 octets (>63 bits de données) débordent un u64 ; on
/// sature alors à u64::MAX (seules les tailles inconnues en atteignent là).
pub(crate) fn decode_vint_data(bytes: &[u8]) -> u64 {
    let mut value = 0u64;
    let mut marker_seen = false;
    for &b in bytes {
        for bit in (0..8).rev() {
            let on = (b >> bit) & 1 == 1;
            if !marker_seen {
                if on {
                    marker_seen = true; // bit marqueur : ignoré
                }
            } else {
                value = value.wrapping_shl(1) | on as u64;
            }
        }
    }
    value
}

/// Encodage d'une taille pour l'écriture EBML : VINT standard (RFC 8794 §4).
///
/// RFC 8794 §4.1 : le premier octet commence par k zéros de poids fort puis un
/// bit 1 (marqueur) ; k+1 = nombre total d'octets. La VINT_DATA (bits restants)
/// donne la valeur. Pour une TAILLE Matroska, la VINT_DATA = taille réelle.
///
/// RFC 8794 Table 7 : si la taille = 2^(8n-1)-1 (tous bits de données à 1),
/// la valeur est réservée « unknown » ; il faut alors n+1 octets.
pub fn encode_vint_size(size: u64) -> Vec<u8> {
    encode_vint_rfc8794(size)
}

/// Encodage RFC 8794 §4 : VINT standard dont la VINT_DATA = value.
///
/// RFC 8794 Table 1/6 : une VINT de n octets fournit 7n bits de données
/// (1 bit par octet est consommé par width+marqueur). La valeur maximale
/// representable est 2^(7n)-2, car 2^(7n)-1 (tous bits de données à 1) est
/// réservée « unknown » (Table 7). On choisit donc n minimal tel que
/// value <= 2^(7n)-2, puis on pose le marqueur au bit 7n du VINT entier.
pub fn encode_vint_rfc8794(value: u64) -> Vec<u8> {
    // Nombre minimal d'octets n tel que value <= 2^(7n)-2.
    let mut n = 1usize;
    loop {
        let data_bits = 7 * n;
        if data_bits >= 64 {
            // On ne peut pas coder plus de 63 bits dans un u64 ; n suffit.
            break;
        }
        let max_value = (1u64 << data_bits) - 2; // 2^(7n)-2 (evite la valeur reservee)
        if value <= max_value {
            break;
        }
        n += 1;
    }
    // n octets big-endian de `value`, puis pose du marqueur au bit 7n.
    let mut out = vec![0u8; n];
    let mut v = value;
    for i in (0..n).rev() {
        out[i] = (v & 0xFF) as u8;
        v >>= 8;
    }
    // Le marqueur est le bit 7n du VINT entier (LSB=0). Dans out[0] (octet de
    // poids fort, bits 8n-1..8n-8), il se trouve au bit (8-n) : 1 << (8-n).
    out[0] |= 1u8 << (8 - n);
    out
}

/// Encodage libebml (`CodedValueLength`) : marqueur au bit (8-CodedSize).
/// Convention mkvmerge : le premier octet est `1 << (8 - n)` ORé avec les bits
/// de données de poids fort. Pour n=2, valeur 66 → `40 42` (l'oracle), alors
/// que RFC 8794 donnerait `c0 42`. Les seuils de `CodedSizeLength` (libebml)
/// sont : <127→1, <16383→2, <2097151→3, <268435455→4, sinon 5.
pub fn encode_vint_size_libebml(value: u64) -> Vec<u8> {
    let n = if value < 127 {
        1
    } else if value < 16383 {
        2
    } else if value < 2097151 {
        3
    } else if value < 268435455 {
        4
    } else {
        5
    };
    let mut out = vec![0u8; n];
    let mut v = value;
    for i in (0..n).rev() {
        out[i] = (v & 0xFF) as u8;
        v >>= 8;
    }
    out[0] |= 1u8 << (8 - n);
    out
}

/// Encodage d'une taille sur exactement 8 octets (convention libebml pour les
/// éléments maîtres : marqueur au bit 56, valeur sur les 56 bits restants).
/// Les fichiers mkvmerge réels utilisent cette queue de 8 octets pour les
/// enfants directs du Segment (Header EBML, Segment, Info, Tracks, Cues…).
pub fn encode_vint_size_8(value: u64) -> Vec<u8> {
    let mut out = [0u8; 8];
    out[0] = 0x01; // marqueur au bit 56 (poids fort de l'octet de tête)
    out[1] = (value >> 48) as u8;
    out[2] = (value >> 40) as u8;
    out[3] = (value >> 32) as u8;
    out[4] = (value >> 24) as u8;
    out[5] = (value >> 16) as u8;
    out[6] = (value >> 8) as u8;
    out[7] = (value & 0xFF) as u8;
    out.to_vec()
}

/// Encodage d'un ID d'élément : la convention Matroska/EBML stocke l'ID
/// conventionnel (ex. 0x1A45DFA3, 0xAE) en big-endian brut, octets minimal.
/// Le « marqueur » VINT est naturally le premier bit 1 du premier octet ;
/// il fait partie de la valeur de l'ID tel que conventionné.
pub fn encode_element_id(id: u64) -> Vec<u8> {
    let full = id.to_be_bytes(); // 8 octets big-endian
    // Retirer les octets de tête nuls (l'ID conventionnel commence par un 1).
    let mut start = 0;
    while start < 7 && full[start] == 0 {
        start += 1;
    }
    full[start..].to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_unknown_size() {
        let mut cursor = std::io::Cursor::new([0x01, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff]);
        let mut reader = EbmlReader::new(&mut cursor);
        let (_, unknown) = reader.read_element_size().unwrap();
        assert!(unknown);
    }

    /// La VINT encodée d'une taille doit être lue par read_element_size()
    /// en donnant la taille réelle, sans erreur.
    #[test]
    fn size_roundtrip() {
        // Limites testées : 0, bornes 1/2 octets, bornes 2/3 octets, grandes valeurs.
        for size in [0u64, 1, 5, 126, 127, 128, 255, 256, 16382, 16383, 16384, 1_000_000] {
            let encoded = encode_vint_size(size);
            let mut cursor = std::io::Cursor::new(encoded.clone());
            let mut reader = EbmlReader::new(&mut cursor);
            let (decoded, unknown) = reader.read_element_size().unwrap();
            assert_eq!(decoded, size, "taille {} -> {:02X?} -> {}", size, encoded, decoded);
            assert!(!unknown, "taille {} -> {:02X?} marquée unknown", size, encoded);
        }
    }

    /// Un ID encodé doit se relire à l'identique via read_element_id().
    #[test]
    fn id_roundtrip() {
        for id in [0x1A45DFA3u64, 0x18538067, 0x18538083, 0xAE, 0xD7, 0x1F43B675, 0x1654AE6B] {
            let encoded = encode_element_id(id);
            let mut cursor = std::io::Cursor::new(encoded);
            let mut reader = EbmlReader::new(&mut cursor);
            let decoded = reader.read_element_id().unwrap();
            assert_eq!(decoded, id, "id {:#X}", id);
        }
    }

    /// Conformité RFC 8794 (vérifiée contre mkvmerge 104.0 réel) :
    /// - un ID s'écrit en big-endian brut (marqueur non compté dans la valeur)
    /// - une taille suit la VINT standard : n octets -> 7n bits de données,
    ///   max 2^(7n)-2 (2^(7n)-1 étant réservée « unknown »).
    #[test]
    fn conforms_to_real_mkv_bytes() {
        // ID EBML header : [1a 45 df a3] dans les fichiers réels.
        assert_eq!(encode_element_id(0x1A45DFA3), vec![0x1A, 0x45, 0xDF, 0xA3]);
        assert_eq!(encode_element_id(0xAE), vec![0xAE]);
        // Taille 0 -> [0x80] ; taille 5 -> [0x85] ; taille 126 -> [0xFE] (max 1 octet).
        assert_eq!(encode_vint_size(0), vec![0x80]);
        assert_eq!(encode_vint_size(5), vec![0x85]);
        assert_eq!(encode_vint_size(126), vec![0xFE]);
        // Taille 127 = 2^7-1 : réservée sur 1 octet -> 2 octets [0x40, 0x7F].
        assert_eq!(encode_vint_size(127), vec![0x40, 0x7F]);
        // Taille 128 -> 2 octets [0x40, 0x80].
        assert_eq!(encode_vint_size(128), vec![0x40, 0x80]);
        // Taille 16382 = 2^14-2 (max 2 octets) ; 16384 -> 3 octets.
        assert_eq!(encode_vint_size(16382).len(), 2);
        assert_eq!(encode_vint_size(16384).len(), 3);
    }

    /// Conformité RFC 8794 Table 2 : la valeur 2 encodée sur 1..4 octets.
    #[test]
    fn rfc8794_table2() {
        // 2 sur 1 octet -> 0x82 ; 2 sur 2 octets -> 0x4002 ; 0x200002 ; 0x10000002.
        assert_eq!(encode_vint_on(2, 1), vec![0x82]);
        assert_eq!(encode_vint_on(2, 2), vec![0x40, 0x02]);
        assert_eq!(encode_vint_on(2, 3), vec![0x20, 0x00, 0x02]);
        assert_eq!(encode_vint_on(2, 4), vec![0x10, 0x00, 0x00, 0x02]);
    }

    /// Encodage forcé sur n octets (pour tests de conformité).
    fn encode_vint_on(value: u64, n: usize) -> Vec<u8> {
        let data_bits = (n as u32) * 8 - 1;
        assert!(value >> data_bits == 0, "value trop grande pour {} octets", n);
        let mut out = vec![0u8; n];
        let mut v = value;
        for i in (0..n).rev() {
            out[i] = (v & 0xFF) as u8;
            v >>= 8;
        }
        out[0] |= 1u8 << (8 - n);
        out
    }
}

#[cfg(test)]
mod tests_debug {
    use super::*;
    #[test]
    fn test_segment_size_decode() {
        // La VINT du segment du sample: 01 00 00 00 01 0a 01 ef (8 octets)
        let bytes = [0x01u8, 0x00, 0x00, 0x00, 0x01, 0x0a, 0x01, 0xef];
        let decoded = decode_vint_data(&bytes);
        println!("decoded segment size: {}", decoded);
        assert_eq!(decoded, 17433071);
    }
}

