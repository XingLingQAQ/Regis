use crate::payload;
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

pub const APP_NAME: &str = "Regis";
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const PUBLISHER: &str = "Regis Contributors";
pub const UNINSTALL_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Regis";

pub fn arch_label() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        "ARM64"
    } else {
        "x64"
    }
}

#[derive(Debug, Clone)]
pub struct InstallOptions {
    pub install_dir: PathBuf,
    pub desktop_shortcut: bool,
    pub start_menu: bool,
    pub add_to_path: bool,
}

#[derive(Debug, Clone)]
pub struct UninstallOptions {
    pub install_dir: PathBuf,
    pub remove_user_data: bool,
}

pub fn default_install_dir() -> PathBuf {
    env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Program Files"))
        .join("Programs")
        .join(APP_NAME)
}

pub fn user_data_dir() -> Option<PathBuf> {
    env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join(APP_NAME))
}

fn normalize_path_entry(entry: &str) -> String {
    entry
        .trim()
        .trim_matches('"')
        .trim_end_matches(['\\', '/'])
        .to_ascii_lowercase()
}

pub fn path_list_add(existing: &str, target: &str) -> (String, bool) {
    let target_norm = normalize_path_entry(target);
    if target_norm.is_empty() {
        return (existing.to_string(), false);
    }
    let mut parts: Vec<String> = existing
        .split(';')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .collect();
    if parts.iter().any(|p| normalize_path_entry(p) == target_norm) {
        return (existing.to_string(), false);
    }
    parts.push(target.trim().trim_end_matches(['\\', '/']).to_string());
    (parts.join(";"), true)
}

pub fn path_list_remove(existing: &str, target: &str) -> (String, bool) {
    let target_norm = normalize_path_entry(target);
    if target_norm.is_empty() {
        return (existing.to_string(), false);
    }
    let mut changed = false;
    let parts: Vec<String> = existing
        .split(';')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .filter(|s| {
            let matches = normalize_path_entry(s) == target_norm;
            if matches {
                changed = true;
            }
            !matches
        })
        .map(ToString::to_string)
        .collect();
    (parts.join(";"), changed)
}

#[cfg(windows)]
mod win {
    use super::*;
    use std::os::windows::{ffi::OsStrExt, process::CommandExt};
    use windows::{
        Win32::{
            Foundation::{HWND, LPARAM, MAX_PATH, WPARAM},
            System::{
                Com::{
                    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance,
                    CoInitializeEx, CoTaskMemFree, CoUninitialize, IPersistFile,
                },
                Registry::*,
            },
            UI::{
                Shell::{
                    FOLDERID_Desktop, FOLDERID_Programs, FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST,
                    FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog, IShellItem, IShellLinkW,
                    KNOWN_FOLDER_FLAG, SHCreateItemFromParsingName, SHGetKnownFolderPath,
                    SIGDN_FILESYSPATH, ShellLink,
                },
                WindowsAndMessaging::{
                    HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE,
                },
            },
        },
        core::{Interface, PCWSTR, PWSTR},
    };

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    fn wide_null(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn wide_path(path: &Path) -> Vec<u16> {
        path.as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    struct ComGuard(bool);
    impl ComGuard {
        fn init() -> Self {
            let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            Self(hr.is_ok())
        }
    }
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

    struct RegKeyGuard(HKEY);
    impl Drop for RegKeyGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = RegCloseKey(self.0);
            }
        }
    }

    fn known_folder(id: &windows::core::GUID) -> Result<PathBuf, String> {
        unsafe {
            let raw: PWSTR = SHGetKnownFolderPath(id, KNOWN_FOLDER_FLAG(0), None)
                .map_err(|e| format!("获取系统目录失败: {e}"))?;
            let path = raw
                .to_string()
                .map_err(|e| format!("解析系统目录路径失败: {e}"))?;
            CoTaskMemFree(Some(raw.0.cast()));
            Ok(PathBuf::from(path))
        }
    }

    pub fn pick_folder_dialog(owner: HWND, initial: &Path) -> Result<Option<PathBuf>, String> {
        let _com = ComGuard::init();
        unsafe {
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)
                    .map_err(|e| format!("打开目录选择对话框失败: {e}"))?;
            let options = dialog
                .GetOptions()
                .map_err(|e| format!("读取对话框选项失败: {e}"))?;
            dialog
                .SetOptions(options | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST)
                .map_err(|e| format!("配置目录选择对话框失败: {e}"))?;

            let title = wide_null("选择 Regis 安装目录");
            let _ = dialog.SetTitle(PCWSTR(title.as_ptr()));

            if initial.exists() {
                let init_w = wide_path(initial);
                if let Ok(item) =
                    SHCreateItemFromParsingName::<_, _, IShellItem>(PCWSTR(init_w.as_ptr()), None)
                {
                    let _ = dialog.SetFolder(&item);
                }
            }

            match dialog.Show(Some(owner)) {
                Ok(()) => {
                    let result = dialog
                        .GetResult()
                        .map_err(|e| format!("获取所选目录失败: {e}"))?;
                    let display = result
                        .GetDisplayName(SIGDN_FILESYSPATH)
                        .map_err(|e| format!("读取目录路径失败: {e}"))?;
                    let path_str = display
                        .to_string()
                        .map_err(|e| format!("转换目录路径失败: {e}"))?;
                    CoTaskMemFree(Some(display.0.cast()));
                    Ok(Some(PathBuf::from(path_str)))
                }
                Err(_) => Ok(None),
            }
        }
    }

    pub fn create_shortcut(
        lnk_path: &Path,
        target: &Path,
        work_dir: &Path,
        description: &str,
    ) -> Result<(), String> {
        if let Some(parent) = lnk_path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("创建快捷方式目录失败: {e}"))?;
        }
        let _com = ComGuard::init();
        unsafe {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| format!("创建 IShellLinkW 失败: {e}"))?;
            let target_w = wide_path(target);
            let dir_w = wide_path(work_dir);
            let desc_w = wide_null(description);
            let lnk_w = wide_path(lnk_path);

            link.SetPath(PCWSTR(target_w.as_ptr()))
                .map_err(|e| format!("设置快捷方式目标失败: {e}"))?;
            link.SetWorkingDirectory(PCWSTR(dir_w.as_ptr()))
                .map_err(|e| format!("设置快捷方式工作目录失败: {e}"))?;
            link.SetDescription(PCWSTR(desc_w.as_ptr()))
                .map_err(|e| format!("设置快捷方式描述失败: {e}"))?;
            link.SetIconLocation(PCWSTR(target_w.as_ptr()), 0)
                .map_err(|e| format!("设置快捷方式图标失败: {e}"))?;

            let persist: IPersistFile = link
                .cast()
                .map_err(|e| format!("获取 IPersistFile 失败: {e}"))?;
            persist
                .Save(PCWSTR(lnk_w.as_ptr()), true)
                .map_err(|e| format!("保存快捷方式失败: {e}"))?;
        }
        Ok(())
    }

    fn read_reg_string(hkey: HKEY, subkey: &str, value_name: &str) -> Option<String> {
        let sub_w = wide_null(subkey);
        let val_w = wide_null(value_name);
        unsafe {
            let mut key = HKEY::default();
            if RegOpenKeyExW(
                hkey,
                PCWSTR(sub_w.as_ptr()),
                None,
                KEY_READ,
                &mut key,
            )
            .is_err()
            {
                return None;
            }
            let _guard = RegKeyGuard(key);
            let mut size = 0u32;
            let mut kind = REG_VALUE_TYPE::default();
            if RegQueryValueExW(
                key,
                PCWSTR(val_w.as_ptr()),
                None,
                Some(&mut kind),
                None,
                Some(&mut size),
            )
            .is_err()
                || size == 0
            {
                return None;
            }
            let mut buf = vec![0u16; (size as usize).div_ceil(2)];
            if RegQueryValueExW(
                key,
                PCWSTR(val_w.as_ptr()),
                None,
                Some(&mut kind),
                Some(buf.as_mut_ptr().cast()),
                Some(&mut size),
            )
            .is_err()
            {
                return None;
            }
            let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            Some(String::from_utf16_lossy(&buf[..end]))
        }
    }

    fn set_reg_sz(key: HKEY, name: &str, value: &str, value_type: REG_VALUE_TYPE) -> Result<(), String> {
        let name_w = wide_null(name);
        let val_w = wide_null(value);
        let bytes = unsafe {
            std::slice::from_raw_parts(val_w.as_ptr().cast::<u8>(), val_w.len() * 2)
        };
        unsafe {
            RegSetValueExW(key, PCWSTR(name_w.as_ptr()), None, value_type, Some(bytes))
                .ok()
                .map_err(|e| format!("写入注册表值 {name} 失败: {e}"))
        }
    }

    fn set_reg_dword(key: HKEY, name: &str, value: u32) -> Result<(), String> {
        let name_w = wide_null(name);
        let bytes = value.to_le_bytes();
        unsafe {
            RegSetValueExW(key, PCWSTR(name_w.as_ptr()), None, REG_DWORD, Some(&bytes))
                .ok()
                .map_err(|e| format!("写入注册表 DWORD {name} 失败: {e}"))
        }
    }

    fn broadcast_environment_change() {
        let env_w = wide_null("Environment");
        unsafe {
            let _ = SendMessageTimeoutW(
                HWND_BROADCAST,
                WM_SETTINGCHANGE,
                WPARAM(0),
                LPARAM(env_w.as_ptr() as isize),
                SMTO_ABORTIFHUNG,
                2000,
                None,
            );
        }
    }

    pub fn add_to_user_path(dir: &Path) -> Result<bool, String> {
        let current = read_reg_string(HKEY_CURRENT_USER, "Environment", "Path").unwrap_or_default();
        let target = dir.to_string_lossy();
        let (updated, changed) = path_list_add(&current, &target);
        if !changed {
            return Ok(false);
        }
        let sub_w = wide_null("Environment");
        unsafe {
            let mut key = HKEY::default();
            RegCreateKeyW(HKEY_CURRENT_USER, PCWSTR(sub_w.as_ptr()), &mut key)
                .ok()
                .map_err(|e| format!("打开 HKCU\\Environment 失败: {e}"))?;
            let _guard = RegKeyGuard(key);
            set_reg_sz(key, "Path", &updated, REG_EXPAND_SZ)?;
        }
        broadcast_environment_change();
        Ok(true)
    }

    pub fn remove_from_user_path(dir: &Path) -> Result<bool, String> {
        let Some(current) = read_reg_string(HKEY_CURRENT_USER, "Environment", "Path") else {
            return Ok(false);
        };
        let target = dir.to_string_lossy();
        let (updated, changed) = path_list_remove(&current, &target);
        if !changed {
            return Ok(false);
        }
        let sub_w = wide_null("Environment");
        unsafe {
            let mut key = HKEY::default();
            if RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(sub_w.as_ptr()),
                None,
                KEY_SET_VALUE,
                &mut key,
            )
            .is_err()
            {
                return Ok(false);
            }
            let _guard = RegKeyGuard(key);
            set_reg_sz(key, "Path", &updated, REG_EXPAND_SZ)?;
        }
        broadcast_environment_change();
        Ok(true)
    }

    pub fn read_installed_location() -> Option<PathBuf> {
        read_reg_string(HKEY_CURRENT_USER, UNINSTALL_SUBKEY, "InstallLocation")
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
    }

    pub fn write_uninstall_registry(install_dir: &Path, total_bytes: u64) -> Result<(), String> {
        let sub_w = wide_null(UNINSTALL_SUBKEY);
        let install_str = install_dir.to_string_lossy().into_owned();
        let regis_exe = install_dir.join("regis.exe");
        let uninstall_exe = install_dir.join("uninstall.exe");
        let display_icon = format!("{},0", regis_exe.display());
        let uninstall_cmd = format!("\"{}\" --uninstall", uninstall_exe.display());
        let quiet_cmd = format!("\"{}\" --uninstall --silent", uninstall_exe.display());
        let estimated_kb = total_bytes.div_ceil(1024).max(1).min(u32::MAX as u64) as u32;

        unsafe {
            let mut key = HKEY::default();
            RegCreateKeyW(HKEY_CURRENT_USER, PCWSTR(sub_w.as_ptr()), &mut key)
                .ok()
                .map_err(|e| format!("创建卸载注册表项失败: {e}"))?;
            let _guard = RegKeyGuard(key);

            set_reg_sz(key, "DisplayName", APP_NAME, REG_SZ)?;
            set_reg_sz(key, "DisplayVersion", APP_VERSION, REG_SZ)?;
            set_reg_sz(key, "Publisher", PUBLISHER, REG_SZ)?;
            set_reg_sz(key, "DisplayIcon", &display_icon, REG_SZ)?;
            set_reg_sz(key, "InstallLocation", &install_str, REG_SZ)?;
            set_reg_sz(key, "UninstallString", &uninstall_cmd, REG_SZ)?;
            set_reg_sz(key, "QuietUninstallString", &quiet_cmd, REG_SZ)?;
            set_reg_dword(key, "EstimatedSize", estimated_kb)?;
            set_reg_dword(key, "NoModify", 1)?;
            set_reg_dword(key, "NoRepair", 1)?;
        }
        Ok(())
    }

    pub fn delete_uninstall_registry() -> Result<(), String> {
        let sub_w = wide_null(UNINSTALL_SUBKEY);
        unsafe {
            let err = RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(sub_w.as_ptr()));
            if err.is_err() && err != windows::Win32::Foundation::ERROR_FILE_NOT_FOUND {
                return Err(format!("删除卸载注册表项失败: {}", err.to_hresult()));
            }
        }
        Ok(())
    }

    pub fn desktop_shortcut_path() -> Result<PathBuf, String> {
        Ok(known_folder(&FOLDERID_Desktop)?.join("Regis.lnk"))
    }

    pub fn start_menu_dir_path() -> Result<PathBuf, String> {
        Ok(known_folder(&FOLDERID_Programs)?.join(APP_NAME))
    }

    pub fn run_install(
        opts: &InstallOptions,
        mut on_progress: impl FnMut(&str, u32),
    ) -> Result<(), String> {
        if opts.install_dir.as_os_str().is_empty() {
            return Err("安装目录不能为空".to_string());
        }
        if opts.install_dir.to_string_lossy().len() > MAX_PATH as usize - 24 {
            return Err("安装目录路径过长".to_string());
        }

        on_progress("正在准备安装目录…", 10);
        fs::create_dir_all(&opts.install_dir)
            .map_err(|e| format!("创建安装目录 {} 失败: {e}", opts.install_dir.display()))?;

        on_progress("正在解压 Regis 程序文件…", 25);
        let entries = payload::unpack_embedded()?;
        let mut total_bytes = 0u64;
        let step_span = 40u32 / (entries.len().max(1) as u32);
        for (idx, entry) in entries.iter().enumerate() {
            let dest = opts.install_dir.join(&entry.name);
            fs::write(&dest, &entry.data)
                .map_err(|e| format!("写入文件 {} 失败: {e}", dest.display()))?;
            total_bytes = total_bytes.saturating_add(entry.data.len() as u64);
            on_progress(
                &format!("已写入 {}", entry.name),
                25 + ((idx as u32 + 1) * step_span).min(40),
            );
        }

        on_progress("正在安装卸载程序…", 70);
        let current_exe = env::current_exe().map_err(|e| format!("获取当前程序路径失败: {e}"))?;
        let uninstall_dest = opts.install_dir.join("uninstall.exe");
        if normalize_path_entry(&current_exe.to_string_lossy())
            != normalize_path_entry(&uninstall_dest.to_string_lossy())
        {
            fs::copy(&current_exe, &uninstall_dest)
                .map_err(|e| format!("复制卸载程序失败: {e}"))?;
        }
        if let Ok(meta) = fs::metadata(&uninstall_dest) {
            total_bytes = total_bytes.saturating_add(meta.len());
        }

        let regis_exe = opts.install_dir.join("regis.exe");
        if opts.desktop_shortcut {
            on_progress("正在创建桌面快捷方式…", 78);
            let lnk = desktop_shortcut_path()?;
            create_shortcut(&lnk, &regis_exe, &opts.install_dir, "Regis 注册表编辑器")?;
        }

        if opts.start_menu {
            on_progress("正在创建开始菜单快捷方式…", 84);
            let menu_dir = start_menu_dir_path()?;
            create_shortcut(
                &menu_dir.join("Regis.lnk"),
                &regis_exe,
                &opts.install_dir,
                "Regis 注册表编辑器",
            )?;
            create_shortcut(
                &menu_dir.join("卸载 Regis.lnk"),
                &uninstall_dest,
                &opts.install_dir,
                "卸载 Regis",
            )?;
        }

        if opts.add_to_path {
            on_progress("正在更新用户 PATH 环境变量…", 90);
            add_to_user_path(&opts.install_dir)?;
        }

        on_progress("正在注册系统卸载信息…", 95);
        write_uninstall_registry(&opts.install_dir, total_bytes)?;

        on_progress("安装完成", 100);
        Ok(())
    }

    pub fn run_uninstall(
        opts: &UninstallOptions,
        mut on_progress: impl FnMut(&str, u32),
    ) -> Result<(), String> {
        on_progress("正在清理快捷方式…", 15);
        if let Ok(desktop_lnk) = desktop_shortcut_path() {
            let _ = fs::remove_file(desktop_lnk);
        }
        if let Ok(menu_dir) = start_menu_dir_path() {
            let _ = fs::remove_dir_all(menu_dir);
        }

        on_progress("正在清理用户 PATH 环境变量…", 35);
        let _ = remove_from_user_path(&opts.install_dir);

        on_progress("正在移除系统卸载注册表项…", 55);
        delete_uninstall_registry()?;

        on_progress("正在删除程序文件…", 75);
        for name in ["regis.exe", "regis.com", "LICENSE", "README.md"] {
            let p = opts.install_dir.join(name);
            if p.exists() {
                fs::remove_file(&p).map_err(|e| format!("删除 {} 失败: {e}", p.display()))?;
            }
        }

        if opts.remove_user_data {
            on_progress("正在清理本地缓存与配置数据…", 88);
            if let Some(data_dir) = user_data_dir()
                && data_dir.exists()
            {
                let _ = fs::remove_dir_all(data_dir);
            }
        }

        on_progress("正在完成清理…", 95);
        let current_exe = env::current_exe().ok();
        let uninstall_exe = opts.install_dir.join("uninstall.exe");
        let running_from_install = current_exe.as_ref().is_some_and(|cur| {
            normalize_path_entry(&cur.to_string_lossy())
                == normalize_path_entry(&uninstall_exe.to_string_lossy())
        });

        if running_from_install {
            schedule_self_delete(&uninstall_exe, &opts.install_dir);
        } else {
            if uninstall_exe.exists() {
                let _ = fs::remove_file(&uninstall_exe);
            }
            let _ = fs::remove_dir(&opts.install_dir);
        }

        on_progress("卸载完成", 100);
        Ok(())
    }

    fn schedule_self_delete(exe_path: &Path, install_dir: &Path) {
        let exe = exe_path.to_string_lossy().replace('"', "");
        let dir = install_dir.to_string_lossy().replace('"', "");
        let raw = format!(
            "/C \"ping 127.0.0.1 -n 3 > nul & del /F /Q \"{exe}\" > nul 2>&1 & rmdir /Q \"{dir}\" > nul 2>&1\""
        );
        let _ = Command::new("cmd.exe")
            .raw_arg(raw)
            .current_dir(env::temp_dir())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    }

    pub fn launch_installed_app(install_dir: &Path) {
        let exe = install_dir.join("regis.exe");
        if exe.is_file() {
            let _ = Command::new(exe).current_dir(install_dir).spawn();
        }
    }
}

#[cfg(windows)]
pub use win::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_list_add_deduplicates_case_and_slash_insensitively() {
        let (out, changed) = path_list_add(r"C:\Tools;D:\Apps\Regis\", r"d:\apps\regis");
        assert!(!changed);
        assert_eq!(out, r"C:\Tools;D:\Apps\Regis\");

        let (out, changed) = path_list_add(r"C:\Tools;", r"C:\Users\Me\AppData\Local\Programs\Regis");
        assert!(changed);
        assert_eq!(out, r"C:\Tools;C:\Users\Me\AppData\Local\Programs\Regis");
    }

    #[test]
    fn path_list_remove_strips_matching_entries() {
        let (out, changed) = path_list_remove(
            r"C:\Tools;C:\Users\Me\AppData\Local\Programs\Regis\;D:\Bin",
            r"c:\users\me\appdata\local\programs\regis",
        );
        assert!(changed);
        assert_eq!(out, r"C:\Tools;D:\Bin");

        let (out, changed) = path_list_remove(r"C:\Tools;D:\Bin", r"E:\Missing");
        assert!(!changed);
        assert_eq!(out, r"C:\Tools;D:\Bin");
    }
}
