mod common;
use common::*;
use regis_backend::{
    CancellationToken, HiveParser, HiveRole, OfflineHiveBackend, RegfParser, offline::HiveKey,
};
use regis_core::{
    CanonicalPath, CanonicalRoot, RegReadBackend, RegResult, RegValueData, RegView,
    model::KeyMeta,
    shield::{RiskTier, Shield},
};
fn off(s: &str) -> CanonicalPath {
    CanonicalPath::new(
        CanonicalRoot::OfflineHive("fixture".into()),
        RegView::Bits64,
        units(s),
    )
    .unwrap()
}
fn put32(b: &mut [u8], o: usize, n: u32) {
    b[o..o + 4].copy_from_slice(&n.to_le_bytes());
}
fn put16(b: &mut [u8], o: usize, n: u16) {
    b[o..o + 2].copy_from_slice(&n.to_le_bytes());
}
fn cell(bin: &mut Vec<u8>, data: &[u8]) -> u32 {
    let offset = bin.len();
    let size = (data.len() + 4).div_ceil(8) * 8;
    bin.resize(offset + size, 0);
    put32(bin, offset, (-(size as i32)) as u32);
    bin[offset + 4..offset + 4 + data.len()].copy_from_slice(data);
    offset as u32
}
fn fixture() -> Vec<u8> {
    let mut bin = vec![0; 32];
    bin[..4].copy_from_slice(b"hbin");
    put32(&mut bin, 8, 4096);
    let mut security = vec![0; 60];
    security[..2].copy_from_slice(b"sk");
    put32(&mut security, 16, 40);
    security[20] = 1;
    put16(&mut security, 22, 0x8004);
    put32(&mut security, 24, 20);
    put32(&mut security, 36, 32);
    security[40..52].copy_from_slice(&[1, 1, 0, 0, 0, 0, 0, 5, 18, 0, 0, 0]);
    security[52..60].copy_from_slice(&[2, 0, 8, 0, 0, 0, 0, 0]);
    let security = cell(&mut bin, &security);
    let mut vk = vec![0; 26];
    vk[..2].copy_from_slice(b"vk");
    put16(&mut vk, 2, 6);
    put32(&mut vk, 4, 0x8000_0003);
    vk[8..11].copy_from_slice(&[65, 0, 7]);
    put32(&mut vk, 12, 1);
    vk[20..26].copy_from_slice(&[65, 0, 0, 0, 0, 0xd8]);
    let vk = cell(&mut bin, &vk);
    let vl = cell(&mut bin, &vk.to_le_bytes());
    let mut root = vec![0; 0x50];
    root[..2].copy_from_slice(b"nk");
    put16(&mut root, 2, 0x20);
    put32(&mut root, 0x24, 1);
    put32(&mut root, 0x28, vl);
    put32(&mut root, 0x2c, security);
    put16(&mut root, 0x48, 4);
    root[0x4c..].copy_from_slice(b"ROOT");
    let root = cell(&mut bin, &root);
    let end = bin.len();
    bin.resize(4096, 0);
    put32(&mut bin, end, (4096 - end) as u32);
    let mut file = vec![0; 4096];
    file[..4].copy_from_slice(b"regf");
    put32(&mut file, 4, 1);
    put32(&mut file, 8, 1);
    put32(&mut file, 0x14, 1);
    put32(&mut file, 0x18, 5);
    put32(&mut file, 0x20, 1);
    put32(&mut file, 0x24, root);
    put32(&mut file, 0x28, 4096);
    checksum(&mut file);
    file.extend(bin);
    file
}
fn checksum(file: &mut [u8]) {
    let mut n = 0;
    for offset in (0..0x1fc).step_by(4) {
        n ^= u32::from_le_bytes(file[offset..offset + 4].try_into().unwrap());
    }
    put32(
        file,
        0x1fc,
        match n {
            0 => 1,
            0xffff_ffff => 0xffff_fffe,
            _ => n,
        },
    );
}
#[test]
fn regf_parser_reads_inline_malformed_strings_and_counted_names() {
    let hive = OfflineHiveBackend::from_bytes(
        &fixture(),
        "fixture".into(),
        &RegfParser,
        CancellationToken::new(),
    )
    .unwrap();
    let values = hive.list_values(&off("")).unwrap();
    assert_eq!(values[0].name, [65, 0, 0xd800]);
    assert_eq!(values[0].data.to_raw(), [65, 0, 7]);
    assert_eq!(hive.role(), HiveRole::Unidentified);
    assert_eq!(hive.unidentified_risk(), Some(RiskTier::T0));
    assert!(hive.register_identity(&mut Shield::new(), None).is_err());
    #[cfg(windows)]
    assert!(!hive.read_acl(&off("")).unwrap().sddl.is_empty());
}
#[test]
fn dirty_checksum_truncation_and_bad_cell_references_are_errors() {
    let mut dirty = fixture();
    put32(&mut dirty, 8, 2);
    checksum(&mut dirty);
    let mut checksum_bad = fixture();
    checksum_bad[0x1fc] ^= 1;
    let mut bad_ref = fixture();
    put32(&mut bad_ref, 0x24, 0xffff_fff0);
    checksum(&mut bad_ref);
    for b in [
        vec![],
        fixture()[..200].to_vec(),
        dirty,
        checksum_bad,
        bad_ref,
    ] {
        assert!(RegfParser.parse(&b, &CancellationToken::new()).is_err());
    }
}
#[test]
fn parser_honors_cancellation_and_offline_identity() {
    let cancel = CancellationToken::new();
    cancel.cancel();
    assert!(cancelled(
        RegfParser.parse(&fixture(), &cancel).unwrap_err()
    ));
    let hive = OfflineHiveBackend::from_bytes(
        &fixture(),
        "fixture".into(),
        &RegfParser,
        CancellationToken::new(),
    )
    .unwrap();
    assert!(hive.get_key_meta(&path("")).is_err());
}
struct FixtureParser(Vec<HiveKey>);
impl HiveParser for FixtureParser {
    fn parse(&self, _: &[u8], cancel: &CancellationToken) -> RegResult<Vec<HiveKey>> {
        cancel.check()?;
        Ok(self.0.clone())
    }
}
fn key(p: &str) -> HiveKey {
    HiveKey {
        subkey: units(p),
        meta: KeyMeta {
            subkey_count: 0,
            value_count: 0,
            last_write_filetime: 1,
            class_name: vec![],
        },
        values: vec![],
        security_descriptor: vec![],
        symbolic_link: false,
    }
}
#[test]
fn unicode_offline_identity_and_children_use_canonical_equivalence() {
    let hive = OfflineHiveBackend::from_bytes(
        &[],
        "Étage".into(),
        &FixtureParser(vec![key(""), key("Top"), key(r"Top\Leaf"), key("Second")]),
        CancellationToken::new(),
    )
    .unwrap();
    let root = CanonicalPath::new(
        CanonicalRoot::OfflineHive("étage".into()),
        RegView::Bits64,
        vec![],
    )
    .unwrap();
    assert_eq!(
        root,
        CanonicalPath {
            root: CanonicalRoot::OfflineHive("Étage".into()),
            ..root.clone()
        }
    );
    assert_eq!(
        hive.list_subkey_names(&root).unwrap(),
        vec![units("Second"), units("Top")]
    );
    let parent = root.join(&units("top")).unwrap();
    assert_eq!(
        hive.list_subkey_names(&parent).unwrap(),
        vec![units("Leaf")]
    );
    assert!(
        hive.list_subkey_names(&parent.join(&units("leaf")).unwrap())
            .unwrap()
            .is_empty()
    );
    let other = CanonicalPath {
        root: CanonicalRoot::OfflineHive("Other".into()),
        ..root
    };
    assert!(hive.list_subkey_names(&other).is_err());
}
#[test]
fn roles_come_from_contents_not_filenames_and_unidentified_stays_t0() {
    let mut select = key("Select");
    select.values = vec![value("Current", RegValueData::Dword(1))];
    let mut version = key(r"Microsoft\Windows NT\CurrentVersion");
    version.values = vec![value("ProductName", RegValueData::string("Windows"))];
    for (keys, role) in [
        (
            vec![
                key(""),
                select,
                key("ControlSet001"),
                key("ControlSet001\\Control"),
                key("ControlSet001\\Services"),
            ],
            HiveRole::System,
        ),
        (
            vec![
                key(""),
                key("Microsoft"),
                key("Microsoft\\Windows NT"),
                version,
                key("Microsoft\\Windows"),
                key(r"Microsoft\Windows\CurrentVersion"),
            ],
            HiveRole::Software,
        ),
        (
            vec![
                key(""),
                key("Software"),
                key("Environment"),
                key(r"Software\Microsoft\Windows\CurrentVersion\Explorer"),
            ],
            HiveRole::NtUser,
        ),
        (vec![key("")], HiveRole::Unidentified),
    ] {
        let hive = OfflineHiveBackend::from_bytes(
            &[],
            "fixture".into(),
            &FixtureParser(keys),
            CancellationToken::new(),
        )
        .unwrap();
        assert_eq!(hive.role(), role);
        let mut shield = Shield::new();
        if role != HiveRole::Unidentified {
            hive.register_identity(&mut shield, Some("S-1-test"))
                .unwrap();
        } else {
            assert_eq!(shield.assess(&off("")).tier, RiskTier::T0);
        }
    }
}
