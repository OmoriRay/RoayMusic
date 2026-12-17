//! All endpoint interfaces and plugin calls stay on the owning audio thread.
mod plugin;
mod wasapi;
use crate::{
    decode::{Resampler, Stream},
    details::blocking,
    storage::Paths,
};
use anyhow::{ensure, Context, Result};
use plugin::Plugin;
use rodio::{
    cpal::{
        self,
        traits::{DeviceTrait, HostTrait},
    },
    OutputStream, Sink, Source,
};
use serde::{Deserialize, Serialize};
use std::{collections::VecDeque, path::PathBuf, sync::Mutex, time::Instant};
use tauri::{AppHandle, Manager, State};
use wasapi::Exclusive;
use windows::{
    core::{HSTRING, PWSTR},
    Win32::{
        Devices::FunctionDiscovery::PKEY_Device_FriendlyName,
        Media::Audio::*,
        System::Com::{
            StructuredStorage::{PropVariantClear, PropVariantToStringAlloc},
            *,
        },
    },
};

#[derive(Default, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Shared,
    Exclusive,
    Plugin,
}
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Config {
    pub mode: Mode,
    pub device: String,
    pub plugin: String,
}
#[derive(Default, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub mode: Mode,
    pub device: String,
    pub rate: u32,
    pub bits: u16,
    pub bit_perfect: bool,
    pub fallback_reason: String,
}
pub type Live = Mutex<Status>;
#[tauri::command]
pub fn output_status(live: State<'_, Live>) -> Status {
    live.lock().unwrap().clone()
}

pub struct Apartment;
impl Apartment {
    pub fn enter() -> Result<Self> {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
        Ok(Self)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}
fn enumerator() -> Result<IMMDeviceEnumerator> {
    Ok(unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? })
}
unsafe fn take_string(p: PWSTR) -> Result<String> {
    let s = p.to_string();
    CoTaskMemFree(Some(p.0.cast()));
    Ok(s?)
}
fn id(d: &IMMDevice) -> Result<String> {
    unsafe { take_string(d.GetId()?) }
}
fn name(d: &IMMDevice) -> Result<String> {
    unsafe {
        let mut value = d
            .OpenPropertyStore(STGM_READ)?
            .GetValue(&PKEY_Device_FriendlyName)?;
        let ptr = PropVariantToStringAlloc(&value);
        PropVariantClear(&mut value)?;
        take_string(ptr?)
    }
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    id: String,
    name: String,
    is_default: bool,
}
#[tauri::command]
pub async fn output_devices() -> Result<Vec<Device>, String> {
    blocking(|| unsafe {
        let _com = Apartment::enter()?;
        let e = enumerator()?;
        let list = e.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        let count = list.GetCount()?;
        if count == 0 {
            return Ok(vec![]);
        }
        let default = id(&e.GetDefaultAudioEndpoint(eRender, eConsole)?)?;
        (0..count)
            .map(|i| {
                let d = list.Item(i)?;
                let id = id(&d)?;
                Ok(Device {
                    is_default: id == default,
                    id,
                    name: name(&d)?,
                })
            })
            .collect()
    })
    .await
}
pub fn directory(app: &AppHandle) -> PathBuf {
    app.state::<Paths>().data.join("tools/output")
}
#[tauri::command]
pub async fn open_output_dir(app: AppHandle) -> Result<(), String> {
    blocking(move || {
        let dir = directory(&app);
        std::fs::create_dir_all(&dir)?;
        std::process::Command::new("explorer.exe")
            .arg(dir)
            .spawn()?;
        Ok(())
    })
    .await
}
#[derive(Serialize)]
pub struct Entry {
    id: PathBuf,
    name: String,
    error: Option<String>,
}
#[tauri::command]
pub async fn output_plugins(app: AppHandle) -> Result<Vec<Entry>, String> {
    blocking(move || {
        let _com = Apartment::enter()?;
        Ok(plugin::paths(&directory(&app))?
            .into_iter()
            .map(|id| match Plugin::load(&id) {
                Ok(p) => Entry {
                    id,
                    name: p.name.clone(),
                    error: None,
                },
                Err(e) => Entry {
                    name: id.file_name().unwrap().to_string_lossy().into_owned(),
                    id,
                    error: Some(e.to_string()),
                },
            })
            .collect())
    })
    .await
}
fn endpoint(selected: &str) -> Result<IMMDevice> {
    unsafe {
        let e = enumerator()?;
        Ok(if selected.is_empty() {
            e.GetDefaultAudioEndpoint(eRender, eConsole)?
        } else {
            e.GetDevice(&HSTRING::from(selected))?
        })
    }
}
fn shared(selected: &str) -> Result<(Sink, OutputStream, Status)> {
    let host = cpal::default_host();
    let device = if selected.is_empty() {
        host.default_output_device().context("无默认音频设备")?
    } else {
        // CPAL 0.15 has no endpoint ID accessor. Its devices() uses eAll in collection order.
        let list = unsafe { enumerator()?.EnumAudioEndpoints(eAll, DEVICE_STATE_ACTIVE)? };
        let mut found = None;
        for (i, d) in host.devices()?.enumerate() {
            let item = unsafe { list.Item(i as u32)? };
            if id(&item)? == selected {
                ensure!(name(&item)? == d.name()?, "设备列表已变化");
                found = Some(d);
                break;
            }
        }
        found.context("所选设备不可用")?
    };
    let config = device.default_output_config()?;
    let status = Status {
        device: device.name()?,
        rate: config.sample_rate().0,
        bits: config.sample_format().sample_size() as u16 * 8,
        ..Default::default()
    };
    let (stream, handle) = OutputStream::try_from_device_config(&device, config)?;
    Ok((Sink::try_new(&handle)?, stream, status))
}

enum Target {
    Wasapi(Exclusive),
    Dll(Plugin),
}
pub struct Pump {
    target: Target,
    source: Stream,
    resampler: Option<Resampler>,
    queue: VecDeque<f32>,
    block: Vec<f32>,
    frames: usize,
    rate: u32,
    written: u64,
    played_ms: u64,
    draining: bool,
    eof: bool,
    last: Instant,
    pub paused: bool,
    pub ended: bool,
    pub native: bool,
}
impl Pump {
    fn new(target: Target, source: Stream, status: &Status, paused: bool) -> Self {
        let frames = match &target {
            Target::Wasapi(w) => w.frames as usize,
            Target::Dll(_) => (status.rate / 100).max(1) as usize,
        };
        let rate = status.rate;
        let native = source.sample_rate() == rate
            && source
                .bits
                .is_some_and(|b| b <= 24 && b <= status.bits as u32)
            && status.mode == Mode::Exclusive;
        let resampler =
            (source.sample_rate() != rate).then(|| Resampler::new(source.sample_rate(), rate));
        Self {
            target,
            source,
            resampler,
            queue: VecDeque::new(),
            block: vec![],
            frames,
            rate,
            written: 0,
            played_ms: 0,
            draining: false,
            eof: false,
            last: Instant::now(),
            paused,
            ended: false,
            native,
        }
    }
    pub fn position(&self) -> u64 {
        self.played_ms
    }
    pub fn pause(&mut self, paused: bool) -> Result<()> {
        if let Target::Wasapi(w) = &mut self.target {
            if paused {
                w.pause()?;
                self.played_ms = w.position()?;
            }
        }
        self.last = Instant::now();
        self.paused = paused;
        Ok(())
    }
    fn fill(&mut self) {
        let ch = self.source.channels() as usize;
        let len = self.frames * ch;
        self.block.clear();
        if let Some(filter) = &mut self.resampler {
            while self.queue.len() < len && !self.eof {
                let mut input = Vec::with_capacity(1024);
                for _ in 0..512 {
                    let Some(l) = self.source.next() else {
                        self.eof = true;
                        break;
                    };
                    let r = if ch == 1 {
                        l
                    } else {
                        self.source.next().unwrap()
                    };
                    input.extend([l, r])
                }
                filter
                    .push(&input, self.eof, |pair| {
                        self.queue.extend(&pair[..ch]);
                        Ok(())
                    })
                    .expect("infallible sample queue");
            }
            self.block
                .extend(self.queue.drain(..len.min(self.queue.len())));
        } else {
            self.block.extend(self.source.by_ref().take(len))
        }
    }
    pub fn tick(&mut self, level: f32) -> Result<()> {
        if let Target::Wasapi(w) = &mut self.target {
            if !w.ready()? {
                ensure!(self.last.elapsed().as_secs() < 2, "独占设备响应超时");
                return Ok(());
            }
            self.last = Instant::now();
            self.played_ms = w.position()?;
        }
        self.fill();
        let frames = self.block.len() / self.source.channels() as usize;
        if frames == 0 {
            // One buffer is still being played when the other becomes writable.
            if let Target::Wasapi(w) = &mut self.target {
                if !self.draining {
                    w.send(&[])?;
                    self.draining = true;
                    return Ok(());
                }
            }
            self.ended = true;
            return Ok(());
        }
        if level != 1. {
            for x in &mut self.block {
                *x *= level
            }
        }
        match &mut self.target {
            Target::Wasapi(w) => w.send(&self.block)?,
            Target::Dll(p) => p.send(&self.block, frames as u32)?,
        }
        self.written += frames as u64;
        if matches!(self.target, Target::Dll(_)) {
            self.played_ms = self.written * 1000 / self.rate as u64
        }
        Ok(())
    }
}

pub enum Route {
    Shared { sink: Sink, _stream: OutputStream },
    Direct(Box<Pump>),
}
pub fn open(
    app: &AppHandle,
    config: &Config,
    source: Stream,
    paused: bool,
    level: f32,
    mut reason: String,
) -> Result<(Route, Status)> {
    let rate = source.sample_rate();
    let ch = source.channels();
    if reason.is_empty() && config.mode != Mode::Shared {
        let target = if config.mode == Mode::Plugin {
            Plugin::start(&directory(app), &config.plugin, rate, ch)
                .map(|p| {
                    let status = Status {
                        mode: Mode::Plugin,
                        device: p.name.clone(),
                        rate,
                        bits: 32,
                        ..Default::default()
                    };
                    (Target::Dll(p), status)
                })
                .context("输出插件")
        } else {
            (|| -> Result<_> {
                let d = endpoint(&config.device)?;
                let device = name(&d)?;
                let w = Exclusive::open(d, rate, ch)?;
                let status = Status {
                    mode: Mode::Exclusive,
                    device,
                    rate: w.rate,
                    bits: w.bits(),
                    ..Default::default()
                };
                Ok((Target::Wasapi(w), status))
            })()
            .context("WASAPI 独占")
        };
        match target {
            Ok((target, status)) => {
                return Ok((
                    Route::Direct(Box::new(Pump::new(target, source, &status, paused))),
                    status,
                ))
            }
            Err(e) => reason = format!("{e:#}"),
        }
    }
    let (sink, stream, mut status) = shared(&config.device)
        .or_else(|e| {
            if config.device.is_empty() {
                return Err(e);
            }
            if !reason.is_empty() {
                reason.push_str(" · ")
            }
            reason.push_str(&format!("所选设备: {e:#}"));
            shared("")
        })
        .with_context(|| format!("{reason} 共享输出失败"))?;
    status.fallback_reason = reason;
    sink.set_volume(level);
    if paused {
        sink.pause()
    }
    sink.append(source);
    Ok((
        Route::Shared {
            sink,
            _stream: stream,
        },
        status,
    ))
}
