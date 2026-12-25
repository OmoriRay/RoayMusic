use crate::{
    analysis::{self, Report},
    aucdtect::{self, Outcome},
    details::blocking,
    library,
};
use anyhow::{ensure, Context, Result};
use image::{codecs::png::PngEncoder, ImageEncoder};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::UNIX_EPOCH,
};
use tauri::{async_runtime::Mutex, ipc::JavaScriptChannelId, AppHandle, Manager, Webview};
use tauri_plugin_dialog::DialogExt;

static WORKER: Mutex<()> = Mutex::const_new(());
static GENERATION: AtomicU64 = AtomicU64::new(0);

fn root(app: &AppHandle) -> PathBuf {
    app.state::<crate::storage::Paths>().analysis.clone()
}

fn key(path: &Path) -> Result<String> {
    let path = path.canonicalize()?;
    let meta = path.metadata()?;
    ensure!(
        meta.is_file() && library::is_audio(&path),
        "请选择本地音频文件"
    );
    let mut hash = Sha256::new();
    hash.update(b"aura-analysis-v1\0");
    hash.update(path.as_os_str().as_encoded_bytes());
    hash.update(meta.len().to_le_bytes());
    hash.update(
        meta.modified()?
            .duration_since(UNIX_EPOCH)?
            .as_nanos()
            .to_le_bytes(),
    );
    Ok(format!("{:x}", hash.finalize()))
}

fn atomic(dest: &Path, write: impl FnOnce(&mut fs::File) -> Result<()>) -> Result<()> {
    let mut tmp = tempfile::NamedTempFile::new_in(dest.parent().context("无效缓存目录")?)?;
    write(tmp.as_file_mut())?;
    tmp.as_file().sync_all()?;
    tmp.persist(dest)?;
    Ok(())
}

fn load<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    match serde_json::from_slice(&bytes) {
        Ok(value) => Ok(Some(value)),
        Err(e) => {
            eprintln!("分析缓存损坏，重新生成 · {} · {e}", path.display());
            Ok(None)
        }
    }
}

fn save(path: &Path, data: &impl Serialize) -> Result<()> {
    atomic(path, |out| Ok(serde_json::to_writer(out, data)?))
}

#[derive(Serialize)]
struct BuiltIn {
    png: PathBuf,
    report: Report,
}

fn built_in(
    dir: &Path,
    path: &Path,
    force: bool,
    check: &dyn Fn() -> Result<()>,
) -> Result<BuiltIn> {
    let png = dir.join("spectrum.png");
    let json = dir.join("result.json");
    if !force && png.try_exists()? {
        match image::image_dimensions(&png) {
            Ok((2560, 1280)) => {
                if let Some(report) = load(&json)? {
                    return Ok(BuiltIn { png, report });
                }
            }
            Err(image::ImageError::IoError(e)) if e.kind() != io::ErrorKind::UnexpectedEof => {
                return Err(e.into())
            }
            invalid => eprintln!("无效的频谱缓存，重新生成 · {} · {invalid:?}", png.display()),
        }
    }
    let (report, img) = analysis::analyze(path, check)?;
    check()?;
    fs::create_dir_all(dir)?;
    atomic(&png, |out| {
        PngEncoder::new(out).write_image(
            img.as_raw(),
            img.width(),
            img.height(),
            image::ExtendedColorType::Rgb8,
        )?;
        check()
    })?;
    save(&json, &report)?;
    Ok(BuiltIn { png, report })
}

#[derive(Serialize, Deserialize)]
struct External {
    sha256: String,
    outcome: Outcome,
}

fn external(
    dir: &Path,
    exe: &Path,
    force: bool,
    run: impl FnOnce() -> Result<Outcome>,
) -> Result<Outcome> {
    let mut hash = Sha256::new();
    io::copy(&mut fs::File::open(exe)?, &mut hash)?;
    let sha256 = format!("{:x}", hash.finalize());
    let json = dir.join("aucdtect.json");
    if !force {
        if let Some(cached) = load::<External>(&json)?.filter(|cache| cache.sha256 == sha256) {
            return Ok(cached.outcome);
        }
    }
    let data = External {
        sha256,
        outcome: run()?,
    };
    save(&json, &data)?;
    Ok(data.outcome)
}

#[derive(Serialize)]
pub struct Analysis {
    #[serde(flatten)]
    built_in: BuiltIn,
    aucdtect: Outcome,
}

#[tauri::command]
pub fn cancel_analysis() {
    GENERATION.fetch_add(1, Ordering::SeqCst);
}

pub async fn shutdown() {
    cancel_analysis();
    // Let the current job reap its child process and close temporary files before app.exit().
    let _worker = WORKER.lock().await;
}

#[tauri::command]
pub async fn analyze_track(
    webview: Webview,
    path: String,
    force: bool,
    tools_dir: Option<String>,
    run_aucdtect: bool,
    on_ready: Option<JavaScriptChannelId>,
) -> Result<Analysis, String> {
    let generation = GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    let _worker = WORKER.lock().await;
    blocking(move || {
        let check = || {
            ensure!(
                GENERATION.load(Ordering::SeqCst) == generation,
                "分析已取消"
            );
            Ok(())
        };
        check()?;
        let app = webview.app_handle().clone();
        let path = Path::new(&path);
        let dir = root(&app).join(key(path)?);
        let built_in = built_in(&dir, path, force, &check)?;
        check()?;
        let detect = || -> Result<Outcome> {
            let report = &built_in.report;
            if let Some(skipped) = aucdtect::skip(report) {
                return Ok(skipped);
            }
            if !run_aucdtect {
                return Ok(Outcome::message("已在设置中关闭自动检测"));
            }
            if let Some(id) = on_ready {
                id.channel_on(webview).send(&built_in)?;
            }
            let tool = aucdtect::inspect(&app, tools_dir)?;
            if !tool.installed {
                return Ok(Outcome::message(
                    "未安装 · 在设置的「频谱与外部工具」中打开目录，放入 auCDtect.exe 即可。",
                ));
            }
            external(&dir, &tool.exe, force, || {
                aucdtect::run(&tool.exe, &dir, path, report, &check)
            })
        };
        let aucdtect =
            detect().unwrap_or_else(|e| Outcome::message(format!("外部检测失败 · {e:#}")));
        check()?;
        ensure!(dir.ends_with(key(path)?), "文件已更改，请重新分析");
        Ok(Analysis { built_in, aucdtect })
    })
    .await
}

#[tauri::command]
pub async fn save_spectrogram(
    app: AppHandle,
    src_png_path: String,
    default_dir: Option<String>,
) -> Result<Option<String>, String> {
    blocking(move || {
        let src = Path::new(&src_png_path).canonicalize()?;
        ensure!(
            src.file_name().is_some_and(|name| name == "spectrum.png")
                && src.starts_with(root(&app).canonicalize()?),
            "无效的频谱缓存路径"
        );
        let mut dialog = app
            .dialog()
            .file()
            .set_title("保存频谱图")
            .add_filter("PNG", &["png"])
            .set_file_name("spectrum.png");
        if let Some(dir) = default_dir.as_deref().map(Path::new).filter(|d| d.is_dir()) {
            dialog = dialog.set_directory(dir);
        }
        let Some(dest) = dialog.blocking_save_file() else {
            return Ok(None);
        };
        let dest = dest.into_path()?;
        ensure!(
            dest.extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("png")),
            "请使用 PNG 文件扩展名"
        );
        let parent = dest.parent().context("无效的保存路径")?.to_path_buf();
        atomic(&dest, |out| {
            io::copy(&mut fs::File::open(src)?, out)?;
            Ok(())
        })?;
        Ok(Some(parent.to_string_lossy().into_owned()))
    })
    .await
}

#[derive(Default, Serialize)]
pub struct Stats {
    bytes: u64,
    files: usize,
}

fn stats(root: &Path) -> Result<Stats> {
    let mut stats = Stats::default();
    if root.try_exists()? {
        for entry in walkdir::WalkDir::new(root) {
            let entry = entry?;
            if entry.file_type().is_file() {
                stats.files += 1;
                stats.bytes += entry.metadata()?.len();
            }
        }
    }
    Ok(stats)
}

fn clear(root: &Path) -> Result<()> {
    if root.try_exists()? {
        fs::remove_dir_all(root)?
    }
    Ok(())
}

#[tauri::command]
pub async fn analysis_cache_stats(app: AppHandle) -> Result<Stats, String> {
    let _worker = WORKER.lock().await;
    blocking(move || stats(&root(&app))).await
}

#[tauri::command]
pub async fn clear_analysis_cache(app: AppHandle) -> Result<(), String> {
    cancel_analysis();
    let _worker = WORKER.lock().await;
    blocking(move || clear(&root(&app))).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn source(path: &Path) -> Result<()> {
        let mut bytes = b"RIFF".to_vec();
        bytes.extend((36 + 4096 * 6u32).to_le_bytes());
        bytes.extend(b"WAVEfmt \x10\0\0\0\x01\0\x02\0");
        bytes.extend(96000u32.to_le_bytes());
        bytes.extend((96000 * 6u32).to_le_bytes());
        bytes.extend(b"\x06\0\x18\0data");
        bytes.extend((4096 * 6u32).to_le_bytes());
        for i in 0..4096 {
            let v = ((std::f32::consts::TAU * i as f32 / 64.).sin() * 32767.).round() as i32 * 256;
            bytes.extend(&v.to_le_bytes()[..3]);
            bytes.extend(&(-v).to_le_bytes()[..3]);
        }
        fs::write(path, bytes)?;
        Ok(())
    }

    #[test]
    fn spectrum_png_raw_wav_cache_hit_and_tool_update() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("analysis");
        let path = temp.path().join("反相.wav");
        source(&path)?;
        let dir = root.join(key(&path)?);
        let mut built = built_in(&dir, &path, false, &|| Ok(()))?;
        let image = image::open(&built.png)?.into_rgb8();
        assert_eq!(image.dimensions(), (2560, 1280));
        assert!((1000..1206).any(|y| image.get_pixel(1000, y)[0] > 240));
        let report = serde_json::to_value(&built.report)?;
        assert_eq!(report["bits"], 24);
        assert_eq!(report["effectiveBits"], 16);
        assert_eq!(report["lossless"], true);
        assert!(aucdtect::skip(&built.report).is_none());
        assert_eq!(stats(&root)?.files, 2);
        let missing = dir.join("absent.exe");
        assert!(aucdtect::run(&missing, &dir, &path, &built.report, &|| Ok(())).is_err());
        built.report.channels = 1;
        assert!(aucdtect::skip(&built.report)
            .unwrap()
            .status
            .contains("立体声"));
        built.report.channels = 2;
        built.report.rate = 32000;
        assert!(aucdtect::skip(&built.report)
            .unwrap()
            .status
            .contains("采样率"));
        built.report.rate = 44100;
        built.report.bits = Some(16);
        assert!(aucdtect::skip(&built.report).is_none());
        built.report.lossless = false;
        assert_eq!(
            aucdtect::skip(&built.report).unwrap().status,
            "有损格式，无需 auCDtect 检测"
        );
        assert_eq!(stats(&root)?.files, 2);
        let exe = temp.path().join("auCDtect.exe");
        fs::write(&exe, b"v1")?;
        external(&dir, &exe, false, || Ok(Outcome::message("one")))?;
        assert_eq!(
            external(&dir, &exe, false, || panic!("cache miss"))?.status,
            "one"
        );
        fs::write(&exe, b"v2")?;
        assert_eq!(
            external(&dir, &exe, false, || Ok(Outcome::message("two")))?.status,
            "two"
        );
        assert_eq!(
            built_in(&dir, &path, false, &|| panic!("regenerated"))?.png,
            built.png
        );
        assert_eq!(stats(&root)?.files, 3);
        assert!(stats(&root)?.bytes > 0);
        clear(&root)?;
        assert_eq!(stats(&root)?.files, 0);
        assert!(path.exists() && exe.exists());
        Ok(())
    }

    #[test]
    fn cache_key_tracks_path_size_and_subsecond_mtime() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let a = temp.path().join("a.wav");
        let b = temp.path().join("b.wav");
        fs::write(&a, b"x")?;
        fs::write(&b, b"x")?;
        let time = UNIX_EPOCH + Duration::from_secs(1700000000);
        let file = fs::File::options().write(true).open(&a)?;
        file.set_modified(time)?;
        fs::File::options()
            .write(true)
            .open(&b)?
            .set_modified(time)?;
        let first = key(&a)?;
        assert_eq!(first, key(&temp.path().join("./a.wav"))?);
        assert_ne!(first, key(&b)?);
        file.set_modified(time + Duration::from_millis(1))?;
        assert_ne!(first, key(&a)?);
        file.set_len(2)?;
        file.set_modified(time)?;
        assert_ne!(first, key(&a)?);
        Ok(())
    }
}
