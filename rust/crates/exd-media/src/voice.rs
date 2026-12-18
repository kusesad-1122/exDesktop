//! Ogg/Opus decoding, exact granule trimming and voice waveform extraction.
use std::{fs::File, io::BufReader, path::Path};

use ogg::reading::PacketReader;
use opus_decoder::OpusDecoder;

use crate::Error;

const RATE: u32 = 24_000;
const MAX_SECONDS: usize = 240;
const WAVEFORM_BINS: usize = 50;

/// Decoded PCM samples and their measured amplitude envelope.
pub struct Voice {
    samples: Vec<i16>,
    channels: usize,
    waveform: [u8; WAVEFORM_BINS],
}

impl Voice {
    /// Decode a bounded, mono or stereo Telegram voice stream. Call on a worker.
    pub fn decode(path: &Path) -> Result<Self, Error> {
        let file = File::open(path)?;
        if file.metadata()?.len() > 8 * 1024 * 1024 {
            return Err(Error::Limit("Opus source bytes"));
        }
        let mut reader = PacketReader::new(BufReader::new(file));
        let header = reader.read_packet_expected().map_err(decode_error)?;
        if !header.data.starts_with(b"OpusHead") || header.data.len() < 19 || header.data[18] != 0 {
            return Err(Error::Decode("unsupported Opus channel mapping".into()));
        }
        let serial = header.stream_serial();
        let channels = usize::from(header.data[9]);
        let pre_skip = u16::from_le_bytes([header.data[10], header.data[11]]) as usize;
        let gain = 10.0_f32
            .powf(f32::from(i16::from_le_bytes([header.data[16], header.data[17]])) / 5120.);
        let tags = reader.read_packet_expected().map_err(decode_error)?;
        if !tags.data.starts_with(b"OpusTags") || tags.stream_serial() != serial {
            return Err(Error::Decode("missing OpusTags".into()));
        }
        let mut decoder = OpusDecoder::new(RATE, channels).map_err(decode_error)?;
        let mut samples = Vec::new();
        let mut packet_pcm = [0; 5760];
        let mut ended = false;
        while let Some(packet) = reader.read_packet().map_err(decode_error)? {
            if packet.stream_serial() != serial || ended || packet.data.is_empty() {
                return Err(Error::Decode("unexpected Opus logical stream".into()));
            }
            let frames = decoder
                .decode(&packet.data, &mut packet_pcm, false)
                .map_err(decode_error)?;
            let count = frames * channels;
            if samples.len() + count > MAX_SECONDS * RATE as usize * channels {
                return Err(Error::Limit("Opus playback duration"));
            }
            samples.extend(
                packet_pcm[..count].iter().map(|sample| {
                    (f32::from(*sample) * gain).round().clamp(-32768., 32767.) as i16
                }),
            );
            if packet.last_in_stream() {
                let count = usize::try_from(packet.absgp_page() / 2).unwrap_or(usize::MAX);
                samples.truncate(count.saturating_mul(channels));
                ended = true;
            }
        }
        let start = pre_skip / 2 * channels;
        if !ended || samples.len() <= start {
            return Err(Error::Decode("truncated Opus stream".into()));
        }
        samples.drain(..start);
        samples.shrink_to_fit();
        let waveform = std::array::from_fn(|i| {
            let left = samples.len() * i / WAVEFORM_BINS;
            let right = samples.len() * (i + 1) / WAVEFORM_BINS;
            let peak = samples[left..right]
                .iter()
                .map(|v| v.unsigned_abs())
                .max()
                .unwrap_or(0);
            (u32::from(peak) * 255 / 32768) as u8
        });
        Ok(Self {
            samples,
            channels,
            waveform,
        })
    }

    /// Number of interleaved decoded samples.
    pub fn sample_count(&self) -> usize {
        self.samples.len()
    }

    /// Exact PCM and envelope bytes stored in the decoded cache.
    pub fn bytes(&self) -> usize {
        self.samples.len() * size_of::<i16>() + self.waveform.len()
    }

    /// Playback length in seconds after pre-skip and EOS trimming.
    pub fn duration(&self) -> f64 {
        self.samples.len() as f64 / (RATE as usize * self.channels) as f64
    }

    /// Peak amplitude for every segment of the displayed voice note.
    pub fn waveform(&self) -> &[u8; WAVEFORM_BINS] {
        &self.waveform
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn wave_file(&self) -> Vec<u8> {
        let bytes = (self.samples.len() * 2) as u32;
        let block = self.channels as u16 * 2;
        let mut wav = Vec::with_capacity(bytes as usize + 44);
        wav.extend(b"RIFF");
        wav.extend((36 + bytes).to_le_bytes());
        wav.extend(b"WAVEfmt ");
        wav.extend(16u32.to_le_bytes());
        wav.extend(1u16.to_le_bytes());
        wav.extend((self.channels as u16).to_le_bytes());
        wav.extend(RATE.to_le_bytes());
        wav.extend((RATE * u32::from(block)).to_le_bytes());
        wav.extend(block.to_le_bytes());
        wav.extend(16u16.to_le_bytes());
        wav.extend(b"data");
        wav.extend(bytes.to_le_bytes());
        for sample in &self.samples {
            wav.extend(sample.to_le_bytes());
        }
        wav
    }
}

fn decode_error(err: impl std::fmt::Display) -> Error {
    Error::Decode(err.to_string())
}
