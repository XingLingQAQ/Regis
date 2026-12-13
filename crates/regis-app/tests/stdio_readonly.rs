#![cfg(windows)]
mod common;
use common::*;
use serde_json::json;
use std::{
    io::Write,
    process::{Command, Stdio},
};

#[test]
fn standalone_stdio_is_readonly_and_respects_admin_default() {
    let directory = Directory::new();
    let executable = directory.0.join("regis.exe");
    std::fs::copy(env!("CARGO_BIN_EXE_regis"), &executable).unwrap();
    std::fs::write(directory.0.join("regis.portable"), []).unwrap();
    let mut child = Command::new(executable)
        .args(["--read-only", "mcp", "--stdio"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    for request in [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
            "protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"readonly-test","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"reg_write_value","arguments":{
            "path":r"HKCU\Software\NeverWritten","value_name":"Number","type_code":4,"bytes":[1,0,0,0]}}}),
    ] {
        // An elevated standalone server may close stdin before initialization.
        if writeln!(input, "{request}").is_err() {
            break;
        }
    }
    drop(input);
    let result = child.wait_with_output().unwrap();
    if regis_backend::try_detect_privilege_level().unwrap()
        == regis_core::model::PrivilegeLevel::Admin
    {
        assert!(!result.status.success());
        assert!(String::from_utf8_lossy(&result.stderr).contains("AdminOptInRequired"));
    } else {
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let responses: Vec<serde_json::Value> = String::from_utf8(result.stdout)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let tools = responses[1]["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 9);
        assert!(
            tools
                .iter()
                .all(|tool| tool["annotations"]["readOnlyHint"] == true)
        );
        assert_eq!(responses[2]["error"]["code"], -32602);
    }
}
