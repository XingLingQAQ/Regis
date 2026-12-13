use crate::{RegError, RegPath, RegResult, RegType, RegValue, RegValueData, model::utf16_units};

use super::{RegDocument, RegOperation};

pub fn parse_reg(bytes: &[u8]) -> RegResult<RegDocument> {
    parse_reg_v5(bytes)
}

pub fn parse_reg_v5(bytes: &[u8]) -> RegResult<RegDocument> {
    let text = if let Some(bytes) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        if !bytes.len().is_multiple_of(2) {
            return Err(RegError::parse("UTF-16LE file has an odd byte count"));
        }
        String::from_utf16(&utf16_units(bytes)).map_err(|e| RegError::parse(e.to_string()))?
    } else {
        let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
        std::str::from_utf8(bytes)
            .map_err(|e| RegError::parse(e.to_string()))?
            .to_owned()
    };
    let mut lines = text.lines().enumerate();
    let (header_line, header) = lines
        .find(|(_, line)| !line.trim().is_empty())
        .ok_or_else(|| RegError::parse("missing .reg header"))?;
    if !header
        .trim()
        .eq_ignore_ascii_case("Windows Registry Editor Version 5.00")
    {
        return Err(at_line(
            header_line + 1,
            "expected Windows Registry Editor Version 5.00",
        ));
    }
    let mut document = RegDocument::default();
    let mut section = Section::None;
    while let Some((index, line)) = lines.next() {
        let mut logical = strip_comment(line)
            .map_err(|e| with_line(e, index + 1))?
            .trim()
            .to_owned();
        if logical.is_empty() {
            continue;
        }
        while logical.ends_with('\\') {
            logical.pop();
            let next = loop {
                let (line_index, line) = lines
                    .next()
                    .ok_or_else(|| at_line(index + 1, "dangling continuation"))?;
                let line = strip_comment(line)
                    .map_err(|e| with_line(e, line_index + 1))?
                    .trim();
                if !line.is_empty() {
                    break line;
                }
            };
            logical.push_str(next);
        }
        parse_line(&logical, &mut section, &mut document).map_err(|e| with_line(e, index + 1))?;
    }
    section.finish(&mut document);
    Ok(document)
}

enum Section {
    None,
    Key(RegPath, usize),
    Deleted,
}

impl Section {
    fn finish(&self, document: &mut RegDocument) {
        // A deletion-only section selects an existing key. An explicit
        // separate empty section is still a CreateKey operation.
        if let Self::Key(_, start) = self {
            let values = &document.operations[*start + 1..];
            if !values.is_empty()
                && values
                    .iter()
                    .all(|op| matches!(op, RegOperation::DeleteValue { .. }))
            {
                document.operations.remove(*start);
            }
        }
    }
}

fn parse_line(line: &str, section: &mut Section, document: &mut RegDocument) -> RegResult<()> {
    if let Some(header) = line.strip_prefix('[') {
        section.finish(document);
        let header = header
            .strip_suffix(']')
            .ok_or_else(|| RegError::parse("unterminated key section"))?;
        if let Some(path) = header.strip_prefix('-') {
            let path = RegPath::parse_stored(path)?;
            require_mutable_key(&path)?;
            document.operations.push(RegOperation::DeleteKey { path });
            *section = Section::Deleted;
        } else {
            let path = RegPath::parse_stored(header)?;
            document
                .operations
                .push(RegOperation::CreateKey { path: path.clone() });
            *section = Section::Key(path, document.operations.len() - 1);
        }
        return Ok(());
    }
    let path = match section {
        Section::Key(path, _) => path.clone(),
        Section::None => return Err(RegError::parse("value appears before a key section")),
        Section::Deleted => return Err(RegError::parse("value appears in a deleted key section")),
    };
    let (name, tail) = if let Some(tail) = line.strip_prefix('@') {
        (String::new(), tail)
    } else {
        parse_quoted(line)?
    };
    let data = tail
        .trim_start()
        .strip_prefix('=')
        .ok_or_else(|| RegError::parse("expected = after value name"))?
        .trim();
    if data == "-" {
        document
            .operations
            .push(RegOperation::DeleteValue { path, name });
    } else {
        let data = parse_data(data)?;
        document.operations.push(RegOperation::SetValue {
            path,
            value: RegValue::new(name, data),
        });
    }
    Ok(())
}

fn parse_data(text: &str) -> RegResult<RegValueData> {
    if text.starts_with('"') {
        let (string, tail) = parse_quoted(text)?;
        if !tail.trim().is_empty() {
            return Err(RegError::parse("unexpected characters after string"));
        }
        return Ok(RegValueData::string(&string));
    }
    let (kind, body) = text
        .split_once(':')
        .ok_or_else(|| RegError::parse("expected quoted string, dword:, or hex:"))?;
    if kind.eq_ignore_ascii_case("dword") {
        let digits = body.trim();
        if digits.is_empty() || digits.len() > 8 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(RegError::parse("DWORD needs 1–8 hexadecimal digits"));
        }
        let value = u32::from_str_radix(digits, 16).map_err(|e| RegError::parse(e.to_string()))?;
        return Ok(RegValueData::Dword(value));
    }
    let kind = kind.to_ascii_lowercase();
    let reg_type = if kind == "hex" {
        RegType::Binary
    } else if let Some(code) = kind.strip_prefix("hex(").and_then(|s| s.strip_suffix(')')) {
        RegType::from_code(
            u32::from_str_radix(code, 16).map_err(|e| RegError::parse(e.to_string()))?,
        )
    } else {
        return Err(RegError::parse(format!("unknown data type: {kind}")));
    };
    let body = body.trim();
    let mut bytes = Vec::new();
    if !body.is_empty() {
        for byte in body.split(',') {
            let byte = byte.trim();
            if byte.len() != 2 || !byte.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(RegError::parse(format!("invalid hex byte: {byte:?}")));
            }
            bytes.push(u8::from_str_radix(byte, 16).map_err(|e| RegError::parse(e.to_string()))?);
        }
    }
    Ok(RegValueData::from_raw(reg_type, bytes))
}

fn parse_quoted(text: &str) -> RegResult<(String, &str)> {
    let body = text
        .strip_prefix('"')
        .ok_or_else(|| RegError::parse("expected quoted value name"))?;
    let mut output = String::new();
    let mut chars = body.char_indices();
    while let Some((i, character)) = chars.next() {
        match character {
            '"' => return Ok((output, &body[i + 1..])),
            '\\' => {
                let (_, escaped) = chars
                    .next()
                    .ok_or_else(|| RegError::parse("unterminated escape"))?;
                match escaped {
                    '\\' | '"' => output.push(escaped),
                    _ => {
                        // Unknown escapes remain literal rather than losing a path separator.
                        output.push('\\');
                        output.push(escaped);
                    }
                }
            }
            other => output.push(other),
        }
    }
    Err(RegError::parse("unterminated quoted string"))
}

fn strip_comment(line: &str) -> RegResult<&str> {
    let section = line.trim_start();
    if section.starts_with('[') {
        let end = section
            .find(']')
            .ok_or_else(|| RegError::parse("unterminated key section"))?;
        let tail = section[end + 1..].trim_start();
        if !tail.is_empty() && !tail.starts_with(['#', ';']) {
            return Err(RegError::parse("unexpected text after key section"));
        }
        return Ok(&section[..=end]);
    }
    let mut quoted = false;
    let mut escaped = false;
    for (index, character) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match character {
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            ';' | '#' if !quoted => return Ok(&line[..index]),
            '\0' => return Err(RegError::parse("NUL in .reg syntax")),
            _ => {}
        }
    }
    Ok(line)
}

pub(super) fn require_mutable_key(path: &RegPath) -> RegResult<()> {
    if path.subkey().is_empty() {
        return Err(RegError::InvalidPath(format!(
            "cannot delete or rename a hive root: {path}"
        )));
    }
    Ok(())
}

fn at_line(line: usize, message: impl Into<String>) -> RegError {
    RegError::ParseError {
        line,
        message: message.into(),
    }
}

fn with_line(error: RegError, line: usize) -> RegError {
    match error {
        RegError::ParseError { message, .. } => at_line(line, message),
        RegError::InvalidPath(message) => at_line(line, message),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn continuations_deletions_comments_and_escapes() {
        let text = concat!(
            "Windows Registry Editor Version 5.00\r\n\r\n",
            "[HKCU\\Software\\Acme]\r\n",
            "\"Bytes\"=hex:01,02,\\\r\n ; continuation comment\r\n 03,ff\r\n",
            "\"Dword\"=DWORD:ffffffff\r\n",
            "@=\"a;#b\\\\c\\\"d\"\r\n",
            "\"Old\"=- ; delete\r\n",
            "[-HKCU\\Software\\Gone]\r\n"
        );
        let doc = parse_reg(text.as_bytes()).unwrap();
        assert_eq!(doc.operations.len(), 6);
        let RegOperation::SetValue { value, .. } = &doc.operations[1] else {
            panic!()
        };
        assert_eq!(value.data, RegValueData::Binary(vec![1, 2, 3, 255]));
        assert!(
            matches!(&doc.operations[4], RegOperation::DeleteValue { name, .. } if name == "Old")
        );
        assert!(matches!(doc.operations[5], RegOperation::DeleteKey { .. }));
    }

    #[test]
    fn typed_hex_is_lossless_even_for_malformed_payloads() {
        let text = "Windows Registry Editor Version 5.00\n[HKCU\\Test]\n\"s\"=hex(2):00,d8\n\"m\"=hex(7):41,00,00,00\n\"q\"=hex(b):ff,ff,ff,ff,ff,ff,ff,ff\n\"u\"=hex(1234):ff";
        let doc = parse_reg(text.as_bytes()).unwrap();
        let RegOperation::SetValue { value, .. } = &doc.operations[1] else {
            panic!()
        };
        assert_eq!(value.data, RegValueData::ExpandSz(vec![0xD800]));
        let RegOperation::SetValue { value, .. } = &doc.operations[3] else {
            panic!()
        };
        assert_eq!(value.data, RegValueData::Qword(u64::MAX));
    }

    #[test]
    fn utf16le_bom_and_utf8_bom() {
        let text = "Windows Registry Editor Version 5.00\n[HKCU\\测试]\n@=\"你好\"";
        let utf16: Vec<u8> = [0xFF, 0xFE]
            .into_iter()
            .chain(text.encode_utf16().flat_map(u16::to_le_bytes))
            .collect();
        assert_eq!(
            parse_reg(&utf16).unwrap(),
            parse_reg(text.as_bytes()).unwrap()
        );
        let utf8: Vec<u8> = [0xEF, 0xBB, 0xBF].into_iter().chain(text.bytes()).collect();
        assert_eq!(
            parse_reg(&utf8).unwrap(),
            parse_reg(text.as_bytes()).unwrap()
        );
        assert!(parse_reg(&[0xFF, 0xFE, 1]).is_err());
    }

    #[test]
    fn bad_input_is_not_silently_dropped() {
        for line in [
            "\"v\"=hex:ff,gg",
            "\"v\"=hex:ff,\\",
            "\"v\"=dword:100000000",
            "\"v\"=\"unterminated",
            "[-HKCU]",
            "[-HKCU\\Test]\n\"v\"=-",
        ] {
            let error = parse_reg(
                format!("Windows Registry Editor Version 5.00\n[HKCU\\Test]\n{line}").as_bytes(),
            )
            .unwrap_err();
            assert!(matches!(
                error,
                RegError::ParseError { line: 3, .. } | RegError::ParseError { line: 4, .. }
            ));
        }
    }
}
