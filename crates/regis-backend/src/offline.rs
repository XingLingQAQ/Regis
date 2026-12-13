use crate::{
    CancellationToken,
    util::{fold, invalid},
};
use regis_core::{
    CanonicalPath, CanonicalRoot, RegError, RegReadBackend, RegResult, RegType, RegValueData,
    RegView,
    backend::CanonicalKeyNode,
    model::{AclSummary, KeyMeta},
    shield::{RiskTier, Shield},
    tx::RawValue,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
    path::Path,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HiveRole {
    System,
    Software,
    NtUser,
    Unidentified,
}
#[derive(Debug, Clone)]
pub struct HiveKey {
    pub subkey: Vec<u16>,
    pub meta: KeyMeta,
    pub values: Vec<RawValue>,
    pub security_descriptor: Vec<u8>,
    pub symbolic_link: bool,
}
pub trait HiveParser: Send + Sync {
    fn parse(&self, bytes: &[u8], cancel: &CancellationToken) -> RegResult<Vec<HiveKey>>;
}
// This reader materializes the entire hive. Refuse over-budget inputs before
// growing a buffer, with independent limits for sparse, shared and decoded data.
const MAX_INPUT: usize = 512 * 1024 * 1024;
const MAX_DECODED: usize = 1024 * 1024 * 1024;
const MAX_VALUE: usize = 64 * 1024 * 1024;
const MAX_CELLS: usize = 4_000_000;
const MAX_INDEX_DEPTH: usize = 12;
const MAX_KEY_DEPTH: usize = 512;
pub struct RegfParser;
pub struct OfflineHiveBackend {
    id: String,
    keys: BTreeMap<Vec<u16>, HiveKey>,
    children: BTreeMap<Vec<u16>, Vec<Vec<u16>>>,
    role: HiveRole,
    cancel: CancellationToken,
}
impl OfflineHiveBackend {
    pub fn open(path: &Path, id: String, cancel: CancellationToken) -> RegResult<Self> {
        cancel.check()?;
        let mut file = std::fs::File::open(path)?;
        if file.metadata()?.len() > MAX_INPUT as u64 {
            return Err(invalid("hive exceeds input budget"));
        }
        let mut bytes = Vec::new();
        let mut chunk = [0_u8; 64 * 1024];
        loop {
            cancel.check()?;
            let count = file.read(&mut chunk)?;
            if count == 0 {
                break;
            }
            if count > MAX_INPUT - bytes.len() {
                return Err(invalid("hive exceeds input budget"));
            }
            bytes
                .try_reserve(count)
                .map_err(|_| invalid("insufficient memory to load hive"))?;
            bytes.extend_from_slice(&chunk[..count]);
        }
        Self::from_bytes(&bytes, id, &RegfParser, cancel)
    }
    pub fn from_bytes(
        bytes: &[u8],
        id: String,
        parser: &dyn HiveParser,
        cancel: CancellationToken,
    ) -> RegResult<Self> {
        CanonicalPath::new(
            CanonicalRoot::OfflineHive(id.clone()),
            RegView::Bits64,
            vec![],
        )?;
        let mut keys = BTreeMap::new();
        for key in parser.parse(bytes, &cancel)? {
            cancel.check()?;
            if keys.insert(fold(&key.subkey), key).is_some() {
                return Err(invalid("duplicate hive key"));
            }
        }
        if !keys.contains_key(&vec![]) {
            return Err(invalid("hive has no root"));
        }
        let mut children: BTreeMap<Vec<u16>, Vec<Vec<u16>>> = BTreeMap::new();
        for (folded, key) in &keys {
            cancel.check()?;
            if folded.is_empty() {
                continue;
            }
            let split = key.subkey.iter().rposition(|&unit| unit == 92);
            let (parent, child) = match split {
                Some(i) => (&key.subkey[..i], &key.subkey[i + 1..]),
                None => (&[][..], key.subkey.as_slice()),
            };
            children
                .entry(fold(parent))
                .or_default()
                .push(child.to_vec());
        }
        let has = |text: &str| keys.contains_key(&fold(&text.encode_utf16().collect::<Vec<_>>()));
        let value = |key: &str, name: &str| {
            keys.get(&fold(&key.encode_utf16().collect::<Vec<_>>()))
                .and_then(|k| {
                    k.values
                        .iter()
                        .find(|v| fold(&v.name) == fold(&name.encode_utf16().collect::<Vec<_>>()))
                })
        };
        let system = match value("Select", "Current") {
            Some(RawValue {
                data: RegValueData::Dword(n),
                ..
            }) => {
                has(&format!(r"ControlSet{n:03}\Control"))
                    && has(&format!(r"ControlSet{n:03}\Services"))
            }
            _ => false,
        };
        let software = value(r"Microsoft\Windows NT\CurrentVersion", "ProductName").is_some()
            && has(r"Microsoft\Windows\CurrentVersion");
        let ntuser = has("Software")
            && has("Environment")
            && has(r"Software\Microsoft\Windows\CurrentVersion\Explorer");
        let role = match (system, software, ntuser) {
            (true, false, false) => HiveRole::System,
            (false, true, false) => HiveRole::Software,
            (false, false, true) => HiveRole::NtUser,
            _ => HiveRole::Unidentified,
        };
        Ok(Self {
            id,
            keys,
            children,
            role,
            cancel,
        })
    }
    pub fn role(&self) -> HiveRole {
        self.role
    }
    pub fn unidentified_risk(&self) -> Option<RiskTier> {
        (self.role == HiveRole::Unidentified).then_some(RiskTier::T0)
    }
    pub fn register_identity(&self, shield: &mut Shield, user_sid: Option<&str>) -> RegResult<()> {
        let (root, prefix) = match self.role {
            HiveRole::System => (CanonicalRoot::Hklm, "SYSTEM"),
            HiveRole::Software => (CanonicalRoot::Hklm, "SOFTWARE"),
            HiveRole::NtUser => (
                CanonicalRoot::Hku(
                    user_sid
                        .ok_or_else(|| invalid("NTUSER identity requires a trusted SID"))?
                        .into(),
                ),
                "",
            ),
            HiveRole::Unidentified => return Err(invalid("unidentified hive remains T0")),
        };
        shield.identify_offline_hive(
            self.id.clone(),
            CanonicalPath::new(root, RegView::Bits64, prefix.encode_utf16().collect())?,
        )
    }
    fn key(&self, path: &CanonicalPath) -> RegResult<&HiveKey> {
        self.cancel.check()?;
        path.validate()?;
        if !path.is_within(&CanonicalPath {
            root: CanonicalRoot::OfflineHive(self.id.clone()),
            view: path.view,
            subkey: vec![],
        }) {
            return Err(RegError::InvalidPath("wrong offline hive identity".into()));
        }
        self.keys
            .get(&fold(&path.subkey))
            .ok_or_else(|| RegError::NotFound(path.to_string()))
    }
    pub fn list_subkey_names(&self, path: &CanonicalPath) -> RegResult<Vec<Vec<u16>>> {
        self.key(path)?;
        let mut names = Vec::new();
        if let Some(children) = self.children.get(&fold(&path.subkey)) {
            names
                .try_reserve_exact(children.len())
                .map_err(|_| invalid("insufficient memory for hive children"))?;
            for child in children {
                self.cancel.check()?;
                names.push(child.clone());
            }
        }
        Ok(names)
    }
    pub fn security_descriptor(&self, path: &CanonicalPath) -> RegResult<&[u8]> {
        Ok(&self.key(path)?.security_descriptor)
    }
    pub fn is_symbolic_link(&self, path: &CanonicalPath) -> RegResult<bool> {
        Ok(self.key(path)?.symbolic_link)
    }
}
impl RegReadBackend for OfflineHiveBackend {
    fn list_subkeys(&self, p: &CanonicalPath) -> RegResult<Vec<CanonicalKeyNode>> {
        self.list_subkey_names(p)?
            .iter()
            .map(|n| {
                let path = p.join(n)?;
                let meta = self.get_key_meta(&path)?;
                Ok(CanonicalKeyNode { path, meta })
            })
            .collect()
    }
    fn list_values(&self, p: &CanonicalPath) -> RegResult<Vec<RawValue>> {
        Ok(self.key(p)?.values.clone())
    }
    fn get_key_meta(&self, p: &CanonicalPath) -> RegResult<KeyMeta> {
        Ok(self.key(p)?.meta.clone())
    }
    fn read_value(&self, p: &CanonicalPath, n: &[u16]) -> RegResult<RawValue> {
        self.key(p)?
            .values
            .iter()
            .find(|v| fold(&v.name) == fold(n))
            .cloned()
            .ok_or_else(|| RegError::NotFound(format!("value at {p}")))
    }
    fn read_acl(&self, p: &CanonicalPath) -> RegResult<AclSummary> {
        let descriptor = self.security_descriptor(p)?;
        #[cfg(windows)]
        {
            crate::windows::descriptor_acl(descriptor)
        }
        #[cfg(not(windows))]
        {
            let _ = descriptor;
            Err(invalid(
                "SDDL conversion requires Windows; use security_descriptor for raw ACL bytes",
            ))
        }
    }
}
struct Hive<'a> {
    bytes: &'a [u8],
    cells: BTreeMap<u32, &'a [u8]>,
    cancel: &'a CancellationToken,
    remaining: std::cell::Cell<usize>,
}
fn debit(remaining: &std::cell::Cell<usize>, cost: usize) -> RegResult<()> {
    let next = remaining
        .get()
        .checked_sub(cost)
        .ok_or_else(|| invalid("hive exceeds decoded data budget"))?;
    remaining.set(next);
    Ok(())
}
fn check_index_depth(depth: usize) -> RegResult<()> {
    if depth > MAX_INDEX_DEPTH {
        return Err(invalid("hive index exceeds depth budget"));
    }
    Ok(())
}
fn check_key_depth(depth: usize) -> RegResult<()> {
    if depth > MAX_KEY_DEPTH {
        return Err(invalid("hive key exceeds depth budget"));
    }
    Ok(())
}
fn check_segments(length: usize, count: usize, list: &[u8]) -> RegResult<()> {
    if length > MAX_VALUE || length.div_ceil(16344) != count || count > list.len() / 4 {
        return Err(invalid("invalid segmented hive value length or count"));
    }
    Ok(())
}
fn bytes(data: &[u8], offset: usize, len: usize) -> RegResult<&[u8]> {
    offset
        .checked_add(len)
        .and_then(|end| data.get(offset..end))
        .ok_or_else(|| invalid("truncated hive field"))
}
fn u16_at(data: &[u8], offset: usize) -> RegResult<u16> {
    Ok(u16::from_le_bytes(
        bytes(data, offset, 2)?.try_into().expect("two bytes"),
    ))
}
fn u32_at(data: &[u8], offset: usize) -> RegResult<u32> {
    Ok(u32::from_le_bytes(
        bytes(data, offset, 4)?.try_into().expect("four bytes"),
    ))
}
fn name(data: &[u8], compressed: bool) -> RegResult<Vec<u16>> {
    if compressed {
        return Ok(data.iter().map(|b| u16::from(*b)).collect());
    }
    if !data.len().is_multiple_of(2) {
        return Err(invalid("odd hive UTF-16 name"));
    }
    Ok(data
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| u16::from_le_bytes(*b))
        .collect())
}
impl HiveParser for RegfParser {
    fn parse(&self, data: &[u8], cancel: &CancellationToken) -> RegResult<Vec<HiveKey>> {
        cancel.check()?;
        if data.len() > MAX_INPUT {
            return Err(invalid("hive exceeds input budget"));
        }
        if bytes(data, 0, 4)? != b"regf" {
            return Err(invalid("not a REGF hive"));
        }
        if u32_at(data, 4)? != u32_at(data, 8)? {
            return Err(invalid("dirty hive requires transaction-log replay"));
        }
        if u32_at(data, 0x14)? != 1 || !(3..=6).contains(&u32_at(data, 0x18)?) {
            return Err(invalid("unsupported REGF version"));
        }
        if u32_at(data, 0x1c)? != 0 || u32_at(data, 0x20)? != 1 {
            return Err(invalid("unsupported hive file type/format"));
        }
        let mut checksum = 0;
        for offset in (0..0x1fc).step_by(4) {
            checksum ^= u32_at(data, offset)?;
        }
        checksum = match checksum {
            0 => 1,
            0xffff_ffff => 0xffff_fffe,
            n => n,
        };
        if checksum != u32_at(data, 0x1fc)? {
            return Err(invalid("invalid hive header checksum"));
        }
        let length = u32_at(data, 0x28)? as usize;
        let bins = bytes(data, 4096, length)?;
        let mut cells = BTreeMap::new();
        let mut bin_offset = 0;
        while bin_offset < bins.len() {
            cancel.check()?;
            if bytes(bins, bin_offset, 4)? != b"hbin"
                || u32_at(bins, bin_offset + 4)? as usize != bin_offset
            {
                return Err(invalid("invalid hive bin"));
            }
            let size = u32_at(bins, bin_offset + 8)? as usize;
            if size < 4096 || !size.is_multiple_of(4096) {
                return Err(invalid("invalid hive bin size"));
            }
            let bin = bytes(bins, bin_offset, size)?;
            let mut offset = 32;
            while offset < size {
                cancel.check()?;
                let signed = u32_at(bin, offset)? as i32;
                let size = signed.unsigned_abs() as usize;
                if size < 8 || !size.is_multiple_of(8) {
                    return Err(invalid("invalid hive cell size"));
                }
                let cell = bytes(bin, offset, size)?;
                if signed < 0 {
                    if cells.len() >= MAX_CELLS {
                        return Err(invalid("too many allocated hive cells"));
                    }
                    cells.insert((bin_offset + offset) as u32, &cell[4..]);
                }
                offset += size;
            }
            bin_offset += size;
        }
        let hive = Hive {
            bytes: data,
            cells,
            cancel,
            remaining: std::cell::Cell::new(MAX_DECODED),
        };
        let mut keys = vec![];
        let mut visited = BTreeSet::new();
        let mut pending = vec![(u32_at(hive.bytes, 0x24)?, vec![], 0usize)];
        while let Some((offset, path, depth)) = pending.pop() {
            check_key_depth(depth)?;
            hive.key(offset, path, &mut visited, &mut keys, depth, &mut pending)?;
        }
        Ok(keys)
    }
}
impl Hive<'_> {
    fn cell(&self, offset: u32) -> RegResult<&[u8]> {
        self.cancel.check()?;
        self.cells
            .get(&offset)
            .copied()
            .ok_or_else(|| invalid("hive references an unallocated cell"))
    }
    fn indices(
        &self,
        offset: u32,
        visited: &mut BTreeSet<u32>,
        depth: usize,
    ) -> RegResult<Vec<u32>> {
        check_index_depth(depth)?;
        if !visited.insert(offset) {
            return Err(invalid("cyclic hive subkey index"));
        }
        let cell = self.cell(offset)?;
        let count = u16_at(cell, 2)? as usize;
        debit(&self.remaining, 32 + count * 8)?;
        let mut result = vec![];
        match bytes(cell, 0, 2)? {
            b"li" => {
                for i in 0..count {
                    result.push(u32_at(cell, 4 + i * 4)?);
                }
            }
            b"lf" | b"lh" => {
                for i in 0..count {
                    result.push(u32_at(cell, 4 + i * 8)?);
                }
            }
            b"ri" => {
                for i in 0..count {
                    result.extend(self.indices(u32_at(cell, 4 + i * 4)?, visited, depth + 1)?);
                }
            }
            _ => return Err(invalid("invalid hive subkey index signature")),
        }
        Ok(result)
    }
    fn key(
        &self,
        offset: u32,
        subkey: Vec<u16>,
        visited: &mut BTreeSet<u32>,
        keys: &mut Vec<HiveKey>,
        depth: usize,
        pending: &mut Vec<(u32, Vec<u16>, usize)>,
    ) -> RegResult<()> {
        debit(&self.remaining, 320)?;
        self.cancel.check()?;
        if !visited.insert(offset) {
            return Err(invalid("cyclic or duplicate hive key"));
        }
        let cell = self.cell(offset)?;
        if bytes(cell, 0, 2)? != b"nk" {
            return Err(invalid("invalid hive key signature"));
        }
        let flags = u16_at(cell, 2)?;
        let count = u32_at(cell, 0x14)?;
        let children = if count == 0 {
            vec![]
        } else {
            self.indices(u32_at(cell, 0x1c)?, &mut BTreeSet::new(), 0)?
        };
        if children.len() != count as usize {
            return Err(invalid("hive subkey count mismatch"));
        }
        let value_count = u32_at(cell, 0x24)?;
        let mut values = vec![];
        let mut names = BTreeSet::new();
        if value_count > 0 {
            let list = self.cell(u32_at(cell, 0x28)?)?;
            if value_count as usize > list.len() / 4 {
                return Err(invalid("truncated hive value list"));
            }
            for i in 0..value_count as usize {
                let value = self.value(u32_at(list, i * 4)?)?;
                if !names.insert(fold(&value.name)) {
                    return Err(invalid("duplicate hive value"));
                }
                values.push(value);
            }
        }
        let security = self.cell(u32_at(cell, 0x2c)?)?;
        if bytes(security, 0, 2)? != b"sk" {
            return Err(invalid("invalid hive security cell"));
        }
        let descriptor = bytes(security, 20, u32_at(security, 16)? as usize)?;
        debit(&self.remaining, descriptor.len())?;
        let descriptor = descriptor.to_vec();
        crate::security::validate_descriptor(&descriptor)?;
        let class_len = u16_at(cell, 0x4a)? as usize;
        debit(&self.remaining, class_len)?;
        let class = if class_len == 0 {
            vec![]
        } else {
            name(bytes(self.cell(u32_at(cell, 0x30)?)?, 0, class_len)?, false)?
        };
        keys.push(HiveKey {
            subkey: subkey.clone(),
            values,
            security_descriptor: descriptor,
            symbolic_link: flags & 0x10 != 0,
            meta: KeyMeta {
                subkey_count: count,
                value_count,
                last_write_filetime: u64::from_le_bytes(
                    bytes(cell, 4, 8)?.try_into().expect("eight bytes"),
                ),
                class_name: class,
            },
        });
        let mut child_names = BTreeSet::new();
        for offset in children {
            let cell = self.cell(offset)?;
            let name_len = u16_at(cell, 0x48)? as usize;
            check_key_depth(depth + 1)?;
            // Charge full paths (including their lookup keys and parent indices)
            // before copying; a shared prefix is materialized once per child.
            debit(&self.remaining, 96 + 8 * (subkey.len() + name_len + 1))?;
            let child = name(bytes(cell, 0x4c, name_len)?, u16_at(cell, 2)? & 0x20 != 0)?;
            if child.is_empty() || child.contains(&92) || !child_names.insert(fold(&child)) {
                return Err(invalid("invalid or duplicate hive child name"));
            }
            let mut path = subkey.clone();
            if !path.is_empty() {
                path.push(92);
            }
            path.extend(child);
            pending.push((offset, path, depth + 1));
        }
        Ok(())
    }
    fn value(&self, offset: u32) -> RegResult<RawValue> {
        let cell = self.cell(offset)?;
        if bytes(cell, 0, 2)? != b"vk" {
            return Err(invalid("invalid hive value signature"));
        }
        let name_len = u16_at(cell, 2)? as usize;
        debit(&self.remaining, 128 + name_len * 4)?;
        let value_name = name(bytes(cell, 20, name_len)?, u16_at(cell, 16)? & 1 != 0)?;
        let raw_length = u32_at(cell, 4)?;
        let length = (raw_length & 0x7fff_ffff) as usize;
        if length > MAX_VALUE {
            return Err(invalid("hive value exceeds size budget"));
        }
        // Multi-string decoding allocates an additional vector per item.
        let weight = if u32_at(cell, 12)? == 7 { 16 } else { 2 };
        debit(&self.remaining, length * weight)?;
        let data = if raw_length & 0x8000_0000 != 0 {
            if length > 4 {
                return Err(invalid("inline hive value exceeds four bytes"));
            }
            bytes(cell, 8, length)?.to_vec()
        } else if length == 0 {
            vec![]
        } else {
            let data = self.cell(u32_at(cell, 8)?)?;
            if length > 16344 && u32_at(self.bytes, 0x18)? >= 4 && bytes(data, 0, 2)? == b"db" {
                let count = u16_at(data, 2)? as usize;
                let list = self.cell(u32_at(data, 4)?)?;
                check_segments(length, count, list)?;
                let mut payload = Vec::new();
                payload
                    .try_reserve_exact(length)
                    .map_err(|_| invalid("insufficient memory for hive value"))?;
                for i in 0..count {
                    let segment = self.cell(u32_at(list, i * 4)?)?;
                    let take = (length - payload.len()).min(16344);
                    payload.extend_from_slice(bytes(segment, 0, take)?);
                }
                if payload.len() != length {
                    return Err(invalid("segmented hive value length mismatch"));
                }
                payload
            } else {
                bytes(data, 0, length)?.to_vec()
            }
        };
        Ok(RawValue {
            name: value_name,
            data: RegValueData::from_raw(RegType::from_code(u32_at(cell, 12)?), data),
        })
    }
}
#[cfg(test)]
mod budget_tests {
    use super::*;
    #[test]
    fn decoding_budget_and_depth_boundaries_are_inclusive() {
        let budget = std::cell::Cell::new(8);
        debit(&budget, 8).unwrap();
        assert!(debit(&budget, 1).is_err());
        assert_eq!(budget.get(), 0);
        assert!(check_index_depth(MAX_INDEX_DEPTH).is_ok());
        assert!(check_index_depth(MAX_INDEX_DEPTH + 1).is_err());
        assert!(check_key_depth(MAX_KEY_DEPTH).is_ok());
        assert!(check_key_depth(MAX_KEY_DEPTH + 1).is_err());
        assert!(check_segments(16345, 2, &[0; 8]).is_ok());
        assert!(check_segments(16345, 2, &[0; 4]).is_err());
        assert!(check_segments(16345, 1, &[0; 8]).is_err());
    }
}
