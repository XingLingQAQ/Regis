use super::*;

struct Sandbox(CanonicalPath);
impl Sandbox {
    fn new() -> Self {
        let path = Win32Backend::current_user_root(RegView::Bits64)
            .unwrap()
            .join(
                &format!("Software\\RegisRemoteReview-{}", std::process::id())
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

#[test]
fn machine_guid_lookup_rejects_intermediate_links() {
    use windows_sys::Win32::System::Registry::{
        KEY_ALL_ACCESS, REG_OPTION_CREATE_LINK, RegCreateKeyExW,
    };
    let sandbox = Sandbox::new();
    let backend = Win32Backend::new();
    let units = |s: &str| s.encode_utf16().collect::<Vec<_>>();
    for name in [
        "Software",
        r"Software\Microsoft",
        r"Software\Microsoft\Cryptography",
    ] {
        backend
            .create_key(&sandbox.0.join(&units(name)).unwrap())
            .unwrap();
    }
    let guid = "01234567-89ab-cdef-0123-456789abcdef";
    backend
        .set_value(
            &sandbox
                .0
                .join(&units(r"Software\Microsoft\Cryptography"))
                .unwrap(),
            &RawValue {
                name: units("MachineGuid"),
                data: RegValueData::string(guid),
            },
        )
        .unwrap();
    let root = backend.open(&sandbox.0, KEY_ALL_ACCESS).unwrap();
    assert_eq!(
        machine_guid(root.0, &CancellationToken::new()).unwrap(),
        guid
    );
    let source = sandbox.0.join(&units(r"Software\Microsoft")).unwrap();
    let target = sandbox.0.join(&units(r"Software\Target")).unwrap();
    backend.rename_key(&source, &target).unwrap();
    let software = backend
        .open(&sandbox.0.join(&units("Software")).unwrap(), KEY_ALL_ACCESS)
        .unwrap();
    let name = windows::wide("Microsoft").unwrap();
    let mut handle = null_mut();
    windows::check("RegCreateKeyExW(test link)", unsafe {
        RegCreateKeyExW(
            software.0,
            name.as_ptr(),
            0,
            std::ptr::null(),
            REG_OPTION_CREATE_LINK,
            KEY_ALL_ACCESS,
            std::ptr::null(),
            &mut handle,
            null_mut(),
        )
    })
    .unwrap();
    let _link = KeyHandle(handle);
    backend
        .set_value(
            &source,
            &RawValue {
                name: units("SymbolicLinkValue"),
                data: RegValueData::Link(
                    crate::native_nt::NativePath::from_canonical(&target)
                        .unwrap()
                        .as_utf16()
                        .to_vec(),
                ),
            },
        )
        .unwrap();
    assert!(matches!(
        machine_guid(root.0, &CancellationToken::new()),
        Err(RegError::Unsupported(_))
    ));
}

#[test]
fn guid_is_validated_without_accepting_truncated_or_nul_names() {
    assert!(validate_guid("01234567-89AB-CDEF-0123-456789abcdef").is_ok());
    for text in [
        "",
        "guid",
        "01234567-89ab-cdef-0123-456789abcde",
        "01234567-89ab-cdef-0123-456789abcdez",
        "01234567-89ab-cdef-0123-456789abcdef\0",
    ] {
        assert!(validate_guid(text).is_err());
    }
}
#[test]
fn invalid_machine_names_are_rejected_before_network_access() {
    for name in ["", r"\\server", r"HKLM\Software", "server\0name"] {
        assert!(matches!(
            RemoteBackend::connect(name, None, CancellationToken::new()),
            Err(RegError::InvalidPath(_))
        ));
    }
}
#[test]
fn cancelled_connection_does_not_enter_rpc() {
    let cancel = CancellationToken::new();
    cancel.cancel();
    assert!(
        matches!(RemoteBackend::connect("unused-host",None,cancel),Err(RegError::Io(e)) if e.kind()==std::io::ErrorKind::Interrupted)
    );
}
