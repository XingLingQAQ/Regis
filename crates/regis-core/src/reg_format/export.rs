use crate::{Hive, RegError, RegResult, RegValueData};

use super::{RegDocument, RegOperation};

pub fn export_reg_v5(document: &RegDocument) -> RegResult<String> {
    let mut output = String::from("Windows Registry Editor Version 5.00\r\n");
    for operation in &document.operations {
        validate_operation(operation)?;
        let path = operation.path();
        match operation {
            RegOperation::CreateKey { .. } => output.push_str(&format!("\r\n[{path}]\r\n")),
            RegOperation::DeleteKey { .. } => output.push_str(&format!("\r\n[-{path}]\r\n")),
            RegOperation::SetValue { value, .. } => {
                let name = reg_name(&value.name);
                let data = reg_data(&value.data);
                output.push_str(&format!("\r\n[{path}]\r\n{name}={data}\r\n"));
            }
            RegOperation::DeleteValue { name, .. } => {
                output.push_str(&format!("\r\n; Delete value only; the target key must already exist.\r\n[{path}]\r\n{}=-\r\n", reg_name(name)));
            }
        }
    }
    Ok(output)
}

pub fn export_reg_v5_utf16(document: &RegDocument) -> RegResult<Vec<u8>> {
    let text = export_reg_v5(document)?;
    Ok([0xFF, 0xFE]
        .into_iter()
        .chain(text.encode_utf16().flat_map(u16::to_le_bytes))
        .collect())
}

fn reg_name(name: &str) -> String {
    if name.is_empty() {
        "@".into()
    } else {
        quoted_reg(name)
    }
}

fn quoted_reg(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

fn canonical_string(data: &RegValueData) -> Option<String> {
    let units = match data {
        RegValueData::Sz(units) | RegValueData::ExpandSz(units) => units,
        _ => return None,
    };
    let body = units.strip_suffix(&[0])?;
    if body.contains(&0) {
        return None;
    }
    String::from_utf16(body).ok()
}

fn reg_data(data: &RegValueData) -> String {
    if let RegValueData::Sz(_) = data
        && let Some(text) = canonical_string(data)
        && !text.chars().any(char::is_control)
    {
        return quoted_reg(&text);
    }
    if let RegValueData::Dword(value) = data {
        return format!("dword:{value:08x}");
    }
    let prefix = if data.reg_type().code() == 3 {
        "hex:".into()
    } else {
        format!("hex({:x}):", data.reg_type().code())
    };
    let bytes = data.to_raw();
    let mut output = prefix;
    for (index, byte) in bytes.iter().enumerate() {
        if index > 0 {
            if index % 24 == 0 {
                output.push_str(",\\\r\n  ");
            } else {
                output.push(',');
            }
        }
        output.push_str(&format!("{byte:02x}"));
    }
    output
}

/// CMD batch syntax; unrepresentable strings/types return Unsupported instead of changing bytes.
pub fn export_reg_exe(document: &RegDocument) -> RegResult<String> {
    let mut output = String::from("@echo off\r\nsetlocal DisableDelayedExpansion\r\n");
    for operation in &document.operations {
        validate_operation(operation)?;
        let path = cmd_quote(&operation.path().to_string())?;
        let command = match operation {
            RegOperation::CreateKey { .. } => format!("reg.exe add {path} /f"),
            RegOperation::DeleteKey { .. } => format!("reg.exe delete {path} /f"),
            RegOperation::DeleteValue { name, .. } => {
                format!("reg.exe delete {path} {} /f", cmd_name(name)?)
            }
            RegOperation::SetValue { value, .. } => {
                let data = match &value.data {
                    RegValueData::Dword(n) => n.to_string(),
                    RegValueData::Qword(n) => n.to_string(),
                    RegValueData::Binary(bytes) | RegValueData::None(bytes) => bytes.iter().map(|b| format!("{b:02x}")).collect(),
                    RegValueData::Sz(_) | RegValueData::ExpandSz(_) => canonical_string(&value.data)
                        .ok_or_else(|| RegError::Unsupported("reg.exe cannot preserve malformed UTF-16 or string terminators; use .reg or PowerShell export".into()))?,
                    _ => return Err(RegError::Unsupported(format!("reg.exe export of {}; use .reg or PowerShell export", value.reg_type()))),
                };
                format!(
                    "reg.exe add {path} {} /t {} /d {} /f",
                    cmd_name(&value.name)?,
                    value.reg_type(),
                    cmd_quote(&data)?
                )
            }
        };
        output.push_str(&command);
        output.push_str("\r\nif errorlevel 1 exit /b 1\r\n");
    }
    output.push_str("endlocal\r\n");
    Ok(output)
}

fn cmd_name(name: &str) -> RegResult<String> {
    if name.is_empty() {
        Ok("/ve".into())
    } else {
        Ok(format!("/v {}", cmd_quote(name)?))
    }
}

fn cmd_quote(text: &str) -> RegResult<String> {
    if text.contains(['"', '\r', '\n', '\0']) {
        return Err(RegError::Unsupported(
            "CMD export cannot safely quote double quotes or line breaks".into(),
        ));
    }
    let text = text.replace('%', "%%");
    // CommandLineToArgvW consumes backslashes immediately before the closing quote.
    let trailing = text.chars().rev().take_while(|c| *c == '\\').count();
    Ok(format!("\"{text}{}\"", "\\".repeat(trailing)))
}

/// PowerShell imports an embedded UTF-16 .reg payload to retain arbitrary registry bytes.
pub fn export_powershell(document: &RegDocument) -> RegResult<String> {
    let bytes = export_reg_v5_utf16(document)?;
    let payload = bytes
        .iter()
        .map(u8::to_string)
        .collect::<Vec<_>>()
        .join(",");
    Ok(format!(
        "$ErrorActionPreference = 'Stop'\r\n\
         $regisFile = Join-Path ([System.IO.Path]::GetTempPath()) (([guid]::NewGuid().ToString()) + '.reg')\r\n\
         try {{\r\n\
         \x20 [System.IO.File]::WriteAllBytes($regisFile, [byte[]]@({payload}))\r\n\
         \x20 & reg.exe import $regisFile\r\n\
         \x20 if ($LASTEXITCODE -ne 0) {{ throw \"Registry import failed with exit code $LASTEXITCODE\" }}\r\n\
         }} finally {{\r\n\
         \x20 if (Test-Path -LiteralPath $regisFile) {{ Remove-Item -LiteralPath $regisFile -ErrorAction Stop }}\r\n\
         }}\r\n"
    ))
}

fn validate_operation(operation: &RegOperation) -> RegResult<()> {
    let path = operation.path();
    if matches!(path.hive(), Hive::NativeNt | Hive::OfflineHive) {
        return Err(RegError::Unsupported(format!(
            ".reg cannot address {}",
            path.hive()
        )));
    }
    if path.subkey().contains(['\r', '\n', ']']) {
        return Err(RegError::Unsupported(
            "key path cannot be represented by a .reg section".into(),
        ));
    }
    if matches!(operation, RegOperation::DeleteKey { .. }) {
        super::parser::require_mutable_key(path)?;
    }
    let name = match operation {
        RegOperation::SetValue { value, .. } => Some(&value.name),
        RegOperation::DeleteValue { name, .. } => Some(name),
        _ => None,
    };
    if name.is_some_and(|name| name.contains(['\0', '\r', '\n'])) {
        return Err(RegError::Unsupported(
            "value name cannot be represented in .reg syntax".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{RegPath, RegType, RegValue, reg_format::parse_reg};

    #[test]
    fn stored_and_exported_key_names_preserve_exact_units() {
        for leaf in ["Space ", "Wide\u{3000}", "A;B", "A#B", "#;\"Quoted ", "  "] {
            let path = RegPath::parse(r"HKCU\Software")
                .unwrap()
                .join(leaf)
                .unwrap();
            let json = serde_json::to_string(&path).unwrap();
            let decoded: RegPath = serde_json::from_str(&json).unwrap();
            assert_eq!(decoded.subkey(), path.subkey());
            for op in [
                RegOperation::CreateKey { path: path.clone() },
                RegOperation::DeleteKey { path: path.clone() },
            ] {
                let doc = RegDocument {
                    operations: vec![op],
                };
                let round = parse_reg(&export_reg_v5_utf16(&doc).unwrap()).unwrap();
                assert_eq!(
                    round.operations[0]
                        .path()
                        .subkey()
                        .encode_utf16()
                        .collect::<Vec<_>>(),
                    path.subkey().encode_utf16().collect::<Vec<_>>()
                );
            }
        }
        let doc =
            parse_reg(b"Windows Registry Editor Version 5.00\n[HKCU\\A;# ] ; outside").unwrap();
        assert_eq!(doc.operations[0].path().subkey(), "A;# ");
    }

    #[test]
    fn delete_value_round_trip_does_not_create_missing_keys() {
        use crate::{reg_format::compute_import_diff, snapshot::KeySnapshot};
        let path = RegPath::parse(r"HKCU\Acme\Child").unwrap();
        let delete = RegOperation::DeleteValue {
            path: path.clone(),
            name: "old".into(),
        };
        let doc = RegDocument {
            operations: vec![delete.clone()],
        };
        let round = parse_reg(&export_reg_v5_utf16(&doc).unwrap()).unwrap();
        assert_eq!(round, doc);
        for baseline in [
            vec![],
            vec![KeySnapshot::new(path.clone(), vec![], vec![]).unwrap()],
            vec![
                KeySnapshot::new(
                    path.clone(),
                    vec![RegValue::new("old", RegValueData::Dword(5))],
                    vec![],
                )
                .unwrap(),
            ],
        ] {
            assert_eq!(
                compute_import_diff(&baseline, &doc).unwrap(),
                compute_import_diff(&baseline, &round).unwrap()
            );
        }
        let explicit = RegDocument {
            operations: vec![RegOperation::CreateKey { path }, delete],
        };
        assert_eq!(
            parse_reg(&export_reg_v5_utf16(&explicit).unwrap()).unwrap(),
            explicit
        );
    }

    #[test]
    fn all_types_round_trip_as_exact_bytes() {
        let path = RegPath::parse(r"HKCU\Test").unwrap();
        for code in 0..16 {
            for bytes in [
                vec![],
                vec![0],
                vec![0, 0xD8],
                vec![1, 2, 3, 4],
                vec![0xFE; 100],
            ] {
                let document = RegDocument {
                    operations: vec![RegOperation::SetValue {
                        path: path.clone(),
                        value: RegValue::new(
                            "a\"\\b",
                            RegValueData::from_raw(RegType::from_code(code), bytes.clone()),
                        ),
                    }],
                };
                let parsed = parse_reg(&export_reg_v5_utf16(&document).unwrap()).unwrap();
                let RegOperation::SetValue { value, .. } = &parsed.operations[1] else {
                    panic!()
                };
                assert_eq!(value.data.to_raw(), bytes);
                assert_eq!(value.reg_type().code(), code);
                assert_eq!(value.name, "a\"\\b");
            }
        }
    }

    #[test]
    fn shell_exports_are_explicit_about_loss_and_quoting() {
        let mut document = RegDocument {
            operations: vec![RegOperation::SetValue {
                path: RegPath::parse(r"HKCU\Test").unwrap(),
                value: RegValue::new("", RegValueData::string("%PATH% & !not-expanded!")),
            }],
        };
        let cmd = export_reg_exe(&document).unwrap();
        assert!(cmd.contains("/ve /t REG_SZ"));
        assert!(cmd.contains("%%PATH%%"));
        assert!(cmd.contains("DisableDelayedExpansion"));
        let RegOperation::SetValue { value, .. } = &mut document.operations[0] else {
            panic!()
        };
        value.data = RegValueData::Sz(vec![0xD800]);
        assert!(export_reg_exe(&document).is_err());
        assert!(
            export_powershell(&document)
                .unwrap()
                .contains("[byte[]]@(255,254,")
        );
    }
}
