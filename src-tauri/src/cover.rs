use anyhow::Result;
use image::{imageops::FilterType, ImageFormat, ImageReader};
use lofty::{
    file::{TaggedFile, TaggedFileExt},
    picture::{Picture, PictureType},
    tag::TagType,
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    io::Cursor,
    path::{Path, PathBuf},
};

pub fn embedded(audio: &TaggedFile) -> Option<(TagType, usize, &Picture)> {
    audio
        .tags()
        .iter()
        .flat_map(|tag| {
            tag.pictures()
                .iter()
                .enumerate()
                .map(move |(i, p)| (tag.tag_type(), i, p))
        })
        .min_by_key(|(kind, _, p)| {
            (
                match p.pic_type() {
                    PictureType::CoverFront => 0,
                    PictureType::Other => 1,
                    _ => 2,
                },
                *kind != audio.primary_tag_type(),
            )
        })
}

pub fn external(path: &Path) -> Option<PathBuf> {
    let dir = path.parent()?;
    [
        path.with_extension(""),
        dir.join("cover"),
        dir.join("folder"),
        dir.join("front"),
    ]
    .into_iter()
    .flat_map(|base| {
        ["jpg", "jpeg", "png", "webp", "gif", "bmp"].map(|ext| {
            let mut p = base.as_os_str().to_owned();
            p.push(".");
            p.push(ext);
            PathBuf::from(p)
        })
    })
    .find(|p| p.is_file())
}

#[derive(Serialize)]
pub struct Info {
    source: String,
    format: String,
    width: u32,
    height: u32,
    bits: u16,
    size: usize,
    hash: String,
    preview: Vec<u8>,
}

pub fn inspect(bytes: &[u8], source: String) -> Result<Info> {
    let format = image::guess_format(bytes)?;
    let image = image::load_from_memory_with_format(bytes, format)?;
    let mut preview = Cursor::new(Vec::new());
    image
        .thumbnail(560, 560)
        .to_rgb8()
        .write_to(&mut preview, ImageFormat::Jpeg)?;
    Ok(Info {
        source,
        format: format.extensions_str()[0].into(),
        width: image.width(),
        height: image.height(),
        bits: image.color().bits_per_pixel(),
        size: bytes.len(),
        hash: format!("{:x}", Sha256::digest(bytes)),
        preview: preview.into_inner(),
    })
}

pub type Cover = (String, Vec<String>);

pub fn cache(bytes: &[u8], dir: &Path, known: &mut HashMap<String, Cover>) -> Result<Cover> {
    let hash = format!("{:x}", Sha256::digest(bytes));
    if let Some(cached) = known.get(&hash) {
        return Ok(cached.clone());
    }
    let path = dir.join(format!("{hash}.jpg"));
    let image = if path.exists() {
        image::open(&path)?
    } else {
        let image = ImageReader::new(Cursor::new(bytes))
            .with_guessed_format()?
            .decode()?;
        let scaled = if image.width().max(image.height()) > 1024 {
            image.resize(1024, 1024, FilterType::Lanczos3)
        } else {
            image
        };
        let tmp = path.with_extension("tmp");
        scaled.to_rgb8().save_with_format(&tmp, ImageFormat::Jpeg)?;
        std::fs::rename(tmp, &path)?;
        scaled
    };
    let mut bins = HashMap::<u16, [u32; 4]>::new();
    for [r, g, b] in image.thumbnail(72, 72).to_rgb8().pixels().map(|p| p.0) {
        let key = ((r as u16 >> 5) << 6) | ((g as u16 >> 5) << 3) | (b as u16 >> 5);
        let sum = bins.entry(key).or_default();
        sum[0] += r as u32;
        sum[1] += g as u32;
        sum[2] += b as u32;
        sum[3] += 1;
    }
    let mut ranked = bins
        .values()
        .map(|&[r, g, b, n]| {
            let rgb = [r / n, g / n, b / n];
            let max = *rgb.iter().max().unwrap();
            let min = *rgb.iter().min().unwrap();
            ((max - min + 18) * n.isqrt(), rgb)
        })
        .collect::<Vec<_>>();
    ranked.sort_unstable_by(|a, b| b.cmp(a));
    let mut colors: Vec<[u32; 3]> = Vec::new();
    for (_, rgb) in ranked {
        if colors.iter().all(|other| {
            (0..3)
                .map(|i| other[i].abs_diff(rgb[i]).pow(2))
                .sum::<u32>()
                > 2500
        }) {
            colors.push(rgb);
        }
        if colors.len() == 4 {
            break;
        }
    }
    let mut palette = Vec::new();
    for i in 0..4 {
        let rgb = colors[i % colors.len()];
        let mean = rgb.iter().sum::<u32>() as f32 / 3.;
        let [r, g, b] =
            rgb.map(|v| ((v as f32 - mean) * 1.3 + mean * 0.65 + [45., 70., 25., 55.][i]) as u8);
        palette.push(format!("#{r:02x}{g:02x}{b:02x}"));
    }
    let value = (path.to_string_lossy().into_owned(), palette);
    known.insert(hash, value.clone());
    Ok(value)
}

#[cfg(test)]
mod tests {
    #[test]
    fn cache_and_reload_art() {
        let root = std::env::temp_dir().join(format!("aura-cover-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let bytes = include_bytes!("../icons/128x128.png");
        let (path, colors) = super::cache(bytes, &root, &mut Default::default()).unwrap();
        assert_eq!(colors.len(), 4);
        assert!(colors[0] != colors[1]);
        assert_eq!(
            super::cache(bytes, &root, &mut Default::default())
                .unwrap()
                .0,
            path
        );
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
}
