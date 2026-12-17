use crate::{decode::Reader, spectrogram::Raster, tags};
use anyhow::{ensure, Context, Result};
use image::RgbImage;
use lofty::{file::TaggedFileExt, tag::ItemKey};
use realfft::{num_complex::Complex32, RealFftPlanner, RealToComplex};
use serde::{Deserialize, Serialize};
use std::{f32::consts::TAU, path::Path, sync::Arc};
use symphonia::core::audio::{AudioBufferRef, SampleBuffer};

const N: usize = 4096;
const BINS: usize = N / 2 + 1;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub codec: String,
    pub lossless: bool,
    pub rate: u32,
    pub channels: usize,
    pub bits: Option<u32>,
    effective_bits: Option<u32>,
    non_silent: u64,
    peak: Option<f64>,
    rms: Option<f64>,
    crest: Option<f64>,
    clipping: f64,
    cutoff: Option<f64>,
    bands: [Option<f64>; 4],
    clue: String,
    basis: String,
    encoder: Vec<String>,
}

#[derive(Default)]
struct Padding {
    used: u32,
    count: u64,
}

impl Padding {
    fn inspect(&mut self, audio: &AudioBufferRef<'_>) {
        if matches!(audio, AudioBufferRef::F32(_) | AudioBufferRef::F64(_)) {
            return;
        }
        // Integer -> integer conversion is lossless and left-aligns all widths, including
        // native S24 WAV and the S32 buffers returned by FLAC and ALAC.
        let mut raw = SampleBuffer::<i32>::new(audio.frames() as u64, *audio.spec());
        raw.copy_interleaved_ref(audio.clone());
        for &v in raw.samples() {
            if v != 0 {
                self.used |= v as u32;
                self.count += 1;
            }
        }
    }
    fn effective(&self) -> Option<u32> {
        (self.count > 0).then(|| 32 - self.used.trailing_zeros())
    }
}

#[derive(Default)]
struct Dynamics {
    peak: f64,
    squares: f64,
    count: u64,
    clipped: u64,
}

impl Dynamics {
    fn push(&mut self, samples: &[f32]) -> Result<()> {
        for &sample in samples {
            let v = f64::from(sample).abs();
            self.peak = self.peak.max(v);
            self.squares += v * v;
            self.clipped += u64::from(v >= 0.9999);
        }
        ensure!(self.squares.is_finite(), "音频包含非有限采样值");
        self.count += samples.len() as u64;
        Ok(())
    }
    fn levels(&self) -> (Option<f64>, Option<f64>, Option<f64>) {
        if self.peak == 0. {
            return (None, None, None);
        }
        let peak = 20. * self.peak.log10();
        let rms = 10. * (self.squares / self.count as f64).log10();
        (Some(peak), Some(rms), Some(peak - rms))
    }
}

struct Stft {
    channels: usize,
    fft: Arc<dyn RealToComplex<f32>>,
    input: Vec<f32>,
    output: Vec<Complex32>,
    scratch: Vec<Complex32>,
    window: Vec<f32>,
    pending: Vec<f32>,
    raster: Raster,
    sums: Vec<f64>,
    frames: u64,
}

impl Stft {
    fn new(channels: usize) -> Self {
        let fft = RealFftPlanner::new().plan_fft_forward(N);
        Self {
            channels,
            input: fft.make_input_vec(),
            output: fft.make_output_vec(),
            scratch: fft.make_scratch_vec(),
            fft,
            window: (0..N)
                .map(|i| 0.5 - 0.5 * (TAU * i as f32 / N as f32).cos())
                .collect(),
            pending: Vec::new(),
            raster: Raster::new(),
            sums: vec![0.; BINS],
            frames: 0,
        }
    }

    fn push(&mut self, samples: &[f32]) -> Result<()> {
        self.pending.extend_from_slice(samples);
        let mut start = 0;
        while self.pending.len() - start >= N * self.channels {
            self.frame(start)?;
            start += N / 2 * self.channels;
        }
        self.pending.drain(..start);
        Ok(())
    }

    fn frame(&mut self, start: usize) -> Result<()> {
        let mut power = [0f32; BINS];
        // Periodic Hann coherent gain = 1/2. A bin-centred full-scale sinusoid is 0 dBFS.
        let gain = (4. / N as f32).powi(2) / self.channels as f32;
        for ch in 0..self.channels {
            let pcm = self.pending[start + ch..].iter().step_by(self.channels);
            for ((dst, w), s) in self.input.iter_mut().zip(&self.window).zip(pcm) {
                *dst = s * w;
            }
            self.fft
                .process_with_scratch(&mut self.input, &mut self.output, &mut self.scratch)?;
            for (v, z) in power.iter_mut().zip(&self.output) {
                *v += z.norm_sqr() * gain;
            }
        }
        power[0] *= 0.25;
        power[BINS - 1] *= 0.25;
        for (sum, p) in self.sums.iter_mut().zip(power) {
            *sum += f64::from(p);
        }
        self.raster.push(&power);
        self.frames += 1;
        Ok(())
    }

    fn finish(&mut self) -> Result<()> {
        if self.frames == 0 || self.pending.len() > N / 2 * self.channels {
            self.pending.resize(N * self.channels, 0.);
            self.frame(0)?;
        }
        for v in &mut self.sums {
            *v /= self.frames as f64
        }
        Ok(())
    }
}

struct Spectrum<'a> {
    power: &'a [f64],
    rate: u32,
}

impl Spectrum<'_> {
    fn band(&self, lo: u32, hi: u32) -> Option<f64> {
        let index = |hz: u32| (u64::from(hz) * N as u64).div_ceil(self.rate as u64) as usize;
        let start = index(lo);
        let end = index(hi).min(N / 2);
        if end <= start {
            return None;
        }
        let avg = self.power[start..end].iter().sum::<f64>() / (end - start) as f64;
        Some(10. * avg.max(1e-12).log10())
    }

    fn cutoff(&self) -> Option<f64> {
        let strongest = self.power.iter().copied().fold(0., f64::max);
        let threshold = (strongest * 1e-7).max(1e-10);
        self.power
            .iter()
            .rposition(|&p| p >= threshold)
            .map(|i| i as f64 * self.rate as f64 / N as f64 / 1000.)
    }

    fn clue(&self, cutoff: Option<f64>) -> (&'static str, String) {
        let Some(khz) = cutoff else {
            return ("信号不足", "没有达到 −100 dBFS 的有效频点".into());
        };
        let nyquist = self.rate / 2;
        for edge in [16000, 18000, 20000, 22050, 24000] {
            if nyquist < edge + 1000 {
                continue;
            }
            let (Some(left), Some(right)) = (
                self.band(edge - 1000, edge - 100),
                self.band(edge + 100, edge + 1000),
            ) else {
                continue;
            };
            if left > -95. && left - right >= 25. && khz <= edge as f64 / 1000. + 1. {
                let label = if edge <= 20000 {
                    "疑似有损截断"
                } else {
                    "疑似高频异常或升频"
                };
                return (
                    label,
                    format!(
                        "{} kHz 两侧频带均值 {left:.1} / {right:.1} dBFS，下降 {:.1} dB",
                        edge as f64 / 1000.,
                        left - right
                    ),
                );
            }
        }
        if nyquist <= 16000 || khz < 14. {
            return (
                "高频证据不足",
                format!("有效上限约 {khz:.2} kHz，无法可靠判断高频来源"),
            );
        }
        if nyquist >= 24000 {
            let low = self.band(0, 16000).unwrap();
            let high = self.band(20000, nyquist).unwrap();
            if low > -80. && high < -110. {
                return (
                    "疑似高频异常或升频",
                    format!("20 kHz 以上均值 {high:.1} dBFS，低于 16 kHz 部分为 {low:.1} dBFS"),
                );
            }
        }
        (
            "频谱自然完整",
            format!("有效上限约 {khz:.2} kHz，检测点未见 ≥25 dB 的明显截断"),
        )
    }
}

fn encoders(path: &Path) -> Result<Vec<String>> {
    let (audio, _) = tags::read(path)?;
    let mut names = Vec::new();
    for item in audio.tags().iter().flat_map(|tag| tag.items()) {
        let relevant = match item.key() {
            ItemKey::EncoderSoftware | ItemKey::EncoderSettings | ItemKey::EncodedBy => true,
            ItemKey::Unknown(key) => matches!(
                key.to_ascii_uppercase()
                    .replace([' ', '_', '-'], "")
                    .as_str(),
                "WRITINGLIBRARY" | "ENCODER" | "ENCODINGTOOL"
            ),
            _ => false,
        };
        if relevant {
            if let Some(s) = item.value().text().map(str::trim).filter(|s| !s.is_empty()) {
                if !names.iter().any(|n| n == s) {
                    names.push(s.to_owned())
                }
            }
        }
    }
    Ok(names)
}

pub fn analyze(path: &Path, check: &dyn Fn() -> Result<()>) -> Result<(Report, RgbImage)> {
    let mut reader = Reader::for_analysis(path)?;
    let (codec, lossless, bits) = reader.encoding();
    let mut padding = Padding::default();
    let mut inspect = |raw: &AudioBufferRef<'_>| {
        if lossless {
            padding.inspect(raw)
        }
    };
    let mut pcm = reader
        .block(&mut inspect)?
        .context("没有可分析的音频样本")?;
    let (rate, channels) = (reader.rate, reader.channels);
    let mut stft = Stft::new(channels);
    let mut dynamics = Dynamics::default();
    loop {
        check()?;
        ensure!(
            (rate, channels) == (reader.rate, reader.channels),
            "音频流参数发生变化"
        );
        dynamics.push(&pcm)?;
        stft.push(&pcm)?;
        match reader.block(&mut inspect)? {
            Some(next) => pcm = next,
            None => break,
        }
    }
    stft.finish()?;
    let spectrum = Spectrum {
        power: &stft.sums,
        rate,
    };
    let cutoff = spectrum.cutoff();
    let (clue, basis) = spectrum.clue(cutoff);
    let bands = [
        (0, 16000),
        (16000, 18000),
        (18000, 20000),
        (20000, rate / 2),
    ]
    .map(|(lo, hi)| spectrum.band(lo, hi));
    let (peak, rms, crest) = dynamics.levels();
    let report = Report {
        codec: codec.into(),
        lossless,
        rate,
        channels,
        bits,
        effective_bits: padding.effective(),
        non_silent: padding.count,
        peak,
        rms,
        crest,
        clipping: 100. * dynamics.clipped as f64 / dynamics.count as f64,
        cutoff,
        bands,
        clue: clue.into(),
        basis,
        encoder: encoders(path)?,
    };
    check()?;
    let duration = dynamics.count as f64 / channels as f64 / rate as f64;
    Ok((report, stft.raster.render(codec, rate, bits, duration)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use symphonia::core::audio::{AsAudioBufferRef, AudioBuffer, Channels, Signal, SignalSpec};

    #[test]
    fn opposite_phase_sine_and_dynamics() -> Result<()> {
        let pcm: Vec<_> = (0..N * 2)
            .flat_map(|i| {
                let a = 0.5 * (TAU * i as f32 / 32.).sin();
                [a, -a]
            })
            .collect();
        let mut stft = Stft::new(2);
        let mut d = Dynamics::default();
        for part in pcm.chunks(382) {
            stft.push(part)?;
            d.push(part)?;
        }
        stft.finish()?;
        assert_eq!(stft.frames, 3);
        assert!((stft.sums[128] - 0.25).abs() < 1e-5);
        let spectrum = Spectrum {
            power: &stft.sums,
            rate: 48000,
        };
        assert!((spectrum.cutoff().unwrap() - 1.5).abs() < 0.02);
        let (peak, rms, crest) = d.levels();
        assert!((peak.unwrap() + 6.021).abs() < 0.001);
        assert!((rms.unwrap() + 9.031).abs() < 0.001);
        assert!((crest.unwrap() - 3.010).abs() < 0.001);
        assert_eq!(d.clipped, 0);
        Ok(())
    }

    #[test]
    fn silence_clipping_and_nyquist() -> Result<()> {
        let mut d = Dynamics::default();
        d.push(&[0., 0.])?;
        assert_eq!(d.levels(), (None, None, None));
        d.push(&[1., -0.99999])?;
        assert_eq!(d.clipped * 2, d.count);
        let s = Spectrum {
            power: &[0.; BINS],
            rate: 32000,
        };
        assert_eq!(s.cutoff(), None);
        assert_eq!(s.band(16000, 18000), None);
        assert_eq!(s.band(0, 16000), Some(-120.));
        Ok(())
    }

    #[test]
    fn sharp_cliff_has_numeric_basis() {
        let mut power = [1e-12; BINS];
        power[..1366].fill(1e-6);
        let s = Spectrum {
            power: &power,
            rate: 48000,
        };
        let (clue, basis) = s.clue(s.cutoff());
        assert_eq!(clue, "疑似有损截断");
        assert!(basis.contains("16 kHz"));
        assert!(basis.contains("60.0 dB"));
    }

    #[test]
    fn left_aligned_24bit_flac_padding_ignores_silence() {
        let mut pcm = AudioBuffer::<i32>::new(4, SignalSpec::new(96000, Channels::FRONT_LEFT));
        pcm.render_reserved(None);
        let mut padding = Padding::default();
        padding.inspect(&pcm.as_audio_buffer_ref());
        assert_eq!(padding.effective(), None);
        pcm.chan_mut(0).copy_from_slice(&[0, -65536, 65536, 0]);
        padding.inspect(&pcm.as_audio_buffer_ref());
        assert_eq!(padding.count, 2);
        assert_eq!(padding.effective(), Some(16));
        pcm.chan_mut(0)[0] = 256;
        padding.inspect(&pcm.as_audio_buffer_ref());
        assert_eq!(padding.effective(), Some(24));
    }
}
