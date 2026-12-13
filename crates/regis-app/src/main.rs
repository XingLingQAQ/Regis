#![cfg_attr(windows, windows_subsystem = "windows")]

use std::process::ExitCode;

fn main() -> ExitCode {
    #[cfg(windows)]
    {
        use std::io::IsTerminal;
        unsafe {
            windows_sys::Win32::System::Console::AttachConsole(
                windows_sys::Win32::System::Console::ATTACH_PARENT_PROCESS,
            );
        }
        if std::io::stderr().is_terminal()
            && std::env::current_exe().is_ok_and(|p| !p.with_file_name("regis.com").exists())
        {
            eprintln!(
                "For terminal commands, install and use the sibling regis.com console forwarder."
            );
        }
    }
    let (parsed, json) = regis_app::cli::parse_with_format(std::env::args_os().skip(1));
    match parsed.and_then(|command| regis_app::cli::run(command, std::io::stdout().lock())) {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            if json {
                eprintln!(
                    "{}",
                    serde_json::json!({"error": error.to_string(), "exit_code": error.exit_code()})
                );
            } else {
                eprintln!("regis: {error}");
            }
            ExitCode::from(error.exit_code())
        }
    }
}
