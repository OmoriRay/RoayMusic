use crate::{report, visibility};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    sync::{mpsc, Mutex},
    thread,
};
use tauri::{AppHandle, Emitter, State};
use windows::Win32::{
    Foundation::{LPARAM, WPARAM},
    System::Threading::GetCurrentThreadId,
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

const ACTIONS: [&str; 7] = ["toggle", "prev", "next", "volUp", "volDown", "mute", "show"];
const MEDIA: [(&str, &str, VIRTUAL_KEY); 4] = [
    ("toggle", "MediaPlayPause", VK_MEDIA_PLAY_PAUSE),
    ("prev", "MediaTrackPrevious", VK_MEDIA_PREV_TRACK),
    ("next", "MediaTrackNext", VK_MEDIA_NEXT_TRACK),
    ("stop", "MediaStop", VK_MEDIA_STOP),
];
const VOLUME: [(&str, &str, VIRTUAL_KEY); 3] = [
    ("mute", "VolumeMute", VK_VOLUME_MUTE),
    ("volDown", "VolumeDown", VK_VOLUME_DOWN),
    ("volUp", "VolumeUp", VK_VOLUME_UP),
];
fn parse(combo: &str) -> Option<(HOT_KEY_MODIFIERS, u32)> {
    let mut parts = combo.split('+');
    let key = parts.next_back()?;
    let mut flags = MOD_NOREPEAT;
    for m in parts {
        let flag = match m {
            "Ctrl" => MOD_CONTROL,
            "Shift" => MOD_SHIFT,
            "Alt" => MOD_ALT,
            "Win" => MOD_WIN,
            _ => return None,
        };
        if flags.contains(flag) {
            return None;
        }
        flags |= flag;
    }
    let vk = if let Some((_, _, vk)) = MEDIA.iter().chain(&VOLUME).find(|x| x.1 == key) {
        vk.0 as u32
    } else {
        if flags == MOD_NOREPEAT {
            return None;
        }
        match key {
            "Space" => 32,
            "Left" => 37,
            "Up" => 38,
            "Right" => 39,
            "Down" => 40,
            k if k.len() == 1
                && (k.as_bytes()[0].is_ascii_uppercase() || k.as_bytes()[0].is_ascii_digit()) =>
            {
                k.as_bytes()[0] as u32
            }
            k if k.starts_with('F') => {
                k[1..]
                    .parse::<u32>()
                    .ok()
                    .filter(|n| (1..=24).contains(n))?
                    + 111
            }
            k => k
                .strip_prefix("VK")?
                .parse::<u32>()
                .ok()
                .filter(|n| (8..=254).contains(n))?,
        }
    };
    Some((flags, vk))
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Config {
    global_hotkeys: bool,
    hotkeys: BTreeMap<String, String>,
    recording: bool,
}
#[derive(serde::Serialize)]
pub struct Registration {
    ok: bool,
    message: String,
}
type Status = BTreeMap<String, Registration>;
type Request = (Config, mpsc::Sender<Status>);
pub struct Service {
    id: u32,
    tx: mpsc::Sender<Request>,
    worker: Mutex<Option<thread::JoinHandle<()>>>,
}
const UPDATE: u32 = WM_APP + 1;

#[tauri::command]
pub fn configure_hotkeys(service: State<'_, Service>, config: Config) -> Result<Status, String> {
    let (tx, rx) = mpsc::channel();
    service.tx.send((config, tx)).map_err(|e| e.to_string())?;
    unsafe { PostThreadMessageW(service.id, UPDATE, WPARAM(0), LPARAM(0)) }
        .map_err(|e| e.to_string())?;
    rx.recv().map_err(|e| e.to_string())
}
struct Keys {
    bindings: Vec<(&'static str, String)>,
    recording: bool,
}
impl Keys {
    fn clear(&mut self) {
        for (id, _) in self.bindings.drain(..).enumerate() {
            if let Err(e) = unsafe { UnregisterHotKey(None, id as i32) } {
                eprintln!("UnregisterHotKey: {e}")
            }
        }
    }
    fn apply(&mut self, c: Config) -> Status {
        self.clear();
        self.recording = c.recording;
        let mut status = Status::new();
        if !c.global_hotkeys && !c.recording {
            return status;
        }
        let mut bind = |action: &'static str, key: &str, group: &str| {
            let Some((flags, vk)) = parse(key) else {
                status.insert(
                    group.into(),
                    Registration {
                        ok: false,
                        message: "无效组合键".into(),
                    },
                );
                return;
            };
            let error = if self
                .bindings
                .iter()
                .any(|(_, k)| parse(k) == Some((flags, vk)))
            {
                Some("已分配给其他操作".to_string())
            } else {
                match unsafe { RegisterHotKey(None, self.bindings.len() as i32, flags, vk) } {
                    Ok(()) => {
                        self.bindings.push((action, key.into()));
                        None
                    }
                    Err(e) => Some(e.to_string()),
                }
            };
            let result = status.entry(group.into()).or_insert_with(|| Registration {
                ok: true,
                message: String::new(),
            });
            if let Some(e) = error {
                result.ok = false;
                let message = &mut result.message;
                if !message.is_empty() {
                    message.push_str(" · ")
                }
                message.push_str(&format!("{key} · {e}"))
            }
        };
        for action in ACTIONS {
            if let Some(key) = c.hotkeys.get(action).filter(|s| !s.is_empty()) {
                bind(action, key, action)
            }
        }
        // Leave unbound system volume keys alone outside recording.
        for (action, key, _) in MEDIA
            .into_iter()
            .chain(VOLUME.into_iter().filter(|_| c.recording))
        {
            if !c.hotkeys.values().any(|k| k == key) {
                bind(action, key, "media")
            }
        }
        status
    }
}
impl Service {
    pub fn start(app: AppHandle) -> anyhow::Result<Self> {
        let (tx, rx) = mpsc::channel::<Request>();
        let (ready, id) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("aura-hotkeys".into())
            .spawn(move || unsafe {
                let mut msg = MSG::default();
                let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
                if ready.send(GetCurrentThreadId()).is_err() {
                    return;
                }
                let mut keys = Keys {
                    bindings: vec![],
                    recording: false,
                };
                loop {
                    match GetMessageW(&mut msg, None, 0, 0).0 {
                        -1 => {
                            eprintln!("GetMessage: {}", windows::core::Error::from_thread());
                            break;
                        }
                        0 => break,
                        _ => match msg.message {
                            UPDATE => {
                                if let Ok((c, reply)) = rx.try_recv() {
                                    let _ = reply.send(keys.apply(c));
                                }
                            }
                            WM_HOTKEY => {
                                if let Some((action, key)) = keys.bindings.get(msg.wParam.0) {
                                    if keys.recording {
                                        report(app.emit("recorded-key", key))
                                    } else if *action == "show" {
                                        let handle = app.clone();
                                        report(app.run_on_main_thread(move || {
                                            report(visibility(&handle, true))
                                        }))
                                    } else {
                                        report(app.emit("transport", action))
                                    }
                                }
                            }
                            _ => {}
                        },
                    }
                }
                keys.clear();
            })?;
        Ok(Self {
            id: id.recv()?,
            tx,
            worker: Mutex::new(Some(worker)),
        })
    }
    pub fn shutdown(&self) {
        if let Some(worker) = self.worker.lock().unwrap().take() {
            if let Err(e) = unsafe { PostThreadMessageW(self.id, WM_QUIT, WPARAM(0), LPARAM(0)) } {
                eprintln!("hotkeys: {e}");
                return;
            }
            if worker.join().is_err() {
                eprintln!("hotkey thread failed")
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn combinations() {
        assert_eq!(
            parse("Ctrl+Alt+Left"),
            Some((MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, 37))
        );
        assert_eq!(parse("Shift+Win+F12").unwrap().1, 123);
        assert_eq!(parse("MediaPlayPause"), Some((MOD_NOREPEAT, 179)));
        assert_eq!(parse("VolumeUp"), Some((MOD_NOREPEAT, 175)));
        for key in ["", "Space", "Ctrl+Ctrl+A", "Ctrl+F25", "Invalid+A"] {
            assert!(parse(key).is_none())
        }
    }
}
