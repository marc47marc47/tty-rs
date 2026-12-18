use crate::{codec, settings::Preset};
use std::collections::HashMap;

pub fn import(input: &[u8]) -> Result<Vec<Preset>, String> {
    if input.len() > 8 * 1024 * 1024 {
        return Err("設定檔超過 8 MB。".into());
    }
    let input = input.strip_prefix(&[239, 187, 191]).unwrap_or(input);
    let utf8 = std::str::from_utf8(input).is_ok();
    let fields: HashMap<usize, &[u8]> = input
        .split(|b| *b == b'\n')
        .filter_map(|line| {
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            let equals = line.iter().position(|b| *b == b'=')?;
            if line.first() != Some(&b'N') {
                return None;
            }
            let key = std::str::from_utf8(&line[1..equals]).ok()?.parse().ok()?;
            Some((key, &line[equals + 1..]))
        })
        .collect();
    let mut rows = vec![];
    for i in 1..=99 {
        let Some(raw) = fields.get(&i) else {
            continue;
        };
        if raw.len() < 2 || raw[1] != b',' || !matches!(raw[0], b'A' | b'H') {
            continue;
        }
        let mut row = Preset {
            name: format!("指令 {i}"),
            order: 0,
            ..Preset::default()
        };
        if let Some(meta) = fields.get(&(i + 100))
            && let (Some(first), Some(last)) = (
                meta.iter().position(|b| *b == b','),
                meta.iter().rposition(|b| *b == b','),
            )
            && last > first
        {
            row.order = String::from_utf8_lossy(&meta[..first]).parse().unwrap_or(0);
            row.enabled = row.order > 0;
            row.delay = String::from_utf8_lossy(&meta[last + 1..])
                .parse()
                .unwrap_or(1000);
            let name = if utf8 {
                String::from_utf8_lossy(&meta[first + 1..last])
            } else {
                encoding_rs::GBK.decode(&meta[first + 1..last]).0
            };
            if !name.is_empty() {
                row.name = traditional(&name);
            }
        }
        let payload = &raw[2..];
        row.hex = raw[0] == b'H' || !payload.is_ascii();
        row.text = if raw[0] == b'H' || !row.hex {
            String::from_utf8_lossy(payload).into_owned()
        } else {
            codec::hex(payload)
        };
        rows.push(row);
    }
    if rows.is_empty() {
        return Err("找不到 SSCOM 的多條指令。".into());
    }
    Ok(rows)
}

#[cfg(windows)]
fn traditional(text: &str) -> String {
    use windows_sys::Win32::Globalization::LCMapStringW;
    let source: Vec<u16> = text.encode_utf16().collect();
    let mut result = vec![0u16; source.len() * 2 + 1];
    // LOCALE_ZH_TW and LCMAP_TRADITIONAL_CHINESE, same mapping as the C# application.
    let count = unsafe {
        LCMapStringW(
            0x404,
            0x04000000,
            source.as_ptr(),
            source.len() as i32,
            result.as_mut_ptr(),
            result.len() as i32,
        )
    };
    let translated = if count > 0 {
        String::from_utf16_lossy(&result[..count as usize])
    } else {
        text.into()
    };
    translated
        .replace("十六進制", "十六進位")
        .replace("數據", "資料")
        .replace("字符串", "字元串")
        .replace("註釋", "註解")
}

#[cfg(not(windows))]
fn traditional(text: &str) -> String {
    text.replace("十六进制", "十六進位")
        .replace("数据", "資料")
        .replace("字符串", "字元串")
        .replace("注释", "註解")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_payload_bytes_are_preserved() {
        let rows = import(include_bytes!("../test/fixtures/sscom51.ini")).unwrap();
        assert_eq!(codec::parse_hex(&rows[0].text).unwrap(), [19, 0, 255, 136]);
        assert_eq!(rows[0].name, "十六進位資料串1");
        assert_eq!(rows[0].order, 1);
        assert_eq!(rows[1].text, "output string");
        assert!(!rows[1].hex);
        assert_eq!(
            codec::parse_hex(&rows[2].text).unwrap(),
            encoding_rs::GBK.encode("欢迎您使用SSCOM!").0.as_ref()
        );
    }
}
