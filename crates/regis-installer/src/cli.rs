use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliArgs {
    pub uninstall: bool,
    pub silent: bool,
    pub dir: Option<PathBuf>,
    pub desktop_shortcut: bool,
    pub start_menu: bool,
    pub add_to_path: bool,
    pub launch_after: bool,
    pub remove_data: bool,
}

impl Default for CliArgs {
    fn default() -> Self {
        Self {
            uninstall: false,
            silent: false,
            dir: None,
            desktop_shortcut: true,
            start_menu: true,
            add_to_path: true,
            launch_after: true,
            remove_data: false,
        }
    }
}

impl CliArgs {
    pub fn parse<I, S>(iter: I) -> Result<Self, String>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut parsed = Self::default();
        let mut launch_explicit = false;
        let mut args = iter.into_iter().skip(1);

        while let Some(raw) = args.next() {
            match raw.as_ref() {
                "--uninstall" => parsed.uninstall = true,
                "--silent" => parsed.silent = true,
                "--dir" => {
                    let value = args
                        .next()
                        .ok_or_else(|| "--dir requires a directory path".to_string())?;
                    let path = PathBuf::from(value.as_ref());
                    if path.as_os_str().is_empty() {
                        return Err("--dir path cannot be empty".to_string());
                    }
                    parsed.dir = Some(path);
                }
                "--no-desktop-shortcut" => parsed.desktop_shortcut = false,
                "--no-start-menu" => parsed.start_menu = false,
                "--no-path" => parsed.add_to_path = false,
                "--remove-data" => parsed.remove_data = true,
                "--launch" => {
                    parsed.launch_after = true;
                    launch_explicit = true;
                }
                "--no-launch" => {
                    parsed.launch_after = false;
                    launch_explicit = true;
                }
                other => return Err(format!("unknown argument: {other}")),
            }
        }

        if parsed.silent && !launch_explicit {
            parsed.launch_after = false;
        }

        Ok(parsed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_for_interactive_install() {
        let args = CliArgs::parse(["regis-setup.exe"]).unwrap();
        assert!(!args.uninstall);
        assert!(!args.silent);
        assert!(args.desktop_shortcut);
        assert!(args.start_menu);
        assert!(args.add_to_path);
        assert!(args.launch_after);
        assert!(!args.remove_data);
        assert_eq!(args.dir, None);
    }

    #[test]
    fn silent_install_with_overrides() {
        let args = CliArgs::parse([
            "regis-setup.exe",
            "--silent",
            "--dir",
            r"C:\Temp\RegisTest",
            "--no-desktop-shortcut",
            "--no-start-menu",
            "--no-path",
        ])
        .unwrap();
        assert!(args.silent);
        assert!(!args.uninstall);
        assert_eq!(args.dir, Some(PathBuf::from(r"C:\Temp\RegisTest")));
        assert!(!args.desktop_shortcut);
        assert!(!args.start_menu);
        assert!(!args.add_to_path);
        assert!(!args.launch_after);
    }

    #[test]
    fn silent_uninstall_with_data_cleanup() {
        let args = CliArgs::parse(["uninstall.exe", "--uninstall", "--silent", "--remove-data"])
            .unwrap();
        assert!(args.uninstall);
        assert!(args.silent);
        assert!(args.remove_data);
    }

    #[test]
    fn rejects_missing_dir_value_and_unknown_flag() {
        assert!(CliArgs::parse(["regis-setup.exe", "--dir"]).is_err());
        assert!(CliArgs::parse(["regis-setup.exe", "--unknown"]).is_err());
    }
}
