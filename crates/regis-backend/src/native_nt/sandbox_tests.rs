use super::*;
use crate::Win32Backend;
use regis_core::{RegBackend, RegReadBackend, tx::RawValue};
use std::ptr::null;
use windows_sys::Win32::{
    Storage::FileSystem::DELETE,
    System::Registry::{KEY_ALL_ACCESS, REG_OPTION_CREATE_LINK, RegCreateKeyExW},
};

struct Sandbox(CanonicalPath);
impl Sandbox {
    fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let root = Win32Backend::current_user_root(RegView::Bits64).unwrap();
        let path = root
            .join(
                &format!(
                    "Software\\RegisNative1B-{}-{}",
                    std::process::id(),
                    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                )
                .encode_utf16()
                .collect::<Vec<_>>(),
            )
            .unwrap();
        Win32Backend::new().create_key(&path).unwrap();
        Self(path)
    }
}
impl Drop for Sandbox {
    fn drop(&mut self) {
        Win32Backend::new().delete_key_tree(&self.0).unwrap();
    }
}
struct HiddenKey {
    key: NtKey,
    delete: unsafe extern "system" fn(HANDLE) -> i32,
}
impl Drop for HiddenKey {
    fn drop(&mut self) {
        nt_check("NtDeleteKey(test)", unsafe {
            (self.delete)(self.key.handle)
        })
        .unwrap();
    }
}

#[test]
fn actual_embedded_nul_names_are_exposed_through_canonical_reader() {
    let sandbox = Sandbox::new();
    let backend = NativeNtBackend::new().unwrap();
    let parent = Win32Backend::new()
        .open(&sandbox.0, KEY_ALL_ACCESS)
        .unwrap();
    let name = [65, 0, 0xd800, 66];
    let mut unicode = UnicodeString::new(&name).unwrap();
    let attributes = ObjectAttributes {
        length: size_of::<ObjectAttributes>() as u32,
        root_directory: parent.0,
        object_name: &mut unicode,
        attributes: 0x40,
        security_descriptor: null_mut(),
        security_quality_of_service: null_mut(),
    };
    type Create = unsafe extern "system" fn(
        *mut HANDLE,
        u32,
        *const ObjectAttributes,
        u32,
        *const UnicodeString,
        u32,
        *mut u32,
    ) -> i32;
    let create: Create =
        unsafe { std::mem::transmute(windows::procedure("ntdll.dll", c"NtCreateKey").unwrap()) };
    let mut handle = null_mut();
    nt_check("NtCreateKey(test)", unsafe {
        create(
            &mut handle,
            KEY_ALL_ACCESS | DELETE,
            &attributes,
            0,
            null(),
            0,
            null_mut(),
        )
    })
    .unwrap();
    let hidden = HiddenKey {
        key: NtKey {
            handle,
            close: backend.api.close,
        },
        delete: unsafe {
            std::mem::transmute::<
                unsafe extern "system" fn() -> isize,
                unsafe extern "system" fn(HANDLE) -> i32,
            >(windows::procedure("ntdll.dll", c"NtDeleteKey").unwrap())
        },
    };
    let vname = [78, 0, 0xdfff];
    let unicode = UnicodeString::new(&vname).unwrap();
    let payload = [0_u8, 0xd8, 7];
    type Set = unsafe extern "system" fn(
        HANDLE,
        *const UnicodeString,
        u32,
        u32,
        *const c_void,
        u32,
    ) -> i32;
    let set: Set =
        unsafe { std::mem::transmute(windows::procedure("ntdll.dll", c"NtSetValueKey").unwrap()) };
    nt_check("NtSetValueKey(test)", unsafe {
        set(
            hidden.key.handle,
            &unicode,
            0,
            1,
            payload.as_ptr().cast(),
            3,
        )
    })
    .unwrap();
    let path = sandbox.0.join(&name).unwrap();
    assert_eq!(backend.list_subkeys(&sandbox.0).unwrap()[0].path, path);
    assert_eq!(
        backend.read_value(&path, &vname).unwrap().data.to_raw(),
        payload
    );
    assert_eq!(backend.list_values(&path).unwrap()[0].name, vname);
    assert!(Win32Backend::new().get_key_meta(&path).is_err());
}

#[test]
fn link_reads_and_deletion_never_touch_target() {
    let sandbox = Sandbox::new();
    let win = Win32Backend::new();
    let nt = NativeNtBackend::new().unwrap();
    let target = sandbox.0.join(&[84]).unwrap();
    win.create_key(&target).unwrap();
    win.set_value(
        &target,
        &RawValue {
            name: vec![],
            data: RegValueData::Dword(42),
        },
    )
    .unwrap();
    let parent = win.open(&sandbox.0, KEY_ALL_ACCESS).unwrap();
    let name = windows::wide("Link").unwrap();
    let mut handle = null_mut();
    windows::check("RegCreateKeyExW(link)", unsafe {
        RegCreateKeyExW(
            parent.0,
            name.as_ptr(),
            0,
            null(),
            REG_OPTION_CREATE_LINK,
            KEY_ALL_ACCESS,
            null(),
            &mut handle,
            null_mut(),
        )
    })
    .unwrap();
    let _link = crate::win32::KeyHandle(handle);
    let link = sandbox
        .0
        .join(&"Link".encode_utf16().collect::<Vec<_>>())
        .unwrap();
    win.set_value(
        &link,
        &RawValue {
            name: "SymbolicLinkValue".encode_utf16().collect(),
            data: RegValueData::Link(
                NativePath::from_canonical(&target)
                    .unwrap()
                    .as_utf16()
                    .to_vec(),
            ),
        },
    )
    .unwrap();
    assert!(win.is_symbolic_link(&link).unwrap());
    assert!(
        nt.list_values(&link)
            .unwrap()
            .iter()
            .any(|v| v.data.reg_type() == RegType::Link)
    );
    assert!(win.capture(std::slice::from_ref(&sandbox.0)).is_err());
    let intermediate = link.join(&[88]).unwrap();
    assert!(matches!(
        win.get_key_meta(&intermediate),
        Err(RegError::Unsupported(_))
    ));
    assert!(matches!(
        nt.get_key_meta(&intermediate),
        Err(RegError::Unsupported(_))
    ));
    win.delete_key_tree(&link).unwrap();
    assert_eq!(
        win.read_value(&target, &[]).unwrap().data,
        RegValueData::Dword(42)
    );
}
