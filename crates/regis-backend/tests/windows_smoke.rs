#![cfg(windows)]
mod common;
use common::*;
use regis_backend::{
    NativeNtBackend, Win32Backend, native_nt::NativePath, try_detect_privilege_level,
};
use regis_core::{RegError, RegReadBackend, RegType, RegView, model::PrivilegeLevel};
#[test]
fn win32_native_read_same_view_and_lossless_values() {
    let win = Win32Backend::new();
    let nt = NativeNtBackend::new().unwrap();
    let p = path(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion");
    for view in [RegView::Bits64, RegView::Bits32] {
        let mut p = p.clone();
        p.view = view;
        let a = win.read_value(&p, &units("ProductName")).unwrap();
        let b = nt.read_value(&p, &units("ProductName")).unwrap();
        assert!(a.data.same_bytes(&b.data));
        assert_eq!(a.data.reg_type(), RegType::Sz);
        assert!(!win.read_acl(&p).unwrap().sddl.is_empty());
    }
    assert!(matches!(
        try_detect_privilege_level().unwrap(),
        PrivilegeLevel::Standard | PrivilegeLevel::Admin
    ));
}
#[test]
fn native_namespace_names_are_separate_from_metadata_reads() {
    let nt = NativeNtBackend::new().unwrap();
    let root = NativePath::new(units(r"\REGISTRY")).unwrap();
    let names = nt.list_subkeys_raw(&root).unwrap();
    assert!(
        names
            .iter()
            .any(|n| n.path.as_utf16() == units(r"\REGISTRY\MACHINE"))
    );
    let machine = path("");
    assert!(
        !Win32Backend::new()
            .list_subkey_names(&machine)
            .unwrap()
            .is_empty()
    );
    assert!(matches!(
        nt.list_values(&path("RegisDoesNotExist-Phase1B")),
        Err(RegError::NotFound(_))
    ));
}

#[test]
fn wow64_view_switch_reads_all_roots_without_access_denied() {
    use regis_core::{CanonicalRoot, model::TargetStatus, path::PathResolver};
    let win = Win32Backend::new();
    let sid = match Win32Backend::current_user_root(RegView::Bits64)
        .unwrap()
        .root
    {
        CanonicalRoot::Hku(s) => s,
        _ => unreachable!(),
    };
    let resolver = PathResolver {
        current_user_sid: sid,
    };

    for raw in [
        "HKCR",
        "HKCU",
        "HKLM",
        "HKCC",
        r"HKCU\Software",
        r"HKLM\SOFTWARE",
        r"HKCC\Software",
    ] {
        for view in [RegView::Bits64, RegView::Bits32] {
            let cp = resolver
                .resolve_display(raw, view, |p| match win.get_key_meta(p) {
                    Ok(_) => Ok(TargetStatus::Exists),
                    Err(RegError::NotFound(_)) => Ok(TargetStatus::Missing),
                    Err(e) => Err(e),
                })
                .unwrap_or_else(|e| panic!("resolve {raw} ({view:?}) failed: {e}"));
            win.get_key_meta(&cp)
                .unwrap_or_else(|e| panic!("get_key_meta {raw} ({view:?}) failed: {e}"));
            win.list_subkeys(&cp)
                .unwrap_or_else(|e| panic!("list_subkeys {raw} ({view:?}) failed: {e}"));
            win.list_values(&cp)
                .unwrap_or_else(|e| panic!("list_values {raw} ({view:?}) failed: {e}"));
            win.read_acl(&cp)
                .unwrap_or_else(|e| panic!("read_acl {raw} ({view:?}) failed: {e}"));
        }
    }
}

#[test]
fn hkcr_reads_real_subkeys_and_does_not_degrade_to_symbolic_link_value() {
    use regis_core::{CanonicalPath, CanonicalRoot, model::TargetStatus, path::PathResolver};
    let win = Win32Backend::new();
    let sid = match Win32Backend::current_user_root(RegView::Bits64)
        .unwrap()
        .root
    {
        CanonicalRoot::Hku(s) => s,
        _ => unreachable!(),
    };
    let resolver = PathResolver {
        current_user_sid: sid.clone(),
    };
    let symbolic_link_name = units("SymbolicLinkValue");

    for view in [RegView::Bits64, RegView::Bits32] {
        let hkcr = resolver
            .resolve_display("HKCR", view, |p| match win.get_key_meta(p) {
                Ok(_) => Ok(TargetStatus::Exists),
                Err(RegError::NotFound(_)) => Ok(TargetStatus::Missing),
                Err(e) => Err(e),
            })
            .unwrap();
        let meta = win.get_key_meta(&hkcr).unwrap();
        assert!(
            meta.subkey_count > 0,
            "HKCR ({view:?}) degraded to 0 subkeys: {meta:?}"
        );
        let children = win.list_subkeys(&hkcr).unwrap();
        assert!(
            !children.is_empty(),
            "HKCR ({view:?}) list_subkeys returned empty"
        );
        let values = win.list_values(&hkcr).unwrap();
        assert!(
            !values
                .iter()
                .any(|v| v.name == symbolic_link_name && v.data.reg_type() == RegType::Link),
            "HKCR ({view:?}) exposed raw SymbolicLinkValue: {values:?}"
        );

        let clsid = resolver
            .resolve_display(r"HKCR\CLSID", view, |p| match win.get_key_meta(p) {
                Ok(_) => Ok(TargetStatus::Exists),
                Err(RegError::NotFound(_)) => Ok(TargetStatus::Missing),
                Err(e) => Err(e),
            })
            .unwrap();
        assert!(win.get_key_meta(&clsid).is_ok());
        let hklm_clsid =
            CanonicalPath::new(CanonicalRoot::Hklm, view, units(r"Software\Classes\CLSID"))
                .unwrap();
        assert!(win.get_key_meta(&hklm_clsid).unwrap().subkey_count > 0);
    }

    // Exact-key link inspection on HKU\<SID>\Software\Classes still reports the kernel link.
    let user_classes = CanonicalPath::new(
        CanonicalRoot::Hku(sid),
        RegView::Bits64,
        units(r"Software\Classes"),
    )
    .unwrap();
    assert!(win.is_symbolic_link(&user_classes).unwrap());
}
