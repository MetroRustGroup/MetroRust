use crate::playback::opus::webm_opus_demuxer::{WebmOpusAudio, WebmOpusDemuxer};
use crate::playback::playback_error::PlaybackEngineError;

pub struct OpusMp4Remuxer;

impl OpusMp4Remuxer {
    pub fn remux(webm: &[u8]) -> Result<Vec<u8>, PlaybackEngineError> {
        let audio = WebmOpusDemuxer::demux(webm)?;
        Self::remux_audio(&audio)
    }

    pub fn remux_audio(audio: &WebmOpusAudio) -> Result<Vec<u8>, PlaybackEngineError> {
        let packets = &audio.packets;
        let duration = audio.duration_samples();
        let media_duration = duration.saturating_add(audio.pre_skip as u64);
        if media_duration > u32::MAX as u64 {
            return Err(PlaybackEngineError::OpusContainer(
                "Opus presentation is too long".to_string(),
            ));
        }
        let min_samples = packets.iter().map(|p| p.samples).min().unwrap_or(960).max(1);
        let roll = (-(((3840 + min_samples - 1) / min_samples) as i32)) as u16;

        let mut writer = Mp4Writer::with_capacity(1024 + 12 * packets.len());
        let mut chunk_offset_pos = 0usize;

        writer.box_atom(b"ftyp", |w| {
            w.bytes(b"iso6");
            w.u32(0);
            w.bytes(b"iso6iso2mp41");
        });

        writer.box_atom(b"moov", |w| {
            w.full_box(b"mvhd", 0, 0, |w| {
                w.u32(0);
                w.u32(0);
                w.u32(48_000);
                w.u32(duration as u32);
                w.u32(0x0001_0000);
                w.u16(0x0100);
                w.zeros(10);
                w.matrix();
                w.zeros(24);
                w.u32(2);
            });
            w.box_atom(b"trak", |w| {
                w.full_box(b"tkhd", 0, 7, |w| {
                    w.u32(0);
                    w.u32(0);
                    w.u32(1);
                    w.u32(0);
                    w.u32(duration as u32);
                    w.zeros(8);
                    w.u16(0);
                    w.u16(0);
                    w.u16(0x0100);
                    w.u16(0);
                    w.matrix();
                    w.u32(0);
                    w.u32(0);
                });
                w.box_atom(b"edts", |w| {
                    w.full_box(b"elst", 0, 0, |w| {
                        w.u32(1);
                        w.u32(duration as u32);
                        w.u32(audio.pre_skip as u32);
                        w.u16(1);
                        w.u16(0);
                    });
                });
                w.box_atom(b"mdia", |w| {
                    w.full_box(b"mdhd", 0, 0, |w| {
                        w.u32(0);
                        w.u32(0);
                        w.u32(48_000);
                        w.u32(media_duration as u32);
                        w.u16(0x55c4);
                        w.u16(0);
                    });
                    w.full_box(b"hdlr", 0, 0, |w| {
                        w.u32(0);
                        w.bytes(b"soun");
                        w.zeros(12);
                        w.u8(0);
                    });
                    w.box_atom(b"minf", |w| {
                        w.full_box(b"smhd", 0, 0, |w| w.zeros(4));
                        w.box_atom(b"dinf", |w| {
                            w.full_box(b"dref", 0, 0, |w| {
                                w.u32(1);
                                w.full_box(b"url ", 0, 1, |_| {});
                            });
                        });
                        w.box_atom(b"stbl", |w| {
                            w.full_box(b"stsd", 0, 0, |w| {
                                w.u32(1);
                                w.box_atom(b"Opus", |w| {
                                    w.zeros(6);
                                    w.u16(1);
                                    w.zeros(8);
                                    w.u16(audio.channels as u16);
                                    w.u16(16);
                                    w.zeros(4);
                                    w.u32(48_000 << 16);
                                    w.box_atom(b"dOps", |w| {
                                        w.u8(0);
                                        w.u8(audio.channels);
                                        w.u16(audio.pre_skip);
                                        w.u32(audio.input_sample_rate);
                                        w.u16(audio.output_gain);
                                        w.u8(0);
                                    });
                                });
                            });
                            w.full_box(b"stts", 0, 0, |w| {
                                w.u32(packets.len() as u32);
                                for (idx, pkt) in packets.iter().enumerate() {
                                    w.u32(1);
                                    let dur = if idx + 1 == packets.len() {
                                        pkt.samples.saturating_sub(audio.discard_samples)
                                    } else {
                                        pkt.samples
                                    };
                                    w.u32(dur);
                                }
                            });
                            w.full_box(b"stsc", 0, 0, |w| {
                                w.u32(1);
                                w.u32(1);
                                w.u32(packets.len() as u32);
                                w.u32(1);
                            });
                            w.full_box(b"stsz", 0, 0, |w| {
                                w.u32(0);
                                w.u32(packets.len() as u32);
                                for pkt in packets {
                                    w.u32(pkt.data.len() as u32);
                                }
                            });
                            w.full_box(b"stco", 0, 0, |w| {
                                w.u32(1);
                                chunk_offset_pos = w.len();
                                w.u32(0);
                            });
                            w.full_box(b"sgpd", 1, 0, |w| {
                                w.bytes(b"roll");
                                w.u32(2);
                                w.u32(1);
                                w.u16(roll);
                            });
                            w.full_box(b"sbgp", 0, 0, |w| {
                                w.bytes(b"roll");
                                w.u32(1);
                                w.u32(packets.len() as u32);
                                w.u32(1);
                            });
                        });
                    });
                });
            });
        });

        let mdat_data_offset = (writer.len() + 8) as u32;
        writer.patch_u32(chunk_offset_pos, mdat_data_offset);
        writer.box_atom(b"mdat", |w| {
            for pkt in packets {
                w.bytes(&pkt.data);
            }
        });

        Ok(writer.into_vec())
    }
}

struct Mp4Writer {
    data: Vec<u8>,
}

impl Mp4Writer {
    fn with_capacity(cap: usize) -> Self {
        Self {
            data: Vec::with_capacity(cap),
        }
    }

    fn len(&self) -> usize {
        self.data.len()
    }

    fn bytes(&mut self, value: &[u8]) {
        self.data.extend_from_slice(value);
    }

    fn u8(&mut self, value: u8) {
        self.data.push(value);
    }

    fn u16(&mut self, value: u16) {
        self.data.extend_from_slice(&value.to_be_bytes());
    }

    fn u32(&mut self, value: u32) {
        self.data.extend_from_slice(&value.to_be_bytes());
    }

    fn zeros(&mut self, count: usize) {
        self.data.resize(self.data.len() + count, 0);
    }

    fn matrix(&mut self) {
        self.u32(0x0001_0000);
        self.u32(0);
        self.u32(0);
        self.u32(0);
        self.u32(0x0001_0000);
        self.u32(0);
        self.u32(0);
        self.u32(0);
        self.u32(0x4000_0000);
    }

    fn patch_u32(&mut self, offset: usize, value: u32) {
        self.data[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
    }

    fn box_atom<F: FnOnce(&mut Self)>(&mut self, atom_type: &[u8; 4], body: F) {
        let start = self.data.len();
        self.u32(0);
        self.bytes(atom_type);
        body(self);
        let size = (self.data.len() - start) as u32;
        self.patch_u32(start, size);
    }

    fn full_box<F: FnOnce(&mut Self)>(&mut self, atom_type: &[u8; 4], version: u8, flags: u32, body: F) {
        self.box_atom(atom_type, |w| {
            w.u32(((version as u32) << 24) | (flags & 0x00FF_FFFF));
            body(w);
        });
    }

    fn into_vec(self) -> Vec<u8> {
        self.data
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::playback::opus::webm_opus_demuxer::OpusPacket;

    #[test]
    fn remuxes_opus_packets_into_valid_mp4_boxes() {
        let audio = WebmOpusAudio {
            channels: 2,
            pre_skip: 312,
            input_sample_rate: 48_000,
            output_gain: 0,
            packets: vec![OpusPacket {
                data: vec![0xFC, 0x01, 0x02, 0x03],
                samples: 960,
            }],
            discard_samples: 0,
        };
        let mp4 = OpusMp4Remuxer::remux_audio(&audio).unwrap();
        assert_eq!(&mp4[4..8], b"ftyp");
        assert!(mp4.windows(4).any(|w| w == b"Opus"));
        assert!(mp4.windows(4).any(|w| w == b"dOps"));
        assert!(mp4.windows(4).any(|w| w == b"mdat"));
    }
}
