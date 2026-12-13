mod common;

use common::{Fixture, SID, confirm};
use regis_app::controller::{AppController, HostAction};
use regis_core::{
    CanonicalPath, CanonicalRoot, RegBackend, RegPath, RegReadBackend, RegType, RegValueData,
    RegView, commands::SearchSelectionItem, reg_format::parse_reg, tx::RawValue,
};
use regis_d2d::ui::{SearchResult, SemanticKind, UiCommand};

fn hkcu(subkey: &str) -> CanonicalPath {
    CanonicalPath::new(
        CanonicalRoot::Hku(SID.into()),
        RegView::Bits64,
        subkey.encode_utf16().collect(),
    )
    .unwrap()
}

fn hklm(subkey: &str) -> CanonicalPath {
    CanonicalPath::new(
        CanonicalRoot::Hklm,
        RegView::Bits64,
        subkey.encode_utf16().collect(),
    )
    .unwrap()
}

fn raw_sz(name: &str, text: &str) -> RawValue {
    RawValue {
        name: name.encode_utf16().collect(),
        data: RegValueData::string(text),
    }
}

fn unlock(app: &mut AppController<'_>, state: &mut regis_d2d::ui::UiState) {
    app.dispatch(state, UiCommand::ToggleReadOnly);
    assert!(!state.read_only_lock);
}

#[test]
fn jump_targets_decode_files_clsid_fallbacks_and_registry_paths() {
    let fixture = Fixture::new();
    fixture.memory.mount_root(CanonicalRoot::Hklm).unwrap();
    let root = hkcu(r"Software\Fixture");
    let target_key = hkcu(r"Software\Fixture\JumpDest");
    fixture.memory.create_key(&target_key).unwrap();

    // Seed primary CLSID and a WOW6432Node-only CLSID to verify fallback resolution.
    let guid = "{11223344-5566-7788-99AA-BBCCDDEEFF00}";
    let guid_wow = "{AABBCCDD-1122-3344-5566-778899001122}";
    let primary_clsid = hklm(&format!(r"SOFTWARE\Classes\CLSID\{guid}"));
    let wow_clsid = hklm(&format!(r"SOFTWARE\Classes\WOW6432Node\CLSID\{guid_wow}"));
    fixture.memory.create_key(&hklm("SOFTWARE")).unwrap();
    fixture
        .memory
        .create_key(&hklm(r"SOFTWARE\Classes"))
        .unwrap();
    fixture
        .memory
        .create_key(&hklm(r"SOFTWARE\Classes\CLSID"))
        .unwrap();
    fixture.memory.create_key(&primary_clsid).unwrap();
    fixture
        .memory
        .create_key(&hklm(r"SOFTWARE\Classes\WOW6432Node"))
        .unwrap();
    fixture
        .memory
        .create_key(&hklm(r"SOFTWARE\Classes\WOW6432Node\CLSID"))
        .unwrap();
    fixture.memory.create_key(&wow_clsid).unwrap();

    let existing_file = fixture.directory.0.join("sample.txt");
    std::fs::write(&existing_file, b"ok").unwrap();
    let missing_file_in_existing_dir = fixture.directory.0.join("missing.exe");

    fixture
        .memory
        .set_value(
            &root,
            &raw_sz(
                "CmdFile",
                &format!("\"{}\" --flag", existing_file.display()),
            ),
        )
        .unwrap();
    fixture
        .memory
        .set_value(&root, &raw_sz("ClsidRef", guid))
        .unwrap();
    fixture
        .memory
        .set_value(&root, &raw_sz("RegRef", r"HKCU\Software\Fixture\JumpDest"))
        .unwrap();

    let (mut app, mut state) = fixture.controller();

    // Verify DecodeCards generated for all 3 categories.
    let cmd_val = state
        .current_values
        .iter()
        .find(|v| v.value.name == "CmdFile")
        .unwrap();
    assert!(
        cmd_val
            .cards
            .iter()
            .any(|c| c.kind == SemanticKind::FilePath
                && c.jump.as_deref() == Some(&existing_file.to_string_lossy()))
    );
    let clsid_val = state
        .current_values
        .iter()
        .find(|v| v.value.name == "ClsidRef")
        .unwrap();
    assert!(
        clsid_val
            .cards
            .iter()
            .any(|c| c.kind == SemanticKind::Clsid)
    );
    let reg_val = state
        .current_values
        .iter()
        .find(|v| v.value.name == "RegRef")
        .unwrap();
    assert!(
        reg_val
            .cards
            .iter()
            .any(|c| c.kind == SemanticKind::RegistryPath)
    );

    // 1. LocateFile existing file -> RevealInExplorer with select = true.
    app.dispatch(
        &mut state,
        UiCommand::LocateFile(existing_file.to_string_lossy().into_owned()),
    );
    let actions = app.drain_host_actions();
    assert!(actions.iter().any(|a| matches!(
        a,
        HostAction::RevealInExplorer { path, select: true } if path == &existing_file.to_string_lossy()
    )));

    // 2. LocateFile missing file whose parent exists -> open parent dir with select = false + toast.
    app.dispatch(
        &mut state,
        UiCommand::LocateFile(missing_file_in_existing_dir.to_string_lossy().into_owned()),
    );
    let actions = app.drain_host_actions();
    assert!(
        actions
            .iter()
            .any(|a| matches!(a, HostAction::RevealInExplorer { select: false, .. }))
    );
    assert!(
        state
            .toasts
            .iter()
            .any(|t| t.message.contains("已打开所在目录"))
    );

    // 3. JumpClsid resolves primary HKCR\CLSID\{guid} and falls back to WOW6432Node.
    app.dispatch(&mut state, UiCommand::JumpClsid(guid.into()));
    assert_eq!(state.path(), format!(r"HKEY_CLASSES_ROOT\CLSID\{guid}"));
    app.dispatch(&mut state, UiCommand::JumpClsid(guid_wow.into()));
    assert_eq!(
        state.path(),
        format!(r"HKEY_CLASSES_ROOT\WOW6432Node\CLSID\{guid_wow}")
    );

    // 4. Jump registry path.
    app.dispatch(
        &mut state,
        UiCommand::Navigate(r"HKCU\Software\Fixture\JumpDest".into()),
    );
    assert_eq!(state.path(), r"HKEY_CURRENT_USER\Software\Fixture\JumpDest");
}

#[test]
fn search_batch_delete_export_and_single_undo() {
    let fixture = Fixture::new();
    let root = hkcu(r"Software\Fixture");
    let sub_a = hkcu(r"Software\Fixture\BatchA");
    let sub_b = hkcu(r"Software\Fixture\BatchB");
    fixture.memory.create_key(&sub_a).unwrap();
    fixture.memory.create_key(&sub_b).unwrap();
    fixture
        .memory
        .set_value(&sub_a, &raw_sz("AVal", "hello"))
        .unwrap();
    fixture
        .memory
        .set_value(&root, &raw_sz("KeepVal", "stay"))
        .unwrap();
    fixture
        .memory
        .set_value(&root, &raw_sz("DropVal", "gone"))
        .unwrap();

    let (mut app, mut state) = fixture.controller();
    state.search_results = vec![
        SearchResult {
            path: r"HKEY_CURRENT_USER\Software\Fixture\BatchA".into(),
            name: String::new(),
            reg_type: RegType::None,
            preview: String::new(),
        },
        SearchResult {
            path: r"HKEY_CURRENT_USER\Software\Fixture".into(),
            name: "DropVal".into(),
            reg_type: RegType::Sz,
            preview: "gone".into(),
        },
        SearchResult {
            path: r"HKEY_CURRENT_USER\Software\Fixture".into(),
            name: "KeepVal".into(),
            reg_type: RegType::Sz,
            preview: "stay".into(),
        },
    ];
    state.search_key_results.insert(0);

    let selected = vec![
        SearchSelectionItem {
            path: r"HKEY_CURRENT_USER\Software\Fixture\BatchA".into(),
            value_name: None,
        },
        SearchSelectionItem {
            path: r"HKEY_CURRENT_USER\Software\Fixture".into(),
            value_name: Some("DropVal".into()),
        },
    ];

    // Batch export produces valid UTF-16LE .reg v5 with both the key subtree and selected value.
    let reg_bytes = app.build_search_export_reg(&selected).unwrap();
    assert!(reg_bytes.starts_with(&[0xFF, 0xFE]));
    let parsed = parse_reg(&reg_bytes).unwrap();
    assert!(parsed.operations.len() >= 3);

    // Read-only lock blocks batch delete.
    app.dispatch(
        &mut state,
        UiCommand::BatchDeleteSearchResults(selected.clone()),
    );
    assert!(fixture.memory.get_key_meta(&sub_a).is_ok());

    // Unlock and batch delete in one transaction batch.
    unlock(&mut app, &mut state);
    app.dispatch(&mut state, UiCommand::BatchDeleteSearchResults(selected));
    confirm(&mut app, &mut state);

    assert!(fixture.memory.get_key_meta(&sub_a).is_err());
    assert!(
        fixture
            .memory
            .read_value(&root, &"DropVal".encode_utf16().collect::<Vec<_>>())
            .is_err()
    );
    assert!(
        fixture
            .memory
            .read_value(&root, &"KeepVal".encode_utf16().collect::<Vec<_>>())
            .is_ok()
    );
    // Search results synced: only KeepVal remains.
    assert_eq!(state.search_results.len(), 1);
    assert_eq!(state.search_results[0].name, "KeepVal");

    // Single Ctrl+Z undoes BOTH the deleted value AND the deleted key!
    app.dispatch(&mut state, UiCommand::Undo);
    confirm(&mut app, &mut state);
    assert!(fixture.memory.get_key_meta(&sub_a).is_ok());
    assert!(
        fixture
            .memory
            .read_value(&sub_a, &"AVal".encode_utf16().collect::<Vec<_>>())
            .is_ok()
    );
    assert!(
        fixture
            .memory
            .read_value(&root, &"DropVal".encode_utf16().collect::<Vec<_>>())
            .is_ok()
    );
}

#[test]
fn find_and_replace_preview_rehearsal_commit_and_single_undo() {
    let fixture = Fixture::new();
    let root = hkcu(r"Software\Fixture");
    fixture
        .memory
        .set_value(&root, &raw_sz("SzPath", r"C:\OldRoot\app.exe"))
        .unwrap();
    fixture
        .memory
        .set_value(
            &root,
            &RawValue {
                name: "ExpPath".encode_utf16().collect(),
                data: RegValueData::ExpandSz(
                    r"%OLDROOT%\bin\tool.exe\0"
                        .replace("\\0", "\0")
                        .encode_utf16()
                        .collect(),
                ),
            },
        )
        .unwrap();
    fixture
        .memory
        .set_value(
            &root,
            &RawValue {
                name: "MultiVal".encode_utf16().collect(),
                data: RegValueData::MultiSz(vec![
                    "OldRoot\\one".encode_utf16().collect(),
                    "keep".encode_utf16().collect(),
                ]),
            },
        )
        .unwrap();

    let (mut app, mut state) = fixture.controller();
    let targets = vec![
        SearchSelectionItem {
            path: r"HKEY_CURRENT_USER\Software\Fixture".into(),
            value_name: Some("SzPath".into()),
        },
        SearchSelectionItem {
            path: r"HKEY_CURRENT_USER\Software\Fixture".into(),
            value_name: Some("ExpPath".into()),
        },
        SearchSelectionItem {
            path: r"HKEY_CURRENT_USER\Software\Fixture".into(),
            value_name: Some("MultiVal".into()),
        },
        SearchSelectionItem {
            path: r"HKEY_CURRENT_USER\Software\Fixture".into(),
            value_name: Some("Number".into()),
        },
    ];

    // Preview (case-insensitive) matches all 3 string values and skips DWORD Number.
    app.dispatch(
        &mut state,
        UiCommand::PreviewFindReplace {
            find: "OldRoot".into(),
            replace: "NewRoot".into(),
            case_sensitive: false,
            targets: targets.clone(),
        },
    );
    assert_eq!(state.find_replace.preview.len(), 3);

    // Case-sensitive skips %OLDROOT% (uppercase).
    app.dispatch(
        &mut state,
        UiCommand::PreviewFindReplace {
            find: "OldRoot".into(),
            replace: "NewRoot".into(),
            case_sensitive: true,
            targets: targets.clone(),
        },
    );
    assert_eq!(state.find_replace.preview.len(), 2);

    // Rehearsal mode writes only to overlay, never live backend.
    unlock(&mut app, &mut state);
    app.dispatch(&mut state, UiCommand::ToggleRehearsal);
    assert!(state.rehearsing);
    // Entering rehearsal resets the rehearsal session's read-only lock.
    unlock(&mut app, &mut state);
    app.dispatch(
        &mut state,
        UiCommand::ApplyFindReplace {
            find: "OldRoot".into(),
            replace: "NewRoot".into(),
            case_sensitive: false,
            targets: targets.clone(),
        },
    );
    confirm(&mut app, &mut state);
    // Rehearsal overlay shows the replaced text without touching the live backend.
    let rehearsal_sz = state
        .current_values
        .iter()
        .find(|v| v.value.name == "SzPath")
        .unwrap();
    assert_eq!(
        rehearsal_sz.value.data,
        RegValueData::string(r"C:\NewRoot\app.exe")
    );
    // Live backend must still have OldRoot!
    let live_sz = fixture
        .memory
        .read_value(&root, &"SzPath".encode_utf16().collect::<Vec<_>>())
        .unwrap();
    assert_eq!(live_sz.data, RegValueData::string(r"C:\OldRoot\app.exe"));

    // Exit rehearsal cleanly and apply on live backend.
    app.discard_rehearsal(&mut state).unwrap();
    assert!(!state.rehearsing);

    app.dispatch(
        &mut state,
        UiCommand::ApplyFindReplace {
            find: "OldRoot".into(),
            replace: "NewRoot".into(),
            case_sensitive: false,
            targets,
        },
    );
    confirm(&mut app, &mut state);

    assert_eq!(
        fixture
            .memory
            .read_value(&root, &"SzPath".encode_utf16().collect::<Vec<_>>())
            .unwrap()
            .data,
        RegValueData::string(r"C:\NewRoot\app.exe")
    );
    assert_eq!(
        fixture
            .memory
            .read_value(&root, &"MultiVal".encode_utf16().collect::<Vec<_>>())
            .unwrap()
            .data,
        RegValueData::MultiSz(vec![
            "NewRoot\\one".encode_utf16().collect(),
            "keep".encode_utf16().collect(),
        ])
    );

    // Single Ctrl+Z reverts ALL 3 replaced values!
    app.dispatch(&mut state, UiCommand::Undo);
    confirm(&mut app, &mut state);
    assert_eq!(
        fixture
            .memory
            .read_value(&root, &"SzPath".encode_utf16().collect::<Vec<_>>())
            .unwrap()
            .data,
        RegValueData::string(r"C:\OldRoot\app.exe")
    );
    assert_eq!(
        fixture
            .memory
            .read_value(&root, &"MultiVal".encode_utf16().collect::<Vec<_>>())
            .unwrap()
            .data,
        RegValueData::MultiSz(vec![
            "OldRoot\\one".encode_utf16().collect(),
            "keep".encode_utf16().collect(),
        ])
    );
}

#[test]
fn copy_paste_subkey_and_values_with_conflict_renaming_undo_redo_and_restart() {
    let fixture = Fixture::new();
    let src = hkcu(r"Software\Fixture\Src");
    let src_child = hkcu(r"Software\Fixture\Src\Child");
    let dst = hkcu(r"Software\Fixture\Dst");
    fixture.memory.create_key(&src).unwrap();
    fixture.memory.create_key(&src_child).unwrap();
    fixture.memory.create_key(&dst).unwrap();
    fixture
        .memory
        .set_value(&src, &raw_sz("Alpha", "one"))
        .unwrap();
    fixture
        .memory
        .set_value(
            &src_child,
            &RawValue {
                name: "Bin".encode_utf16().collect(),
                data: RegValueData::Binary(vec![0xDE, 0xAD, 0xBE, 0xEF]),
            },
        )
        .unwrap();

    {
        let (mut app, mut state) = fixture.controller();
        unlock(&mut app, &mut state);

        // Copy & paste values twice into Dst -> Alpha, then Alpha - 副本.
        app.dispatch(
            &mut state,
            UiCommand::CopyValues {
                path: r"HKEY_CURRENT_USER\Software\Fixture\Src".into(),
                names: vec!["Alpha".into()],
            },
        );
        app.dispatch(
            &mut state,
            UiCommand::PasteToKey(r"HKEY_CURRENT_USER\Software\Fixture\Dst".into()),
        );
        confirm(&mut app, &mut state);
        app.dispatch(
            &mut state,
            UiCommand::PasteToKey(r"HKEY_CURRENT_USER\Software\Fixture\Dst".into()),
        );
        confirm(&mut app, &mut state);

        assert_eq!(
            fixture
                .memory
                .read_value(&dst, &"Alpha".encode_utf16().collect::<Vec<_>>())
                .unwrap()
                .data,
            RegValueData::string("one")
        );
        assert_eq!(
            fixture
                .memory
                .read_value(&dst, &"Alpha - 副本".encode_utf16().collect::<Vec<_>>())
                .unwrap()
                .data,
            RegValueData::string("one")
        );

        // Copy subkey Src (with nested Child + binary value) and paste into Dst twice.
        app.dispatch(
            &mut state,
            UiCommand::CopySubkey(r"HKEY_CURRENT_USER\Software\Fixture\Src".into()),
        );
        app.dispatch(
            &mut state,
            UiCommand::PasteToKey(r"HKEY_CURRENT_USER\Software\Fixture\Dst".into()),
        );
        confirm(&mut app, &mut state);
        app.dispatch(
            &mut state,
            UiCommand::PasteToKey(r"HKEY_CURRENT_USER\Software\Fixture\Dst".into()),
        );
        confirm(&mut app, &mut state);

        let copy1_child = hkcu(r"Software\Fixture\Dst\Src\Child");
        let copy2 = hkcu(r"Software\Fixture\Dst\Src - 副本");
        let copy2_child = hkcu(r"Software\Fixture\Dst\Src - 副本\Child");
        assert_eq!(
            fixture
                .memory
                .read_value(&copy1_child, &"Bin".encode_utf16().collect::<Vec<_>>())
                .unwrap()
                .data,
            RegValueData::Binary(vec![0xDE, 0xAD, 0xBE, 0xEF])
        );
        assert!(fixture.memory.get_key_meta(&copy2).is_ok());
        assert!(fixture.memory.get_key_meta(&copy2_child).is_ok());

        // Single Ctrl+Z undoes the entire second pasted subtree, then Ctrl+Y redoes it!
        app.dispatch(&mut state, UiCommand::Undo);
        confirm(&mut app, &mut state);
        assert!(fixture.memory.get_key_meta(&copy2).is_err());

        app.dispatch(&mut state, UiCommand::Redo);
        confirm(&mut app, &mut state);
        assert!(fixture.memory.get_key_meta(&copy2_child).is_ok());
    }

    // Restart AppController with the same directory: persisted undo-batches.json + undo.jsonl
    // allow a single Ctrl+Z after restart to undo the entire pasted subtree!
    {
        let (mut app, mut state) = fixture.controller();
        unlock(&mut app, &mut state);
        app.dispatch(&mut state, UiCommand::Undo);
        confirm(&mut app, &mut state);
        let copy2 = hkcu(r"Software\Fixture\Dst\Src - 副本");
        assert!(fixture.memory.get_key_meta(&copy2).is_err());
        // First copy remains intact.
        let copy1 = hkcu(r"Software\Fixture\Dst\Src");
        assert!(fixture.memory.get_key_meta(&copy1).is_ok());
        assert_eq!(
            RegPath::parse(r"HKCU\Software\Fixture\Dst\Src")
                .unwrap()
                .leaf(),
            "Src"
        );
    }
}

#[cfg(windows)]
#[test]
fn real_windows_e2e_power_features() {
    use regis_app::{
        backend::BackendRouter, cli::GuiOptions, controller::ControllerOptions,
        platform::current_sid,
    };
    use regis_backend::Win32Backend;
    use std::sync::Arc;

    let sid = current_sid().expect("current Windows SID");
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis();
    let root_subkey = format!(r"Software\Regis_E2E_PowerFeatures_{ts}");
    let root_display = format!(r"HKEY_CURRENT_USER\{root_subkey}");
    let real_hkcu = |sub: &str| {
        CanonicalPath::new(
            CanonicalRoot::Hku(sid.clone()),
            RegView::Bits64,
            sub.encode_utf16().collect(),
        )
        .unwrap()
    };

    let win32 = Arc::new(Win32Backend::new());
    let root = real_hkcu(&root_subkey);

    struct RegCleanup {
        win32: Arc<Win32Backend>,
        root: CanonicalPath,
    }
    impl Drop for RegCleanup {
        fn drop(&mut self) {
            let _ = self.win32.delete_key_tree(&self.root);
        }
    }
    let _cleanup = RegCleanup {
        win32: win32.clone(),
        root: root.clone(),
    };

    let dir = common::Directory::new();
    let router = Arc::new(BackendRouter::new(win32.clone()));

    // Seed real Windows registry tree under HKCU\Software\Regis_E2E_PowerFeatures_<ts>
    let target_sub = real_hkcu(&format!(r"{root_subkey}\TargetSub"));
    let batch_sub = real_hkcu(&format!(r"{root_subkey}\BatchSub"));
    let copy_src = real_hkcu(&format!(r"{root_subkey}\CopySrc"));
    let copy_src_nested = real_hkcu(&format!(r"{root_subkey}\CopySrc\Nested"));
    let copy_dst = real_hkcu(&format!(r"{root_subkey}\CopyDst"));
    for key in [
        &root,
        &target_sub,
        &batch_sub,
        &copy_src,
        &copy_src_nested,
        &copy_dst,
    ] {
        win32.create_key(key).unwrap();
    }

    // 1. Jump targets
    let clsid_this_pc = "{20D04FE0-3AEA-1069-A2D8-08002B30309D}";
    win32
        .set_value(
            &root,
            &raw_sz("CmdNotepad", r#""%SystemRoot%\System32\notepad.exe" --e2e"#),
        )
        .unwrap();
    win32
        .set_value(&root, &raw_sz("ClsidRef", clsid_this_pc))
        .unwrap();
    win32
        .set_value(
            &root,
            &raw_sz("RegRef", &format!(r"HKCU\{root_subkey}\TargetSub")),
        )
        .unwrap();

    // 2. Batch delete & export
    win32
        .set_value(&batch_sub, &raw_sz("SubVal", "inside"))
        .unwrap();
    win32.set_value(&root, &raw_sz("DropVal", "drop")).unwrap();
    win32.set_value(&root, &raw_sz("KeepVal", "keep")).unwrap();

    // 3. Find & Replace
    win32
        .set_value(&root, &raw_sz("FrSz", r"C:\OldToken\a.txt"))
        .unwrap();
    win32
        .set_value(
            &root,
            &RawValue {
                name: "FrExpand".encode_utf16().collect(),
                data: RegValueData::ExpandSz(
                    r"%OLDTOKEN%\b.txt".encode_utf16().chain([0]).collect(),
                ),
            },
        )
        .unwrap();
    win32
        .set_value(
            &root,
            &RawValue {
                name: "FrMulti".encode_utf16().collect(),
                data: RegValueData::MultiSz(vec![
                    "OldToken-1".encode_utf16().collect(),
                    "OldToken-2".encode_utf16().collect(),
                ]),
            },
        )
        .unwrap();
    win32
        .set_value(
            &root,
            &RawValue {
                name: "FrDword".encode_utf16().collect(),
                data: RegValueData::Dword(7),
            },
        )
        .unwrap();

    // 4. Copy & Paste
    win32
        .set_value(&copy_src, &raw_sz("ValA", "alpha"))
        .unwrap();
    win32
        .set_value(
            &copy_src_nested,
            &RawValue {
                name: "Bin".encode_utf16().collect(),
                data: RegValueData::Binary(vec![0xCA, 0xFE, 0xBA, 0xBE]),
            },
        )
        .unwrap();

    let (mut app, mut state) = AppController::new(
        &router,
        ControllerOptions {
            initial: GuiOptions {
                path: Some(RegPath::parse(&root_display).unwrap()),
                ..Default::default()
            },
            sid: sid.clone(),
            directory: dir.0.clone(),
            ..Default::default()
        },
    )
    .unwrap();
    unlock(&mut app, &mut state);

    // --- E2E 1: Jump targets ---
    let cmd_val = state
        .current_values
        .iter()
        .find(|v| v.value.name == "CmdNotepad")
        .unwrap();
    let file_card = cmd_val
        .cards
        .iter()
        .find(|c| c.kind == SemanticKind::FilePath)
        .expect("FilePath DecodeCard for notepad.exe");
    let resolved_notepad = file_card.jump.clone().unwrap();
    app.dispatch(&mut state, UiCommand::LocateFile(resolved_notepad));
    let actions = app.drain_host_actions();
    assert!(actions.iter().any(|a| matches!(
        a,
        HostAction::RevealInExplorer { path, select: true }
            if path.to_ascii_lowercase().ends_with("notepad.exe")
    )));

    app.dispatch(&mut state, UiCommand::JumpClsid(clsid_this_pc.into()));
    assert_eq!(
        state.path().to_ascii_uppercase(),
        format!(r"HKEY_CLASSES_ROOT\CLSID\{clsid_this_pc}").to_ascii_uppercase()
    );

    app.dispatch(
        &mut state,
        UiCommand::Navigate(format!(r"HKCU\{root_subkey}\TargetSub")),
    );
    assert_eq!(state.path(), format!(r"{root_display}\TargetSub"));

    // --- E2E 2: Search batch export + batch delete + single Ctrl+Z ---
    let selection = vec![
        SearchSelectionItem {
            path: format!(r"{root_display}\BatchSub"),
            value_name: None,
        },
        SearchSelectionItem {
            path: root_display.clone(),
            value_name: Some("DropVal".into()),
        },
    ];
    let export_path = dir.0.join("e2e-batch.reg");
    let reg_bytes = app.build_search_export_reg(&selection).unwrap();
    std::fs::write(&export_path, &reg_bytes).unwrap();
    assert_eq!(&reg_bytes[..2], &[0xFF, 0xFE]);
    let parsed = parse_reg(&reg_bytes).unwrap();
    assert!(parsed.operations.len() >= 2);

    app.dispatch(&mut state, UiCommand::BatchDeleteSearchResults(selection));
    confirm(&mut app, &mut state);
    assert!(win32.get_key_meta(&batch_sub).is_err());
    assert!(
        win32
            .read_value(&root, &"DropVal".encode_utf16().collect::<Vec<_>>())
            .is_err()
    );
    assert!(
        win32
            .read_value(&root, &"KeepVal".encode_utf16().collect::<Vec<_>>())
            .is_ok()
    );

    // Single Ctrl+Z restores both BatchSub (with SubVal) and DropVal!
    app.dispatch(&mut state, UiCommand::Undo);
    confirm(&mut app, &mut state);
    assert!(win32.get_key_meta(&batch_sub).is_ok());
    assert_eq!(
        win32
            .read_value(&batch_sub, &"SubVal".encode_utf16().collect::<Vec<_>>())
            .unwrap()
            .data,
        RegValueData::string("inside")
    );
    assert_eq!(
        win32
            .read_value(&root, &"DropVal".encode_utf16().collect::<Vec<_>>())
            .unwrap()
            .data,
        RegValueData::string("drop")
    );

    // --- E2E 3: Find & Replace preview + commit + single Ctrl+Z ---
    let fr_targets = vec![
        SearchSelectionItem {
            path: root_display.clone(),
            value_name: Some("FrSz".into()),
        },
        SearchSelectionItem {
            path: root_display.clone(),
            value_name: Some("FrExpand".into()),
        },
        SearchSelectionItem {
            path: root_display.clone(),
            value_name: Some("FrMulti".into()),
        },
        SearchSelectionItem {
            path: root_display.clone(),
            value_name: Some("FrDword".into()),
        },
    ];
    app.dispatch(
        &mut state,
        UiCommand::PreviewFindReplace {
            find: "OldToken".into(),
            replace: "NewToken".into(),
            case_sensitive: false,
            targets: fr_targets.clone(),
        },
    );
    assert_eq!(state.find_replace.preview.len(), 3);

    app.dispatch(
        &mut state,
        UiCommand::ApplyFindReplace {
            find: "OldToken".into(),
            replace: "NewToken".into(),
            case_sensitive: false,
            targets: fr_targets,
        },
    );
    confirm(&mut app, &mut state);
    assert_eq!(
        win32
            .read_value(&root, &"FrSz".encode_utf16().collect::<Vec<_>>())
            .unwrap()
            .data,
        RegValueData::string(r"C:\NewToken\a.txt")
    );
    assert_eq!(
        win32
            .read_value(&root, &"FrMulti".encode_utf16().collect::<Vec<_>>())
            .unwrap()
            .data,
        RegValueData::MultiSz(vec![
            "NewToken-1".encode_utf16().collect(),
            "NewToken-2".encode_utf16().collect(),
        ])
    );

    app.dispatch(&mut state, UiCommand::Undo);
    confirm(&mut app, &mut state);
    assert_eq!(
        win32
            .read_value(&root, &"FrSz".encode_utf16().collect::<Vec<_>>())
            .unwrap()
            .data,
        RegValueData::string(r"C:\OldToken\a.txt")
    );

    // --- E2E 4: Cross-path Copy / Paste subkey & values + conflict rename + Undo/Redo ---
    let src_display = format!(r"{root_display}\CopySrc");
    let dst_display = format!(r"{root_display}\CopyDst");
    app.dispatch(&mut state, UiCommand::CopySubkey(src_display.clone()));
    app.dispatch(&mut state, UiCommand::PasteToKey(dst_display.clone()));
    confirm(&mut app, &mut state);
    app.dispatch(&mut state, UiCommand::PasteToKey(dst_display.clone()));
    confirm(&mut app, &mut state);

    let copy1 = real_hkcu(&format!(r"{root_subkey}\CopyDst\CopySrc\Nested"));
    let copy2 = real_hkcu(&format!(r"{root_subkey}\CopyDst\CopySrc - 副本\Nested"));
    assert_eq!(
        win32
            .read_value(&copy1, &"Bin".encode_utf16().collect::<Vec<_>>())
            .unwrap()
            .data,
        RegValueData::Binary(vec![0xCA, 0xFE, 0xBA, 0xBE])
    );
    assert!(win32.get_key_meta(&copy2).is_ok());

    // Undo & Redo second pasted subtree
    app.dispatch(&mut state, UiCommand::Undo);
    confirm(&mut app, &mut state);
    assert!(win32.get_key_meta(&copy2).is_err());
    app.dispatch(&mut state, UiCommand::Redo);
    confirm(&mut app, &mut state);
    assert!(win32.get_key_meta(&copy2).is_ok());

    // Copy & Paste value twice -> conflict rename
    app.dispatch(
        &mut state,
        UiCommand::CopyValues {
            path: src_display,
            names: vec!["ValA".into()],
        },
    );
    app.dispatch(&mut state, UiCommand::PasteToKey(dst_display.clone()));
    confirm(&mut app, &mut state);
    app.dispatch(&mut state, UiCommand::PasteToKey(dst_display));
    confirm(&mut app, &mut state);
    assert_eq!(
        win32
            .read_value(&copy_dst, &"ValA".encode_utf16().collect::<Vec<_>>())
            .unwrap()
            .data,
        RegValueData::string("alpha")
    );
    assert_eq!(
        win32
            .read_value(&copy_dst, &"ValA - 副本".encode_utf16().collect::<Vec<_>>())
            .unwrap()
            .data,
        RegValueData::string("alpha")
    );

    // Explicit cleanup + verify deleted
    drop(_cleanup);
    assert!(win32.get_key_meta(&root).is_err());
}
