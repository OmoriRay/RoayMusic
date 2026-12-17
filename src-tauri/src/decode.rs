//! Keep the decoder's full f32 precision through the rodio mixer, including 24-bit FLAC.
use anyhow::{anyhow, bail, ensure, Context, Result};
use rodio::Source;
use std::{f64::consts::PI, fs::File, io::ErrorKind, path::Path, sync::mpsc, time::Duration};
use symphonia::core::{
    audio::{AudioBufferRef, SampleBuffer},
    codecs::{
        Decoder, CODEC_TYPE_ALAC, CODEC_TYPE_FLAC, CODEC_TYPE_NULL, CODEC_TYPE_OPUS,
        CODEC_TYPE_PCM_ALAW, CODEC_TYPE_PCM_MULAW,
    },
    errors::Error,
    formats::{FormatOptions, FormatReader, SeekMode, SeekTo},
    io::MediaSourceStream,
    probe::Hint,
    units::Time,
};

enum Codec {
    Standard(Box<dyn Decoder>),
    Opus(Box<ruopus::OpusDecoder>, f32),
}

pub struct Reader {
    format: Box<dyn FormatReader>,
    codec: Codec,
    id: u32,
    pub rate: u32,
    pub channels: usize,
    skip_ms: f64,
}

impl Reader {
    pub fn for_analysis(path: &Path) -> Result<Self> {
        Self::open(path, 0)
    }

    pub fn encoding(&self) -> (&'static str, bool, Option<u32>) {
        let Codec::Standard(decoder) = &self.codec else {
            return ("Opus", false, None);
        };
        let params = decoder.codec_params();
        let id = params.codec;
        let name = symphonia::default::get_codecs()
            .get_codec(id)
            .unwrap()
            .short_name;
        let lossless = matches!(id, CODEC_TYPE_FLAC | CODEC_TYPE_ALAC)
            || (name.starts_with("pcm_")
                && !matches!(id, CODEC_TYPE_PCM_ALAW | CODEC_TYPE_PCM_MULAW));
        // ALACSpecificConfig carries bitDepth at byte 5, independent of MP4 sample size.
        let bits = if id == CODEC_TYPE_ALAC {
            params
                .extra_data
                .as_ref()
                .map(|cookie| u32::from(cookie[5]))
        } else {
            params.bits_per_sample
        };
        (name, lossless, bits.filter(|_| lossless))
    }

    fn open(path: &Path, at: u64) -> Result<Self> {
        let mut hint = Hint::new();
        if let Some(ext) = path.extension().and_then(|s| s.to_str()) {
            hint.with_extension(ext);
        }
        let probe = || -> Result<Box<dyn FormatReader>> {
            let input = MediaSourceStream::new(Box::new(File::open(path)?), Default::default());
            let options = FormatOptions {
                enable_gapless: true,
                ..Default::default()
            };
            Ok(symphonia::default::get_probe()
                .format(&hint, input, &options, &Default::default())?
                .format)
        };
        let mut format = probe()?;
        let track = format
            .tracks()
            .iter()
            .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
            .context("找不到音轨")?;
        let id = track.id;
        let params = track.codec_params.clone();
        let mut channels = params.channels.map(|c| c.count()).unwrap_or_default();
        let mut rate = params.sample_rate.unwrap_or_default();
        let codec = if params.codec == CODEC_TYPE_OPUS {
            rate = 48000;
            let mut gain = 1.0;
            if let Some(head) = &params.extra_data {
                if head.starts_with(b"OpusHead") && head.len() >= 19 {
                    channels = head[9] as usize;
                    let db = i16::from_le_bytes([head[16], head[17]]) as f32 / 256.0;
                    gain = 10f32.powf(db / 20.);
                }
            }
            ensure!((1..=2).contains(&channels), "Opus 仅支持单声道或立体声");
            Codec::Opus(Box::new(ruopus::OpusDecoder::new(channels)), gain)
        } else {
            Codec::Standard(symphonia::default::get_codecs().make(&params, &Default::default())?)
        };
        let mut skip_ms = at as f64;
        // Seek slightly early to prime the codec. Raw ADTS has no seek index.
        if at > 250 {
            if let Some(base) = params.time_base {
                let target = Time::from((at - 250) as f64 / 1000.);
                match format.seek(
                    SeekMode::Accurate,
                    SeekTo::Time {
                        time: target,
                        track_id: Some(id),
                    },
                ) {
                    Ok(pos) => {
                        let actual = base.calc_time(pos.actual_ts);
                        skip_ms -= (actual.seconds as f64 + actual.frac) * 1000.;
                    }
                    Err(Error::SeekError(_)) => format = probe()?,
                    Err(e) => return Err(e.into()),
                }
            }
        }
        Ok(Self {
            format,
            codec,
            id,
            rate,
            channels,
            skip_ms,
        })
    }

    fn chunk(&mut self) -> Result<Option<Vec<f32>>> {
        self.block(|_| {})
    }

    pub fn block(
        &mut self,
        mut inspect: impl FnMut(&AudioBufferRef<'_>),
    ) -> Result<Option<Vec<f32>>> {
        loop {
            let packet = match self.format.next_packet() {
                Ok(p) if p.track_id() == self.id => p,
                Ok(_) => continue,
                Err(Error::IoError(e)) if e.kind() == ErrorKind::UnexpectedEof => return Ok(None),
                Err(e) => return Err(e.into()),
            };
            let mut pcm = match &mut self.codec {
                Codec::Standard(codec) => {
                    let audio = codec.decode(&packet)?;
                    let spec = *audio.spec();
                    self.rate = spec.rate;
                    self.channels = spec.channels.count();
                    inspect(&audio);
                    let mut buf = SampleBuffer::<f32>::new(audio.capacity() as u64, spec);
                    buf.copy_interleaved_ref(audio);
                    buf.samples().to_vec()
                }
                Codec::Opus(codec, gain) => {
                    let mut samples = codec
                        .decode_packet(&packet.data)
                        .map_err(|e| anyhow!("Opus: {e:?}"))?;
                    samples.truncate(
                        samples
                            .len()
                            .saturating_sub(packet.trim_end as usize * self.channels),
                    );
                    samples.drain(
                        ..samples
                            .len()
                            .min(packet.trim_start as usize * self.channels),
                    );
                    if *gain != 1.0 {
                        for sample in &mut samples {
                            *sample *= *gain;
                        }
                    }
                    samples
                }
            };
            ensure!(self.rate > 0 && self.channels > 0, "无效的采样参数");
            if self.skip_ms > 0. {
                let skip = ((self.skip_ms * self.rate as f64 / 1000.).round() as usize
                    * self.channels)
                    .min(pcm.len());
                pcm.drain(..skip);
                self.skip_ms -= 1000. * skip as f64 / (self.channels as f64 * self.rate as f64);
            }
            if !pcm.is_empty() {
                return Ok(Some(pcm));
            }
        }
    }
}

pub struct Stream {
    pub bits: Option<u32>,
    rate: u32,
    channels: u16,
    samples: std::vec::IntoIter<f32>,
    blocks: mpsc::Receiver<Vec<f32>>,
}

impl Stream {
    pub fn open(path: &str, at: u64) -> Result<(Self, mpsc::Receiver<String>)> {
        let mut reader = Reader::open(Path::new(path), at)?;
        let Some(first) = reader.chunk()? else {
            bail!("此位置无可播放的音频");
        };
        let (tx, blocks) = mpsc::sync_channel(16);
        let (error, errors) = mpsc::channel();
        let source = Self {
            bits: reader.encoding().2,
            rate: reader.rate,
            channels: reader.channels as u16,
            samples: first.into_iter(),
            blocks,
        };
        std::thread::Builder::new()
            .name("aura-decode".into())
            .spawn(move || {
                loop {
                    match reader.chunk() {
                        Ok(Some(samples)) => {
                            if tx.send(samples).is_err() {
                                break;
                            }
                        }
                        Ok(None) => break,
                        Err(e) => {
                            let _ = error.send(e.to_string());
                            break;
                        }
                    }
                }
                drop(reader);
                drop(error);
            })?;
        Ok((source, errors))
    }
}

impl Iterator for Stream {
    type Item = f32;
    fn next(&mut self) -> Option<f32> {
        self.samples.next().or_else(|| {
            self.samples = self.blocks.recv().ok()?.into_iter();
            self.samples.next()
        })
    }
}

impl Source for Stream {
    fn current_frame_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> u16 {
        self.channels
    }
    fn sample_rate(&self) -> u32 {
        self.rate
    }
    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

const PHASES: usize = 256;

// Fractional delay table with a Blackman-windowed low-pass sinc. Keep one filter
// radius on each side across packet boundaries. Integer phase avoids clock drift.
pub struct Resampler {
    target: u64,
    rate: u64,
    next: u64,
    radius: usize,
    kernels: Vec<Vec<f32>>,
    samples: Vec<[f32; 2]>,
}

impl Resampler {
    pub fn new(rate: u32, target: u32) -> Self {
        let ratio = (target as f64 / rate as f64).min(1.);
        let radius = (20. / ratio).ceil() as usize;
        let kernels = (0..=PHASES)
            .map(|phase| {
                let mut taps: Vec<_> = (0..=2 * radius)
                    .map(|i| {
                        let x = i as f64 - radius as f64 - phase as f64 / PHASES as f64;
                        let a = PI * x / radius as f64;
                        let b = PI * x * ratio * 0.94;
                        let sinc = if b == 0. { 1. } else { b.sin() / b };
                        (sinc * (0.42 + 0.5 * a.cos() + 0.08 * (2. * a).cos())) as f32
                    })
                    .collect();
                let sum = taps.iter().sum::<f32>();
                for tap in &mut taps {
                    *tap /= sum
                }
                taps
            })
            .collect();
        Self {
            target: target.into(),
            rate: rate.into(),
            next: 0,
            radius,
            kernels,
            samples: vec![[0.; 2]; radius],
        }
    }

    pub fn push(
        &mut self,
        pcm: &[f32],
        end: bool,
        mut output: impl FnMut([f32; 2]) -> Result<()>,
    ) -> Result<()> {
        self.samples
            .extend(pcm.chunks_exact(2).map(|p| [p[0], p[1]]));
        if end {
            self.samples
                .resize(self.samples.len() + self.radius, [0.; 2])
        }
        while (self.next / self.target) as usize + 2 * self.radius < self.samples.len() {
            let start = (self.next / self.target) as usize;
            let phase = ((self.next % self.target) * PHASES as u64 + self.target / 2) / self.target;
            let mut pair = [0.; 2];
            for (s, w) in self.samples[start..]
                .iter()
                .zip(&self.kernels[phase as usize])
            {
                pair[0] += s[0] * w;
                pair[1] += s[1] * w;
            }
            output(pair)?;
            self.next += self.rate;
        }
        let consumed = self.next / self.target;
        self.samples.drain(..consumed as usize);
        self.next %= self.target;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn upsample_fractional_blocks_without_drift() -> Result<()> {
        let mut filter = Resampler::new(44100, 192000);
        let mut out = Vec::new();
        let mut collect = |frame| {
            out.push(frame);
            Ok(())
        };
        for part in [0.5, -0.25].repeat(4410).chunks(226) {
            filter.push(part, false, &mut collect)?;
        }
        filter.push(&[], true, collect)?;
        assert_eq!(out.len(), 19200);
        for [l, r] in &out[100..19100] {
            assert!((l - 0.5).abs() < 1e-5 && (r + 0.25).abs() < 1e-5);
        }
        Ok(())
    }
}
