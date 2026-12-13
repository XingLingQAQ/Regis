use super::*;
use regis_core::{RegType, RegValue, RegValueData, model::PrivilegeLevel};

/// Synthetic registry snapshot; never reads the host registry.
pub fn workspace() -> UiState {
    let path = r"HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced";
    let mut s = UiState {
        tabs: vec![
            TabState::new(1, path),
            TabState::new(
                2,
                r"HKEY_LOCAL_MACHINE\SOFTWARE\Microsoft\Windows\CurrentVersion\Run",
            ),
            TabState::new(3, r"HKEY_CLASSES_ROOT\CLSID"),
        ],
        bookmarks: vec![
            Bookmark {
                label: "资源管理器设置".into(),
                path: path.into(),
            },
            Bookmark {
                label: "开机启动项".into(),
                path: r"HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Run".into(),
            },
            Bookmark {
                label: "环境变量".into(),
                path: r"HKEY_CURRENT_USER\Environment".into(),
            },
        ],
        current_values: vec![
            ValueState::new(RegValue::new("Hidden", RegValueData::Dword(1))),
            ValueState::new(RegValue::new("HideFileExt", RegValueData::Dword(0))),
            ValueState::new(RegValue::new("TaskbarAnimations", RegValueData::Dword(1))),
            ValueState::new(RegValue::new("Start_TrackProgs", RegValueData::Dword(1))),
            ValueState::new(RegValue::new(
                "FeatureFlags",
                RegValueData::Dword(0x8000_0085),
            )),
            ValueState::new(RegValue::new(
                "LastWriteTime",
                RegValueData::Qword(134_094_321_000_000_000),
            )),
            ValueState::new(RegValue::new(
                "DisplayName",
                RegValueData::string("Windows Explorer"),
            )),
            ValueState::new(RegValue::new(
                "ShellPath",
                RegValueData::ExpandSz(
                    r"%SystemRoot%\explorer.exe"
                        .encode_utf16()
                        .chain([0])
                        .collect(),
                ),
            )),
            ValueState::new(RegValue::new(
                "ContextMenu",
                RegValueData::string("{86ca1aa0-34aa-4e8b-a509-50c905bae2a2}"),
            )),
            ValueState::new(RegValue::new(
                "AllowedApps",
                RegValueData::MultiSz(vec![
                    "explorer.exe".encode_utf16().collect(),
                    "regis.exe".encode_utf16().collect(),
                ]),
            )),
            ValueState::new(RegValue::new(
                "WindowState",
                RegValueData::Binary(vec![
                    0x52, 0x45, 0x47, 0x49, 0x53, 0, 0x10, 0x80, 0xFF, 0x7F, 0x01, 0x04, 0x41,
                    0x42, 0x43, 0,
                ]),
            )),
            ValueState::new(RegValue::new("OwnerSID", RegValueData::string("S-1-5-18"))),
            ValueState::new(RegValue::new(
                "LocalizedName",
                RegValueData::string("@shell32.dll,-21770"),
            )),
        ],
        subkey_count: 3,
        last_write: "2026-12-09 10:15".into(),
        values_state: LoadState::Ready,
        environment: [("SystemRoot".into(), r"C:\Windows".into())]
            .into_iter()
            .collect(),
        owner: "SYSTEM".into(),
        acl_summary: vec![
            "TrustedInstaller     完全控制".into(),
            "SYSTEM               完全控制".into(),
            "Administrators       完全控制".into(),
            "Users                只读".into(),
        ],
        dock_open: true,
        dock_tab: DockTab::Search,
        mcp_connected: true,
        privilege_level: PrivilegeLevel::Admin,
        undo_depth: 3,
        redo_depth: 1,
        ..UiState::default()
    };
    s.tabs[0].can_back = true;
    let roots = [
        (r"HKEY_CLASSES_ROOT", 0, 214),
        (r"HKEY_CURRENT_USER", 0, 13),
        (r"HKEY_CURRENT_USER\Environment", 1, 0),
        (r"HKEY_CURRENT_USER\Software", 1, 81),
        (r"HKEY_CURRENT_USER\Software\Microsoft", 2, 94),
        (r"HKEY_CURRENT_USER\Software\Microsoft\Windows", 3, 18),
        (
            r"HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion",
            4,
            32,
        ),
        (
            r"HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Explorer",
            5,
            22,
        ),
        (path, 6, 3),
        (
            r"HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced\Folder",
            7,
            0,
        ),
        (
            r"HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Run",
            5,
            0,
        ),
        (r"HKEY_LOCAL_MACHINE", 0, 7),
        (r"HKEY_USERS", 0, 6),
        (r"HKEY_CURRENT_CONFIG", 0, 1),
    ];
    for (path, depth, count) in roots {
        let mut n = TreeNode::new(path, depth, count);
        n.expanded = path.starts_with("HKEY_CURRENT_USER") && count > 0;
        n.children_state = if n.expanded {
            LoadState::Ready
        } else {
            LoadState::Idle
        };
        s.tree_nodes.push(n);
    }
    s.current_values[5].cards.push(DecodeCard {
        kind: SemanticKind::Filetime,
        title: "FILETIME 解码".into(),
        text: regis_core::decoder::decode_filetime(134_094_321_000_000_000),
        jump: None,
    });
    s.current_values[7].cards.push(DecodeCard {
        kind: SemanticKind::Environment,
        title: "环境变量展开预览".into(),
        text: r"C:\Windows\explorer.exe".into(),
        jump: None,
    });
    s.current_values[8].cards.push(DecodeCard {
        kind: SemanticKind::Clsid,
        title: "CLSID 智能解码".into(),
        text: "Windows 11 Context Menu Shell Extension".into(),
        jump: Some(r"HKEY_CLASSES_ROOT\CLSID\{86ca1aa0-34aa-4e8b-a509-50c905bae2a2}".into()),
    });
    s.current_values[11].cards.push(DecodeCard {
        kind: SemanticKind::Sid,
        title: "SID 账户解析".into(),
        text: "LocalSystem".into(),
        jump: None,
    });
    s.current_values[12].cards.push(DecodeCard {
        kind: SemanticKind::Mui,
        title: "MUI 资源字符串解析".into(),
        text: "资源管理器".into(),
        jump: None,
    });
    s.search_results = s
        .current_values
        .iter()
        .take(4)
        .map(|v| SearchResult {
            path: path.into(),
            name: v.value.name.clone(),
            preview: v.preview.clone(),
            reg_type: v.value.reg_type(),
        })
        .collect();
    s.search_state = LoadState::Ready;
    s.pending_approvals.push(Approval {
        id: 1,
        operation: ApprovalOperation::Write,
        path: path.into(),
        name: "HideFileExt".into(),
        reg_type: RegType::Dword,
        before: Some("1".into()),
        after: Some("0".into()),
        submitting: false,
        error: None,
    });
    s.audit_logs.push(LogEntry {
        target: None,
        id: 1,
        time: "10:15:01".into(),
        source: "Claude Code".into(),
        operation: "get_value".into(),
        path: path.into(),
        detail: "HideFileExt".into(),
        status: "allowed".into(),
    });
    s.history.push(HistoryEntry {
        target: None,
        id: 1,
        time: "10:14:58".into(),
        actor: "User".into(),
        path: path.into(),
        name: "HideFileExt".into(),
        before: Some("1".into()),
        after: Some("0".into()),
    });
    s.mcp_config = "{\n  \"mcpServers\": {\n    \"regis\": {\n      \"command\": \"regis.exe\",\n      \"args\": [\"mcp\", \"--stdio\"]\n    }\n  }\n}".into();
    s.mcp_tools = vec![
        ("get_value".into(), true),
        ("set_value".into(), true),
        ("delete_value".into(), false),
    ];
    s.recipes = regis_core::recipes::builtin_recipes()
        .into_iter()
        .map(|r| RecipeCard {
            id: r.id,
            title: r.title,
            description: r.description,
        })
        .collect();
    s.mirror_available = true;
    s.select_value(4);
    s
}
