use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::{Hive, RegError, RegPath, RegResult, RegValueData};

static GUID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\{[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\}")
        .expect("constant GUID regex")
});

static REG_PATH_PREFIX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:^|[\s\x22'(\[])(?:(?:Computer|计算机)\\)?((?:HKEY_LOCAL_MACHINE|HKEY_CURRENT_USER|HKEY_CLASSES_ROOT|HKEY_USERS|HKEY_CURRENT_CONFIG|HKLM|HKCU|HKCR|HKU|HKCC)\\[^\r\n\x22'\]]+)",
    )
    .expect("constant registry path regex")
});

pub fn extract_guids(text: &str) -> Vec<String> {
    GUID.find_iter(text)
        .map(|m| m.as_str().to_ascii_uppercase())
        .collect()
}

pub fn parse_clsid_jump(text: &str) -> Option<RegPath> {
    GUID.find(text).map(|m| {
        RegPath::root(Hive::Hkcr)
            .join(&format!(r"CLSID\{}", m.as_str().to_ascii_uppercase()))
            .expect("GUID contains no path separators")
    })
}

pub fn parse_registry_path_jump(text: &str) -> Option<RegPath> {
    let trimmed = text.trim().trim_matches('"').trim_matches('\'');
    if let Ok(path) = RegPath::parse(trimmed)
        && !path.subkey().is_empty()
    {
        return Some(path);
    }
    let captures = REG_PATH_PREFIX.captures(text)?;
    let raw = captures.get(1)?.as_str().trim_end_matches(['\\', ';', ',', '.', ')']);
    let path = RegPath::parse(raw).ok()?;
    (!path.subkey().is_empty()).then_some(path)
}

/// Replace all literal occurrences of `find` with `replace` in string-typed
/// registry values (`REG_SZ`, `REG_EXPAND_SZ`, `REG_MULTI_SZ`). Returns `None`
/// for non-string types, empty `find`, or when nothing changed.
pub fn replace_string_value_data(
    data: &RegValueData,
    find: &str,
    replace: &str,
    case_sensitive: bool,
) -> Option<RegValueData> {
    if find.is_empty() {
        return None;
    }
    let pattern = if case_sensitive {
        None
    } else {
        Some(
            regex::RegexBuilder::new(&regex::escape(find))
                .case_insensitive(true)
                .build()
                .ok()?,
        )
    };
    let replace_str = |input: &str| -> Option<String> {
        if let Some(re) = &pattern {
            if !re.is_match(input) {
                return None;
            }
            Some(re.replace_all(input, regex::NoExpand(replace)).into_owned())
        } else if input.contains(find) {
            Some(input.replace(find, replace))
        } else {
            None
        }
    };
    match data {
        RegValueData::Sz(units) | RegValueData::ExpandSz(units) => {
            let has_nul = units.last() == Some(&0);
            let body = if has_nul {
                &units[..units.len() - 1]
            } else {
                units.as_slice()
            };
            let text = String::from_utf16(body).ok()?;
            let updated = replace_str(&text)?;
            let mut out: Vec<u16> = updated.encode_utf16().collect();
            if has_nul {
                out.push(0);
            }
            Some(if matches!(data, RegValueData::Sz(_)) {
                RegValueData::Sz(out)
            } else {
                RegValueData::ExpandSz(out)
            })
        }
        RegValueData::MultiSz(lines) => {
            let mut changed = false;
            let mut updated_lines = Vec::with_capacity(lines.len());
            for line in lines {
                let text = String::from_utf16(line).ok()?;
                if let Some(next) = replace_str(&text) {
                    changed = true;
                    updated_lines.push(next.encode_utf16().collect());
                } else {
                    updated_lines.push(line.clone());
                }
            }
            changed.then_some(RegValueData::MultiSz(updated_lines))
        }
        _ => None,
    }
}

/// Generate a conflict-free name for copy/paste in the same registry key:
/// `base`, `base - 副本`, `base - 副本 (2)`, ...
pub fn unique_copy_name(base: &str, exists: impl Fn(&str) -> bool) -> String {
    if !exists(base) {
        return base.to_owned();
    }
    let stem = if base.is_empty() { "默认" } else { base };
    let first = format!("{stem} - 副本");
    if !exists(&first) {
        return first;
    }
    for n in 2_usize.. {
        let candidate = format!("{stem} - 副本 ({n})");
        if !exists(&candidate) {
            return candidate;
        }
    }
    unreachable!()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SidInfo {
    pub sid: String,
    pub account: Option<String>,
}

pub fn decode_sid(text: &str) -> RegResult<SidInfo> {
    let parts: Vec<&str> = text.split('-').collect();
    if parts.len() < 3 || !parts[0].eq_ignore_ascii_case("S") || parts[1] != "1" || parts.len() > 18
    {
        return Err(RegError::parse(
            "SID must use revision 1 and contain 0–15 subauthorities",
        ));
    }
    let authority = parts[2]
        .parse::<u64>()
        .map_err(|e| RegError::parse(e.to_string()))?;
    if authority > 0xFFFF_FFFF_FFFF {
        return Err(RegError::parse("SID authority exceeds 48 bits"));
    }
    let mut sid = format!("S-1-{authority}");
    for part in &parts[3..] {
        let value = part
            .parse::<u32>()
            .map_err(|e| RegError::parse(e.to_string()))?;
        sid.push_str(&format!("-{value}"));
    }
    let account = match sid.as_str() {
        "S-1-0-0" => Some("Nobody"),
        "S-1-1-0" => Some("Everyone"),
        "S-1-2-0" => Some("Local"),
        "S-1-2-1" => Some("Console Logon"),
        "S-1-3-0" => Some("Creator Owner"),
        "S-1-3-1" => Some("Creator Group"),
        "S-1-5-2" => Some("Network"),
        "S-1-5-4" => Some("Interactive"),
        "S-1-5-6" => Some("Service"),
        "S-1-5-7" => Some("Anonymous Logon"),
        "S-1-5-9" => Some("Enterprise Domain Controllers"),
        "S-1-5-10" => Some("Principal Self"),
        "S-1-5-11" => Some("Authenticated Users"),
        "S-1-5-12" => Some("Restricted Code"),
        "S-1-5-18" => Some("LocalSystem"),
        "S-1-5-19" => Some("LocalService"),
        "S-1-5-20" => Some("NetworkService"),
        "S-1-5-32-544" => Some("Administrators"),
        "S-1-5-32-545" => Some("Users"),
        "S-1-5-32-546" => Some("Guests"),
        "S-1-5-32-547" => Some("Power Users"),
        "S-1-5-32-551" => Some("Backup Operators"),
        "S-1-5-32-555" => Some("Remote Desktop Users"),
        "S-1-15-2-1" => Some("All Application Packages"),
        "S-1-16-4096" => Some("Low Integrity"),
        "S-1-16-8192" => Some("Medium Integrity"),
        "S-1-16-12288" => Some("High Integrity"),
        "S-1-16-16384" => Some("System Integrity"),
        _ => None,
    };
    Ok(SidInfo {
        sid,
        account: account.map(str::to_owned),
    })
}

pub fn decode_filetime(ticks: u64) -> String {
    let seconds = ticks / 10_000_000;
    let days = (seconds / 86_400) as i64 - 134_774;
    let (year, month, day) = civil_from_unix_days(days);
    let within_day = seconds % 86_400;
    let hour = within_day / 3600;
    let minute = within_day / 60 % 60;
    let second = within_day % 60;
    let year = if year <= 9999 {
        format!("{year:04}")
    } else {
        format!("+{year:06}")
    };
    let fraction = ticks % 10_000_000;
    let suffix = if fraction == 0 {
        "Z".to_owned()
    } else {
        format!(".{fraction:07}Z")
    };
    format!("{year}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}{suffix}")
}

fn civil_from_unix_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = month_prime + if month_prime < 10 { 3 } else { -9 };
    (year + i64::from(month <= 2), month, day)
}

pub fn decode_rot13(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            'a'..='z' => char::from(b'a' + (c as u8 - b'a' + 13) % 26),
            'A'..='Z' => char::from(b'A' + (c as u8 - b'A' + 13) % 26),
            _ => c,
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MuiReference {
    pub module: String,
    pub resource_id: i32,
}

pub fn parse_mui_ref(text: &str) -> RegResult<MuiReference> {
    let body = text
        .trim()
        .strip_prefix('@')
        .ok_or_else(|| RegError::parse("MUI reference must start with @"))?;
    let (module, resource_id) = body
        .rsplit_once(',')
        .ok_or_else(|| RegError::parse("MUI reference needs a resource ID"))?;
    if module.trim().is_empty() || module.contains('\0') {
        return Err(RegError::parse("MUI module is empty or contains NUL"));
    }
    Ok(MuiReference {
        module: module.trim().to_owned(),
        resource_id: resource_id
            .trim()
            .parse::<i32>()
            .map_err(|e| RegError::parse(e.to_string()))?,
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvPreview {
    pub text: String,
    pub unresolved: Vec<String>,
}

/// The resolver supplies the environment; no process-global reads or recursive expansion.
pub fn expand_env_preview(
    text: &str,
    mut resolve: impl FnMut(&str) -> Option<String>,
) -> EnvPreview {
    let mut result = String::new();
    let mut unresolved = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find('%') {
        result.push_str(&rest[..start]);
        let tail = &rest[start + 1..];
        let Some(end) = tail.find('%') else {
            result.push_str(&rest[start..]);
            rest = "";
            break;
        };
        let name = &tail[..end];
        match resolve(name) {
            Some(value) => result.push_str(&value),
            None => {
                result.push('%');
                result.push_str(name);
                result.push('%');
                unresolved.push(name.to_owned());
            }
        }
        rest = &tail[end + 1..];
    }
    result.push_str(rest);
    EnvPreview {
        text: result,
        unresolved,
    }
}

pub fn summarize_sddl(sddl: &str) -> RegResult<Vec<String>> {
    if !sddl.is_ascii() {
        return Err(RegError::parse("SDDL summary requires ASCII SDDL"));
    }
    let mut sections = Vec::new();
    let mut depth = 0_i32;
    let bytes = sddl.as_bytes();
    for (i, &byte) in bytes.iter().enumerate() {
        match byte {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth < 0 {
                    return Err(RegError::parse("unbalanced SDDL parentheses"));
                }
            }
            b':' if depth == 0 && i > 0 && matches!(bytes[i - 1], b'O' | b'G' | b'D' | b'S') => {
                sections.push(i - 1)
            }
            _ => {}
        }
    }
    if depth != 0 || sections.first() != Some(&0) {
        return Err(RegError::parse("invalid SDDL sections or parentheses"));
    }
    let mut result = Vec::new();
    for (index, &start) in sections.iter().enumerate() {
        let end = sections.get(index + 1).copied().unwrap_or(sddl.len());
        let body = &sddl[start + 2..end];
        match bytes[start] {
            b'O' => result.push(format!("Owner: {}", trustee(body))),
            b'G' => result.push(format!("Group: {}", trustee(body))),
            section => {
                let label = if section == b'D' { "DACL" } else { "SACL" };
                let (flags, aces) = match body.find('(') {
                    Some(start) => (&body[..start], &body[start..]),
                    None => (body, ""),
                };
                let mut rest = flags;
                while !rest.is_empty() {
                    if let Some(tail) = rest
                        .strip_prefix("AI")
                        .or_else(|| rest.strip_prefix("AR"))
                        .or_else(|| rest.strip_prefix('P'))
                    {
                        rest = tail;
                    } else {
                        break;
                    }
                }
                if !rest.is_empty() && !(flags == "NO_ACCESS_CONTROL" && aces.is_empty()) {
                    result.push(format!(
                        "{label}: unrecognized ACL syntax (not evaluated): {body}"
                    ));
                    continue;
                }
                if aces.is_empty() {
                    let meaning = if flags == "NO_ACCESS_CONTROL" {
                        "null ACL (unrestricted)"
                    } else if section == b'D' {
                        "empty ACL (no access granted)"
                    } else {
                        "empty ACL"
                    };
                    result.push(format!("{label}: {meaning}; flags={flags}"));
                } else {
                    result.push(format!("{label}: flags={flags}"));
                    summarize_aces(aces, &mut result)?;
                }
            }
        }
    }
    Ok(result)
}

fn summarize_aces(mut text: &str, result: &mut Vec<String>) -> RegResult<()> {
    while !text.is_empty() {
        let body = text
            .strip_prefix('(')
            .ok_or_else(|| RegError::parse("expected SDDL ACE"))?;
        let mut depth = 1;
        let mut end = None;
        for (i, c) in body.char_indices() {
            if c == '(' {
                depth += 1;
            }
            if c == ')' {
                depth -= 1;
            }
            if depth == 0 {
                end = Some(i);
                break;
            }
        }
        let end = end.ok_or_else(|| RegError::parse("unterminated SDDL ACE"))?;
        let ace = &body[..end];
        let fields: Vec<&str> = ace.splitn(7, ';').collect();
        if fields.len() < 6 {
            return Err(RegError::parse("SDDL ACE needs six fields"));
        }
        if fields.len() > 6 || !fields[3].is_empty() || !fields[4].is_empty() {
            result.push(format!("Extended ACE (not evaluated): ({ace})"));
        } else {
            let effect = match fields[0] {
                "A" => "Allow",
                "D" => "Deny",
                "AU" => "Audit",
                other => other,
            };
            let rights = match fields[2] {
                "KA" | "GA" => "full control",
                "KR" | "GR" => "read",
                "KW" | "GW" => "write",
                "KX" | "GX" => "execute/read",
                "RC" => "read permissions",
                "WD" => "change permissions",
                "WO" => "take ownership",
                other => other,
            };
            result.push(format!(
                "{effect} {}: {rights}; flags={}",
                trustee(fields[5]),
                fields[1]
            ));
        }
        text = &body[end + 1..];
    }
    Ok(())
}

fn trustee(value: &str) -> &str {
    match value {
        "SY" => "LocalSystem",
        "BA" => "Administrators",
        "BU" => "Users",
        "WD" => "Everyone",
        "AU" => "Authenticated Users",
        "CO" => "Creator Owner",
        "LS" => "LocalService",
        "NS" => "NetworkService",
        other => other,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TimeInterpretation {
    UnixTimestamp(String),
    Filetime(String),
}

pub fn interpret_time(data: &crate::RegValueData) -> Option<TimeInterpretation> {
    match data {
        crate::RegValueData::Dword(seconds) => Some(TimeInterpretation::UnixTimestamp(
            decode_unix_timestamp(*seconds),
        )),
        crate::RegValueData::Qword(ticks) => {
            Some(TimeInterpretation::Filetime(decode_filetime(*ticks)))
        }
        _ => None,
    }
}

pub fn decode_unix_timestamp(seconds: u32) -> String {
    let (year, month, day) = civil_from_unix_days(i64::from(seconds / 86_400));
    let time = seconds % 86_400;
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        time / 3600,
        time / 60 % 60,
        time % 60
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorType {
    U8,
    U16,
    U32,
    U64,
    Filetime,
    Guid,
    Sid,
    Utf16 { units: usize },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CursorValue {
    Integer { bits: u8, value: u64 },
    Filetime(String),
    Guid(String),
    Sid(SidInfo),
    Utf16(Vec<u16>),
}

pub fn decode_cursor(bytes: &[u8], offset: usize, kind: CursorType) -> RegResult<CursorValue> {
    let tail = bytes
        .get(offset..)
        .ok_or_else(|| RegError::parse("cursor is outside the binary data"))?;
    let take = |length| {
        tail.get(..length)
            .ok_or_else(|| RegError::parse(format!("cursor decoding needs {length} bytes")))
    };
    let integer = |length| -> RegResult<u64> {
        let mut value = [0; 8];
        value[..length].copy_from_slice(take(length)?);
        Ok(u64::from_le_bytes(value))
    };
    match kind {
        CursorType::U8 | CursorType::U16 | CursorType::U32 | CursorType::U64 => {
            let length = match kind {
                CursorType::U8 => 1,
                CursorType::U16 => 2,
                CursorType::U32 => 4,
                _ => 8,
            };
            Ok(CursorValue::Integer {
                bits: (length * 8) as u8,
                value: integer(length)?,
            })
        }
        CursorType::Filetime => Ok(CursorValue::Filetime(decode_filetime(integer(8)?))),
        CursorType::Guid => {
            let b = take(16)?;
            Ok(CursorValue::Guid(format!(
                "{{{:08X}-{:04X}-{:04X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}}}",
                u32::from_le_bytes([b[0], b[1], b[2], b[3]]),
                u16::from_le_bytes([b[4], b[5]]),
                u16::from_le_bytes([b[6], b[7]]),
                b[8],
                b[9],
                b[10],
                b[11],
                b[12],
                b[13],
                b[14],
                b[15]
            )))
        }
        CursorType::Sid => {
            let header = take(8)?;
            if header[0] != 1 || header[1] > 15 {
                return Err(RegError::parse(
                    "binary SID requires revision 1 and at most 15 subauthorities",
                ));
            }
            let data = take(8 + usize::from(header[1]) * 4)?;
            let authority =
                u64::from_be_bytes([0, 0, data[2], data[3], data[4], data[5], data[6], data[7]]);
            let mut sid = format!("S-1-{authority}");
            for part in data[8..].chunks_exact(4) {
                sid.push_str(&format!(
                    "-{}",
                    u32::from_le_bytes([part[0], part[1], part[2], part[3]])
                ));
            }
            Ok(CursorValue::Sid(decode_sid(&sid)?))
        }
        CursorType::Utf16 { units } => {
            let length = units
                .checked_mul(2)
                .ok_or_else(|| RegError::parse("UTF-16 selection length overflows"))?;
            Ok(CursorValue::Utf16(crate::model::utf16_units(take(length)?)))
        }
    }
}

#[cfg(test)]
mod cursor_tests {
    use super::*;
    use crate::RegValueData;

    #[test]
    fn time_interpretations_obey_registry_type() {
        assert_eq!(
            interpret_time(&RegValueData::Dword(0)),
            Some(TimeInterpretation::UnixTimestamp(
                "1970-01-01T00:00:00Z".into()
            ))
        );
        assert_eq!(decode_unix_timestamp(u32::MAX), "2106-02-07T06:28:15Z");
        assert!(matches!(
            interpret_time(&RegValueData::Qword(0)),
            Some(TimeInterpretation::Filetime(_))
        ));
        assert!(interpret_time(&RegValueData::Binary(vec![0; 8])).is_none());
        assert!(interpret_time(&RegValueData::DwordBigEndian(0)).is_none());
    }

    #[test]
    fn cursor_reads_little_endian_at_offset_and_rejects_truncation() {
        for (kind, size) in [
            (CursorType::U8, 1),
            (CursorType::U16, 2),
            (CursorType::U32, 4),
            (CursorType::U64, 8),
            (CursorType::Filetime, 8),
            (CursorType::Guid, 16),
            (CursorType::Utf16 { units: 2 }, 4),
        ] {
            let mut data = vec![0; size + 1];
            data[1] = 1;
            assert!(decode_cursor(&data, 1, kind).is_ok());
            for length in 0..size {
                assert!(decode_cursor(&data[..length], 0, kind).is_err());
            }
            assert!(decode_cursor(&data, usize::MAX, kind).is_err());
        }
        assert_eq!(
            decode_cursor(&[0, 1, 2], 1, CursorType::U16).unwrap(),
            CursorValue::Integer {
                bits: 16,
                value: 513
            }
        );
        assert_eq!(
            decode_cursor(&[0, 0xD8, 0, 0], 0, CursorType::Utf16 { units: 2 }).unwrap(),
            CursorValue::Utf16(vec![0xD800, 0])
        );
        assert!(decode_cursor(&[], 0, CursorType::Utf16 { units: usize::MAX }).is_err());
    }

    #[test]
    fn binary_guid_and_sid_layouts() {
        let guid = [
            0x78, 0x56, 0x34, 0x12, 0xCD, 0xAB, 0x21, 0x43, 0x98, 0x76, 0x12, 0x34, 0x56, 0x78,
            0x90, 0xAB,
        ];
        assert_eq!(
            decode_cursor(&guid, 0, CursorType::Guid).unwrap(),
            CursorValue::Guid("{12345678-ABCD-4321-9876-1234567890AB}".into())
        );
        let sid = [1, 1, 0, 0, 0, 0, 0, 5, 18, 0, 0, 0];
        assert_eq!(
            decode_cursor(&sid, 0, CursorType::Sid).unwrap(),
            CursorValue::Sid(decode_sid("S-1-5-18").unwrap())
        );
        for length in 0..sid.len() {
            assert!(decode_cursor(&sid[..length], 0, CursorType::Sid).is_err());
        }
        assert!(decode_cursor(&[1, 16, 0, 0, 0, 0, 0, 5], 0, CursorType::Sid).is_err());
        assert!(decode_cursor(&[2, 0, 0, 0, 0, 0, 0, 5], 0, CursorType::Sid).is_err());
        assert_eq!(
            decode_cursor(&[1, 0, 0, 0, 0, 0, 0, 5], 0, CursorType::Sid).unwrap(),
            CursorValue::Sid(SidInfo {
                sid: "S-1-5".into(),
                account: None
            })
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clsid_jump_only_accepts_braced_complete_guids() {
        let guid = "{12345678-abcd-4321-9876-1234567890ab}";
        assert_eq!(extract_guids(&format!("{guid} broken {{xyz}}")).len(), 1);
        assert_eq!(
            parse_clsid_jump(guid).unwrap().to_string(),
            r"HKEY_CLASSES_ROOT\CLSID\{12345678-ABCD-4321-9876-1234567890AB}"
        );
        assert!(parse_clsid_jump("12345678-abcd-4321-9876-1234567890ab").is_none());
    }

    #[test]
    fn known_and_unknown_sids_are_distinct() {
        assert_eq!(
            decode_sid("S-1-5-18").unwrap().account.as_deref(),
            Some("LocalSystem")
        );
        assert_eq!(
            decode_sid("S-1-5-32-544").unwrap().account.as_deref(),
            Some("Administrators")
        );
        assert!(
            decode_sid("S-1-5-21-123-456-789-1001")
                .unwrap()
                .account
                .is_none()
        );
        for invalid in [
            "S-2-5-18",
            "S-1",
            "S-1-5-4294967296",
            "S-1-281474976710656-1",
        ] {
            assert!(decode_sid(invalid).is_err());
        }
    }

    #[test]
    fn filetime_epoch_leap_day_and_subseconds() {
        assert_eq!(decode_filetime(0), "1601-01-01T00:00:00Z");
        assert_eq!(
            decode_filetime(116_444_736_000_000_000),
            "1970-01-01T00:00:00Z"
        );
        assert_eq!(
            decode_filetime(125_962_560_000_000_000),
            "2000-02-29T00:00:00Z"
        );
        assert_eq!(
            decode_filetime(116_444_736_000_000_001),
            "1970-01-01T00:00:00.0000001Z"
        );
        assert_eq!(decode_filetime(u64::MAX), "+060056-05-28T05:36:10.9551615Z");
    }

    #[test]
    fn rot13_preserves_unicode_and_is_involutive() {
        let text = r"C:\Users\测试\Explorer.exe";
        assert_eq!(decode_rot13("HfreNffvfg"), "UserAssist");
        assert_eq!(decode_rot13(&decode_rot13(text)), text);
    }

    #[test]
    fn mui_and_nonrecursive_environment_preview() {
        let mui = parse_mui_ref(r"@%SystemRoot%\System32\shell32.dll,-100").unwrap();
        assert_eq!(mui.resource_id, -100);
        assert!(parse_mui_ref("@module,not-an-id").is_err());
        let preview = expand_env_preview(r"%SystemRoot%\%missing%\%nested% %", |name| {
            if name.eq_ignore_ascii_case("SystemRoot") {
                Some(r"C:\Windows".into())
            } else if name == "nested" {
                Some("%SystemRoot%".into())
            } else {
                None
            }
        });
        assert_eq!(preview.text, r"C:\Windows\%missing%\%SystemRoot% %");
        assert_eq!(preview.unresolved, ["missing"]);
    }

    #[test]
    fn sddl_unknown_sections_never_claim_an_empty_acl() {
        for value in [
            "D:UNKNOWN",
            "S:INVALID",
            "D:PUNKNOWN",
            "D:NO_ACCESS_CONTROL(A;;KA;;;SY)",
        ] {
            let lines = summarize_sddl(value).unwrap();
            assert!(lines[0].contains("not evaluated"));
            assert!(!lines[0].contains("empty ACL"));
        }
        assert!(summarize_sddl("D:PAI").unwrap()[0].contains("empty ACL"));
    }

    #[test]
    fn sddl_does_not_claim_unknown_aces_are_safe() {
        let lines = summarize_sddl("O:SYG:BAD:P(A;;KA;;;SY)(D;;KW;;;BU)").unwrap();
        assert!(lines.contains(&"Owner: LocalSystem".into()));
        assert!(lines.iter().any(|s| s.contains("Deny Users: write")));
        assert!(summarize_sddl("D:(A;;KA;;;SY").is_err());
        assert!(summarize_sddl("D:").unwrap()[0].contains("no access granted"));
        assert!(summarize_sddl("D:NO_ACCESS_CONTROL").unwrap()[0].contains("unrestricted"));
    }

    #[test]
    fn registry_path_jump_recognizes_hives_and_ignores_file_paths() {
        assert_eq!(
            parse_registry_path_jump(r"HKLM\SOFTWARE\Microsoft\Windows")
                .unwrap()
                .to_string(),
            r"HKEY_LOCAL_MACHINE\SOFTWARE\Microsoft\Windows"
        );
        assert_eq!(
            parse_registry_path_jump(r#""HKEY_CURRENT_USER\Software\Regis""#)
                .unwrap()
                .to_string(),
            r"HKEY_CURRENT_USER\Software\Regis"
        );
        assert_eq!(
            parse_registry_path_jump(r"see HKCR\CLSID\{12345678-1234-1234-1234-1234567890AB};")
                .unwrap()
                .to_string(),
            r"HKEY_CLASSES_ROOT\CLSID\{12345678-1234-1234-1234-1234567890AB}"
        );
        assert!(parse_registry_path_jump(r"C:\Windows\System32\notepad.exe").is_none());
        assert!(parse_registry_path_jump("HKCU").is_none());
    }

    #[test]
    fn replace_string_value_data_supports_sz_expand_and_multisz() {
        let sz = RegValueData::string(r"C:\OldDir\app.exe");
        let replaced = replace_string_value_data(&sz, "olddir", "NewDir", false).unwrap();
        assert_eq!(replaced, RegValueData::string(r"C:\NewDir\app.exe"));
        assert!(replace_string_value_data(&sz, "olddir", "NewDir", true).is_none());

        let expand = RegValueData::ExpandSz("%OLD%\\bin\0".encode_utf16().collect());
        let replaced = replace_string_value_data(&expand, "%OLD%", "$1\\New", true).unwrap();
        assert_eq!(
            replaced,
            RegValueData::ExpandSz("$1\\New\\bin\0".encode_utf16().collect())
        );

        let multi = RegValueData::MultiSz(vec![
            "alpha".encode_utf16().collect(),
            "beta_alpha".encode_utf16().collect(),
        ]);
        let replaced = replace_string_value_data(&multi, "ALPHA", "gamma", false).unwrap();
        assert_eq!(
            replaced,
            RegValueData::MultiSz(vec![
                "gamma".encode_utf16().collect(),
                "beta_gamma".encode_utf16().collect(),
            ])
        );
        assert!(replace_string_value_data(&RegValueData::Dword(42), "42", "99", false).is_none());
    }

    #[test]
    fn unique_copy_name_appends_chinese_copy_suffixes() {
        let mut taken = vec!["Alpha".to_owned(), "Alpha - 副本".to_owned()];
        let next = unique_copy_name("Alpha", |c| {
            taken.iter().any(|t| t.eq_ignore_ascii_case(c))
        });
        assert_eq!(next, "Alpha - 副本 (2)");
        taken.push(next);
        assert_eq!(
            unique_copy_name("Beta", |c| taken.iter().any(|t| t.eq_ignore_ascii_case(c))),
            "Beta"
        );
        assert_eq!(unique_copy_name("", |c| c.is_empty()), "默认 - 副本");
    }
}
