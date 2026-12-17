use anyhow::{ensure, Context, Result};

// A SYLT descriptor and each timed fragment share an ID3 text encoding.
fn text(data: &mut &[u8], encoding: u8, little: &mut bool) -> Result<String> {
    let wide = matches!(encoding, 1 | 2);
    let width = if wide { 2 } else { 1 };
    let end = data
        .chunks_exact(width)
        .position(|s| s.iter().all(|b| *b == 0))
        .context("SYLT 缺少终止符")?
        * width;
    let bytes = &data[..end];
    *data = &data[end + width..];
    if wide {
        let bytes = match bytes {
            [0xff, 0xfe, rest @ ..] => {
                *little = true;
                rest
            }
            [0xfe, 0xff, rest @ ..] => {
                *little = false;
                rest
            }
            _ => bytes,
        };
        let units: Vec<_> = bytes
            .chunks_exact(2)
            .map(|p| {
                if *little {
                    u16::from_le_bytes([p[0], p[1]])
                } else {
                    u16::from_be_bytes([p[0], p[1]])
                }
            })
            .collect();
        Ok(String::from_utf16(&units)?)
    } else if encoding == 0 {
        Ok(bytes.iter().map(|b| *b as char).collect())
    } else {
        Ok(std::str::from_utf8(bytes)?.to_owned())
    }
}

pub fn to_lrc(data: &[u8], hz: u32) -> Result<String> {
    ensure!(
        data.len() >= 7 && data[0] <= 3 && matches!(data[4], 1 | 2),
        "无效的 SYLT 数据"
    );
    let mut rest = &data[6..];
    let mut little = data[0] == 1;
    text(&mut rest, data[0], &mut little)?;
    let mut pieces = Vec::new();
    while !rest.is_empty() {
        let word = text(&mut rest, data[0], &mut little)?;
        let mut ms =
            u32::from_be_bytes(rest.get(..4).context("缺少 SYLT 时间戳")?.try_into()?) as u64;
        rest = &rest[4..];
        if data[4] == 1 {
            let samples = if hz >= 32000 { 1152 } else { 576 };
            ms = ms * samples * 1000 / hz.max(1) as u64;
        }
        pieces.push((ms, word));
    }
    let grouped = pieces.iter().any(|(_, s)| s.contains(['\n', '\r']));
    let mut out = String::new();
    for (ms, word) in pieces {
        let stamp = format!("{:02}:{:02}.{:03}", ms / 60000, ms / 1000 % 60, ms % 1000);
        if word.starts_with(['\n', '\r']) {
            out.push('\n');
        }
        if out.is_empty() || out.ends_with('\n') {
            out.push_str(&format!("[{stamp}]"));
        }
        out.push_str(&format!("<{stamp}>{}", word.trim_matches(['\r', '\n'])));
        if !grouped || word.ends_with(['\n', '\r']) {
            out.push('\n');
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    #[test]
    fn timed_words() {
        let data = b"\x03eng\x02\x01\0one \0\0\0\0\x64two\n\0\0\0\x03\xe8";
        assert_eq!(
            super::to_lrc(data, 44100).unwrap(),
            "[00:00.100]<00:00.100>one <00:01.000>two\n"
        );
        assert!(super::to_lrc(&data[..data.len() - 1], 44100).is_err());
    }
}
