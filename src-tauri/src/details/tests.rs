use super::*;
use crate::tags::{Artwork, Change, Edits};
use lofty::{
    picture::Picture,
    prelude::*,
    tag::{Tag, TagType},
};
use sha2::{Digest, Sha256};

fn wav(dir: &Path) -> Result<std::path::PathBuf> {
    let path = dir.join("歌曲.wav");
    let mut bytes = b"RIFF".to_vec();
    bytes.extend(16036u32.to_le_bytes());
    bytes.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x80\x3e\0\0\x02\0\x10\0data");
    bytes.extend(16000u32.to_le_bytes());
    bytes.resize(16044, 0);
    fs::write(&path, bytes)?;
    Ok(path)
}

fn save(path: &Path, edits: Edits, delete: Option<Vec<String>>) -> Result<()> {
    let draft = Draft {
        revision: revision(path)?,
        edits,
        delete,
    };
    let sender = mpsc::channel().0;
    let warnings = commit(path, draft, &sender)?;
    assert!(warnings.is_empty(), "{warnings:?}");
    Ok(())
}

fn add(items: &[(&str, &str)]) -> Edits {
    Edits {
        additions: items
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
        ..Default::default()
    }
}

#[test]
fn wav_common_duplicates_and_lyrics() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = wav(dir.path())?;
    save(
        &path,
        add(&[
            ("TIT2", "标题"),
            ("TPE1", "甲"),
            ("TPE1", "乙"),
            ("TALB", "专辑"),
            ("TRCK", "3"),
            ("TDRC", "2025"),
            ("TCON", "Pop"),
            ("COMM", "说明"),
            ("USLT", "[00:00]中文"),
            ("CUSTOM", "原样"),
        ]),
        None,
    )?;
    let (track, warnings) = library::refresh(&path, dir.path())?;
    assert!(warnings.is_empty());
    assert_eq!(track.title, "标题");
    assert_eq!(track.artist, "甲");
    assert_eq!(track.duration, 1000);
    let audio = tags::read(&path)?.0;
    assert_eq!(tags::lyrics(&audio), Some("[00:00]中文"));
    let changes = audio
        .primary_tag()
        .unwrap()
        .items()
        .enumerate()
        .filter_map(|(index, item)| {
            let value = match item.value().text()? {
                "乙" => Some("丙".into()),
                "[00:00]中文" => None,
                _ => return None,
            };
            Some(Change {
                tag: "Id3v2".into(),
                index,
                value,
            })
        })
        .collect();
    save(
        &path,
        Edits {
            changes,
            ..Default::default()
        },
        None,
    )?;
    let audio = tags::read(&path)?.0;
    let tag = audio.primary_tag().unwrap();
    assert_eq!(
        tag.get_strings(&ItemKey::TrackArtist).collect::<Vec<_>>(),
        ["甲", "丙"]
    );
    assert_eq!(
        tag.get_string(&ItemKey::Unknown("CUSTOM".into())),
        Some("原样")
    );
    assert_eq!(tag.track(), Some(3));
    assert_eq!(tag.year(), Some(2025));
    assert_eq!(tags::lyrics(&audio), None);
    Ok(())
}

#[test]
fn flac_unknown_and_duplicate_items() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("file.flac");
    // FLAC STREAMINFO, 44.1 kHz, stereo, 16-bit, one second.
    let mut bytes = b"fLaC\x80\0\0\x22\x10\0\x10\0\0\0\0\0\0\0".to_vec();
    bytes.extend(((44100u64 << 44) | (1 << 41) | (15 << 36) | 44100).to_be_bytes());
    bytes.extend([0; 16]);
    let payload = [0xa5; 512];
    bytes.extend(payload);
    fs::write(&path, bytes)?;
    save(
        &path,
        add(&[
            ("TITLE", "歌"),
            ("CUSTOM", "1"),
            ("CUSTOM", "2"),
            ("UNSYNCEDLYRICS", "歌词"),
            ("COMPOSER", "作曲者"),
        ]),
        None,
    )?;
    let info = serde_json::to_value(inspect(&path)?)?;
    let rows = info["metadata"]["rows"].as_array().unwrap();
    let lyric = rows.iter().find(|r| r["key"] == "UNSYNCEDLYRICS").unwrap();
    assert_eq!(lyric["field"], "lyrics");
    assert!(rows
        .iter()
        .any(|r| r["key"] == "COMPOSER" && r["field"].is_null()));
    let mut edits = add(&[("ALBUM", "专辑")]);
    let audio = tags::read(&path)?.0;
    let index = audio
        .primary_tag()
        .unwrap()
        .items()
        .position(|t| t.value().text() == Some("2"))
        .unwrap();
    edits.changes.push(Change {
        tag: "VorbisComments".into(),
        index,
        value: Some("3".into()),
    });
    save(&path, edits, None)?;
    let audio = tags::read(&path)?.0;
    assert_eq!(
        audio
            .primary_tag()
            .unwrap()
            .get_strings(&ItemKey::Unknown("CUSTOM".into()))
            .collect::<Vec<_>>(),
        ["1", "3"]
    );
    assert_eq!(tags::lyrics(&audio), Some("歌词"));
    let info = serde_json::to_value(inspect(&path)?)?;
    let rows = info["metadata"]["rows"].as_array().unwrap();
    let mut edits = Edits::default();
    for (key, value) in [("UNSYNCEDLYRICS", "新歌词"), ("COMPOSER", "新作曲者")] {
        let row = rows.iter().find(|r| r["key"] == key).unwrap();
        edits.changes.push(Change {
            tag: "VorbisComments".into(),
            index: row["index"].as_u64().unwrap() as usize,
            value: Some(value.into()),
        });
    }
    save(&path, edits, None)?;
    let audio = tags::read(&path)?.0;
    assert_eq!(tags::lyrics(&audio), Some("新歌词"));
    let tag = audio.primary_tag().unwrap();
    assert_eq!(tag.album().as_deref(), Some("专辑"));
    assert_eq!(tag.get_string(&ItemKey::Composer), Some("新作曲者"));
    assert!(fs::read(&path)?.ends_with(&payload));
    Ok(())
}

#[test]
fn mp3_binary_frames_survive_text_edits() -> Result<()> {
    use lofty::id3::v2::{BinaryFrame, Frame, FrameId, Id3v2Tag};
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("test.mp3");
    let mut frame = [0; 417];
    frame[..4].copy_from_slice(&[0xff, 0xfb, 0x90, 0]);
    let payload = frame.repeat(40);
    fs::write(&path, &payload)?;
    let mut tag = Id3v2Tag::default();
    tag.insert(Frame::Binary(BinaryFrame::new(
        FrameId::Valid("XBIN".into()),
        vec![0, 1, 2, 3],
    )));
    tag.save_to_path(&path, Default::default())?;
    save(&path, add(&[("TIT2", "歌名"), ("USLT", "歌词")]), None)?;
    let info = serde_json::to_value(inspect(&path)?)?;
    assert!(info["metadata"]["rows"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["key"] == "XBIN" && row["editable"] == false));
    assert!(fs::read(&path)?.ends_with(&payload));
    Ok(())
}

#[test]
fn external_cover_uses_original_dimensions_and_size() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = wav(dir.path())?;
    let art = dir.path().join("folder.png");
    assert!(original_cover(&path, None).is_err());
    image::RgbaImage::new(1200, 480).save(&art)?;
    assert_eq!(original_cover(&path, None)?, fs::read(&art)?);
    let (track, _) = library::refresh(&path, dir.path())?;
    assert_eq!(image::image_dimensions(track.cover.unwrap())?.0, 1024);
    let info = serde_json::to_value(inspect(&path)?)?;
    assert_eq!(info["cover"]["width"], 1200);
    assert_eq!(info["cover"]["height"], 480);
    assert_eq!(info["cover"]["bits"], 32);
    assert_eq!(info["cover"]["size"], art.metadata()?.len());
    assert_eq!(info["cover"]["source"], art.display().to_string());
    Ok(())
}

#[cfg(windows)]
#[test]
fn locked_file_is_retried_only_after_release() -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = tempfile::tempdir()?;
    let path = wav(dir.path())?;
    let lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&path)?;
    let (sender, receiver) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let Command::Replace {
            path,
            replace,
            reply,
        } = receiver.recv().unwrap()
        else {
            panic!("expected replacement");
        };
        drop(lock);
        reply.send(replace(Path::new(&path))).unwrap();
    });
    let draft = Draft {
        revision: revision(&path)?,
        edits: add(&[("TIT2", "完成")]),
        delete: None,
    };
    commit(&path, draft, &sender)?;
    drop(sender);
    worker.join().unwrap();
    assert_eq!(library::refresh(&path, dir.path())?.0.title, "完成");
    Ok(())
}

#[test]
fn replace_and_delete_front_keep_back() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = wav(dir.path())?;
    let bytes = include_bytes!("../../icons/32x32.png");
    let mut tag = Tag::new(TagType::Id3v2);
    for kind in [PictureType::CoverBack, PictureType::CoverFront] {
        let mut pic = Picture::from_reader(&mut bytes.as_slice())?;
        pic.set_pic_type(kind);
        tag.push_picture(pic);
    }
    tag.save_to_path(&path, Default::default())?;
    let file = dir.path().join("cover.png");
    let new = include_bytes!("../../icons/128x128.png");
    fs::write(&file, new)?;
    assert_eq!(original_cover(&path, None)?, bytes);
    assert_eq!(original_cover(&path, Some(&file))?, new);
    let edit = |path, hash| Edits {
        artwork: Some(Artwork { path, hash }),
        ..Default::default()
    };
    save(
        &path,
        edit(
            Some(file.display().to_string()),
            Some(format!("{:x}", Sha256::digest(new))),
        ),
        None,
    )?;
    let audio = tags::read(&path)?.0;
    assert_eq!(cover::embedded(&audio).unwrap().2.data(), new);
    assert!(inspect(&path)?.removable);
    save(&path, edit(None, None), None)?;
    let audio = tags::read(&path)?.0;
    let remaining = audio.primary_tag().unwrap().pictures();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].pic_type(), PictureType::CoverBack);
    assert_eq!(remaining[0].data(), bytes);
    Ok(())
}

#[test]
fn stale_draft_preserves_newer_file() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = wav(dir.path())?;
    let stale = Draft {
        revision: revision(&path)?,
        edits: add(&[("TIT2", "旧标题")]),
        delete: None,
    };
    save(&path, add(&[("TIT2", "新标题")]), None)?;
    let newer = fs::read(&path)?;
    assert!(commit(&path, stale, &mpsc::channel().0).is_err());
    assert_eq!(fs::read(&path)?, newer);
    Ok(())
}

#[cfg(windows)]
#[test]
fn locked_lyrics_report_cleanup_failure_after_successful_write() -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = tempfile::tempdir()?;
    let path = wav(dir.path())?;
    let lrc = path.with_extension("lrc");
    fs::write(&lrc, "\u{feff}歌词")?;
    let _lock = fs::OpenOptions::new().read(true).share_mode(1).open(&lrc)?;
    let draft = Draft {
        revision: revision(&path)?,
        edits: add(&[("USLT", "歌词")]),
        delete: Some(vec![]),
    };
    let warnings = commit(&path, draft, &mpsc::channel().0)?;
    assert_eq!(warnings.len(), 1);
    assert!(lrc.exists());
    assert_eq!(tags::lyrics(&tags::read(&path)?.0), Some("歌词"));
    Ok(())
}

#[test]
fn external_delete_requires_confirmation_and_exact_roundtrip() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = wav(dir.path())?;
    let lrc = path.with_extension("lrc");
    fs::write(&lrc, b"[00:01]\xd6\xd0\xce\xc4")?;
    fs::write(path.with_extension("flac"), [])?;
    let original = fs::read(&path)?;
    let shared = sibling(&path)?.shared;
    assert_eq!(shared, ["歌曲.flac"]);
    for (text, others) in [("[00:01]中文", vec![]), ("已变化", shared.clone())] {
        assert!(save(&path, add(&[("USLT", text)]), Some(others)).is_err());
        assert_eq!(fs::read(&path)?, original);
        assert!(lrc.exists());
        assert_eq!(fs::read_dir(dir.path())?.count(), 3);
    }
    let edits = add(&[("USLT", "[00:01]中文"), ("TRCK", "invalid")]);
    assert!(save(&path, edits, Some(shared.clone())).is_err());
    assert_eq!(fs::read(&path)?, original);
    assert!(lrc.exists());
    save(&path, add(&[("USLT", "[00:01]中文")]), Some(shared))?;
    assert!(!lrc.exists());
    assert_eq!(tags::lyrics(&tags::read(&path)?.0), Some("[00:01]中文"));
    Ok(())
}
