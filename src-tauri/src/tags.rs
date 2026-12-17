use crate::cover;
use anyhow::{ensure, Result};
use lofty::{
    config::{ParseOptions, WriteOptions},
    file::{AudioFile, FileType, TaggedFile, TaggedFileExt},
    id3::v2::{Frame, Id3v2Tag},
    mp4::{Atom, Ilst, Mp4Codec, Mp4File},
    picture::{MimeType, Picture, PictureType},
    prelude::TagExt,
    probe::Probe,
    tag::{ItemKey, ItemValue, Tag, TagItem, TagType},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, fs, path::Path};

// Lofty's generic MP4 conversion consumes only the first data block of each atom.
pub fn read(path: &Path) -> Result<(TaggedFile, &'static str)> {
    let probe = Probe::open(path)?.guess_file_type()?;
    let codec = match probe.file_type() {
        Some(FileType::Flac) => "Free Lossless Audio Codec",
        Some(FileType::Mpeg) => "MPEG Audio Layer III",
        Some(FileType::Wav) => "Waveform Audio File Format",
        Some(FileType::Aac) => "Advanced Audio Coding",
        Some(FileType::Vorbis) => "Ogg Vorbis",
        Some(FileType::Opus) => "Ogg Opus",
        Some(FileType::Speex) => "Ogg Speex",
        Some(FileType::Mp4) => {
            let file = Mp4File::read_from(&mut probe.into_inner(), ParseOptions::new())?;
            let codec = match file.properties().codec() {
                Mp4Codec::ALAC => "Apple Lossless Audio Codec",
                Mp4Codec::AAC => "Advanced Audio Coding",
                Mp4Codec::MP3 => "MPEG Audio Layer III",
                Mp4Codec::FLAC => "Free Lossless Audio Codec",
                _ => "MPEG-4 Audio",
            };
            let mut extra = Vec::new();
            if let Some(ilst) = file.ilst() {
                for atom in ilst {
                    for data in atom.data().skip(1) {
                        let mut single = Ilst::new();
                        single.insert(Atom::new(atom.ident().clone().into_owned(), data.clone()));
                        extra.push(Tag::from(single));
                    }
                }
            }
            let mut audio: TaggedFile = file.into();
            if let Some(tag) = audio.primary_tag_mut() {
                for more in extra {
                    ensure!(
                        !more.has_format_specific_items(),
                        "不支持含多项二进制数据的 MP4 标签"
                    );
                    for item in more.items() {
                        tag.push_unchecked(item.clone());
                    }
                    for pic in more.pictures() {
                        tag.push_picture(pic.clone());
                    }
                }
            }
            return Ok((audio, codec));
        }
        _ => "Audio",
    };
    Ok((probe.read()?, codec))
}

pub fn lyrics(audio: &TaggedFile) -> Option<&str> {
    audio
        .primary_tag()
        .into_iter()
        .chain(audio.tags())
        .flat_map(|tag| tag.items())
        .find_map(|item| match item.value() {
            ItemValue::Text(text) if field_of(item.key()) == Some("lyrics") => Some(text.as_str()),
            _ => None,
        })
}

const FIELDS: [(&str, ItemKey); 8] = [
    ("title", ItemKey::TrackTitle),
    ("artist", ItemKey::TrackArtist),
    ("album", ItemKey::AlbumTitle),
    ("track", ItemKey::TrackNumber),
    ("year", ItemKey::RecordingDate),
    ("genre", ItemKey::Genre),
    ("comment", ItemKey::Comment),
    ("lyrics", ItemKey::Lyrics),
];

// Keep the original keys for indexed writes. Share aliases with the add-tag editor.
const ALIASES: &[(&str, &[&str])] = &[
    (
        "lyrics",
        &[
            "LYRICS",
            "UNSYNCEDLYRICS",
            "UNSYNCED LYRICS",
            "UNSYNCED_LYRICS",
            "USLT",
            "©LYR",
        ],
    ),
    ("title", &["TITLE", "TIT2", "©NAM"]),
    ("artist", &["ARTIST", "TPE1", "©ART"]),
    ("album", &["ALBUM", "TALB", "©ALB"]),
    ("track", &["TRACK", "TRACKNUMBER", "TRCK", "TRKN"]),
    ("year", &["DATE", "YEAR", "TDRC", "TYER", "©DAY"]),
    ("genre", &["GENRE", "TCON", "©GEN"]),
    ("comment", &["COMMENT", "COMM", "©CMT"]),
];

fn field_of(key: &ItemKey) -> Option<&'static str> {
    match key {
        ItemKey::Year => Some("year"),
        ItemKey::Unknown(name) => ALIASES
            .iter()
            .find(|(_, names)| names.iter().any(|n| n.eq_ignore_ascii_case(name.trim())))
            .map(|(field, _)| *field),
        _ => FIELDS
            .iter()
            .find(|(_, k)| k == key)
            .map(|(field, _)| *field),
    }
}

#[derive(Serialize)]
pub struct Metadata {
    primary: String,
    keys: HashMap<&'static str, String>,
    aliases: &'static [(&'static str, &'static [&'static str])],
    rows: Vec<Row>,
}

#[derive(Serialize)]
struct Row {
    tag: String,
    index: usize,
    key: String,
    value: String,
    editable: bool,
    field: Option<&'static str>,
}

fn key_name(key: &ItemKey, kind: TagType) -> String {
    key.map_key(kind, true)
        .map(str::to_owned)
        .unwrap_or_else(|| format!("{key:?}"))
}

fn editable(audio: &TaggedFile, kind: TagType, item: &TagItem) -> bool {
    matches!(item.value(), ItemValue::Text(_))
        && kind != TagType::Id3v1
        && audio.supports_tag_type(kind)
        && item.key().map_key(kind, true).is_some()
        && !(audio.file_type() == FileType::Flac && kind == TagType::Id3v2)
}

fn companion(tag: &Tag) -> Tag {
    let mut other = tag.clone();
    other.clear();
    other
}

pub fn metadata(audio: &TaggedFile) -> Metadata {
    let primary = audio.primary_tag_type();
    let mut rows = Vec::new();
    for tag in audio.tags() {
        let kind = tag.tag_type();
        let name = format!("{kind:?}");
        for (index, item) in tag.items().enumerate() {
            let value = match item.value() {
                ItemValue::Text(s) | ItemValue::Locator(s) => s.clone(),
                ItemValue::Binary(b) => format!("二进制 · {} B", b.len()),
            };
            let field = field_of(item.key());
            rows.push(Row {
                tag: name.clone(),
                index,
                key: key_name(item.key(), kind),
                value,
                editable: editable(audio, kind, item),
                field,
            });
        }
        if tag.has_format_specific_items() {
            let other = companion(tag);
            let mut add = |key, value| {
                rows.push(Row {
                    tag: name.clone(),
                    index: rows.len(),
                    key,
                    value,
                    editable: false,
                    field: None,
                })
            };
            match kind {
                TagType::Id3v2 => {
                    for frame in Id3v2Tag::from(other) {
                        let value = match &frame {
                            Frame::Binary(b) => format!("二进制 · {} B", b.data.len()),
                            Frame::UserText(t) => format!("{} · {}", t.description, t.content),
                            _ => "格式专用帧".into(),
                        };
                        add(frame.id().as_str().into(), value);
                    }
                }
                TagType::Mp4Ilst => {
                    for atom in Ilst::from(other) {
                        add(format!("{:?}", atom.ident()), "格式专用数据".into());
                    }
                }
                _ => add(name.clone(), "格式专用数据".into()),
            }
        }
    }
    let name = format!("{primary:?}");
    rows.sort_by_key(|r| r.tag != name);
    Metadata {
        primary: name,
        aliases: ALIASES,
        keys: FIELDS
            .iter()
            .map(|(f, k)| (*f, key_name(k, primary)))
            .collect(),
        rows,
    }
}

#[derive(Deserialize, Default)]
pub struct Edits {
    pub changes: Vec<Change>,
    pub additions: Vec<(String, String)>,
    pub artwork: Option<Artwork>,
}

#[derive(Deserialize)]
pub struct Change {
    pub tag: String,
    pub index: usize,
    pub value: Option<String>,
}

#[derive(Deserialize)]
pub struct Artwork {
    pub path: Option<String>,
    pub hash: Option<String>,
}

fn new_item(kind: TagType, key: &str, value: String) -> Result<TagItem> {
    let key = key.trim();
    ensure!(
        !key.is_empty() && !key.contains('\0') && !value.contains('\0'),
        "标签名为空或含无效字符"
    );
    if kind == TagType::VorbisComments {
        ensure!(
            key.bytes().all(|c| (32..=125).contains(&c) && c != b'=')
                && !matches!(
                    key.to_ascii_uppercase().as_str(),
                    "METADATA_BLOCK_PICTURE" | "COVERART"
                ),
            "无效的 Vorbis 标签名"
        );
    }
    // Both halves of the ID3/MP4 number pair map to the same native key.
    let mapped = FIELDS
        .iter()
        .find(|(_, k)| key_name(k, kind).eq_ignore_ascii_case(key))
        .map(|(_, k)| k.clone())
        .unwrap_or_else(|| ItemKey::from_key(kind, key));
    Ok(TagItem::new(mapped, ItemValue::Text(value)))
}

pub fn apply(path: &Path, audio: &mut TaggedFile, edits: Edits) -> Result<()> {
    let primary = audio.primary_tag_type();
    let mut changed = Vec::new();
    let mut changes: HashMap<_, _> = edits
        .changes
        .into_iter()
        .map(|c| ((c.tag, c.index), c.value))
        .collect();
    for tag in audio.tags() {
        let kind = tag.tag_type();
        let name = format!("{kind:?}");
        if !changes.keys().any(|(t, _)| t == &name) {
            continue;
        }
        // Keep the companion tag, picture list, order and language descriptors intact.
        let mut updated = tag.clone();
        updated.retain(|_| false);
        for (index, item) in tag.items().enumerate() {
            let Some(value) = changes.remove(&(name.clone(), index)) else {
                updated.push_unchecked(item.clone());
                continue;
            };
            ensure!(editable(audio, kind, item), "只读标签不能修改");
            if let Some(value) = value {
                ensure!(!value.contains('\0'), "标签值含无效字符");
                let mut next = TagItem::new(item.key().clone(), ItemValue::Text(value));
                next.set_lang(*item.lang());
                next.set_description(item.description().into());
                updated.push_unchecked(next);
            }
        }
        changed.push(updated);
    }
    ensure!(changes.is_empty(), "原始标签已变化，请重新打开");
    let mut edit_tag = |kind| {
        if !changed.iter().any(|t| t.tag_type() == kind) {
            changed.push(audio.tag(kind).cloned().unwrap_or_else(|| Tag::new(kind)));
        }
        changed.iter().position(|t| t.tag_type() == kind).unwrap()
    };
    let target = if !edits.additions.is_empty()
        || edits.artwork.as_ref().is_some_and(|a| a.path.is_some())
    {
        Some(edit_tag(primary))
    } else {
        None
    };
    let old = cover::embedded(audio)
        .filter(|(_, _, p)| matches!(p.pic_type(), PictureType::CoverFront | PictureType::Other));
    let remove = if edits.artwork.is_some() {
        old.map(|(kind, i, _)| (edit_tag(kind), i))
    } else {
        None
    };
    if let Some((tag, i)) = remove {
        changed[tag].remove_picture(i);
    }
    if let Some(index) = target {
        let tag = &mut changed[index];
        for (key, value) in edits.additions {
            tag.push_unchecked(new_item(primary, &key, value)?);
        }
        if let Some(Artwork {
            path: Some(file),
            hash,
        }) = edits.artwork
        {
            let bytes = fs::read(file)?;
            ensure!(
                hash == Some(format!("{:x}", Sha256::digest(&bytes))),
                "所选封面已变化，请重新选择"
            );
            let format = image::guess_format(&bytes)?;
            let kind = if primary == TagType::Mp4Ilst {
                PictureType::Other
            } else {
                PictureType::CoverFront
            };
            let pic = Picture::new_unchecked(
                kind,
                Some(MimeType::from_str(format.to_mime_type())),
                None,
                bytes,
            );
            let mut others = Vec::new();
            while !tag.pictures().is_empty() {
                others.push(tag.remove_picture(0));
            }
            tag.push_picture(pic);
            for p in others {
                tag.push_picture(p);
            }
        }
    }
    for tag in changed {
        if tag.tag_type() == TagType::Id3v2 {
            ensure!(
                audio.file_type() != FileType::Flac,
                "FLAC 中的 ID3v2 为只读"
            );
            Id3v2Tag::from(tag.clone()).save_to_path(path, WriteOptions::default())?;
        } else {
            tag.save_to_path(path, WriteOptions::default())?;
        }
        audio.insert_tag(tag);
    }
    Ok(())
}

#[derive(Hash, PartialEq, Eq)]
enum Entry<'a> {
    Item(&'a TagItem),
    Picture(u8, &'a str, &'a [u8]),
    Companion(Vec<u8>),
}

fn snapshot(audio: &TaggedFile) -> Result<HashMap<(String, Entry<'_>), usize>> {
    let mut counts = HashMap::new();
    for tag in audio.tags() {
        let kind = tag.tag_type();
        let mut count = |entry| *counts.entry((format!("{kind:?}"), entry)).or_default() += 1;
        for item in tag.items() {
            if kind == TagType::VorbisComments
                && item.key() == &ItemKey::EncoderSoftware
                && item.value().is_empty()
            {
                continue;
            }
            count(Entry::Item(item));
        }
        for pic in tag.pictures() {
            count(Entry::Picture(
                pic.pic_type().as_u8(),
                pic.description().unwrap_or_default(),
                pic.data(),
            ));
        }
        if tag.has_format_specific_items() {
            let mut bytes = Vec::new();
            companion(tag).dump_to(&mut bytes, WriteOptions::default())?;
            count(Entry::Companion(bytes));
        }
    }
    Ok(counts)
}

pub fn verify(expected: &TaggedFile, actual: &TaggedFile) -> Result<()> {
    let a = expected.properties();
    let b = actual.properties();
    ensure!(
        expected.file_type() == actual.file_type()
            && a.sample_rate() == b.sample_rate()
            && a.channels() == b.channels()
            && a.bit_depth() == b.bit_depth()
            && a.duration().abs_diff(b.duration()).as_millis() <= 50,
        "音频属性校验失败"
    );
    let wanted = snapshot(expected)?;
    let found = snapshot(actual)?;
    ensure!(
        wanted == found
            && lyrics(expected) == lyrics(actual)
            && cover::embedded(expected).map(|(_, _, p)| p.data())
                == cover::embedded(actual).map(|(_, _, p)| p.data()),
        "标签或封面无法无损写入此格式"
    );
    Ok(())
}
