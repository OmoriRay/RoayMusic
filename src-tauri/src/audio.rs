#[cfg(windows)]
use crate::output::{self, Route};
use crate::{decode::Stream, library::Track, report};
#[cfg(not(windows))]
enum Route {
    Shared {
        sink: rodio::Sink,
        _stream: rodio::OutputStream,
    },
}
impl Route {
    fn paused(&self) -> bool {
        match self {
            Self::Shared { sink: s, .. } => s.is_paused(),
            #[cfg(windows)]
            Self::Direct(p) => p.paused,
        }
    }
    fn ended(&self) -> bool {
        match self {
            Self::Shared { sink: s, .. } => s.empty(),
            #[cfg(windows)]
            Self::Direct(p) => p.ended,
        }
    }
    fn position(&self) -> u64 {
        match self {
            Self::Shared { sink: s, .. } => s.get_pos().as_millis() as u64,
            #[cfg(windows)]
            Self::Direct(p) => p.position(),
        }
    }
    fn pause(&mut self, paused: bool) -> anyhow::Result<()> {
        match self {
            Self::Shared { sink: s, .. } => {
                if paused {
                    s.pause()
                } else {
                    s.play()
                }
            }
            #[cfg(windows)]
            Self::Direct(p) => p.pause(paused)?,
        }
        Ok(())
    }
}
use serde::{Deserialize, Serialize};
use std::{
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender},
    time::Duration,
};
use tauri::{AppHandle, Emitter, State};

type ReplaceFile = Box<dyn FnOnce(&std::path::Path) -> anyhow::Result<()> + Send>;

#[derive(Deserialize)]
#[serde(tag = "type", content = "value")]
pub enum Command {
    PlayTrack {
        track: Track,
        at: u64,
        paused: bool,
    },
    Pause,
    #[serde(skip)]
    PauseSnapshot(Sender<Option<(String, u64)>>),
    Resume,
    TogglePlay,
    Seek(u64),
    SetVolume(f32),
    SetMuted(bool),
    Stop,
    #[serde(skip)]
    Release(Sender<()>),
    #[cfg(windows)]
    SetOutput(output::Config),
    #[serde(skip)]
    Refresh(Track),
    #[serde(skip)]
    Replace {
        path: String,
        replace: ReplaceFile,
        reply: Sender<anyhow::Result<()>>,
    },
}

#[tauri::command]
pub fn control(sender: State<'_, Sender<Command>>, command: Command) -> Result<(), String> {
    sender.send(command).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn pause_snapshot(
    sender: State<'_, Sender<Command>>,
) -> Result<Option<(String, u64)>, String> {
    let (tx, rx) = mpsc::channel();
    sender
        .send(Command::PauseSnapshot(tx))
        .map_err(|e| e.to_string())?;
    tauri::async_runtime::spawn_blocking(move || rx.recv())
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

struct Active {
    track: Track,
    sink: Route,
    base: u64,
    errors: Receiver<String>,
}

#[derive(Clone, Serialize)]
struct Playback<'a> {
    path: Option<&'a str>,
    playing: bool,
    position: u64,
    ended: bool,
    seeked: bool,
    volume: f32,
    muted: bool,
}

#[derive(Default)]
struct Engine {
    #[cfg(windows)]
    config: output::Config,
    #[cfg(windows)]
    status: output::Status,
    active: Option<Active>,
    volume: f32,
    muted: bool,
}

impl Engine {
    fn level(&self) -> f32 {
        if self.muted {
            0.
        } else {
            self.volume
        }
    }

    fn load(&mut self, app: &AppHandle, track: Track, at: u64, paused: bool) -> anyhow::Result<()> {
        self.reopen(app, track, at, paused, String::new())
    }
    fn reopen(
        &mut self,
        _app: &AppHandle,
        track: Track,
        at: u64,
        paused: bool,
        _reason: String,
    ) -> anyhow::Result<()> {
        let (source, errors) = Stream::open(&track.path, at)?;
        self.active = None;
        #[cfg(windows)]
        let sink = {
            let (route, status) =
                output::open(_app, &self.config, source, paused, self.level(), _reason)
                    .inspect_err(|e| {
                        self.status = output::Status {
                            mode: self.config.mode,
                            fallback_reason: format!("{e:#}"),
                            ..Default::default()
                        }
                    })?;
            self.status = status;
            route
        };
        #[cfg(not(windows))]
        let sink = {
            let (stream, handle) = rodio::OutputStream::try_default()?;
            let sink = rodio::Sink::try_new(&handle)?;
            sink.set_volume(self.level());
            if paused {
                sink.pause()
            }
            sink.append(source);
            Route::Shared {
                sink,
                _stream: stream,
            }
        };
        self.active = Some(Active {
            track,
            sink,
            base: at,
            errors,
        });
        Ok(())
    }
    #[cfg(windows)]
    fn publish(&mut self, app: &AppHandle) {
        use tauri::Manager;
        if let Some(a) = &self.active {
            self.status.bit_perfect =
                matches!(&a.sink,Route::Direct(p) if p.native && self.level()==1.);
        } else if self.status.rate != 0 || self.config.mode != self.status.mode {
            self.status = output::Status {
                mode: self.config.mode,
                ..Default::default()
            };
        }
        let live = app.state::<output::Live>();
        let mut previous = live.lock().unwrap();
        if *previous != self.status {
            *previous = self.status.clone();
            report(app.emit("output-status", &self.status))
        }
    }
    fn apply(&mut self, app: &AppHandle, command: Command) -> anyhow::Result<()> {
        match command {
            Command::PauseSnapshot(reply) => {
                if let Some(a) = &mut self.active {
                    a.sink.pause(true)?;
                }
                let state = self.state();
                reply
                    .send(state.path.map(|path| {
                        (
                            path.to_owned(),
                            if state.ended { 0 } else { state.position },
                        )
                    }))
                    .map_err(|_| anyhow::anyhow!("退出请求已关闭"))?;
            }
            Command::Refresh(track) => {
                if let Some(a) = self.active.as_mut().filter(|a| a.track.path == track.path) {
                    a.track = track;
                }
            }
            Command::Replace {
                path,
                replace,
                reply,
            } => {
                // Serialize release, replacement and restore with transport commands.
                let resume = if self.active.as_ref().is_some_and(|a| a.track.path == path) {
                    let mut a = self.active.take().unwrap();
                    let paused = a.sink.paused();
                    a.sink.pause(true)?;
                    let at = a.base + a.sink.position();

                    drop(a.sink);
                    // The decoder disconnects after releasing its reader.
                    while let Ok(message) = a.errors.recv_timeout(Duration::from_secs(2)) {
                        eprintln!("decoder: {message}");
                    }
                    Some((a.track, at, paused))
                } else {
                    None
                };
                let result = replace(std::path::Path::new(&path));
                let restored = match resume {
                    Some((track, at, paused)) => self.load(app, track, at, paused),
                    None => Ok(()),
                };
                reply
                    .send(result)
                    .map_err(|_| anyhow::anyhow!("保存请求已关闭"))?;
                restored?;
            }
            Command::PlayTrack { track, at, paused } => self.load(app, track, at, paused)?,
            #[cfg(windows)]
            Command::SetOutput(config) => {
                self.config = config;
                if self.active.is_none() {
                    self.status.fallback_reason.clear()
                }
                if let Some(a) = &self.active {
                    self.load(app, a.track.clone(), self.state().position, a.sink.paused())?;
                }
            }
            Command::Release(reply) => {
                self.active = None;
                reply
                    .send(())
                    .map_err(|_| anyhow::anyhow!("退出请求已关闭"))?;
            }
            Command::Stop => self.active = None,
            Command::SetMuted(value) => self.muted = value,
            Command::SetVolume(value) => self.volume = value.clamp(0., 1.),
            action => {
                if let Some(a) = &mut self.active {
                    match action {
                        Command::Seek(ms) => {
                            let track = a.track.clone();
                            let paused = a.sink.paused();
                            self.load(app, track, ms, paused)?
                        }
                        Command::Pause => a.sink.pause(true)?,
                        Command::Resume => a.sink.pause(false)?,
                        Command::TogglePlay => a.sink.pause(!a.sink.paused())?,
                        _ => unreachable!(),
                    }
                }
            }
        }
        if let Some(Active {
            sink: Route::Shared { sink: s, .. },
            ..
        }) = &self.active
        {
            s.set_volume(self.level())
        }
        Ok(())
    }
    fn state(&self) -> Playback<'_> {
        let a = self.active.as_ref();
        Playback {
            path: a.map(|a| a.track.path.as_str()),
            playing: a.is_some_and(|a| !a.sink.paused() && !a.sink.ended()),
            ended: a.is_some_and(|a| a.sink.ended()),
            seeked: false,
            position: a.map_or(0, |a| (a.base + a.sink.position()).min(a.track.duration)),
            volume: self.volume,
            muted: self.muted,
        }
    }
}

pub async fn release(sender: &Sender<Command>) -> anyhow::Result<()> {
    let (tx, rx) = mpsc::channel();
    sender
        .send(Command::Release(tx))
        .map_err(|_| anyhow::anyhow!("音频线程已关闭"))?;
    tauri::async_runtime::spawn_blocking(move || rx.recv()).await??;
    Ok(())
}

pub fn start(app: AppHandle) -> std::io::Result<Sender<Command>> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("aura-audio".into())
        .spawn(move || run(app, rx))?;
    Ok(tx)
}

fn run(app: AppHandle, rx: Receiver<Command>) {
    #[cfg(windows)]
    let _com = output::Apartment::enter().inspect_err(|e| eprintln!("COM: {e}"));
    #[cfg(windows)]
    let mut last_update = std::time::Instant::now();
    let mut engine = Engine {
        volume: 0.8,
        ..Default::default()
    };
    #[cfg(windows)]
    let mut media = windows::attach(&app);
    #[cfg(windows)]
    let mut displayed = None::<String>;
    loop {
        let timeout = if engine.active.as_ref().is_some_and(|a| !a.sink.paused()) {
            Duration::from_millis(50)
        } else {
            Duration::from_secs(3600)
        };
        #[cfg(windows)]
        let direct = matches!(&engine.active,Some(Active{sink:Route::Direct(p),..}) if !p.paused);
        #[cfg(windows)]
        let timeout = if direct { Duration::ZERO } else { timeout };
        let mut seeked = false;
        let changed = match rx.recv_timeout(timeout) {
            Ok(command) => {
                seeked = matches!(command, Command::Seek(_) | Command::PlayTrack { .. });
                #[cfg(windows)]
                if matches!(&command, Command::Refresh(t) if displayed.as_ref()==Some(&t.path)) {
                    displayed = None;
                }
                if let Err(e) = engine.apply(&app, command) {
                    report(app.emit("failure", format!("{e:#}")));
                }
                true
            }
            Err(RecvTimeoutError::Timeout) => {
                #[cfg(windows)]
                if direct {
                    let level = engine.level();
                    if let Some(Active {
                        sink: Route::Direct(p),
                        track,
                        base,
                        ..
                    }) = &mut engine.active
                    {
                        if let Err(e) = p.tick(level) {
                            let at = *base + p.position();
                            let track = track.clone();
                            engine.active = None;
                            if let Err(error) =
                                engine.reopen(&app, track, at, false, format!("输出中断 · {e:#}"))
                            {
                                report(app.emit("failure", format!("{error:#}")));
                            }
                        } else if !p.ended && last_update.elapsed() < Duration::from_millis(50) {
                            continue;
                        }
                    }
                }
                false
            }
            Err(RecvTimeoutError::Disconnected) => break,
        };
        #[cfg(windows)]
        {
            engine.publish(&app);
            last_update = std::time::Instant::now();
        }
        let mut state = engine.state();
        state.seeked = seeked;
        let finished = state.ended;
        if finished {
            if let Ok(message) = engine.active.as_ref().unwrap().errors.try_recv() {
                report(app.emit("failure", message));
                state.ended = false;
                state.path = None;
            }
        }
        #[cfg(windows)]
        if changed || finished {
            if let Some(controls) = media.as_mut() {
                let metadata = if displayed.as_deref() != state.path {
                    displayed = state.path.map(str::to_owned);
                    engine.active.as_ref().map(|a| &a.track)
                } else {
                    None
                };
                windows::update(controls, &state, metadata);
            }
        }
        report(app.emit("playback", state));
        if finished {
            engine.active = None;
            #[cfg(windows)]
            engine.publish(&app);
        }
    }
}

#[cfg(windows)]
mod windows {
    use super::*;
    use souvlaki::{
        MediaControlEvent as Event, MediaControls, MediaMetadata, MediaPlayback, MediaPosition,
        PlatformConfig,
    };
    use tauri::Manager;

    pub(super) fn attach(app: &AppHandle) -> Option<MediaControls> {
        let win = app.get_webview_window("main")?;
        let hwnd = win
            .hwnd()
            .inspect_err(|e| eprintln!("SMTC HWND: {e}"))
            .ok()?;
        let mut controls = MediaControls::new(PlatformConfig {
            dbus_name: "roaymusic",
            display_name: "RoayMusic",
            hwnd: Some(hwnd.0 as _),
        })
        .inspect_err(|e| eprintln!("SMTC: {e:?}"))
        .ok()?;
        let app = app.clone();
        controls
            .attach(move |event| {
                let action = match event {
                    Event::Play => "resume",
                    Event::Pause => "pause",
                    Event::Toggle => "toggle",
                    Event::Previous => "prev",
                    Event::Next => "next",
                    Event::Stop => "stop",
                    Event::SetPosition(pos) => {
                        report(app.emit("seek", pos.0.as_millis() as u64));
                        return;
                    }
                    _ => return,
                };
                report(app.emit("transport", action));
            })
            .inspect_err(|e| eprintln!("SMTC attach: {e:?}"))
            .ok()?;
        Some(controls)
    }

    pub(super) fn update(
        controls: &mut MediaControls,
        state: &Playback<'_>,
        track: Option<&Track>,
    ) {
        if let Some(t) = track {
            let cover = t
                .cover
                .as_ref()
                .and_then(|p| tauri::Url::from_file_path(p).ok());
            if let Err(e) = controls.set_metadata(MediaMetadata {
                title: Some(&t.title),
                artist: Some(&t.artist),
                album: Some(&t.album),
                cover_url: cover.as_ref().map(|url| url.as_str()),
                duration: Some(Duration::from_millis(t.duration)),
            }) {
                eprintln!("SMTC metadata: {e:?}");
            }
        }
        let progress = Some(MediaPosition(Duration::from_millis(state.position)));
        let playback = if state.ended || state.path.is_none() {
            MediaPlayback::Stopped
        } else if state.playing {
            MediaPlayback::Playing { progress }
        } else {
            MediaPlayback::Paused { progress }
        };
        if let Err(e) = controls.set_playback(playback) {
            eprintln!("SMTC status: {e:?}");
        }
    }
}
