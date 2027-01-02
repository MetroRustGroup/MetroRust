use crate::playback::playback_error::PlaybackEngineError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpusPacket {
    pub data: Vec<u8>,
    pub samples: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebmOpusAudio {
    pub channels: u8,
    pub pre_skip: u16,
    pub input_sample_rate: u32,
    pub output_gain: u16,
    pub packets: Vec<OpusPacket>,
    pub discard_samples: u32,
}

impl WebmOpusAudio {
    pub fn duration_samples(&self) -> u64 {
        let total: u64 = self.packets.iter().map(|p| p.samples as u64).sum();
        total
            .saturating_sub(self.pre_skip as u64)
            .saturating_sub(self.discard_samples as u64)
    }
}

/// Computes the duration (in 48 kHz samples) of a single Opus packet per RFC 6716 section 3.1.
pub fn opus_packet_samples(packet: &[u8]) -> Result<u32, PlaybackEngineError> {
    if packet.is_empty() {
        return Err(PlaybackEngineError::OpusContainer(
            "Empty Opus packet".to_string(),
        ));
    }
    let toc = packet[0];
    let frame_samples: u32 = if toc & 0x80 != 0 {
        120 << ((toc >> 3) & 3)
    } else if (toc & 0x60) == 0x60 {
        if toc & 8 != 0 { 960 } else { 480 }
    } else if ((toc >> 3) & 3) == 3 {
        2880
    } else {
        480 << ((toc >> 3) & 3)
    };

    let frames: u32 = match toc & 3 {
        0 => 1,
        1 | 2 => 2,
        _ => {
            if packet.len() < 2 {
                return Err(PlaybackEngineError::OpusContainer(
                    "Truncated Opus frame count".to_string(),
                ));
            }
            (packet[1] & 0x3f) as u32
        }
    };

    let total = frame_samples.saturating_mul(frames);
    if frames == 0 || total > 5760 {
        return Err(PlaybackEngineError::OpusContainer(
            "Invalid Opus packet duration".to_string(),
        ));
    }
    Ok(total)
}

const SEGMENT_ID: u64 = 0x1853_8067;
const CLUSTER_ID: u64 = 0x1F43_B675;
const SEGMENT_CHILDREN: &[u64] = &[
    0x114D_9B74,
    0x1549_A966,
    0x1654_AE6B,
    CLUSTER_ID,
    0x1C53_BB6B,
    0x1941_A469,
    0x1043_A770,
    0x1254_C367,
];

#[derive(Debug, Clone, Copy)]
struct EbmlElement {
    id: u64,
    start: usize,
    end: usize,
    unknown: bool,
}

struct EbmlReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> EbmlReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn integer(&mut self, size: usize, end: usize) -> Result<u64, PlaybackEngineError> {
        if !(1..=8).contains(&size) || self.pos + size > end {
            return Err(PlaybackEngineError::OpusContainer(
                "Truncated WebM integer".to_string(),
            ));
        }
        let mut val = 0u64;
        for _ in 0..size {
            val = (val << 8) | (self.data[self.pos] as u64);
            self.pos += 1;
        }
        Ok(val)
    }

    fn vint(&mut self, end: usize, is_id: bool) -> Result<(u64, usize), PlaybackEngineError> {
        if self.pos >= end {
            return Err(PlaybackEngineError::OpusContainer(
                "Truncated EBML variable integer".to_string(),
            ));
        }
        let first = self.data[self.pos];
        if first == 0 {
            return Err(PlaybackEngineError::OpusContainer(
                "Invalid EBML variable integer".to_string(),
            ));
        }
        let width = (first.leading_zeros() as usize) + 1;
        let max_w = if is_id { 4 } else { 8 };
        if !(1..=max_w).contains(&width) {
            return Err(PlaybackEngineError::OpusContainer(
                "Invalid EBML integer width".to_string(),
            ));
        }
        let val = self.integer(width, end)?;
        let masked = if is_id {
            val
        } else {
            val & ((1u64 << (7 * width)) - 1)
        };
        Ok((masked, width))
    }

    fn element(&mut self, end: usize) -> Result<EbmlElement, PlaybackEngineError> {
        let (id, _) = self.vint(end, true)?;
        let (size, width) = self.vint(end, false)?;
        let unknown = size == (1u64 << (7 * width)) - 1;
        if unknown && id != SEGMENT_ID && id != CLUSTER_ID {
            return Err(PlaybackEngineError::OpusContainer(
                "Unknown size on a WebM leaf".to_string(),
            ));
        }
        let elem_end = if unknown {
            end
        } else {
            let sz = usize::try_from(size).map_err(|_| {
                PlaybackEngineError::OpusContainer("WebM element too large".to_string())
            })?;
            self.pos
                .checked_add(sz)
                .filter(|&e| e <= end)
                .ok_or_else(|| {
                    PlaybackEngineError::OpusContainer("Truncated WebM element".to_string())
                })?
        };
        Ok(EbmlElement {
            id,
            start: self.pos,
            end: elem_end,
            unknown,
        })
    }

    fn bytes(&self, el: EbmlElement) -> &'a [u8] {
        &self.data[el.start..el.end]
    }

    fn unsigned(&mut self, el: EbmlElement) -> Result<u64, PlaybackEngineError> {
        self.pos = el.start;
        self.integer(el.end - el.start, el.end)
    }

    fn signed(&mut self, el: EbmlElement) -> Result<i64, PlaybackEngineError> {
        let val = self.unsigned(el)?;
        let shift = 64 - (el.end - el.start) * 8;
        Ok(((val << shift) as i64) >> shift)
    }

    fn float(&mut self, el: EbmlElement) -> Result<f64, PlaybackEngineError> {
        let val = self.unsigned(el)?;
        match el.end - el.start {
            4 => Ok(f32::from_bits(val as u32) as f64),
            8 => Ok(f64::from_bits(val)),
            _ => Err(PlaybackEngineError::OpusContainer(
                "Invalid WebM float".to_string(),
            )),
        }
    }
}

struct TrackInfo {
    number: u64,
    channels: u8,
    pre_skip: u16,
    rate: u32,
    gain: u16,
}

pub struct WebmOpusDemuxer;

impl WebmOpusDemuxer {
    pub fn demux(bytes: &[u8]) -> Result<WebmOpusAudio, PlaybackEngineError> {
        let mut reader = EbmlReader::new(bytes);
        let header = reader.element(bytes.len())?;
        if header.id != 0x1A45_DFA3 {
            return Err(PlaybackEngineError::OpusContainer(
                "Missing EBML header".to_string(),
            ));
        }
        let mut is_webm = false;
        reader.pos = header.start;
        while reader.pos < header.end {
            let child = reader.element(header.end)?;
            if child.id == 0x4282 {
                is_webm = reader.bytes(child) == b"webm";
            }
            reader.pos = child.end;
        }
        if !is_webm {
            return Err(PlaybackEngineError::OpusContainer(
                "Not a WebM document".to_string(),
            ));
        }

        let segment = reader.element(bytes.len())?;
        if segment.id != SEGMENT_ID {
            return Err(PlaybackEngineError::OpusContainer(
                "Missing WebM segment".to_string(),
            ));
        }

        let mut _scale: u64 = 1_000_000;
        let mut track: Option<TrackInfo> = None;
        let mut packets = Vec::new();
        let mut discard_samples = 0u32;

        reader.pos = segment.start;
        while reader.pos < segment.end {
            let element = reader.element(segment.end)?;
            match element.id {
                0x1549_A966 => {
                    reader.pos = element.start;
                    while reader.pos < element.end {
                        let info = reader.element(element.end)?;
                        if info.id == 0x2AD7_B1 {
                            let s = reader.unsigned(info)?;
                            if !(1..=1_000_000_000).contains(&s) {
                                return Err(PlaybackEngineError::OpusContainer(
                                    "Invalid WebM timestamp scale".to_string(),
                                ));
                            }
                            _scale = s;
                        }
                        reader.pos = info.end;
                    }
                }
                0x1654_AE6B => {
                    reader.pos = element.start;
                    while reader.pos < element.end {
                        let entry = reader.element(element.end)?;
                        if entry.id == 0xAE {
                            if let Some(t) = read_track(&mut reader, entry)? {
                                if track.is_some() {
                                    return Err(PlaybackEngineError::OpusContainer(
                                        "Multiple Opus tracks".to_string(),
                                    ));
                                }
                                track = Some(t);
                            }
                        }
                        reader.pos = entry.end;
                    }
                }
                CLUSTER_ID => {
                    let selected = track.as_ref().ok_or_else(|| {
                        PlaybackEngineError::OpusContainer(
                            "WebM tracks must precede clusters".to_string(),
                        )
                    })?;
                    reader.pos = element.start;
                    while reader.pos < element.end {
                        let start_pos = reader.pos;
                        let child = reader.element(element.end)?;
                        if element.unknown && SEGMENT_CHILDREN.contains(&child.id) {
                            reader.pos = start_pos;
                            break;
                        }
                        if child.id == 0xA3 || child.id == 0xA0 {
                            let mut block = (child.id == 0xA3).then_some(child);
                            let mut padding_ns = 0i64;
                            if child.id == 0xA0 {
                                reader.pos = child.start;
                                while reader.pos < child.end {
                                    let grp = reader.element(child.end)?;
                                    if grp.id == 0xA1 {
                                        block = Some(grp);
                                    } else if grp.id == 0x75A2 {
                                        padding_ns = reader.signed(grp)?;
                                    }
                                    reader.pos = grp.end;
                                }
                            }
                            if let Some(blk) = block {
                                reader.pos = blk.start;
                                let (track_num, _) = reader.vint(blk.end, false)?;
                                if track_num == selected.number {
                                    let _rel = reader.integer(2, blk.end)?;
                                    let flags = reader.integer(1, blk.end)? as u8;
                                    for pkt in read_laces(&mut reader, blk.end, flags)? {
                                        packets.push(pkt);
                                    }
                                    if padding_ns > 0 && !packets.is_empty() {
                                        let d = ((padding_ns as u64 * 48_000 + 500_000_000)
                                            / 1_000_000_000)
                                            as u32;
                                        discard_samples = d;
                                    }
                                }
                            }
                        }
                        if !child.unknown {
                            reader.pos = child.end;
                        }
                    }
                }
                _ => {}
            }
            if !element.unknown {
                reader.pos = element.end;
            }
        }

        let selected = track.ok_or_else(|| {
            PlaybackEngineError::OpusContainer("No Opus audio track".to_string())
        })?;
        if packets.is_empty() {
            return Err(PlaybackEngineError::OpusContainer(
                "No Opus packets".to_string(),
            ));
        }
        let audio = WebmOpusAudio {
            channels: selected.channels,
            pre_skip: selected.pre_skip,
            input_sample_rate: selected.rate,
            output_gain: selected.gain,
            packets,
            discard_samples,
        };
        if audio.duration_samples() == 0 {
            return Err(PlaybackEngineError::OpusContainer(
                "Empty Opus presentation".to_string(),
            ));
        }
        Ok(audio)
    }
}

fn read_track(
    reader: &mut EbmlReader<'_>,
    entry: EbmlElement,
) -> Result<Option<TrackInfo>, PlaybackEngineError> {
    let mut number = 0u64;
    let mut track_type = 0u64;
    let mut codec = String::new();
    let mut private_data: &[u8] = &[];
    let mut channels = 1u64;
    let mut encoded = false;
    let mut timestamp_scale = 1.0f64;

    reader.pos = entry.start;
    while reader.pos < entry.end {
        let child = reader.element(entry.end)?;
        match child.id {
            0xD7 => number = reader.unsigned(child)?,
            0x83 => track_type = reader.unsigned(child)?,
            0x86 => codec = String::from_utf8_lossy(reader.bytes(child)).into_owned(),
            0x63A2 => private_data = reader.bytes(child),
            0x6D80 => encoded = true,
            0x2331_4F => timestamp_scale = reader.float(child)?,
            0xE1 => {
                reader.pos = child.start;
                while reader.pos < child.end {
                    let audio = reader.element(child.end)?;
                    if audio.id == 0x9F {
                        channels = reader.unsigned(audio)?;
                    }
                    reader.pos = audio.end;
                }
            }
            _ => {}
        }
        reader.pos = child.end;
    }

    if track_type != 2 || codec != "A_OPUS" {
        return Ok(None);
    }
    if number == 0 || encoded || (timestamp_scale - 1.0).abs() > f64::EPSILON {
        return Err(PlaybackEngineError::OpusContainer(
            "Unsupported Opus track encoding".to_string(),
        ));
    }
    if private_data.len() != 19 || &private_data[0..8] != b"OpusHead" {
        return Err(PlaybackEngineError::OpusContainer(
            "Invalid OpusHead".to_string(),
        ));
    }
    if private_data[8] != 1 || private_data[18] != 0 || !(1..=2).contains(&channels) {
        return Err(PlaybackEngineError::OpusContainer(
            "Unsupported Opus channel configuration".to_string(),
        ));
    }
    let pre_skip = u16::from_le_bytes([private_data[10], private_data[11]]);
    let rate = u32::from_le_bytes([
        private_data[12],
        private_data[13],
        private_data[14],
        private_data[15],
    ]);
    let gain = u16::from_le_bytes([private_data[16], private_data[17]]);
    Ok(Some(TrackInfo {
        number,
        channels: channels as u8,
        pre_skip,
        rate,
        gain,
    }))
}

fn read_laces(
    reader: &mut EbmlReader<'_>,
    end: usize,
    flags: u8,
) -> Result<Vec<OpusPacket>, PlaybackEngineError> {
    let mode = flags & 6;
    if mode == 0 {
        let data = reader.data[reader.pos..end].to_vec();
        let samples = opus_packet_samples(&data)?;
        reader.pos = end;
        return Ok(vec![OpusPacket { data, samples }]);
    }
    let count = (reader.integer(1, end)? as usize) + 1;
    let mut sizes = Vec::with_capacity(count);
    match mode {
        2 => {
            for _ in 0..count - 1 {
                let mut sz = 0usize;
                loop {
                    let part = reader.integer(1, end)? as usize;
                    sz += part;
                    if part != 255 {
                        break;
                    }
                }
                sizes.push(sz);
            }
        }
        4 => {
            let rem = end - reader.pos;
            if rem % count != 0 {
                return Err(PlaybackEngineError::OpusContainer(
                    "Invalid fixed Opus lacing".to_string(),
                ));
            }
            for _ in 0..count - 1 {
                sizes.push(rem / count);
            }
        }
        6 => {
            if count > 1 {
                let (first, _) = reader.vint(end, false)?;
                sizes.push(usize::try_from(first).map_err(|_| {
                    PlaybackEngineError::OpusContainer("Opus lace overflow".to_string())
                })?);
                for _ in 0..count - 2 {
                    let (val, width) = reader.vint(end, false)?;
                    let bias = (1i64 << (7 * width - 1)) - 1;
                    let sz = (sizes[sizes.len() - 1] as i64) + (val as i64) - bias;
                    if sz <= 0 {
                        return Err(PlaybackEngineError::OpusContainer(
                            "Invalid EBML Opus lace size".to_string(),
                        ));
                    }
                    sizes.push(sz as usize);
                }
            }
        }
        _ => {}
    }

    let remaining = end - reader.pos;
    let used: usize = sizes.iter().sum();
    if used >= remaining {
        return Err(PlaybackEngineError::OpusContainer(
            "Opus laces exceed block".to_string(),
        ));
    }
    sizes.push(remaining - used);

    let mut packets = Vec::with_capacity(sizes.len());
    for sz in sizes {
        if sz == 0 || reader.pos + sz > end {
            return Err(PlaybackEngineError::OpusContainer(
                "Invalid Opus lace size".to_string(),
            ));
        }
        let data = reader.data[reader.pos..reader.pos + sz].to_vec();
        let samples = opus_packet_samples(&data)?;
        reader.pos += sz;
        packets.push(OpusPacket { data, samples });
    }
    Ok(packets)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_rfc6716_packet_samples() {
        // TOC byte: config=31 (CELT 20ms @ 48kHz = 960 samples), mono, code=0 (1 frame)
        let pkt = [0xF8u8, 0x01, 0x02];
        assert_eq!(opus_packet_samples(&pkt).unwrap(), 960);
    }
}
