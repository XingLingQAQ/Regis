use crate::{AppError, AppResult};
use regis_core::reg_format::RegDocument;

pub fn parse(bytes: &[u8]) -> AppResult<RegDocument> {
    #[cfg(windows)]
    {
        let header = bytes
            .split(|&b| b == b'\n')
            .find(|line| !line.trim_ascii().is_empty());
        if header.is_some_and(|line| line.trim_ascii().eq_ignore_ascii_case(b"REGEDIT4")) {
            return legacy::parse(bytes);
        }
    }
    Ok(regis_core::reg_format::parse_reg(bytes)?)
}

pub fn export_ansi(document: &RegDocument) -> AppResult<Vec<u8>> {
    #[cfg(windows)]
    {
        legacy::export(document)
    }
    #[cfg(not(windows))]
    {
        let _ = document;
        Err(AppError::Operation(
            "ANSI registry export requires the Windows system code page".into(),
        ))
    }
}

#[cfg(windows)]
mod legacy {
    use super::*;
    use regis_core::{
        RegValueData,
        reg_format::{RegOperation, export_reg_v5, parse_reg},
    };
    use windows_sys::Win32::Globalization::{
        CP_UTF8, GetACP, MB_ERR_INVALID_CHARS, MultiByteToWideChar, WC_ERR_INVALID_CHARS,
        WC_NO_BEST_FIT_CHARS, WideCharToMultiByte,
    };

    fn encode(units: &[u16]) -> AppResult<Vec<u8>> {
        if units.is_empty() {
            return Ok(vec![]);
        }
        String::from_utf16(units).map_err(|e| AppError::Operation(e.to_string()))?;
        let length = i32::try_from(units.len()).map_err(|e| AppError::Operation(e.to_string()))?;
        let code_page = unsafe { GetACP() };
        let mut replaced = 0;
        let (flags, used) = if code_page == CP_UTF8 {
            (WC_ERR_INVALID_CHARS, std::ptr::null_mut())
        } else {
            (WC_NO_BEST_FIT_CHARS, &mut replaced as *mut i32)
        };
        let size = unsafe {
            WideCharToMultiByte(
                code_page,
                flags,
                units.as_ptr(),
                length,
                std::ptr::null_mut(),
                0,
                std::ptr::null(),
                used,
            )
        };
        if size == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let mut bytes = vec![0; size as usize];
        if unsafe {
            WideCharToMultiByte(
                code_page,
                flags,
                units.as_ptr(),
                length,
                bytes.as_mut_ptr(),
                size,
                std::ptr::null(),
                used,
            )
        } == 0
        {
            return Err(std::io::Error::last_os_error().into());
        }
        if replaced != 0 {
            return Err(AppError::Operation(
                "Data is not representable in the system ANSI code page; use export instead of /a"
                    .into(),
            ));
        }
        Ok(bytes)
    }

    fn decode(bytes: &[u8]) -> AppResult<Vec<u16>> {
        if bytes.is_empty() {
            return Ok(vec![]);
        }
        let length = i32::try_from(bytes.len()).map_err(|e| AppError::Operation(e.to_string()))?;
        let size = unsafe {
            MultiByteToWideChar(
                GetACP(),
                MB_ERR_INVALID_CHARS,
                bytes.as_ptr(),
                length,
                std::ptr::null_mut(),
                0,
            )
        };
        if size == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let mut units = vec![0; size as usize];
        if unsafe {
            MultiByteToWideChar(
                GetACP(),
                MB_ERR_INVALID_CHARS,
                bytes.as_ptr(),
                length,
                units.as_mut_ptr(),
                size,
            )
        } == 0
        {
            return Err(std::io::Error::last_os_error().into());
        }
        Ok(units)
    }

    pub(super) fn export(document: &RegDocument) -> AppResult<Vec<u8>> {
        let mut document = document.clone();
        for operation in &mut document.operations {
            if let RegOperation::SetValue { value, .. } = operation
                && matches!(value.data.reg_type().code(), 1 | 2 | 7)
            {
                let bytes = value.data.to_raw();
                if !bytes.len().is_multiple_of(2) {
                    return Err(AppError::Operation(
                        "Malformed UTF-16 data cannot be exported as ANSI".into(),
                    ));
                }
                let units: Vec<_> = bytes
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|b| u16::from_le_bytes(*b))
                    .collect();
                value.data = RegValueData::Raw {
                    reg_type: value.data.reg_type(),
                    bytes: encode(&units)?,
                };
            }
        }
        let text = export_reg_v5(&document)?.replacen(
            "Windows Registry Editor Version 5.00",
            "REGEDIT4",
            1,
        );
        encode(&text.encode_utf16().collect::<Vec<_>>())
    }

    fn hex_string(line: &str) -> bool {
        let mut quoted = false;
        let mut escaped = false;
        for (index, ch) in line.char_indices() {
            if escaped {
                escaped = false;
                continue;
            }
            if quoted && ch == '\\' {
                escaped = true;
                continue;
            }
            if ch == '"' {
                quoted = !quoted;
            }
            if ch == '=' && !quoted {
                let value = line[index + 1..].trim_start().to_ascii_lowercase();
                return ["hex(1):", "hex(2):", "hex(7):"]
                    .iter()
                    .any(|p| value.starts_with(p));
            }
        }
        false
    }

    pub(super) fn parse(bytes: &[u8]) -> AppResult<RegDocument> {
        let text =
            String::from_utf16(&decode(bytes)?).map_err(|e| AppError::Operation(e.to_string()))?;
        let header = text
            .lines()
            .find(|line| !line.trim().is_empty())
            .expect("REGEDIT4 header");
        let text = text.replacen(header, "Windows Registry Editor Version 5.00", 1);
        let mut hex_strings = text
            .lines()
            .map(str::trim_start)
            .filter(|line| line.starts_with(['"', '@']))
            .map(hex_string);
        let mut document = parse_reg(text.as_bytes())?;
        for operation in &mut document.operations {
            match operation {
                RegOperation::SetValue { value, .. } => {
                    if hex_strings.next().expect("parsed value declaration") {
                        let units = decode(&value.data.to_raw())?;
                        value.data = RegValueData::from_raw(
                            value.data.reg_type(),
                            units.into_iter().flat_map(u16::to_le_bytes).collect(),
                        );
                    }
                }
                RegOperation::DeleteValue { .. } => {
                    hex_strings.next();
                }
                _ => {}
            }
        }
        Ok(document)
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use regis_core::{RegPath, RegValue, RegValueData, reg_format::RegOperation};

    #[test]
    fn legacy_ansi_export_roundtrips_string_types_and_binary() {
        let path = RegPath::parse(r"HKCU\Software\Legacy").unwrap();
        for data in [
            RegValueData::string("text"),
            RegValueData::ExpandSz("%TEMP%\0".encode_utf16().collect()),
            RegValueData::MultiSz(vec![
                "one".encode_utf16().collect(),
                "two".encode_utf16().collect(),
            ]),
            RegValueData::Binary(vec![0, 255, 2]),
            RegValueData::Dword(42),
        ] {
            let document = RegDocument {
                operations: vec![RegOperation::SetValue {
                    path: path.clone(),
                    value: RegValue::new("Name", data.clone()),
                }],
            };
            let bytes = export_ansi(&document).unwrap();
            assert!(bytes.starts_with(b"REGEDIT4\r\n"));
            let parsed = parse(&bytes).unwrap();
            let RegOperation::SetValue { value, .. } = parsed.operations.last().unwrap() else {
                panic!()
            };
            assert!(value.data.same_bytes(&data));
        }
    }

    #[test]
    fn legacy_quoted_values_and_continued_hex_are_distinct() {
        let document = parse(
            br#"REGEDIT4
[HKEY_CURRENT_USER\Software\Legacy]
"quoted"="hello"
"hex(2):=name"=hex(2):61,62,\
  63,00
"deleted"=-
"#,
        )
        .unwrap();
        let RegOperation::SetValue { value, .. } = &document.operations[1] else {
            panic!()
        };
        assert_eq!(value.data, RegValueData::string("hello"));
        let RegOperation::SetValue { value, .. } = &document.operations[2] else {
            panic!()
        };
        assert_eq!(
            value.data,
            RegValueData::ExpandSz("abc\0".encode_utf16().collect())
        );
    }

    #[test]
    fn malformed_utf16_is_not_silently_changed_by_ansi_export() {
        let document = RegDocument {
            operations: vec![RegOperation::SetValue {
                path: RegPath::parse(r"HKCU\Software\Legacy").unwrap(),
                value: RegValue::new("Name", RegValueData::Sz(vec![0xd800, 0])),
            }],
        };
        assert!(export_ansi(&document).is_err());
    }
}
