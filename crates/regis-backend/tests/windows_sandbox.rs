#![cfg(windows)]
mod common;
use common::*;
use regis_backend::{
    BackupPrivileges, CancellationToken, KeyWatcher, Win32Backend, watcher::WatchChange,
};
use regis_core::{
    RegBackend, RegError, RegReadBackend, RegType, RegValueData, RegView, tx::RawValue,
};
#[test]
fn exact_string_writes_preserve_odd_and_missing_terminators() {
    let sandbox = Sandbox::new();
    let b = Win32Backend::new();
    for code in [1, 2, 7] {
        for (i, bytes) in [
            vec![],
            vec![65],
            vec![0, 0xd8, 7],
            vec![65, 0],
            vec![65, 0, 0, 0],
            vec![65, 0, 0, 0, 0, 0],
        ]
        .into_iter()
        .enumerate()
        {
            let v = RawValue {
                name: vec![0xd800, code as u16, 65 + i as u16],
                data: RegValueData::from_raw(RegType::from_code(code), bytes.clone()),
            };
            b.set_value(&sandbox.0, &v).unwrap();
            assert_eq!(
                b.read_value(&sandbox.0, &v.name).unwrap().data.to_raw(),
                bytes,
                "type {code} sample {i}"
            );
        }
    }
    assert_eq!(b.list_values(&sandbox.0).unwrap().len(), 18);
}
#[test]
fn counted_nul_value_names_survive_write_capture_restore_and_delete() {
    let sandbox = Sandbox::new();
    let backend = Win32Backend::new();
    let prefix = RawValue {
        name: units("prefix"),
        data: RegValueData::Dword(7),
    };
    let hidden = RawValue {
        name: [units("prefix"), vec![0, 0xd800]].concat(),
        data: RegValueData::Sz(vec![65, 0, 66, 0, 0]),
    };
    backend.set_value(&sandbox.0, &prefix).unwrap();
    backend.set_value(&sandbox.0, &hidden).unwrap();
    assert_eq!(
        backend.read_value(&sandbox.0, &hidden.name).unwrap(),
        hidden
    );
    assert_eq!(
        backend.read_value(&sandbox.0, &prefix.name).unwrap(),
        prefix
    );
    let state = backend.capture(std::slice::from_ref(&sandbox.0)).unwrap();
    backend.delete_value(&sandbox.0, &hidden.name).unwrap();
    assert!(matches!(
        backend.read_value(&sandbox.0, &hidden.name),
        Err(RegError::NotFound(_))
    ));
    assert_eq!(
        backend.read_value(&sandbox.0, &prefix.name).unwrap(),
        prefix
    );
    backend.restore(&state).unwrap();
    assert_eq!(
        backend.read_value(&sandbox.0, &hidden.name).unwrap(),
        hidden
    );
    assert!(state.same_data(&backend.capture(std::slice::from_ref(&sandbox.0)).unwrap()));
}

#[test]
fn large_names_binary_and_unknown_types() {
    let sandbox = Sandbox::new();
    let b = Win32Backend::new();
    for v in [
        RawValue {
            name: vec![65; 4096],
            data: RegValueData::Binary(vec![7; 100_000]),
        },
        value(
            "",
            RegValueData::Unknown {
                type_code: 0x9876,
                bytes: vec![1, 2, 3],
            },
        ),
    ] {
        b.set_value(&sandbox.0, &v).unwrap();
        assert_eq!(b.read_value(&sandbox.0, &v.name).unwrap(), v);
        assert!(b.list_values(&sandbox.0).unwrap().contains(&v));
    }
}
#[test]
fn creation_does_not_create_ancestors_and_rename_is_scoped() {
    let sandbox = Sandbox::new();
    let b = Win32Backend::new();
    let missing = sandbox.0.join(&units("Missing\\Child")).unwrap();
    assert!(matches!(b.create_key(&missing), Err(RegError::NotFound(_))));
    let p = sandbox.0.join(&units("Old")).unwrap();
    b.create_key(&p).unwrap();
    let target = sandbox.0.join(&units("New")).unwrap();
    b.rename_key(&p, &target).unwrap();
    assert!(matches!(b.get_key_meta(&p), Err(RegError::NotFound(_))));
    let mut wrong = target.clone();
    wrong.view = RegView::Bits32;
    assert!(b.rename_key(&target, &wrong).is_err());
}
#[test]
fn capture_restore_is_scoped_and_keeps_empty_keys() {
    let sandbox = Sandbox::new();
    let b = Win32Backend::new();
    let p = sandbox.0.join(&units("Tree")).unwrap();
    b.create_key(&p).unwrap();
    b.create_key(&p.join(&units("Empty")).unwrap()).unwrap();
    b.set_value(&p, &value("", RegValueData::Sz(vec![0xdfff])))
        .unwrap();
    let state = b.capture(std::slice::from_ref(&p)).unwrap();
    b.delete_key_tree(&p).unwrap();
    b.restore(&state).unwrap();
    assert!(state.same_data(&b.capture(&[p]).unwrap()));
    assert!(b.get_key_meta(&sandbox.0).is_ok());
}
#[test]
fn watcher_is_armed_before_return_and_cancels_idle_wait() {
    let sandbox = Sandbox::new();
    let (tx, rx) = std::sync::mpsc::channel();
    let watcher = KeyWatcher::start(sandbox.0.clone(), tx).unwrap();
    Win32Backend::new()
        .set_value(&sandbox.0, &value("notify", RegValueData::Dword(42)))
        .unwrap();
    assert_eq!(
        rx.recv_timeout(std::time::Duration::from_secs(5))
            .unwrap()
            .change,
        WatchChange::SubtreeInvalidated
    );
    watcher.stop().unwrap();
}
#[test]
fn watcher_deletion_is_terminal_and_visible() {
    let sandbox = Sandbox::new();
    let p = sandbox.0.join(&units("Watched")).unwrap();
    Win32Backend::new().create_key(&p).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let watcher = KeyWatcher::start(p.clone(), tx).unwrap();
    Win32Backend::new().delete_key_tree(&p).unwrap();
    loop {
        if rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap()
            .change
            == WatchChange::KeyDeleted
        {
            break;
        }
    }
    watcher.stop().unwrap();
}
#[test]
fn cancellation_is_checked_before_open() {
    let cancel = CancellationToken::new();
    cancel.cancel();
    assert!(cancelled(
        Win32Backend::new()
            .with_cancellation(cancel)
            .list_values(&path(""))
            .unwrap_err()
    ));
}
#[test]
fn backup_privileges_guard_requires_real_privileges() {
    match BackupPrivileges::enter() {
        Ok(_guard) => {
            let backend = Win32Backend::new();
            let sandbox = Sandbox::new();
            backend
                .set_value(&sandbox.0, &value("backup", RegValueData::Dword(7)))
                .unwrap();
            let state = backend.capture(std::slice::from_ref(&sandbox.0)).unwrap();
            backend.delete_value(&sandbox.0, &units("backup")).unwrap();
            backend.restore(&state).unwrap();
            assert_eq!(
                backend
                    .read_value(&sandbox.0, &units("backup"))
                    .unwrap()
                    .data,
                RegValueData::Dword(7)
            );
            assert!(matches!(
                backend.list_values(&sandbox.0.join(&units("Missing")).unwrap()),
                Err(RegError::NotFound(_))
            ));
        }
        Err(RegError::AccessDenied(_)) => {}
        Err(RegError::Backend { code: 1300, .. }) => {}
        Err(error) => panic!("unexpected privilege failure: {error}"),
    }
}
