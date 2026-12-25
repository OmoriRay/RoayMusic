use crate::{
    audio::Command,
    cover,
    library::{self, Track},
    tags,
};
use anyhow::{ensure, Context, Result};
use lofty::{file::AudioFile, picture::PictureType};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Read, Write},
    path::Path,
    sync::mpsc::{self, Sender},
    time::UNIX_EPOCH,
};
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::DialogExt;

#[cfg(test)]
mod tests;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Details {
    revision: String,
    filename: String,
    codec: &'static str,
    duration: u128,
    size: u64,
    bitrate: Option<u32>,
    channels: Option<u8>,
    rate: Option<u32>,
    depth: Option<u8>,
    external: Option<String>,
    metadata: tags::Metadata,
    cover: Option<cover::Info>,
    removable: bool,
    warnings: Vec<String>,
}

fn revision(path: &Path) -> Result<String> {
    let meta = path.symlink_metadata()?;
    ensure!(
        meta.is_file() && library::is_audio(path),
        "请选择本地音频文件"
    );
    Ok(format!(
        "{}-{}",
        meta.len(),
        meta.modified()?.duration_since(UNIX_EPOCH)?.as_nanos()
    ))
}

fn inspect(path: &Path) -> Result<Details> {
    let revision = revision(path)?;
    let (audio, codec) = tags::read(path)?;
    let props = audio.properties();
    let embedded = cover::embedded(&audio);
    let mut warnings = Vec::new();
    let art = match embedded {
        Some((_, _, pic)) => Some(cover::inspect(pic.data(), "<内嵌专辑封面>".into())),
        None => cover::external(path).map(|file| {
            fs::read(&file)
                .map_err(Into::into)
                .and_then(|bytes| cover::inspect(&bytes, file.display().to_string()))
        }),
    };
    let cover = match art.transpose() {
        Ok(art) => art,
        Err(e) => {
            warnings.push(format!("封面读取失败 · {e}"));
            None
        }
    };
    let lrc = path.with_extension("lrc");
    Ok(Details {
        revision,
        filename: path.file_name().unwrap().to_string_lossy().into_owned(),
        codec,
        duration: props.duration().as_millis(),
        size: path.metadata()?.len(),
        bitrate: props.audio_bitrate().or_else(|| props.overall_bitrate()),
        channels: props.channels(),
        rate: props.sample_rate(),
        depth: props.bit_depth(),
        external: lrc.try_exists()?.then(|| lrc.display().to_string()),
        metadata: tags::metadata(&audio),
        cover,
        removable: embedded.is_some_and(|(_, _, p)| {
            matches!(p.pic_type(), PictureType::CoverFront | PictureType::Other)
        }),
        warnings,
    })
}

pub(crate) async fn blocking<T: Send + 'static>(
    job: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(job)
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("{e:#}"))
}

#[tauri::command]
pub async fn track_details(path: String) -> Result<Details, String> {
    blocking(move || inspect(Path::new(&path))).await
}

#[derive(Serialize)]
#[serde(untagged)]
pub enum Attachment {
    Lyrics(String),
    Cover(cover::Info),
}

#[tauri::command]
pub async fn pick_attachment(app: AppHandle, lyrics: bool) -> Result<Option<Attachment>, String> {
    blocking(move || {
        let dialog = app.dialog().file();
        let dialog = if lyrics {
            dialog.add_filter("LRC 歌词", &["lrc"])
        } else {
            dialog.add_filter("专辑封面", &["jpg", "jpeg", "png", "webp", "bmp", "gif"])
        };
        let Some(file) = dialog.blocking_pick_file() else {
            return Ok(None);
        };
        let file = file.into_path()?;
        Ok(Some(if lyrics {
            Attachment::Lyrics(library::read_lrc(&file)?)
        } else {
            Attachment::Cover(cover::inspect(
                &fs::read(&file)?,
                file.display().to_string(),
            )?)
        }))
    })
    .await
}

fn original_cover(path: &Path, custom: Option<&Path>) -> Result<Vec<u8>> {
    if let Some(file) = custom {
        return Ok(fs::read(file)?);
    }
    let (audio, _) = tags::read(path)?;
    if let Some((_, _, picture)) = cover::embedded(&audio) {
        return Ok(picture.data().to_vec());
    }
    Ok(fs::read(cover::external(path).context("无可用封面")?)?)
}

#[tauri::command]
pub async fn save_cover(
    app: AppHandle,
    path: String,
    custom_cover_path: Option<String>,
    hash: String,
    default_dir: Option<String>,
) -> Result<Option<String>, String> {
    use sha2::{Digest, Sha256};
    blocking(move || {
        let path = Path::new(&path);
        let bytes = original_cover(path, custom_cover_path.as_deref().map(Path::new))?;
        ensure!(
            hash == format!("{:x}", Sha256::digest(&bytes)),
            "封面已变化，请重新读取或选择图片"
        );
        let extensions = image::guess_format(&bytes)?.extensions_str();
        let stem = path
            .file_stem()
            .context("无效的歌曲路径")?
            .to_string_lossy();
        let mut dialog = app
            .dialog()
            .file()
            .set_title("保存封面")
            .add_filter("专辑封面", extensions)
            .set_file_name(format!("{stem}-cover.{}", extensions[0]));
        if let Some(dir) = default_dir.as_deref().map(Path::new).filter(|d| d.is_dir()) {
            dialog = dialog.set_directory(dir);
        }
        let Some(dest) = dialog.blocking_save_file() else {
            return Ok(None);
        };
        let dest = dest.into_path()?;
        ensure!(
            extensions.iter().any(|ext| dest
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case(ext))),
            "请使用原始封面扩展名 .{}",
            extensions[0]
        );
        let parent = dest.parent().context("无效的保存路径")?.to_path_buf();
        let mut tmp = tempfile::NamedTempFile::new_in(&parent)?;
        tmp.write_all(&bytes)?;
        tmp.persist(dest)?;
        Ok(Some(parent.to_string_lossy().into_owned()))
    })
    .await
}

#[derive(Serialize)]
pub struct Sibling {
    text: String,
    shared: Vec<String>,
}

fn sibling(path: &Path) -> Result<Sibling> {
    let text = library::read_lrc(&path.with_extension("lrc"))?;
    ensure!(!text.trim().is_empty(), "外部歌词为空");
    let stem = path
        .file_stem()
        .context("无效的音频文件名")?
        .to_string_lossy()
        .to_lowercase();
    let mut shared = Vec::new();
    for entry in fs::read_dir(path.parent().context("无效的音频路径")?)? {
        let other = entry?.path();
        let ext = other.extension().unwrap_or_default().to_ascii_lowercase();
        if ext == path.extension().unwrap_or_default().to_ascii_lowercase()
            || other
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .to_lowercase()
                != stem
        {
            continue;
        }
        let extra = [
            "ape", "wv", "aiff", "aif", "wma", "mpc", "dsf", "dff", "ac3", "mka", "tta",
        ];
        if (library::is_audio(&other) || extra.contains(&ext.to_str().unwrap_or_default()))
            && other.metadata()?.is_file()
        {
            shared.push(other.file_name().unwrap().to_string_lossy().into_owned());
        }
    }
    shared.sort();
    Ok(Sibling { text, shared })
}

#[tauri::command]
pub async fn sibling_lyrics(path: String) -> Result<Sibling, String> {
    blocking(move || sibling(Path::new(&path))).await
}

#[derive(Deserialize)]
pub struct Draft {
    revision: String,
    edits: tags::Edits,
    // None keeps the sibling. Some lists precisely the other files confirmed by the user.
    delete: Option<Vec<String>>,
}

fn check_lyrics(path: &Path, confirmed: &[String], audio: &lofty::file::TaggedFile) -> Result<()> {
    let current = sibling(path)?;
    ensure!(
        current.shared == confirmed,
        "共用歌词的音频文件已变化，请重新确认"
    );
    ensure!(
        tags::lyrics(audio) == Some(current.text.as_str()),
        "歌词不一致，已保留外部文件"
    );
    Ok(())
}

// Lofty 0.22 can clear the wrong byte when adding missing FLAC padding. Supply
// a final empty padding block on the copy so the writer never touches frame data.
fn copy_audio(path: &Path, output: &mut fs::File) -> Result<()> {
    let mut source = fs::File::open(path)?;
    let mut header = [0; 4];
    source.read_exact(&mut header)?;
    output.write_all(&header)?;
    if &header == b"fLaC" {
        loop {
            source.read_exact(&mut header)?;
            let last = header[0] & 128 != 0;
            let pad = last && header[0] != 0x81;
            if pad {
                header[0] &= 127;
            }
            output.write_all(&header)?;
            header[0] = 0;
            let length = u32::from_be_bytes(header) as u64;
            ensure!(
                io::copy(&mut (&mut source).take(length), output)? == length,
                "FLAC 元数据不完整"
            );
            if pad {
                output.write_all(&[0x81, 0, 0, 0])?;
            }
            if last {
                break;
            }
        }
    }
    io::copy(&mut source, output)?;
    Ok(())
}

fn commit(path: &Path, draft: Draft, sender: &Sender<Command>) -> Result<Vec<String>> {
    let unchanged = || -> Result<()> {
        ensure!(
            revision(path)? == draft.revision,
            "音频文件已变化，请重新打开详细信息"
        );
        Ok(())
    };
    unchanged()?;
    let mut temp = tempfile::Builder::new()
        .prefix(".aura-")
        .suffix(".tmp")
        .tempfile_in(path.parent().context("无效的音频路径")?)?;
    copy_audio(path, temp.as_file_mut())?;
    temp.flush()?;
    let mut expected = tags::read(temp.path())?.0;
    tags::apply(temp.path(), &mut expected, draft.edits)?;
    temp.as_file().sync_all()?;
    let verified = tags::read(temp.path())?.0;
    tags::verify(&expected, &verified).context("校验失败，原文件未修改")?;
    if let Some(shared) = &draft.delete {
        check_lyrics(path, shared, &verified)?;
    }
    unchanged()?;
    if let Err(e) = temp.into_temp_path().persist(path) {
        // MoveFileExW may return access denied or sharing/lock violation for an open decoder.
        if !matches!(e.error.raw_os_error(), Some(5 | 32 | 33)) {
            return Err(e.error.into());
        }
        let (reply, rx) = mpsc::channel();
        sender
            .send(Command::Replace {
                path: path.display().to_string(),
                replace: Box::new(move |path| {
                    ensure!(
                        revision(path)? == draft.revision,
                        "音频文件已变化，请重新打开详细信息"
                    );
                    e.path.persist(path).map_err(|e| e.error)?;
                    Ok(())
                }),
                reply,
            })
            .map_err(|_| anyhow::anyhow!("音频线程不可用"))?;
        rx.recv()??;
    }
    let mut warnings = Vec::new();
    if let Some(shared) = draft.delete {
        let cleanup = || -> Result<()> {
            let saved = tags::read(path)?.0;
            tags::verify(&verified, &saved)?;
            check_lyrics(path, &shared, &saved)?;
            fs::remove_file(path.with_extension("lrc"))?;
            Ok(())
        };
        if let Err(e) = cleanup() {
            warnings.push(format!("音频已保存，外部歌词未删除 · {e}"));
        }
    }
    Ok(warnings)
}

#[derive(Serialize)]
pub struct Saved {
    track: Option<Track>,
    warnings: Vec<String>,
}

#[tauri::command]
pub async fn save_details(app: AppHandle, path: String, draft: Draft) -> Result<Saved, String> {
    blocking(move || {
        let path = Path::new(&path);
        let sender = app.state::<Sender<Command>>();
        let dir = app.state::<crate::storage::Paths>().covers.clone();
        let mut warnings = commit(path, draft, &sender)?;
        let track = match library::refresh(path, &dir) {
            Ok((track, issues)) => {
                warnings.extend(issues);
                if sender.send(Command::Refresh(track.clone())).is_err() {
                    warnings.push("音频线程不可用，系统媒体信息未更新".into());
                }
                Some(track)
            }
            Err(e) => {
                warnings.push(format!("音频已保存，资料库刷新失败，请重新扫描 · {e}"));
                None
            }
        };
        Ok(Saved { track, warnings })
    })
    .await
}
