const SAMPLE_RATES: [u32; 13] = [
    96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350,
];

#[derive(Debug, PartialEq, Eq)]
pub struct AacConfig {
    pub id: u8,
    pub profile: u8,
    pub sampling_frequency_index: u8,
    pub channels: u8,
}

pub fn parse_audio_specific_config(data: &[u8]) -> Option<AacConfig> {
    let mut bits = BitReader::new(data);
    let profile = bits.read(5)? as u8;
    let sampling_frequency_index = bits.read(4)? as u8;
    let sampling_frequency = if sampling_frequency_index == 0x0f {
        bits.read(24)?
    } else {
        *SAMPLE_RATES.get(sampling_frequency_index as usize)? as u64
    };
    let channels = bits.read(4)? as u8;
    if profile == 0 || profile > 32 || sampling_frequency == 0 {
        return None;
    }
    Some(AacConfig {
        id: 0,
        profile: profile - 1,
        sampling_frequency_index,
        channels,
    })
}

pub fn adts_header(config: &AacConfig, payload_len: usize) -> Option<[u8; 7]> {
    let frame_len = payload_len.checked_add(7)?;
    if frame_len > 0x1fff || config.profile > 3 || config.channels > 7 {
        return None;
    }
    let mut header = [0u8; 7];
    header[0] = 0xff;
    header[1] = 0xf0 | (config.id << 3) | 1;
    header[2] = (config.profile << 6) | (config.sampling_frequency_index << 2) | ((config.channels & 4) >> 2);
    header[3] = ((config.channels & 3) << 6) | ((frame_len >> 11) as u8 & 0x03);
    header[4] = (frame_len >> 3) as u8;
    header[5] = (((frame_len & 7) as u8) << 5) | 0x1f;
    header[6] = 0xfc;
    Some(header)
}

pub fn unlace_xiph_frames(flags: u8, data: &[u8]) -> Option<Vec<Vec<u8>>> {
    if flags & 0x06 == 0 {
        return Some(vec![data.to_vec()]);
    }
    if flags & 0x06 != 0x02 {
        return None;
    }
    let (&count_byte, mut remaining) = data.split_first()?;
    let count = if count_byte == 255 {
        // Le cas 255 nécessite une VINT supplémentaire ; on ne l'implémente pas
        // sans avoir vérifié son encodage dans les samples.
        return None;
    } else {
        count_byte as usize + 1
    };
    let mut sizes = Vec::with_capacity(count.saturating_sub(1));
    for _ in 0..count.saturating_sub(1) {
        let mut size = 0usize;
        loop {
            let (&byte, tail) = remaining.split_first()?;
            size = size.checked_add(byte as usize)?;
            remaining = tail;
            if byte != 255 {
                break;
            }
        }
        sizes.push(size);
    }
    let total_data_len: usize = sizes.iter().try_fold(0usize, |sum, size| sum.checked_add(*size))?;
    if remaining.len() < total_data_len {
        return None;
    }
    let mut frames = Vec::with_capacity(count);
    for size in sizes {
        let (frame, tail) = remaining.split_at(size);
        frames.push(frame.to_vec());
        remaining = tail;
    }
    frames.push(remaining.to_vec());
    Some(frames)
}

struct BitReader<'a> {
    data: &'a [u8],
    position: usize,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, position: 0 }
    }

    fn read(&mut self, count: usize) -> Option<u64> {
        if count > 64 || self.position + count > self.data.len() * 8 {
            return None;
        }
        let mut value = 0u64;
        for _ in 0..count {
            let byte = self.data[self.position / 8];
            let bit = 7 - (self.position % 8);
            value = (value << 1) | ((byte >> bit) & 1) as u64;
            self.position += 1;
        }
        Some(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_lc_stereo_44khz_config() {
        assert_eq!(parse_audio_specific_config(&[0x12, 0x10]), Some(AacConfig {
            id: 0,
            profile: 1,
            sampling_frequency_index: 4,
            channels: 2,
        }));
    }

    #[test]
    fn creates_expected_adts_header() {
        let config = AacConfig { id: 0, profile: 1, sampling_frequency_index: 3, channels: 2 };
        assert_eq!(adts_header(&config, 430), Some([0xff, 0xf1, 0x4c, 0x80, 0x36, 0xbf, 0xfc]));
    }

    #[test]
    fn splits_two_xiph_frames() {
        let frames = unlace_xiph_frames(0x02, &[0x01, 0x02, 0xaa, 0xbb, 0xcc, 0xdd, 0xee]).unwrap();
        assert_eq!(frames, vec![vec![0xaa, 0xbb], vec![0xcc, 0xdd, 0xee]]);
    }
}
