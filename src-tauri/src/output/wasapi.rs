use anyhow::{ensure, Context, Result};
use windows::{
    core::Owned,
    Win32::{
        Foundation::{HANDLE, S_OK, WAIT_OBJECT_0, WAIT_TIMEOUT},
        Media::{
            Audio::*, KernelStreaming::KSDATAFORMAT_SUBTYPE_PCM,
            Multimedia::KSDATAFORMAT_SUBTYPE_IEEE_FLOAT,
        },
        System::{
            Com::CLSCTX_ALL,
            Threading::{CreateEventW, WaitForSingleObject},
        },
    },
};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Sample {
    Float,
    Padded,
    Packed,
    Short,
}
use Sample::*;
impl Sample {
    fn bits(self) -> u16 {
        match self {
            Float => 32,
            Padded | Packed => 24,
            Short => 16,
        }
    }
    fn bytes(self) -> u16 {
        match self {
            Float | Padded => 4,
            Packed => 3,
            Short => 2,
        }
    }
    fn format(self, rate: u32, ch: u16) -> WAVEFORMATEXTENSIBLE {
        let align = ch * self.bytes();
        WAVEFORMATEXTENSIBLE {
            Format: WAVEFORMATEX {
                wFormatTag: 0xfffe,
                nChannels: ch,
                nSamplesPerSec: rate,
                nAvgBytesPerSec: rate * align as u32,
                nBlockAlign: align,
                wBitsPerSample: self.bytes() * 8,
                cbSize: 22,
            },
            Samples: WAVEFORMATEXTENSIBLE_0 {
                wValidBitsPerSample: self.bits(),
            },
            dwChannelMask: if ch == 1 { 4 } else { 3 },
            SubFormat: if self == Float {
                KSDATAFORMAT_SUBTYPE_IEEE_FLOAT
            } else {
                KSDATAFORMAT_SUBTYPE_PCM
            },
        }
    }
    fn pack(self, pcm: &[f32], dest: &mut [u8]) {
        for (&x, out) in pcm.iter().zip(dest.chunks_exact_mut(self.bytes() as usize)) {
            match self {
                Float => out.copy_from_slice(&x.to_le_bytes()),
                Short => out.copy_from_slice(&((x * 32768.).round() as i16).to_le_bytes()),
                Padded | Packed => {
                    let n = (x * 8388608.).round().clamp(-8388608., 8388607.) as i32;
                    if self == Packed {
                        out.copy_from_slice(&n.to_le_bytes()[..3])
                    } else {
                        out.copy_from_slice(&(n << 8).to_le_bytes())
                    }
                }
            }
        }
    }
}
fn candidates(native: u32) -> impl Iterator<Item = (u32, Sample)> {
    std::iter::once(native)
        .chain(
            [192000, 176400, 96000, 88200, 48000, 44100]
                .into_iter()
                .filter(move |r| *r != native),
        )
        .flat_map(|r| [Float, Padded, Packed, Short].map(|f| (r, f)))
}

pub struct Exclusive {
    clock: IAudioClock,
    frequency: u64,
    render: IAudioRenderClient,
    client: IAudioClient,
    event: Owned<HANDLE>,
    pub frames: u32,
    pub rate: u32,
    format: Sample,
    bytes: usize,
    running: bool,
    primed: bool,
}
impl Exclusive {
    pub fn bits(&self) -> u16 {
        self.format.bits()
    }
    pub fn open(device: IMMDevice, native: u32, ch: u16) -> Result<Self> {
        unsafe {
            ensure!((1000..=768000).contains(&native), "独占输出采样率超出范围");
            ensure!((1..=2).contains(&ch), "独占输出仅支持单声道或立体声");
            let mut client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            let mode = AUDCLNT_SHAREMODE_EXCLUSIVE;
            let mut last = AUDCLNT_E_UNSUPPORTED_FORMAT;
            let (rate, format) = candidates(native)
                .find(|&(rate, s)| {
                    let wave = s.format(rate, ch);
                    last = client.IsFormatSupported(mode, &raw const wave.Format, None);
                    last == S_OK
                })
                .with_context(|| format!("设备不支持独占格式 ({last:?})"))?;
            let wave = format.format(rate, ch);
            let mut period = 0;
            client.GetDevicePeriod(Some(&mut period), None)?;
            let init = |client: &IAudioClient, t| {
                client.Initialize(
                    mode,
                    AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                    t,
                    t,
                    &raw const wave.Format,
                    None,
                )
            };
            if let Err(e) = init(&client, period) {
                if e.code() != AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED {
                    let cause = match e.code() {
                        AUDCLNT_E_DEVICE_IN_USE => "设备正在被其他应用占用",
                        AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED => "系统未允许独占此设备",
                        AUDCLNT_E_DEVICE_INVALIDATED => "音频设备已断开或已更改",
                        AUDCLNT_E_SERVICE_NOT_RUNNING => "Windows 音频服务未运行",
                        AUDCLNT_E_UNSUPPORTED_FORMAT => "设备拒绝所选音频格式",
                        _ => "音频客户端初始化失败",
                    };
                    return Err(e)
                        .with_context(|| format!("{cause} · {rate} Hz / {}-bit", format.bits()));
                }
                let aligned = client.GetBufferSize()? as i64;
                drop(client);
                client = device.Activate(CLSCTX_ALL, None)?;
                init(
                    &client,
                    (aligned * 10_000_000 + rate as i64 / 2) / rate as i64,
                )?;
            }
            let frames = client.GetBufferSize()?;
            let event = Owned::new(CreateEventW(None, false, false, None)?);
            client.SetEventHandle(*event)?;
            let render = client.GetService()?;
            let clock: IAudioClock = client.GetService()?;
            let frequency = clock.GetFrequency()?;
            Ok(Self {
                clock,
                frequency,
                render,
                client,
                event,
                frames,
                rate,
                format,
                bytes: frames as usize * wave.Format.nBlockAlign as usize,
                running: false,
                primed: false,
            })
        }
    }
    pub fn position(&self) -> Result<u64> {
        let mut ticks = 0;
        unsafe { self.clock.GetPosition(&mut ticks, None)? }
        Ok(ticks * 1000 / self.frequency)
    }
    pub fn pause(&mut self) -> Result<()> {
        if self.running {
            unsafe { self.client.Stop()? };
            self.running = false
        }
        Ok(())
    }
    fn start(&mut self) -> Result<()> {
        if !self.running {
            unsafe { self.client.Start()? };
            self.running = true
        }
        Ok(())
    }
    pub fn ready(&mut self) -> Result<bool> {
        if !self.primed {
            return Ok(true);
        }
        self.start()?;
        match unsafe { WaitForSingleObject(*self.event, 25) } {
            WAIT_OBJECT_0 => Ok(true),
            WAIT_TIMEOUT => Ok(false),
            _ => Err(windows::core::Error::from_thread().into()),
        }
    }
    pub fn send(&mut self, pcm: &[f32]) -> Result<()> {
        unsafe {
            // Exclusive event mode always owns one complete period per signal.
            let ptr = self.render.GetBuffer(self.frames)?;
            let buf = std::slice::from_raw_parts_mut(ptr, self.bytes);
            self.format.pack(pcm, buf);
            buf[pcm.len() * self.format.bytes() as usize..].fill(0);
            self.render.ReleaseBuffer(self.frames, 0)?;
            self.primed = true;
            self.start()
        }
    }
}
impl Drop for Exclusive {
    fn drop(&mut self) {
        if let Err(e) = self.pause() {
            eprintln!("WASAPI stop: {e}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_before_high_rates() {
        let list: Vec<_> = candidates(48000).collect();
        assert_eq!(list.len(), 24);
        assert_eq!(
            &list[..5],
            &[
                (48000, Float),
                (48000, Padded),
                (48000, Packed),
                (48000, Short),
                (192000, Float)
            ]
        );
        assert_eq!(candidates(32000).count(), 28);
    }
    #[test]
    fn signed_pcm() {
        let mut out = [0; 12];
        Padded.pack(&[-1., 0.5, 1.], &mut out);
        assert_eq!(out, [0, 0, 0, 128, 0, 0, 0, 64, 0, 255, 255, 127]);
        Packed.pack(&[-1., -0.5, 1.], &mut out);
        assert_eq!(out[..9], [0, 0, 128, 0, 0, 192, 255, 255, 127]);
        Short.pack(&[-2., 1.], &mut out);
        assert_eq!(out[..4], [0, 128, 255, 127]);
        Float.pack(&[-0.125], &mut out);
        assert_eq!(out[..4], (-0.125f32).to_le_bytes());
    }
}
