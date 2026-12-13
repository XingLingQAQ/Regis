use super::state::InspectorField;
use regis_core::{RegType, RegValue, RegValueData};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DraftEditor {
    Text(String),
    Number {
        hex: String,
        unsigned: String,
        signed: String,
    },
    Multi(Vec<String>),
    Bytes(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InspectorDraft {
    pub path: String,
    pub original: RegValue,
    pub value: RegValue,
    pub editor: DraftEditor,
    pub filetime: Option<String>,
    pub environment_preview: Option<String>,
    pub dirty: bool,
    pub submitting: bool,
    pub error: Option<String>,
    pub submit_error: Option<String>,
}

impl InspectorDraft {
    pub fn new(path: String, value: RegValue) -> Self {
        let editor = editor_for(&value.data);
        let filetime = filetime(&value.data);
        Self {
            path,
            original: value.clone(),
            value,
            editor,
            filetime,
            environment_preview: None,
            dirty: false,
            submitting: false,
            error: None,
            submit_error: None,
        }
    }
    pub fn reset(&mut self) {
        *self = Self::new(self.path.clone(), self.original.clone());
    }
    pub fn finish_apply(&mut self, result: Result<(), String>) {
        assert!(
            self.submitting,
            "an edit must be submitted before it completes"
        );
        self.submitting = false;
        match result {
            Ok(()) => {
                self.original = self.value.clone();
                self.dirty = false;
                self.submit_error = None;
            }
            Err(error) => self.submit_error = Some(error),
        }
    }
    pub fn update_environment(&mut self, variables: &std::collections::BTreeMap<String, String>) {
        if self.value.reg_type() == RegType::ExpandSz
            && let DraftEditor::Text(text) = &self.editor
        {
            self.environment_preview = Some(
                regis_core::decoder::expand_env_preview(text, |name| {
                    variables
                        .iter()
                        .find(|(key, _)| key.eq_ignore_ascii_case(name))
                        .map(|(_, value)| value.clone())
                })
                .text,
            );
        }
    }
    pub fn number(&self) -> Option<u64> {
        match self.value.data {
            RegValueData::Dword(n) | RegValueData::DwordBigEndian(n) => Some(n as u64),
            RegValueData::Qword(n) => Some(n),
            _ => None,
        }
    }
    pub fn buffer(&self, field: InspectorField) -> &str {
        match (&self.editor, field) {
            (DraftEditor::Text(s), InspectorField::Text)
            | (DraftEditor::Bytes(s), InspectorField::Binary) => s,
            (DraftEditor::Number { hex, .. }, InspectorField::Hex) => hex,
            (DraftEditor::Number { unsigned, .. }, InspectorField::Unsigned) => unsigned,
            (DraftEditor::Number { signed, .. }, InspectorField::Signed) => signed,
            (DraftEditor::Multi(lines), InspectorField::MultiLine(i)) => &lines[i],
            _ => unreachable!("field must belong to the active editor"),
        }
    }
    fn buffer_mut(&mut self, field: InspectorField) -> &mut String {
        match (&mut self.editor, field) {
            (DraftEditor::Text(s), InspectorField::Text)
            | (DraftEditor::Bytes(s), InspectorField::Binary) => s,
            (DraftEditor::Number { hex, .. }, InspectorField::Hex) => hex,
            (DraftEditor::Number { unsigned, .. }, InspectorField::Unsigned) => unsigned,
            (DraftEditor::Number { signed, .. }, InspectorField::Signed) => signed,
            (DraftEditor::Multi(lines), InspectorField::MultiLine(i)) => &mut lines[i],
            _ => unreachable!("field must belong to the active editor"),
        }
    }
    pub fn edit(&mut self, field: InspectorField, text: String) {
        self.submit_error = None;
        *self.buffer_mut(field) = text;
        let result = self.parse(field);
        match result {
            Ok(data) => {
                self.filetime = filetime(&data);
                self.value.data = data;
                self.error = None;
                self.dirty = !self.original.data.same_bytes(&self.value.data);
                if matches!(self.editor, DraftEditor::Number { .. }) {
                    let text = std::mem::take(self.buffer_mut(field));
                    self.editor = editor_for(&self.value.data);
                    *self.buffer_mut(field) = text;
                }
            }
            Err(error) => {
                self.error = Some(error);
                self.dirty = true;
            }
        }
    }
    fn parse(&self, field: InspectorField) -> Result<RegValueData, String> {
        let kind = self.original.reg_type();
        match &self.editor {
            DraftEditor::Text(text) => {
                if text.contains('\0') {
                    return Err("字符串包含 NUL；草稿尚未保存，请移除该字符后重试。".into());
                }
                let bytes = text
                    .encode_utf16()
                    .chain([0])
                    .flat_map(u16::to_le_bytes)
                    .collect();
                Ok(RegValueData::from_raw(kind, bytes))
            }
            DraftEditor::Number { .. } => {
                let n = parse_number(kind, field, self.buffer(field))?;
                let width = if kind == RegType::Qword { 8 } else { 4 };
                let mut bytes = n.to_le_bytes()[..width].to_vec();
                if kind == RegType::DwordBigEndian {
                    bytes.reverse();
                }
                Ok(RegValueData::from_raw(kind, bytes))
            }
            DraftEditor::Multi(lines) => parse_multi(lines),
            DraftEditor::Bytes(text) => {
                let bytes = text
                    .split_whitespace()
                    .map(|part| {
                        if part.len() != 2 {
                            return Err("每个字节需为两位十六进制数，并以空格分隔。".to_owned());
                        }
                        u8::from_str_radix(part, 16)
                            .map_err(|_| format!("无效字节 {part}；请输入 00–FF。"))
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(RegValueData::from_raw(kind, bytes))
            }
        }
    }
    pub fn toggle_bit(&mut self, bit: u8) {
        assert!(
            bit < if self.value.reg_type() == RegType::Qword {
                64
            } else {
                32
            }
        );
        if let Some(n) = self.number() {
            let next = n ^ (1_u64 << bit);
            self.edit(InspectorField::Unsigned, next.to_string());
        }
    }
    pub fn add_line(&mut self) {
        if let DraftEditor::Multi(lines) = &mut self.editor {
            lines.push(String::new());
            self.dirty = true;
            self.error = Some("请填写新增条目，或移除空行。".into());
        }
    }
    pub fn remove_line(&mut self, index: usize) {
        if let DraftEditor::Multi(lines) = &mut self.editor {
            lines.remove(index);
            self.submit_error = None;
            match parse_multi(lines) {
                Ok(data) => {
                    self.value.data = data;
                    self.dirty = !self.original.data.same_bytes(&self.value.data);
                    self.error = None;
                }
                Err(error) => {
                    self.dirty = true;
                    self.error = Some(error);
                }
            }
        }
    }
}

fn parse_multi(lines: &[String]) -> Result<RegValueData, String> {
    if lines.iter().any(|s| s.is_empty() || s.contains('\0')) {
        return Err("多字符串条目不能为空或包含 NUL；请填写或移除无效条目。".into());
    }
    Ok(RegValueData::MultiSz(
        lines.iter().map(|s| s.encode_utf16().collect()).collect(),
    ))
}

fn filetime(data: &RegValueData) -> Option<String> {
    match data {
        RegValueData::Qword(n) => Some(regis_core::decoder::decode_filetime(*n)),
        _ => None,
    }
}

fn parse_number(kind: RegType, field: InspectorField, text: &str) -> Result<u64, String> {
    let text = text.trim();
    let error = || {
        if kind == RegType::Qword {
            "请输入有效的 64 位整数；有符号范围为 −2^63 至 2^63−1。".to_owned()
        } else {
            "请输入有效的 32 位整数；无符号范围为 0 至 4294967295。".to_owned()
        }
    };
    let n = match field {
        InspectorField::Signed if kind == RegType::Qword => {
            text.parse::<i64>().map(|n| n as u64).map_err(|_| error())?
        }
        InspectorField::Signed => text
            .parse::<i32>()
            .map(|n| n as u32 as u64)
            .map_err(|_| error())?,
        InspectorField::Hex => u64::from_str_radix(
            text.strip_prefix("0x")
                .or_else(|| text.strip_prefix("0X"))
                .unwrap_or(text),
            16,
        )
        .map_err(|_| error())?,
        _ => text.parse::<u64>().map_err(|_| error())?,
    };
    if kind != RegType::Qword && n > u32::MAX as u64 {
        return Err(error());
    }
    Ok(n)
}

fn editor_for(data: &RegValueData) -> DraftEditor {
    match data {
        RegValueData::Dword(n) | RegValueData::DwordBigEndian(n) => DraftEditor::Number {
            hex: format!("0x{n:08X}"),
            unsigned: n.to_string(),
            signed: (*n as i32).to_string(),
        },
        RegValueData::Qword(n) => DraftEditor::Number {
            hex: format!("0x{n:016X}"),
            unsigned: n.to_string(),
            signed: (*n as i64).to_string(),
        },
        RegValueData::Sz(units) | RegValueData::ExpandSz(units) | RegValueData::Link(units) => {
            let content = units.strip_suffix(&[0]).unwrap_or(units);
            match String::from_utf16(content) {
                Ok(s) if !s.contains('\0') => DraftEditor::Text(s),
                _ => DraftEditor::Bytes(hex(&data.to_raw())),
            }
        }
        RegValueData::MultiSz(lines) => {
            match lines
                .iter()
                .map(|s| String::from_utf16(s))
                .collect::<Result<Vec<_>, _>>()
            {
                Ok(lines) if lines.iter().all(|line| !line.contains('\0')) => {
                    DraftEditor::Multi(lines)
                }
                _ => DraftEditor::Bytes(hex(&data.to_raw())),
            }
        }
        _ => DraftEditor::Bytes(hex(&data.to_raw())),
    }
}

pub fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
    let mut text = String::with_capacity(bytes.len() * 3);
    for (index, &byte) in bytes.iter().enumerate() {
        if index != 0 {
            text.push(' ');
        }
        text.push(DIGITS[(byte >> 4) as usize] as char);
        text.push(DIGITS[(byte & 0xf) as usize] as char);
    }
    text
}
