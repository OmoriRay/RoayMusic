use crate::{
    analysis::Report,
    decode::{Reader, Resampler},
    details::blocking,
};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{BufWriter, Read, Seek, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use tauri::{AppHandle, Manager};

#[derive(Serialize)]
pub struct Tools {
    pub exe: PathBuf,
    pub installed: bool,
}

fn directory(app: &AppHandle, custom: Option<String>) -> Result<PathBuf> {
    if let Some(path) = custom {
        let dir = PathBuf::from(path);
        ensure!(dir.is_absolute(), "工具目录必须是绝对路径");
        Ok(dir)
    } else {
        Ok(app.state::<crate::storage::Paths>().data.join("tools"))
    }
}

pub fn inspect(app: &AppHandle, custom: Option<String>) -> Result<Tools> {
    let exe = directory(app, custom)?.join("auCDtect.exe");
    let installed = exe.try_exists()? && exe.metadata()?.is_file();
    Ok(Tools { exe, installed })
}

#[tauri::command]
pub async fn inspect_tools(app: AppHandle, custom_dir: Option<String>) -> Result<Tools, String> {
    blocking(move || inspect(&app, custom_dir)).await
}

#[tauri::command]
pub async fn open_tools_dir(app: AppHandle, custom_dir: Option<String>) -> Result<(), String> {
    blocking(move || {
        let dir = directory(&app, custom_dir)?;
        fs::create_dir_all(&dir)?;
        Command::new("explorer.exe").arg(dir).spawn()?;
        Ok(())
    })
    .await
}

#[derive(Serialize, Deserialize, Default)]
pub struct Outcome {
    pub status: String,
    verdict: Option<String>,
    probability: Option<u8>,
    raw: Option<String>,
    downsampled: bool,
}

impl Outcome {
    pub fn message(status: impl Into<String>) -> Self {
        Self {
            status: status.into(),
            ..Default::default()
        }
    }
}

pub fn skip(report: &Report) -> Option<Outcome> {
    if !report.lossless {
        Some(Outcome::message("有损格式，无需 auCDtect 检测"))
    } else if report.channels != 2 {
        Some(Outcome::message("仅支持立体声，已跳过单声道或多声道音频"))
    } else if report.rate < 44100 {
        Some(Outcome::message("采样率低于 44.1 kHz，已跳过"))
    } else if report.bits.is_none_or(|b| b < 16) {
        Some(Outcome::message("位深未知或小于 16 bit，已跳过"))
    } else {
        None
    }
}

fn parse(output: &str) -> Result<Outcome> {
    for line in output.lines().rev() {
        let upper = line.to_ascii_uppercase();
        let Some((_, tail)) = upper
            .split_once("THIS TRACK LOOKS LIKE ")
            .or_else(|| upper.split_once("CONCLUSION:"))
        else {
            continue;
        };
        let mut words = tail.split_whitespace();
        let Some(kind @ ("CDDA" | "MPEG")) = words.next() else {
            continue;
        };
        let Some(pct) = words.find_map(|s| {
            s.trim_end_matches('.')
                .strip_suffix('%')?
                .parse::<u8>()
                .ok()
        }) else {
            continue;
        };
        if pct <= 100 {
            return Ok(Outcome {
                status: "检测完成".into(),
                verdict: Some(kind.into()),
                probability: Some(pct),
                raw: Some(line.trim().to_owned()),
                downsampled: false,
            });
        }
    }
    bail!(
        "未识别 auCDtect 结论 · {}",
        output.trim().chars().take(240).collect::<String>()
    )
}

fn wav(
    path: &Path,
    report: &Report,
    file: &mut fs::File,
    check: &dyn Fn() -> Result<()>,
) -> Result<()> {
    ensure!(report.rate <= 768000, "采样率过高，无法降采样");
    let mut reader = Reader::for_analysis(path)?;
    let mut out = BufWriter::new(file);
    out.write_all(&[0; 44])?;
    let mut resampler = (report.rate > 44100).then(|| Resampler::new(report.rate, 44100));
    let mut length = 0u32;
    let mut write = |frame: [f32; 2]| -> Result<()> {
        for v in frame {
            out.write_all(&((v * 32768.).round() as i16).to_le_bytes())?;
        }
        length = length.checked_add(4).context("超出 WAV 长度限制")?;
        Ok(())
    };
    while let Some(block) = reader.block(|_| {})? {
        check()?;
        ensure!(
            reader.channels == 2 && reader.rate == report.rate,
            "音频参数已改变"
        );
        if let Some(filter) = &mut resampler {
            filter.push(&block, false, &mut write)?;
        } else {
            for pair in block.chunks_exact(2) {
                write([pair[0], pair[1]])?
            }
        }
    }
    if let Some(filter) = &mut resampler {
        filter.push(&[], true, write)?
    }
    out.rewind()?;
    out.write_all(b"RIFF")?;
    out.write_all(
        &length
            .checked_add(36)
            .context("超出 WAV 长度限制")?
            .to_le_bytes(),
    )?;
    out.write_all(b"WAVEfmt \x10\0\0\0\x01\0\x02\0")?;
    out.write_all(&44100u32.to_le_bytes())?;
    out.write_all(&176400u32.to_le_bytes())?;
    out.write_all(b"\x04\0\x10\0data")?;
    out.write_all(&length.to_le_bytes())?;
    out.flush()?;
    Ok(())
}

fn execute(
    exe: &Path,
    dir: &Path,
    filename: &std::ffi::OsStr,
    check: &dyn Fn() -> Result<()>,
) -> Result<Outcome> {
    // Redirect both streams to a private file so verbose output can't fill a pipe.
    let mut log = tempfile::tempfile_in(dir)?;
    let mut cmd = Command::new(exe);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    check()?;
    let mut child = cmd
        .current_dir(dir)
        .args(["-v", "-m0"])
        .arg(filename)
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log.try_clone()?)
        .spawn()?;
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        let active = check().and_then(|_| {
            ensure!(
                started.elapsed() < Duration::from_secs(60),
                "auCDtect 检测超时（60 秒）"
            );
            Ok(())
        });
        if let Err(error) = active {
            child.kill()?;
            child.wait()?;
            return Err(error);
        }
        std::thread::sleep(Duration::from_millis(80));
    };
    log.rewind()?;
    let mut bytes = Vec::new();
    log.take(1024 * 1024).read_to_end(&mut bytes)?;
    let output = String::from_utf8_lossy(&bytes);
    ensure!(
        status.success(),
        "auCDtect {status} · {}",
        output.chars().take(240).collect::<String>()
    );
    parse(&output)
}

pub fn run(
    exe: &Path,
    dir: &Path,
    path: &Path,
    report: &Report,
    check: &dyn Fn() -> Result<()>,
) -> Result<Outcome> {
    let mut temp = tempfile::Builder::new()
        .prefix("aura-")
        .suffix(".wav")
        .tempfile_in(dir)?;
    wav(path, report, temp.as_file_mut(), check)?;
    let temp = temp.into_temp_path();
    // Pass just the ASCII basename even if the cache or user profile contains Unicode.
    let result = execute(exe, dir, temp.file_name().unwrap(), check);
    temp.close()?;
    let mut outcome = result?;
    outcome.downsampled = report.rate != 44100 || report.bits != Some(16);
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn console_and_task_manager_verdicts() -> Result<()> {
        let cd = parse("auCDtect\r\nThis track looks like CDDA with probability 100%\r\n")?;
        assert_eq!(cd.verdict.as_deref(), Some("CDDA"));
        assert_eq!(cd.probability, Some(100));
        let mp = parse("File: example.wav\nConclusion: MPEG 93%\n")?;
        assert_eq!(mp.verdict.as_deref(), Some("MPEG"));
        assert_eq!(mp.probability, Some(93));
        assert_eq!(parse("Conclusion: CDDA 100%")?.probability, Some(100));
        assert!(parse("Conclusion: MPEG 102%").is_err());
        assert!(parse("MPEG analysis 50%").is_err());
        Ok(())
    }

    #[test]
    fn sinc_preserves_passband_and_rejects_alias_across_blocks() -> Result<()> {
        let mut filter = Resampler::new(96000, 44100);
        let mut result = Vec::new();
        let pcm: Vec<_> = (0..9600)
            .flat_map(|i| {
                [1000., 30000.]
                    .map(|hz| (2. * std::f64::consts::PI * i as f64 * hz / 96000.).sin() as f32)
            })
            .collect();
        let mut collect = |p| {
            result.push(p);
            Ok(())
        };
        for part in pcm.chunks(254) {
            filter.push(part, false, &mut collect)?
        }
        filter.push(&[], true, collect)?;
        assert_eq!(result.len(), 4410);
        for (i, frame) in result.iter().enumerate().take(4370).skip(40) {
            let expected = (2. * std::f64::consts::PI * i as f64 * 1000. / 44100.).sin() as f32;
            assert!((frame[0] - expected).abs() < 0.001);
            assert!(frame[1].abs() < 0.001);
        }
        Ok(())
    }
}
