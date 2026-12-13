mod common;
use common::*;
use regis_app::cli::*;
use regis_core::{RegReadBackend, RegValueData};
#[test]
fn parses_all_commands_and_options() {
    for args in [
        vec!["jump", r"HKCU\Software"],
        vec!["query", "HKLM", "--json"],
        vec!["export", "HKCU", "file.reg"],
        vec!["import", "file.reg", "--dry-run"],
        vec!["diff", "a.reg", "b.reg"],
        vec!["lint", "file.reg"],
        vec!["snapshot", "HKCU", "file.json"],
        vec!["mcp", "--stdio"],
        vec!["--recover-regedit", "--yes", "--allow-critical"],
        vec!["--read-only"],
        vec!["/s", "file.reg"],
        vec!["/e", "file.reg", "HKCU"],
        vec!["/a", "file.reg", "HKCU"],
        vec!["/m"],
    ] {
        assert!(parse(args.clone()).is_ok(), "{args:?}");
    }
    for args in [
        vec!["query"],
        vec!["--unknown"],
        vec!["jump", "HKCU", "/bad", "v"],
    ] {
        assert!(parse(args).is_err());
    }
}
#[test]
fn jump_value_arguments_are_not_reinterpreted_as_global_flags() {
    for name in ["--json", "--read-only", "--tab", "--yes", ""] {
        let parsed = parse(["jump", r"HKCU\Software", "/V", name]).unwrap();
        let Command::Gui(options) = parsed.command else {
            panic!()
        };
        assert_eq!(options.value.as_deref(), Some(name));
        assert_eq!(parsed.flags, Flags::default());
    }
    let parsed = parse(["import", "--", "--yes"]).unwrap();
    assert_eq!(parsed.command, Command::Import("--yes".into()));
    assert!(!parsed.flags.yes);
    assert!(parse(["mcp", "--stdio", "--original-sid", SID]).is_err());
}

#[test]
fn ifeo_prefix_and_legacy_flags_are_case_insensitive() {
    for flag in ["/e", "/E", "/a", "/A"] {
        let parsed = parse([r"C:\Windows\regedit.exe", "/M", flag, "out.reg", "HKCU"]).unwrap();
        assert_eq!(
            parsed.command,
            Command::Export("HKCU".into(), "out.reg".into())
        );
    }
    assert!(
        parse([r"C:\Windows\regedit.exe", "/S", "in.reg"])
            .unwrap()
            .flags
            .yes
    );
}

#[test]
fn json_snapshot_diff_accepts_leading_whitespace() {
    use regis_core::RegBackend;
    let fixture = Fixture::new();
    let before = fixture.directory.0.join("before.json");
    let after = fixture.directory.0.join("after.json");
    let state = fixture.memory.capture(&[path()]).unwrap();
    let bytes = serde_json::to_vec(&state).unwrap();
    std::fs::write(&before, [b"\r\n  ".as_slice(), bytes.as_slice()].concat()).unwrap();
    std::fs::write(&after, bytes).unwrap();
    let mut output = Vec::new();
    assert_eq!(
        run(
            Invocation {
                command: Command::Diff(before, after),
                flags: Flags::default()
            },
            &mut output
        )
        .unwrap(),
        0
    );
    let result: serde_json::Value = serde_json::from_slice(&output).unwrap();
    assert!(result["operations"].as_array().unwrap().is_empty());
}

#[test]
fn flags_preserve_native_file_names_and_elevation_state() {
    let parsed = parse([
        "--original-sid",
        SID,
        "--tab",
        r"HKU\S-1-5-18\Software",
    ])
    .unwrap();
    let Command::Gui(options) = parsed.command else {
        panic!()
    };
    assert_eq!(options.original_sid.as_deref(), Some(SID));
    assert_eq!(options.tabs.len(), 1);
}
#[test]
fn lint_and_diff_do_not_touch_registry() {
    let a = regis_core::reg_format::parse_reg(b"Windows Registry Editor Version 5.00\n[HKEY_CURRENT_USER\\Software\\Demo]\n\"x\"=dword:00000001").unwrap();
    let b = regis_core::reg_format::parse_reg(b"Windows Registry Editor Version 5.00\n[HKEY_CURRENT_USER\\Software\\Demo]\n\"x\"=dword:00000002").unwrap();
    assert_eq!(
        diff_documents(&a, &b)["changes"].as_array().unwrap().len(),
        1
    );
    assert_eq!(lint_bytes(b"bad")["ok"], false);
    assert_eq!(
        lint_bytes(b"Windows Registry Editor Version 5.00\n[-HKEY_LOCAL_MACHINE\\SYSTEM]")["ok"],
        false
    );
}
#[test]
fn dry_run_uses_overlay_and_durable_pipeline_without_live_changes() {
    let fixture = Fixture::new();
    let reader = regis_app::reader::DisplayReader::new(fixture.memory.clone(), SID.into());
    let overlay = regis_backend::OverlayBackend::new(fixture.memory.clone());
    let directory = Directory::new();
    let mut session =
        regis_app::journal::WriteSession::open(&overlay, SID.into(), &directory.0).unwrap();
    let document = regis_core::reg_format::parse_reg(b"Windows Registry Editor Version 5.00\n[HKEY_CURRENT_USER\\Software\\Fixture]\n\"Number\"=dword:00000007").unwrap();
    apply_document(
        &reader,
        &mut session,
        &document,
        &Flags {
            dry_run: true,
            ..Default::default()
        },
        true,
    )
    .unwrap();
    assert_eq!(
        overlay.read_value(&path(), &value(0).name).unwrap().data,
        RegValueData::Dword(7)
    );
    assert_eq!(
        fixture.memory.read_value(&path(), &value(0).name).unwrap(),
        value(1)
    );
    assert_eq!(session.pipeline.history().len(), 1);
}
#[test]
fn readonly_wins_over_yes_and_critical() {
    let fixture = Fixture::new();
    let reader = regis_app::reader::DisplayReader::new(fixture.memory.clone(), SID.into());
    let mut session = regis_app::journal::WriteSession::open(
        fixture.memory.as_ref(),
        SID.into(),
        &fixture.directory.0,
    )
    .unwrap();
    let document = regis_core::reg_format::parse_reg(b"Windows Registry Editor Version 5.00\n[HKEY_CURRENT_USER\\Software\\Fixture]\n\"Number\"=dword:00000008").unwrap();
    assert!(
        apply_document(
            &reader,
            &mut session,
            &document,
            &Flags {
                yes: true,
                allow_critical: true,
                read_only: true,
                ..Default::default()
            },
            false
        )
        .is_err()
    );
    assert_eq!(
        fixture.memory.read_value(&path(), &value(0).name).unwrap(),
        value(1)
    );
}
#[test]
fn portable_directory_and_exit_errors() {
    let directory = Directory::new();
    std::fs::write(directory.0.join("regis.portable"), []).unwrap();
    assert_eq!(
        regis_app::platform::data_directory(&directory.0.join("regis.exe")).unwrap(),
        directory.0.join("regis-data")
    );
    let result = std::process::Command::new(env!("CARGO_BIN_EXE_regis"))
        .arg("--not-a-command")
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(2));
    assert!(!result.stderr.is_empty());
}
