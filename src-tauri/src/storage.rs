use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fs,
    io::{BufWriter, ErrorKind, Write},
    path::{Path, PathBuf},
    sync::{mpsc, Mutex},
    time::Duration,
};
use tauri::{AppHandle, Manager, PhysicalPosition, PhysicalSize, Window};

pub struct Paths {
    pub data: PathBuf,
    pub covers: PathBuf,
    pub analysis: PathBuf,
}

impl Paths {
    fn new(data: PathBuf, cache: PathBuf) -> Self {
        Self {
            data,
            covers: cache.join("covers"),
            analysis: cache.join("analysis"),
        }
    }

    pub fn resolve(app: &AppHandle, portable: Option<Self>) -> anyhow::Result<Self> {
        if let Some(paths) = portable {
            return Ok(paths);
        }
        let paths = Self::new(app.path().app_data_dir()?, app.path().app_cache_dir()?);
        for dir in [&paths.data, &paths.covers, &paths.analysis] {
            fs::create_dir_all(dir)?;
        }
        Ok(paths)
    }

    pub fn webview_dir(&self) -> PathBuf {
        self.data.join("webview")
    }
}

pub fn portable_paths(exe: &Path) -> std::io::Result<Option<Paths>> {
    // Directory attributes alone don't reflect Windows ACLs.
    resolve_portable(exe, |dir| {
        fs::create_dir_all(dir)?;
        tempfile::NamedTempFile::new_in(dir)?.close()
    })
}

fn resolve_portable(
    exe: &Path,
    probe: impl Fn(&Path) -> std::io::Result<()>,
) -> std::io::Result<Option<Paths>> {
    let parent = exe.parent().ok_or(ErrorKind::InvalidInput)?;
    let data = parent.join("data");
    let paths = Paths::new(data.clone(), data.join("cache"));
    for dir in [
        parent,
        &data,
        &paths.covers,
        &paths.analysis,
        &paths.webview_dir(),
    ] {
        match probe(dir) {
            Ok(()) => (),
            Err(e)
                if matches!(
                    e.kind(),
                    ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem
                ) =>
            {
                return Ok(None)
            }
            Err(e) => return Err(e),
        }
    }
    Ok(Some(paths))
}

fn file(app: &AppHandle, library: bool) -> PathBuf {
    app.state::<Paths>().data.join(if library {
        "library.json"
    } else {
        "session.json"
    })
}

fn remap_covers(value: &mut Value, covers: &Path) {
    let Some(Value::Array(tracks)) = value.get_mut("tracks") else {
        return;
    };
    for track in tracks {
        let Some(Value::String(cover)) = track.get_mut("cover") else {
            continue;
        };
        let old = Path::new(cover);
        if old.parent() == Some(covers) || old.extension().is_none_or(|ext| ext != "jpg") {
            continue;
        }
        if let Some(filename) = old.file_name() {
            let local = covers.join(filename);
            if local.is_file() {
                *cover = local.to_string_lossy().into_owned();
            }
        }
    }
}

#[tauri::command]
pub async fn load(app: AppHandle, library: bool) -> Result<Option<Value>, String> {
    let path = file(&app, library);
    match fs::read(&path) {
        Ok(data) => {
            let mut value =
                serde_json::from_slice(&data).map_err(|e| format!("{}: {e}", path.display()))?;
            if library {
                remap_covers(&mut value, &app.state::<Paths>().covers);
            }
            Ok(Some(value))
        }
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

#[tauri::command]
pub async fn save(app: AppHandle, library: bool, data: Value) -> Result<(), String> {
    let path = file(&app, library);
    tauri::async_runtime::spawn_blocking(move || write(&path, &data))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

fn write(path: &Path, data: &impl Serialize) -> anyhow::Result<()> {
    let tmp = path.with_extension("tmp");
    let mut out = BufWriter::new(fs::File::create(&tmp)?);
    serde_json::to_writer(&mut out, &data)?;
    out.flush()?;
    out.get_ref().sync_all()?;
    drop(out);
    fs::rename(tmp, path)?;
    Ok(())
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
struct Geometry {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    maximized: bool,
}

struct WorkArea {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    scale: f64,
}

impl From<&tauri::Monitor> for WorkArea {
    fn from(m: &tauri::Monitor) -> Self {
        let area = m.work_area();
        Self {
            x: area.position.x,
            y: area.position.y,
            width: area.size.width,
            height: area.size.height,
            scale: m.scale_factor(),
        }
    }
}

impl Geometry {
    fn fit(mut self, monitors: &[WorkArea], primary: &WorkArea) -> Self {
        let cx = i64::from(self.x) + i64::from(self.width / 2);
        let cy = i64::from(self.y) + i64::from(self.height / 2);
        let target = monitors.iter().find(|m| {
            let x = cx - i64::from(m.x);
            let y = cy - i64::from(m.y);
            (0..i64::from(m.width)).contains(&x) && (0..i64::from(m.height)).contains(&y)
        });
        let area = target.unwrap_or(primary);
        let fit_axis = |pos: i32, size: u32, start: i32, available: u32, min: f64| {
            let size = size.min(available).max((min * area.scale).ceil() as u32);
            let room = available.saturating_sub(size) as i32;
            let offset = if target.is_some() {
                pos.saturating_sub(start).clamp(0, room)
            } else {
                room / 2
            };
            (start.saturating_add(offset), size)
        };
        (self.x, self.width) = fit_axis(self.x, self.width, area.x, area.width, 480.);
        (self.y, self.height) = fit_axis(self.y, self.height, area.y, area.height, 560.);
        self
    }
}

type Receipt = mpsc::Sender<Result<(), String>>;
struct WindowState {
    bounds: Mutex<Geometry>,
    writer: mpsc::Sender<(Geometry, Option<Receipt>)>,
}

pub fn restore_window(win: &Window) -> anyhow::Result<()> {
    let path = win.state::<Paths>().data.join("window.json");
    let p = win.outer_position()?;
    let s = win.inner_size()?;
    let mut bounds = Geometry {
        x: p.x,
        y: p.y,
        width: s.width,
        height: s.height,
        maximized: false,
    };
    match fs::read(&path) {
        Ok(bytes) => match serde_json::from_slice(&bytes) {
            Ok(saved) => bounds = saved,
            Err(e) => eprintln!("{}: {e}", path.display()),
        },
        Err(e) if e.kind() == ErrorKind::NotFound => (),
        Err(e) => eprintln!("{}: {e}", path.display()),
    }
    let areas: Vec<_> = win
        .available_monitors()?
        .iter()
        .map(WorkArea::from)
        .collect();
    let primary = win.primary_monitor()?.as_ref().map(WorkArea::from);
    if let Some(main) = primary.as_ref().or(areas.first()) {
        bounds = bounds.fit(&areas, main);
        win.set_position(PhysicalPosition::new(bounds.x, bounds.y))?;
        win.set_size(PhysicalSize::new(bounds.width, bounds.height))?;
    }
    let (writer, rx) = mpsc::channel::<(Geometry, Option<Receipt>)>();
    // One writer serializes delayed updates with close/quit barriers.
    std::thread::Builder::new()
        .name("aura-window".into())
        .spawn(move || {
            while let Ok((mut latest, mut receipt)) = rx.recv() {
                while receipt.is_none() {
                    match rx.recv_timeout(Duration::from_millis(250)) {
                        Ok(next) => (latest, receipt) = next,
                        Err(_) => break,
                    }
                }
                let result = write(&path, &latest).map_err(|e| e.to_string());
                if let Some(tx) = receipt {
                    if tx.send(result).is_err() {
                        eprintln!("Window save receiver disconnected");
                    }
                } else if let Err(e) = result {
                    eprintln!("{}: {e}", path.display());
                }
            }
        })?;
    win.manage(WindowState {
        bounds: Mutex::new(bounds),
        writer,
    });
    Ok(())
}

pub fn start_maximized(win: &Window) -> bool {
    win.state::<WindowState>().bounds.lock().unwrap().maximized
}

pub fn save_window(win: &Window, flush: bool) -> anyhow::Result<()> {
    let state = win.state::<WindowState>();
    let normal = !win.is_minimized()? && !win.is_fullscreen()?;
    let maximized = normal && win.is_maximized()?;
    let current = if normal && !maximized {
        Some((win.outer_position()?, win.inner_size()?))
    } else {
        None
    };
    let mut bounds = state.bounds.lock().unwrap();
    if let Some((p, s)) = current {
        if s.width > 0 && s.height > 0 {
            *bounds = Geometry {
                x: p.x,
                y: p.y,
                width: s.width,
                height: s.height,
                maximized: false,
            };
        }
    } else if maximized {
        bounds.maximized = true;
    }
    if flush {
        let (tx, rx) = mpsc::channel();
        state.writer.send((*bounds, Some(tx)))?;
        rx.recv()?.map_err(anyhow::Error::msg)?;
    } else {
        state.writer.send((*bounds, None))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn portable_layout_is_relative_to_executable() -> std::io::Result<()> {
        let temp = tempfile::tempdir()?;
        let exe = temp.path().join("roay-music.exe");
        let data = temp.path().join("data");
        for _ in 0..2 {
            let paths = portable_paths(&exe)?.unwrap();
            assert_eq!(paths.data, data);
            assert_eq!(paths.covers, data.join("cache/covers"));
            assert_eq!(paths.analysis, data.join("cache/analysis"));
            assert_eq!(paths.webview_dir(), data.join("webview"));
            for dir in [paths.webview_dir(), paths.covers, paths.analysis] {
                assert_eq!(fs::read_dir(dir)?.count(), 0);
            }
        }
        Ok(())
    }

    #[test]
    fn only_access_and_read_only_errors_select_fallback() {
        let exe = Path::new("app/roay-music.exe");
        for kind in [ErrorKind::PermissionDenied, ErrorKind::ReadOnlyFilesystem] {
            assert!(resolve_portable(exe, |_| Err(kind.into()))
                .unwrap()
                .is_none());
        }
        assert!(matches!(
            resolve_portable(exe, |_| Err(ErrorKind::AlreadyExists.into())),
            Err(e) if e.kind() == ErrorKind::AlreadyExists
        ));
    }

    #[test]
    fn migrated_covers_prefer_local_files_and_preserve_cache_misses() -> std::io::Result<()> {
        let temp = tempfile::tempdir()?;
        let covers = temp.path().join("covers");
        fs::create_dir(&covers)?;
        let name = format!("{}.jpg", "ab".repeat(32));
        let local = covers.join(&name);
        let old = temp.path().join(&name);
        fs::write(&local, [])?;
        fs::write(&old, [])?;
        let mut library = json!({"tracks": [
            {"cover": old}, {"cover": temp.path().join("gone").join(&name)},
            {"cover": local}, {"cover": "old/missing.jpg"}, {"cover": null}, {}
        ]});
        let mut expected = library.clone();
        expected["tracks"][0]["cover"] = json!(local);
        expected["tracks"][1]["cover"] = json!(local);
        remap_covers(&mut library, &covers);
        assert_eq!(library, expected);
        Ok(())
    }

    const PRIMARY: WorkArea = WorkArea {
        x: 0,
        y: 0,
        width: 1920,
        height: 1040,
        scale: 1.,
    };
    const SAVED: Geometry = Geometry {
        x: -1200,
        y: 50,
        width: 900,
        height: 700,
        maximized: true,
    };

    #[test]
    fn disconnected_monitor_recenters_normal_bounds() {
        let left = WorkArea {
            x: -1920,
            ..PRIMARY
        };
        assert_eq!(SAVED.fit(&[left, PRIMARY], &PRIMARY), SAVED);
        assert_eq!(
            SAVED.fit(&[PRIMARY], &PRIMARY),
            Geometry {
                x: 510,
                y: 170,
                ..SAVED
            }
        );
    }

    #[test]
    fn clamps_to_scaled_minimum_and_work_area() {
        let screen = WorkArea {
            scale: 1.5,
            ..PRIMARY
        };
        let small = Geometry {
            x: 1800,
            y: 900,
            width: 60,
            height: 40,
            ..SAVED
        };
        assert_eq!(
            small.fit(std::slice::from_ref(&screen), &screen),
            Geometry {
                x: 1200,
                y: 200,
                width: 720,
                height: 840,
                ..SAVED
            }
        );
        let huge = Geometry {
            x: i32::MAX,
            y: i32::MIN,
            width: u32::MAX,
            height: u32::MAX,
            ..SAVED
        };
        assert_eq!(
            huge.fit(&[PRIMARY], &PRIMARY),
            Geometry {
                x: 0,
                y: 0,
                width: 1920,
                height: 1040,
                ..SAVED
            }
        );
    }
}
