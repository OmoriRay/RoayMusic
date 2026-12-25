use crate::cover::{self, Cover};
use anyhow::Result;
use lofty::{
    file::{AudioFile, TaggedFileExt},
    id3::v2::{Frame, Id3v2Tag},
    tag::{Accessor, TagType},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};
use tauri::{AppHandle, Emitter, Manager};
use walkdir::WalkDir;

#[derive(Clone, Deserialize, Serialize)]
pub struct Track {
    pub path: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    modified: Option<u64>,
    number: u32,
    format: String,
    bitrate: u32,
    pub cover: Option<String>,
    colors: Vec<String>,
}

#[derive(Default, Serialize)]
pub struct Batch {
    folders: Vec<String>,
    files: Vec<String>,
    tracks: Vec<Track>,
    failed: Vec<String>,
    missing: Vec<String>,
    warnings: Vec<String>,
}

#[derive(Default, Serialize)]
pub struct MissingReport {
    folders: Vec<String>,
    files: Vec<String>,
    tracks: Vec<String>,
}

fn volume_exists(path: &Path) -> bool {
    path.ancestors().last().is_some_and(Path::exists)
}

fn is_missing_on_disk(path: &Path) -> bool {
    !path.exists() && volume_exists(path)
}

#[tauri::command]
pub async fn prune_missing(
    folders: Vec<String>,
    files: Vec<String>,
    tracks: Vec<String>,
) -> Result<MissingReport, String> {
    tauri::async_runtime::spawn_blocking(move || MissingReport {
        folders: folders
            .into_iter()
            .filter(|p| is_missing_on_disk(Path::new(p)))
            .collect(),
        files: files
            .into_iter()
            .filter(|p| is_missing_on_disk(Path::new(p)))
            .collect(),
        tracks: tracks
            .into_iter()
            .filter(|p| is_missing_on_disk(Path::new(p)))
            .collect(),
    })
    .await
    .map_err(|e| e.to_string())
}

pub fn is_audio(path: &Path) -> bool {
    matches!(
        path.extension()
            .unwrap_or_default()
            .to_string_lossy()
            .to_uppercase()
            .as_str(),
        "FLAC"
            | "MP3"
            | "WAV"
            | "M4A"
            | "MP4"
            | "AAC"
            | "ALAC"
            | "OGG"
            | "OGA"
            | "OPUS"
            | "AIF"
            | "AIFF"
    )
}

fn modified_ms(path: &Path) -> Result<u64> {
    Ok(fs::metadata(path)?
        .modified()?
        .duration_since(UNIX_EPOCH)?
        .as_millis() as u64)
}

#[tauri::command]
pub async fn modification_times(
    paths: Vec<String>,
) -> Result<(HashMap<String, u64>, Vec<String>), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut times = HashMap::new();
        let mut warnings = Vec::new();
        for path in paths {
            match modified_ms(Path::new(&path)) {
                Ok(ms) => {
                    times.insert(path, ms);
                }
                Err(e) => warnings.push(format!("{path} 修改时间: {e}")),
            }
        }
        (times, warnings)
    })
    .await
    .map_err(|e| e.to_string())
}

fn read_track(
    path: &Path,
    dir: &Path,
    known: &mut HashMap<String, Cover>,
    batch: &mut Batch,
) -> Result<()> {
    if !is_audio(path) {
        return Ok(());
    }
    let format = path
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_uppercase();
    let audio = lofty::probe::Probe::open(path)?.guess_file_type()?.read()?;
    let tags = || audio.primary_tag().into_iter().chain(audio.tags());
    let props = audio.properties();
    let mut track = Track {
        path: path.to_string_lossy().into_owned(),
        title: tags()
            .find_map(|t| t.title())
            .filter(|s| !s.trim().is_empty())
            .map(|s| s.into_owned())
            .unwrap_or_else(|| {
                path.file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            }),
        artist: tags()
            .find_map(|t| t.artist())
            .unwrap_or_default()
            .into_owned(),
        album: tags()
            .find_map(|t| t.album())
            .unwrap_or_default()
            .into_owned(),
        number: tags().find_map(|t| t.track()).unwrap_or_default(),
        duration: props.duration().as_millis() as u64,
        modified: match modified_ms(path) {
            Ok(ms) => Some(ms),
            Err(e) => {
                batch
                    .warnings
                    .push(format!("{} 修改时间: {e}", path.display()));
                None
            }
        },
        bitrate: props
            .audio_bitrate()
            .or_else(|| props.overall_bitrate())
            .unwrap_or_default(),
        format,
        cover: None,
        colors: Vec::new(),
    };
    let picture = cover::embedded(&audio);
    let artwork = match picture {
        Some((_, _, p)) => Some(cover::cache(p.data(), dir, known)),
        None => cover::external(path).map(|p| {
            fs::read(p)
                .map_err(Into::into)
                .and_then(|bytes| cover::cache(&bytes, dir, known))
        }),
    };
    if let Some(result) = artwork {
        match result {
            Ok((path, colors)) => {
                track.cover = Some(path);
                track.colors = colors;
            }
            Err(e) => batch.warnings.push(format!("{} 封面: {e}", track.title)),
        }
    }
    batch.tracks.push(track);
    Ok(())
}

pub fn refresh(path: &Path, dir: &Path) -> Result<(Track, Vec<String>)> {
    let mut batch = Batch::default();
    fs::create_dir_all(dir)?;
    read_track(path, dir, &mut HashMap::new(), &mut batch)?;
    Ok((
        batch
            .tracks
            .pop()
            .ok_or_else(|| anyhow::anyhow!("不支持的音频格式"))?,
        batch.warnings,
    ))
}

fn folder_key(path: &Path) -> PathBuf {
    PathBuf::from(path.to_string_lossy().to_lowercase())
}

fn walk_enabled<'a>(
    root: &str,
    disabled: &'a HashSet<PathBuf>,
) -> impl Iterator<Item = walkdir::Result<walkdir::DirEntry>> + 'a {
    // Enabled roots are scanned separately. Prune disabled subtrees of a parent scan.
    WalkDir::new(root).into_iter().filter_entry(|entry| {
        disabled.is_empty()
            || !entry.file_type().is_dir()
            || !disabled.contains(&folder_key(entry.path()))
    })
}

fn collect(app: AppHandle, paths: Vec<String>, disabled: Vec<String>) -> Result<Batch> {
    let dir = app.state::<crate::storage::Paths>().covers.clone();
    fs::create_dir_all(&dir)?;
    let mut batch = Batch::default();
    let mut seen = HashSet::new();
    let mut known = HashMap::new();
    let disabled: HashSet<_> = disabled.iter().map(|p| folder_key(Path::new(p))).collect();
    for root in paths {
        let root_path = Path::new(&root);
        if !root_path.exists() {
            if volume_exists(root_path) {
                batch.missing.push(root);
            } else {
                batch.failed.push(root.clone());
                batch.warnings.push(format!("{root}: 路径不可用"));
            }
            continue;
        }
        if root_path.is_dir() {
            batch.folders.push(root.clone());
        } else if root_path.is_file() {
            batch.files.push(root.clone());
        }
        for entry in walk_enabled(&root, &disabled) {
            match entry {
                Ok(entry) if entry.file_type().is_file() => {
                    let path = entry.path();
                    if !seen.insert(path.to_path_buf()) {
                        continue;
                    }
                    if let Err(e) = read_track(path, &dir, &mut known, &mut batch) {
                        batch.failed.push(path.to_string_lossy().into_owned());
                        batch.warnings.push(format!("{}: {e}", path.display()));
                    }
                    if seen.len() % 50 == 0 {
                        app.emit("scanning", batch.tracks.len())?;
                    }
                }
                Err(e) => {
                    if e.io_error().is_some_and(|io| io.kind() == ErrorKind::NotFound) {
                        if let Some(missing) = e.path() {
                            batch.missing.push(missing.to_string_lossy().into_owned());
                        }
                        continue;
                    }
                    batch.failed.push(
                        e.path()
                            .unwrap_or(root_path)
                            .to_string_lossy()
                            .into_owned(),
                    );
                    batch.warnings.push(e.to_string());
                }
                _ => {}
            }
        }
    }
    Ok(batch)
}

#[tauri::command]
pub async fn scan(
    app: AppHandle,
    paths: Vec<String>,
    disabled: Vec<String>,
) -> Result<Batch, String> {
    tauri::async_runtime::spawn_blocking(move || collect(app, paths, disabled))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

pub fn read_lrc(path: &Path) -> std::io::Result<String> {
    let bytes = fs::read(path)?;
    if let Ok(text) = std::str::from_utf8(&bytes) {
        return Ok(text.trim_start_matches('\u{feff}').to_owned());
    }
    let (text, _, invalid) = encoding_rs::GB18030.decode(&bytes);
    if invalid {
        return Err(std::io::Error::new(
            ErrorKind::InvalidData,
            "无法解码歌词，请使用 UTF-8 或 GBK",
        ));
    }
    Ok(text.into_owned())
}

fn load_lyrics(path: PathBuf) -> Result<String> {
    match read_lrc(&path.with_extension("lrc")) {
        Ok(text) => {
            if !text.trim().is_empty() {
                return Ok(text);
            }
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    let audio = lofty::probe::Probe::open(path)?.guess_file_type()?.read()?;
    if let Some(text) = crate::tags::lyrics(&audio) {
        return Ok(text.to_owned());
    }
    for tag in audio.tags() {
        if tag.tag_type() == TagType::Id3v2 {
            // Lofty preserves SYLT as a binary ID3 frame in its companion tag.
            let id3 = Id3v2Tag::from(tag.clone());
            for frame in &id3 {
                match frame {
                    Frame::Binary(binary) if frame.id().as_str() == "SYLT" => {
                        let hz = audio.properties().sample_rate().unwrap_or(44100);
                        return crate::sylt::to_lrc(&binary.data, hz);
                    }
                    _ => {}
                }
            }
        }
    }
    Ok(String::new())
}

#[tauri::command]
pub async fn lyrics(path: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || load_lyrics(path.into()))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_detection_distinguishes_deleted_paths_on_mounted_volume() -> Result<()> {
        let root = std::env::temp_dir().join(format!("aura-missing-{}", std::process::id()));
        fs::create_dir_all(&root)?;
        let gone = root.join("deleted_folder");
        assert!(volume_exists(&gone));
        assert!(is_missing_on_disk(&gone));
        assert!(!is_missing_on_disk(&root));
        fs::remove_dir(root)?;
        Ok(())
    }

    #[test]
    fn disabled_subtree_is_skipped_during_parent_scan() -> Result<()> {
        let root = std::env::temp_dir().join(format!("aura-scan-{}", std::process::id()));
        let hidden = root.join("Live");
        let visible = root.join("Lively");
        fs::create_dir_all(hidden.join("disc"))?;
        fs::create_dir(&visible)?;
        let disabled = HashSet::from([folder_key(&root.join("LIVE"))]);
        let paths = walk_enabled(&root.to_string_lossy(), &disabled)
            .map(|entry| entry.map(|e| e.into_path()))
            .collect::<walkdir::Result<Vec<_>>>()?;
        assert_eq!(paths, [root.clone(), visible.clone()]);
        fs::remove_dir(hidden.join("disc"))?;
        fs::remove_dir(hidden)?;
        fs::remove_dir(visible)?;
        fs::remove_dir(root)?;
        Ok(())
    }

    #[test]
    fn open_and_seek_pcm_without_an_audio_device() -> Result<()> {
        let root = std::env::temp_dir().join(format!("aura-pcm-{}", std::process::id()));
        fs::create_dir_all(&root)?;
        let path = root.join("音频.wav");
        // One second of 8 kHz mono PCM, with a known sample at the halfway mark.
        let mut bytes = b"RIFF".to_vec();
        bytes.extend(16036u32.to_le_bytes());
        bytes.extend(b"WAVEfmt ");
        bytes.extend(16u32.to_le_bytes());
        bytes.extend(1u16.to_le_bytes());
        bytes.extend(1u16.to_le_bytes());
        bytes.extend(8000u32.to_le_bytes());
        bytes.extend(16000u32.to_le_bytes());
        bytes.extend(2u16.to_le_bytes());
        bytes.extend(16u16.to_le_bytes());
        bytes.extend(b"data");
        bytes.extend(16000u32.to_le_bytes());
        for sample in 0..8000i16 {
            bytes.extend(sample.to_le_bytes());
        }
        fs::write(&path, bytes)?;
        let mut batch = Batch::default();
        read_track(&path, &root, &mut HashMap::new(), &mut batch)?;
        let track = &batch.tracks[0];
        assert_eq!(track.duration, 1000);
        assert_eq!(track.modified, Some(modified_ms(&path)?));
        let mut legacy = serde_json::to_value(track)?;
        legacy.as_object_mut().unwrap().remove("modified");
        assert!(serde_json::from_value::<Track>(legacy)?.modified.is_none());
        assert_eq!(track.title, "音频");
        let (mut pcm, errors) = crate::decode::Stream::open(&track.path, 500)?;
        assert!((pcm.next().unwrap() - 4000.0 / 32768.0).abs() < 0.0001);
        assert_eq!(pcm.count(), 3999);
        assert!(errors.recv().is_err());
        let lrc = path.with_extension("lrc");
        fs::write(&lrc, b"[00:01.20]\xd6\xd0\xce\xc4")?;
        assert_eq!(load_lyrics(path.clone())?, "[00:01.20]中文");
        fs::remove_file(path)?;
        fs::remove_file(lrc)?;
        fs::remove_dir(root)?;
        Ok(())
    }
}
