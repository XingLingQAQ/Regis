pub fn hive_label(path: &str) -> &str {
    let path = path.strip_prefix(r"\\").map_or(path, |remote| {
        remote.split_once('\\').map_or(remote, |(_, path)| path)
    });
    let root = path.split('\\').next().expect("path component");
    match root {
        "HKEY_LOCAL_MACHINE" => "HKLM",
        "HKEY_CURRENT_USER" => "HKCU",
        "HKEY_CLASSES_ROOT" => "HKCR",
        "HKEY_USERS" => "HKU",
        "HKEY_CURRENT_CONFIG" => "HKCC",
        _ => root,
    }
}

use regis_core::RegValueData;

pub fn value_preview(data: &RegValueData) -> String {
    match data {
        RegValueData::Sz(units) | RegValueData::ExpandSz(units) | RegValueData::Link(units) => {
            display_units(units.strip_suffix(&[0]).unwrap_or(units))
        }
        RegValueData::MultiSz(lines) => lines
            .iter()
            .map(|line| display_units(line))
            .collect::<Vec<_>>()
            .join(" · "),
        RegValueData::Dword(n) | RegValueData::DwordBigEndian(n) => format!("0x{n:08x} ({n})"),
        RegValueData::Qword(n) => format!("0x{n:016x} ({n})"),
        _ => data.display_escaped(),
    }
}

fn display_units(units: &[u16]) -> String {
    char::decode_utf16(units.iter().copied())
        .map(|c| match c {
            Ok('\0') => "\\0".to_owned(),
            Ok('\n') => "\\n".to_owned(),
            Ok('\r') => "\\r".to_owned(),
            Ok('\t') => "\\t".to_owned(),
            Ok(c) => c.to_string(),
            Err(error) => format!("\\u{{{:04X}}}", error.unpaired_surrogate()),
        })
        .collect()
}

pub fn byte_size(bytes: usize) -> String {
    if bytes >= 1_048_576 {
        format!("{:.1} MB", bytes as f64 / 1_048_576.0)
    } else if bytes >= 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}
