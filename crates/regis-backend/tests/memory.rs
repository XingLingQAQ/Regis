mod common;
use common::*;
use regis_backend::{CancellationToken, KeyFlags, MemoryBackend};
use regis_core::{
    CanonicalRoot, RegBackend, RegError, RegReadBackend, RegType, RegValueData, RegView,
    model::TargetStatus,
};

#[test]
fn crud_case_folding_default_and_counted_names() {
    let b = MemoryBackend::new();
    let p = path("Test");
    b.create_key(&p).unwrap();
    assert!(matches!(b.create_key(&p), Err(RegError::Conflict(_))));
    for name in ["", "NAME", "name"] {
        b.set_value(&p, &value(name, RegValueData::Dword(7)))
            .unwrap();
    }
    assert_eq!(b.list_values(&p).unwrap().len(), 2);
    assert_eq!(
        b.read_value(&p, &units("NaMe")).unwrap().data,
        RegValueData::Dword(7)
    );
    let raw = regis_core::tx::RawValue {
        name: vec![65, 0, 0xd800],
        data: RegValueData::Sz(vec![0xdfff]),
    };
    b.set_value(&p, &raw).unwrap();
    assert_eq!(b.read_value(&p, &raw.name).unwrap(), raw);
    b.delete_value(&p, &units("name")).unwrap();
    assert!(matches!(
        b.delete_value(&p, &units("name")),
        Err(RegError::NotFound(_))
    ));
    b.delete_key_tree(&p).unwrap();
    assert_eq!(b.target_status(&p).unwrap(), TargetStatus::Missing);
}
#[test]
fn creation_requires_parent_and_rejects_roots() {
    let b = MemoryBackend::new();
    assert!(matches!(
        b.create_key(&path("Absent\\Child")),
        Err(RegError::NotFound(_))
    ));
    assert!(b.create_key(&path("")).is_err());
    assert!(b.delete_key_tree(&path("")).is_err());
}
#[test]
fn views_and_root_identity_are_isolated() {
    let b = MemoryBackend::new();
    let p = path("View");
    let mut other = p.clone();
    other.view = RegView::Bits32;
    b.create_key(&p).unwrap();
    assert_eq!(b.target_status(&other).unwrap(), TargetStatus::Missing);
    b.create_key(&other).unwrap();
    b.set_value(&other, &value("", RegValueData::Dword(32)))
        .unwrap();
    assert!(b.list_values(&p).unwrap().is_empty());
    b.mount_root(CanonicalRoot::Hku("S-1-5-21-test".into()))
        .unwrap();
    let mut user = p;
    user.root = CanonicalRoot::Hku("S-1-5-21-test".into());
    b.create_key(&user).unwrap();
    assert!(b.list_values(&user).unwrap().is_empty());
}
#[test]
fn rename_preserves_descendants_and_rejects_cross_view() {
    let b = MemoryBackend::new();
    let p = path("Old");
    seed(&b, &p.join(&units("Child\\Empty")).unwrap());
    b.set_value(&p, &value("raw", RegValueData::Sz(vec![0xd800])))
        .unwrap();
    let target = path("New");
    let mut expected = b.capture(std::slice::from_ref(&p)).unwrap();
    assert_eq!(expected.keys.len(), 3);
    expected.roots = vec![target.clone()];
    for (key, name) in expected
        .keys
        .iter_mut()
        .zip(["New", r"New\Child", r"New\Child\Empty"])
    {
        key.path = path(name);
    }
    b.rename_key(&p, &target).unwrap();
    assert_eq!(b.capture(std::slice::from_ref(&target)).unwrap(), expected);
    assert_eq!(b.target_status(&p).unwrap(), TargetStatus::Missing);
    let mut cross = path("Other");
    cross.view = RegView::Bits32;
    assert!(b.rename_key(&target, &cross).is_err());
    b.create_key(&path("Existing")).unwrap();
    assert!(b.rename_key(&target, &path("Existing")).is_err());
    assert_eq!(b.capture(std::slice::from_ref(&target)).unwrap(), expected);
}
#[test]
fn snapshot_restore_preserves_acl_class_timestamps_and_scope() {
    let b = MemoryBackend::new();
    let p = path("Acl");
    b.create_key(&p).unwrap();
    b.set_acl(&p, "O:SYD:(A;;KR;;;BU)").unwrap();
    b.create_key(&p.join(&units("Child")).unwrap()).unwrap();
    b.create_key(&path("Keep")).unwrap();
    let mut state = b.capture(std::slice::from_ref(&p)).unwrap();
    state.keys[0].class_name = vec![0xd800];
    state.keys[0].last_write_time = Some(123);
    b.restore(&state).unwrap();
    assert_eq!(b.capture(&[p]).unwrap(), state);
    assert_eq!(
        b.target_status(&path("Keep")).unwrap(),
        TargetStatus::Exists
    );
}
#[test]
fn all_raw_types_survive_capture_restore() {
    let b = MemoryBackend::new();
    let p = path("Raw");
    b.create_key(&p).unwrap();
    for code in 0..16 {
        for (i, bytes) in [vec![], vec![0], vec![0, 0xd8, 7], vec![65, 0, 0, 0, 0, 0]]
            .iter()
            .enumerate()
        {
            b.set_value(
                &p,
                &value(
                    &format!("{code}-{i}"),
                    RegValueData::from_raw(RegType::from_code(code), bytes.clone()),
                ),
            )
            .unwrap();
        }
    }
    let state = b.capture(std::slice::from_ref(&p)).unwrap();
    b.delete_key_tree(&p).unwrap();
    b.restore(&state).unwrap();
    assert_eq!(b.capture(&[p]).unwrap(), state);
}
#[test]
fn flags_are_explicit_and_never_lossily_captured() {
    let b = MemoryBackend::new();
    for (p, flags) in [
        (
            path("Volatile"),
            KeyFlags {
                volatile: true,
                symbolic_link: false,
            },
        ),
        (
            path("Link"),
            KeyFlags {
                volatile: false,
                symbolic_link: true,
            },
        ),
    ] {
        b.create_key_with_flags(&p, flags).unwrap();
        assert_eq!(b.key_flags(&p).unwrap(), flags);
        assert!(matches!(
            b.capture(std::slice::from_ref(&p)),
            Err(RegError::Unsupported(_))
        ));
        b.delete_key_tree(&p).unwrap();
    }
}
#[test]
fn cancellation_is_an_error_and_does_not_create_data() {
    let cancel = CancellationToken::new();
    let b = MemoryBackend::new().with_cancellation(cancel.clone());
    cancel.cancel();
    assert!(cancelled(b.create_key(&path("No")).unwrap_err()));
    assert!(cancelled(b.capture(&[path("")]).unwrap_err()));
}
#[test]
fn concurrent_writers_preserve_all_updates() {
    let b = MemoryBackend::new();
    let p = path("Threads");
    b.create_key(&p).unwrap();
    std::thread::scope(|scope| {
        for worker in 0..8 {
            let b = &b;
            let p = &p;
            scope.spawn(move || {
                for i in 0..100 {
                    b.set_value(p, &value(&format!("{worker}-{i}"), RegValueData::Dword(i)))
                        .unwrap();
                }
            });
        }
    });
    assert_eq!(b.get_key_meta(&p).unwrap().value_count, 800);
}
