use std::{fmt, str::FromStr};

use serde::{Deserialize, Serialize};

use crate::{RegError, RegResult, path::RegPath};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Hive {
    Hklm,
    Hkcu,
    Hkcr,
    Hku,
    Hkcc,
    NativeNt,
    OfflineHive,
}

impl Hive {
    pub const fn full_name(self) -> &'static str {
        match self {
            Self::Hklm => "HKEY_LOCAL_MACHINE",
            Self::Hkcu => "HKEY_CURRENT_USER",
            Self::Hkcr => "HKEY_CLASSES_ROOT",
            Self::Hku => "HKEY_USERS",
            Self::Hkcc => "HKEY_CURRENT_CONFIG",
            Self::NativeNt => r"\REGISTRY",
            Self::OfflineHive => "OFFLINE_HIVE",
        }
    }

    pub const fn abbreviation(self) -> &'static str {
        match self {
            Self::Hklm => "HKLM",
            Self::Hkcu => "HKCU",
            Self::Hkcr => "HKCR",
            Self::Hku => "HKU",
            Self::Hkcc => "HKCC",
            Self::NativeNt => "NT",
            Self::OfflineHive => "OFFLINE",
        }
    }
}

impl FromStr for Hive {
    type Err = RegError;

    fn from_str(value: &str) -> RegResult<Self> {
        [
            Self::Hklm,
            Self::Hkcu,
            Self::Hkcr,
            Self::Hku,
            Self::Hkcc,
            Self::NativeNt,
            Self::OfflineHive,
        ]
        .into_iter()
        .find(|hive| {
            value.eq_ignore_ascii_case(hive.full_name())
                || value.eq_ignore_ascii_case(hive.abbreviation())
        })
        .ok_or_else(|| RegError::InvalidPath(format!("unknown hive: {value}")))
    }
}

impl fmt::Display for Hive {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.full_name())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RegType {
    Sz,
    ExpandSz,
    Binary,
    Dword,
    DwordBigEndian,
    Link,
    MultiSz,
    ResourceList,
    Qword,
    None,
    Unknown(u32),
}

impl RegType {
    pub const fn from_code(code: u32) -> Self {
        match code {
            0 => Self::None,
            1 => Self::Sz,
            2 => Self::ExpandSz,
            3 => Self::Binary,
            4 => Self::Dword,
            5 => Self::DwordBigEndian,
            6 => Self::Link,
            7 => Self::MultiSz,
            8 => Self::ResourceList,
            11 => Self::Qword,
            other => Self::Unknown(other),
        }
    }

    pub const fn code(self) -> u32 {
        match self {
            Self::None => 0,
            Self::Sz => 1,
            Self::ExpandSz => 2,
            Self::Binary => 3,
            Self::Dword => 4,
            Self::DwordBigEndian => 5,
            Self::Link => 6,
            Self::MultiSz => 7,
            Self::ResourceList => 8,
            Self::Qword => 11,
            Self::Unknown(code) => code,
        }
    }
}

impl fmt::Display for RegType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sz => f.write_str("REG_SZ"),
            Self::ExpandSz => f.write_str("REG_EXPAND_SZ"),
            Self::Binary => f.write_str("REG_BINARY"),
            Self::Dword => f.write_str("REG_DWORD"),
            Self::DwordBigEndian => f.write_str("REG_DWORD_BIG_ENDIAN"),
            Self::Link => f.write_str("REG_LINK"),
            Self::MultiSz => f.write_str("REG_MULTI_SZ"),
            Self::ResourceList => f.write_str("REG_RESOURCE_LIST"),
            Self::Qword => f.write_str("REG_QWORD"),
            Self::None => f.write_str("REG_NONE"),
            Self::Unknown(code) => write!(f, "REG_UNKNOWN({code})"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RegValueData {
    /// Raw code units, including any terminators.
    Sz(Vec<u16>),
    ExpandSz(Vec<u16>),
    Link(Vec<u16>),
    Binary(Vec<u8>),
    Dword(u32),
    DwordBigEndian(u32),
    Qword(u64),
    /// Logical strings; canonical encoding adds the final double NUL.
    MultiSz(Vec<Vec<u16>>),
    ResourceList(Vec<u8>),
    None(Vec<u8>),
    Unknown {
        type_code: u32,
        bytes: Vec<u8>,
    },
    /// Malformed known types, including odd UTF-16 byte counts.
    Raw {
        reg_type: RegType,
        bytes: Vec<u8>,
    },
}

impl RegValueData {
    pub fn reg_type(&self) -> RegType {
        match self {
            Self::Sz(_) => RegType::Sz,
            Self::ExpandSz(_) => RegType::ExpandSz,
            Self::Link(_) => RegType::Link,
            Self::Binary(_) => RegType::Binary,
            Self::Dword(_) => RegType::Dword,
            Self::DwordBigEndian(_) => RegType::DwordBigEndian,
            Self::Qword(_) => RegType::Qword,
            Self::MultiSz(_) => RegType::MultiSz,
            Self::ResourceList(_) => RegType::ResourceList,
            Self::None(_) => RegType::None,
            Self::Unknown { type_code, .. } => RegType::Unknown(*type_code),
            Self::Raw { reg_type, .. } => *reg_type,
        }
    }

    pub fn from_raw(reg_type: RegType, bytes: Vec<u8>) -> Self {
        match reg_type {
            RegType::Sz | RegType::ExpandSz | RegType::Link if bytes.len().is_multiple_of(2) => {
                let units = utf16_units(&bytes);
                match reg_type {
                    RegType::Sz => Self::Sz(units),
                    RegType::ExpandSz => Self::ExpandSz(units),
                    _ => Self::Link(units),
                }
            }
            RegType::Dword | RegType::DwordBigEndian if bytes.len() == 4 => {
                let array = [bytes[0], bytes[1], bytes[2], bytes[3]];
                if reg_type == RegType::Dword {
                    Self::Dword(u32::from_le_bytes(array))
                } else {
                    Self::DwordBigEndian(u32::from_be_bytes(array))
                }
            }
            RegType::Qword if bytes.len() == 8 => Self::Qword(u64::from_le_bytes([
                bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
            ])),
            RegType::MultiSz if bytes.len().is_multiple_of(2) => {
                let units = utf16_units(&bytes);
                if units == [0, 0] {
                    return Self::MultiSz(Vec::new());
                }
                if let Some(body) = units.strip_suffix(&[0, 0]) {
                    let strings: Vec<Vec<u16>> =
                        body.split(|unit| *unit == 0).map(<[u16]>::to_vec).collect();
                    if strings.iter().all(|s| !s.is_empty()) {
                        return Self::MultiSz(strings);
                    }
                }
                Self::Raw { reg_type, bytes }
            }
            RegType::Binary => Self::Binary(bytes),
            RegType::ResourceList => Self::ResourceList(bytes),
            RegType::None => Self::None(bytes),
            RegType::Unknown(type_code) => Self::Unknown { type_code, bytes },
            _ => Self::Raw { reg_type, bytes },
        }
    }

    pub fn raw_len(&self) -> usize {
        match self {
            Self::Sz(units) | Self::ExpandSz(units) | Self::Link(units) => units.len() * 2,
            Self::Dword(_) | Self::DwordBigEndian(_) => 4,
            Self::Qword(_) => 8,
            Self::MultiSz(strings) => {
                (strings.iter().map(|s| s.len() + 1).sum::<usize>() + 1).max(2) * 2
            }
            Self::Binary(bytes)
            | Self::ResourceList(bytes)
            | Self::None(bytes)
            | Self::Unknown { bytes, .. }
            | Self::Raw { bytes, .. } => bytes.len(),
        }
    }

    pub fn to_raw(&self) -> Vec<u8> {
        match self {
            Self::Sz(units) | Self::ExpandSz(units) | Self::Link(units) => utf16_bytes(units),
            Self::Dword(value) => value.to_le_bytes().to_vec(),
            Self::DwordBigEndian(value) => value.to_be_bytes().to_vec(),
            Self::Qword(value) => value.to_le_bytes().to_vec(),
            Self::MultiSz(strings) => {
                let mut units = Vec::new();
                for string in strings {
                    units.extend(string);
                    units.push(0);
                }
                if strings.is_empty() {
                    units.push(0);
                }
                units.push(0);
                utf16_bytes(&units)
            }
            Self::Binary(bytes)
            | Self::ResourceList(bytes)
            | Self::None(bytes)
            | Self::Unknown { bytes, .. }
            | Self::Raw { bytes, .. } => bytes.clone(),
        }
    }

    pub fn string(value: &str) -> Self {
        Self::Sz(value.encode_utf16().chain([0]).collect())
    }

    pub fn display_escaped(&self) -> String {
        match self {
            Self::Sz(units) | Self::ExpandSz(units) | Self::Link(units) => escape_utf16(units),
            Self::MultiSz(strings) => strings
                .iter()
                .map(|s| escape_utf16(s))
                .collect::<Vec<_>>()
                .join(" | "),
            Self::Dword(value) | Self::DwordBigEndian(value) => format!("{value} (0x{value:08X})"),
            Self::Qword(value) => format!("{value} (0x{value:016X})"),
            Self::Binary(bytes)
            | Self::ResourceList(bytes)
            | Self::None(bytes)
            | Self::Unknown { bytes, .. }
            | Self::Raw { bytes, .. } => {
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
        }
    }

    pub fn same_bytes(&self, other: &Self) -> bool {
        self.reg_type().code() == other.reg_type().code() && self.to_raw() == other.to_raw()
    }
}

pub use crate::path::{escape_utf16, parse_escaped_utf16};

pub(crate) fn utf16_units(bytes: &[u8]) -> Vec<u16> {
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect()
}

pub(crate) fn utf16_bytes(units: &[u16]) -> Vec<u8> {
    units.iter().flat_map(|unit| unit.to_le_bytes()).collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegValue {
    /// Empty name denotes the default value.
    pub name: String,
    pub data: RegValueData,
}

impl RegValue {
    pub fn new(name: impl Into<String>, data: RegValueData) -> Self {
        Self {
            name: name.into(),
            data,
        }
    }

    pub fn reg_type(&self) -> RegType {
        self.data.reg_type()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyMeta {
    pub subkey_count: u32,
    pub value_count: u32,
    pub last_write_filetime: u64,
    pub class_name: Vec<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyNode {
    pub path: RegPath,
    pub meta: KeyMeta,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AclSummary {
    pub sddl: String,
    pub summary: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PrivilegeLevel {
    Standard,
    Admin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ExpertMode {
    #[default]
    Disabled,
    Enabled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TargetStatus {
    Exists,
    Missing,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnreadableSubtree {
    pub path: crate::path::CanonicalPath,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct UndoLossReport {
    pub acl: Vec<crate::path::CanonicalPath>,
    pub last_write_time: Vec<crate::path::CanonicalPath>,
    pub unreadable_subtrees: Vec<UnreadableSubtree>,
}

impl UndoLossReport {
    pub fn is_empty(&self) -> bool {
        self.acl.is_empty()
            && self.last_write_time.is_empty()
            && self.unreadable_subtrees.is_empty()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KnownKeyNote {
    pub name: &'static str,
    pub subkey: &'static str,
    pub explanation: &'static str,
}

pub const KNOWN_KEY_NOTES: &[KnownKeyNote] = &[
    KnownKeyNote {
        name: "Run",
        subkey: r"Software\Microsoft\Windows\CurrentVersion\Run",
        explanation: "Programs started each time the user signs in.",
    },
    KnownKeyNote {
        name: "RunOnce",
        subkey: r"Software\Microsoft\Windows\CurrentVersion\RunOnce",
        explanation: "Programs scheduled to run once at sign-in.",
    },
    KnownKeyNote {
        name: "RunOnceEx",
        subkey: r"Software\Microsoft\Windows\CurrentVersion\RunOnceEx",
        explanation: "Ordered one-time setup commands.",
    },
    KnownKeyNote {
        name: "App Paths",
        subkey: r"Software\Microsoft\Windows\CurrentVersion\App Paths",
        explanation: "Executable lookup paths used by ShellExecute.",
    },
    KnownKeyNote {
        name: "Uninstall",
        subkey: r"Software\Microsoft\Windows\CurrentVersion\Uninstall",
        explanation: "Installed application metadata and uninstall commands.",
    },
    KnownKeyNote {
        name: "Services",
        subkey: r"SYSTEM\CurrentControlSet\Services",
        explanation: "Service and driver startup configuration.",
    },
    KnownKeyNote {
        name: "Winlogon",
        subkey: r"Software\Microsoft\Windows NT\CurrentVersion\Winlogon",
        explanation: "Sign-in shell and initialization settings.",
    },
    KnownKeyNote {
        name: "Environment",
        subkey: "Environment",
        explanation: "Per-user environment variables; new processes inherit changes.",
    },
    KnownKeyNote {
        name: "System Environment",
        subkey: r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment",
        explanation: "Machine environment variables.",
    },
    KnownKeyNote {
        name: "Policies",
        subkey: r"Software\Policies",
        explanation: "Policy-controlled settings may be reapplied by policy management.",
    },
    KnownKeyNote {
        name: "Policies",
        subkey: r"Software\Microsoft\Windows\CurrentVersion\Policies",
        explanation: "Windows and Explorer policy settings.",
    },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BackendMode {
    Win32,
    NativeNt,
    OfflineHive,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hive_and_type_codes_round_trip() {
        for hive in [
            Hive::Hklm,
            Hive::Hkcu,
            Hive::Hkcr,
            Hive::Hku,
            Hive::Hkcc,
            Hive::NativeNt,
            Hive::OfflineHive,
        ] {
            assert_eq!(hive.full_name().parse::<Hive>().unwrap(), hive);
            assert_eq!(
                hive.abbreviation().to_lowercase().parse::<Hive>().unwrap(),
                hive
            );
        }
        for code in 0..100 {
            assert_eq!(RegType::from_code(code).code(), code);
        }
    }

    #[test]
    fn isolated_surrogates_and_missing_nul_survive() {
        let units = vec![0x41, 0xD800, 0xDC00, 0xDFFF, 0x5C, 0x0A];
        let value = RegValueData::from_raw(RegType::Sz, utf16_bytes(&units));
        assert_eq!(value.to_raw(), utf16_bytes(&units));
        assert_eq!(value.display_escaped(), "A\u{10000}`u{DFFF}\\`u{000A}");
        let json = serde_json::to_string(&value).unwrap();
        assert_eq!(serde_json::from_str::<RegValueData>(&json).unwrap(), value);
    }

    #[test]
    fn every_type_preserves_malformed_bytes() {
        for code in 0..15 {
            for bytes in [
                vec![],
                vec![0],
                vec![0, 0],
                vec![0; 4],
                vec![0; 8],
                vec![0xFF, 0xD8, 0, 0, 0, 0],
                vec![1, 2, 3, 4, 5],
            ] {
                let data = RegValueData::from_raw(RegType::from_code(code), bytes.clone());
                assert_eq!(data.to_raw(), bytes, "type {code}");
                assert_eq!(data.raw_len(), bytes.len(), "type {code}");
                assert_eq!(data.reg_type().code(), code);
            }
        }
    }

    #[test]
    fn byte_displays_preserve_every_hex_digit_and_empty_values() {
        let bytes: Vec<_> = (0..=255).collect();
        let expected = bytes
            .iter()
            .map(|b| format!("{b:02X}"))
            .collect::<Vec<_>>()
            .join(" ");
        for data in [
            RegValueData::Binary(bytes.clone()),
            RegValueData::ResourceList(bytes.clone()),
            RegValueData::None(bytes.clone()),
            RegValueData::Unknown {
                type_code: 42,
                bytes: bytes.clone(),
            },
            RegValueData::Raw {
                reg_type: RegType::Sz,
                bytes,
            },
        ] {
            assert_eq!(data.display_escaped(), expected);
        }
        assert_eq!(RegValueData::Binary(Vec::new()).display_escaped(), "");
    }

    #[test]
    fn raw_length_includes_multi_string_terminators() {
        for strings in [
            vec![],
            vec![vec![]],
            vec![vec![65]],
            vec![vec![65], vec![66, 0xD800]],
            vec![vec![], vec![0, 0]],
        ] {
            let data = RegValueData::MultiSz(strings);
            assert_eq!(data.raw_len(), data.to_raw().len());
        }
    }

    #[test]
    fn multi_sz_preserves_noncanonical_termination() {
        for units in [
            vec![],
            vec![0],
            vec![0, 0],
            vec![65, 0],
            vec![65, 0, 0],
            vec![65, 0, 0, 0],
            vec![0xD800, 0, 66, 0, 0],
        ] {
            let bytes = utf16_bytes(&units);
            assert_eq!(
                RegValueData::from_raw(RegType::MultiSz, bytes.clone()).to_raw(),
                bytes
            );
        }
        assert_eq!(
            RegValueData::MultiSz(vec![vec![65], vec![66]]).to_raw(),
            utf16_bytes(&[65, 0, 66, 0, 0])
        );
    }
}
