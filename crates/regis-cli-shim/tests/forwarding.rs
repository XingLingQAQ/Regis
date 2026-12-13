#![cfg(windows)]

use std::{
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
};

struct Directory(PathBuf);
impl Directory {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("regis-shim-test-{}", std::process::id()));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn forwards_arguments_binary_stdio_and_full_exit_code() {
    let directory = Directory::new();
    let shim = directory.0.join("regis.com");
    std::fs::copy(env!("CARGO_BIN_EXE_regis-com"), &shim).unwrap();
    let missing = Command::new(&shim).output().unwrap();
    assert_eq!(missing.status.code(), Some(2));

    let source = directory.0.join("child.rs");
    std::fs::write(
        &source,
        r#"
use std::io::{Read, Write};
fn main() {
    let mut input = Vec::new();
    std::io::stdin().read_to_end(&mut input).unwrap();
    for argument in std::env::args().skip(1) {
        writeln!(std::io::stderr(), "{argument:?}").unwrap();
    }
    std::io::stdout().write_all(&input).unwrap();
    std::process::exit(0xdead_beefu32 as i32);
}
"#,
    )
    .unwrap();
    assert!(
        Command::new("rustc")
            .args(["--edition=2024", "-C", "panic=abort"])
            .arg(&source)
            .arg("-o")
            .arg(directory.0.join("regis.exe"))
            .status()
            .unwrap()
            .success()
    );

    let arguments = [
        "space argument",
        "quote\"inside",
        "",
        "中文路径\\",
        "tail\\\\",
    ];
    let mut child = Command::new(&shim)
        .args(arguments)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let payload = [0, 255, 254, b'\n', b'x', b'\r'];
    child.stdin.take().unwrap().write_all(&payload).unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(0xdead_beefu32 as i32));
    assert_eq!(output.stdout, payload);
    assert_eq!(
        String::from_utf8(output.stderr).unwrap(),
        arguments
            .iter()
            .map(|arg| format!("{arg:?}\n"))
            .collect::<String>()
    );
}
