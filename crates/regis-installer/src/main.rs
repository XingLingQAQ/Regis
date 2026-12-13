#![cfg_attr(windows, windows_subsystem = "windows")]

mod cli;
mod payload;
mod system;
#[cfg(windows)]
mod ui;

use cli::CliArgs;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args = match CliArgs::parse(std::env::args()) {
        Ok(args) => args,
        Err(_) => return ExitCode::from(2),
    };

    #[cfg(windows)]
    {
        if args.silent {
            return run_silent(&args);
        }
        match ui::run_wizard(&args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) => ExitCode::FAILURE,
        }
    }

    #[cfg(not(windows))]
    {
        let _ = args;
        ExitCode::FAILURE
    }
}

#[cfg(windows)]
fn run_silent(args: &CliArgs) -> ExitCode {
    use std::path::PathBuf;
    use system::{
        InstallOptions, UninstallOptions, default_install_dir, launch_installed_app,
        read_installed_location, run_install, run_uninstall,
    };

    if args.uninstall {
        let install_dir = args
            .dir
            .clone()
            .or_else(read_installed_location)
            .or_else(|| {
                std::env::current_exe()
                    .ok()
                    .and_then(|p| p.parent().map(PathBuf::from))
            })
            .unwrap_or_else(default_install_dir);
        let opts = UninstallOptions {
            install_dir,
            remove_user_data: args.remove_data,
        };
        match run_uninstall(&opts, |_, _| {}) {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) => ExitCode::FAILURE,
        }
    } else {
        let install_dir = args.dir.clone().unwrap_or_else(default_install_dir);
        let opts = InstallOptions {
            install_dir: install_dir.clone(),
            desktop_shortcut: args.desktop_shortcut,
            start_menu: args.start_menu,
            add_to_path: args.add_to_path,
        };
        match run_install(&opts, |_, _| {}) {
            Ok(()) => {
                if args.launch_after {
                    launch_installed_app(&install_dir);
                }
                ExitCode::SUCCESS
            }
            Err(_) => ExitCode::FAILURE,
        }
    }
}
