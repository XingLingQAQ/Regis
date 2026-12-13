use std::collections::HashMap;
use std::path::{Path, PathBuf};

use regis_backend::RegistryReader;
use regis_core::{AppEntry, CanonicalPath, CanonicalRoot, RegValueData, RegView};
use regis_d2d::ui::state::AppIconBitmap;

const MAX_INSTALL_SEARCH_DEPTH: usize = 2;
const MAX_INSTALL_DIR_ENTRIES: usize = 256;
const MAX_START_MENU_DEPTH: usize = 3;
const MAX_START_MENU_ENTRIES: usize = 512;

const ICON_RESOURCE_EXTENSIONS: [&str; 5] = [".exe", ".dll", ".ico", ".cpl", ".msc"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IconSpec {
    pub path: PathBuf,
    pub index: i32,
}

/// Fast one-time index of Start Menu `.lnk` shortcuts built per catalog/index pass.
#[derive(Debug, Clone, Default)]
pub struct StartMenuIndex {
    entries: Vec<(String, PathBuf)>,
    exact: HashMap<String, PathBuf>,
}

impl StartMenuIndex {
    pub fn build_default() -> Self {
        let mut roots = Vec::with_capacity(2);
        if let Some(program_data) = lookup_env_case_insensitive("ProgramData") {
            let dir = PathBuf::from(program_data)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs");
            if dir.is_dir() {
                roots.push(dir);
            }
        }
        if let Some(app_data) = lookup_env_case_insensitive("AppData") {
            let dir = PathBuf::from(app_data)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs");
            if dir.is_dir() {
                roots.push(dir);
            }
        }
        Self::from_roots(&roots)
    }

    pub fn from_roots(roots: &[PathBuf]) -> Self {
        let mut entries: Vec<(String, PathBuf)> = Vec::new();
        let mut exact: HashMap<String, PathBuf> = HashMap::new();
        for root in roots {
            if !root.is_dir() {
                continue;
            }
            collect_start_menu_links(root, 0, &mut entries);
        }
        entries.sort_by(|a, b| a.0.len().cmp(&b.0.len()).then_with(|| a.0.cmp(&b.0)));
        for (norm, path) in &entries {
            exact.entry(norm.clone()).or_insert_with(|| path.clone());
        }
        Self { entries, exact }
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn find(&self, display_name: &str, exe_names: &[String]) -> Option<&Path> {
        if self.entries.is_empty() {
            return None;
        }

        let norm_display = normalize_token(display_name);
        if !norm_display.is_empty()
            && let Some(path) = self.exact.get(&norm_display)
        {
            return Some(path.as_path());
        }

        for exe in exe_names {
            if let Some(stem) = Path::new(exe).file_stem().and_then(|s| s.to_str()) {
                let stem_lower = stem.to_ascii_lowercase();
                if is_skipped_exe_stem(&stem_lower) {
                    continue;
                }
                let norm_exe = normalize_token(stem);
                if !norm_exe.is_empty()
                    && let Some(path) = self.exact.get(&norm_exe)
                {
                    return Some(path.as_path());
                }
            }
        }

        if norm_display.len() >= 4
            && let Some((_, path)) = self.entries.iter().find(|(stem, _)| {
                stem.len() >= 4
                    && (stem.contains(&norm_display) || norm_display.contains(stem.as_str()))
            })
        {
            return Some(path.as_path());
        }

        for exe in exe_names {
            if let Some(stem) = Path::new(exe).file_stem().and_then(|s| s.to_str()) {
                let stem_lower = stem.to_ascii_lowercase();
                if is_skipped_exe_stem(&stem_lower) {
                    continue;
                }
                let norm_exe = normalize_token(stem);
                if norm_exe.len() >= 4
                    && let Some((_, path)) = self.entries.iter().find(|(s, _)| {
                        s.len() >= 4 && (s.contains(&norm_exe) || norm_exe.contains(s.as_str()))
                    })
                {
                    return Some(path.as_path());
                }
            }
        }

        None
    }
}

fn collect_start_menu_links(dir: &Path, depth: usize, out: &mut Vec<(String, PathBuf)>) {
    if depth > MAX_START_MENU_DEPTH || out.len() >= MAX_START_MENU_ENTRIES {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut subdirs = Vec::new();
    for entry in entries.flatten() {
        if out.len() >= MAX_START_MENU_ENTRIES {
            break;
        }
        let path = entry.path();
        if path.is_dir() {
            if depth < MAX_START_MENU_DEPTH {
                subdirs.push(path);
            }
            continue;
        }
        if !has_extension_ignore_case(&path, "lnk") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if is_skipped_shortcut_stem(stem) {
            continue;
        }
        let norm = normalize_token(stem);
        if !norm.is_empty() {
            out.push((norm, path));
        }
    }
    for subdir in subdirs {
        if out.len() >= MAX_START_MENU_ENTRIES {
            break;
        }
        collect_start_menu_links(&subdir, depth + 1, out);
    }
}

/// Parses a Windows `DisplayIcon` registry value into a file path and icon index.
///
/// Supports indirect `@path,-resId` strings, quoted paths (`"C:\App\app.exe",0`),
/// negative resource IDs (`C:\App\app.dll,-101`), trailing command-line arguments,
/// `.ico` paths, and `%ENV%` variable expansion. Skips generic installer stubs
/// (`msiexec.exe`, `rundll32.exe`, `unins*.exe`, `uninstall.exe`) so callers fall
/// through to real application icons.
pub fn parse_display_icon(raw: &str) -> Option<IconSpec> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    // Handle indirect resource syntax: `@C:\Path\app.dll,-101` or `"@C:\Path\app.dll,-101"`.
    let stripped_at = trimmed.strip_prefix('@').unwrap_or(trimmed).trim();

    let (path_part, index) = if let Some(rest) = stripped_at.strip_prefix('"') {
        if let Some(close) = rest.find('"') {
            let quoted = &rest[..close];
            let after = rest[close + 1..].trim();
            let index = after
                .strip_prefix(',')
                .and_then(|s| parse_leading_i32(s.trim()))
                .unwrap_or(0);
            (quoted, index)
        } else {
            split_unquoted_icon_spec(rest)
        }
    } else {
        split_unquoted_icon_spec(stripped_at)
    };

    let cleaned = path_part
        .trim()
        .trim_matches('"')
        .trim()
        .strip_prefix('@')
        .unwrap_or(path_part.trim().trim_matches('"').trim())
        .trim();
    if cleaned.is_empty() {
        return None;
    }

    let cleaned = strip_trailing_args_after_extension(cleaned);
    let expanded = expand_env_vars(cleaned);
    let expanded = expanded.trim().trim_matches('"').trim();
    if expanded.is_empty() {
        return None;
    }

    let path = PathBuf::from(expanded);
    if is_generic_stub_path(&path) {
        return None;
    }

    Some(IconSpec { path, index })
}

fn parse_leading_i32(input: &str) -> Option<i32> {
    let token = input.split_whitespace().next()?;
    token.parse::<i32>().ok()
}

fn split_unquoted_icon_spec(input: &str) -> (&str, i32) {
    if let Some((head, tail)) = input.rsplit_once(',')
        && let Some(index) = parse_leading_i32(tail.trim())
    {
        return (head, index);
    }
    (input, 0)
}

fn strip_trailing_args_after_extension(input: &str) -> &str {
    let lower = input.to_ascii_lowercase();
    let mut best_end: Option<usize> = None;
    for ext in ICON_RESOURCE_EXTENSIONS {
        let mut search_from = 0;
        while let Some(pos) = lower[search_from..].find(ext) {
            let end = search_from + pos + ext.len();
            let boundary_ok = match input.as_bytes().get(end) {
                None => true,
                Some(b) => b.is_ascii_whitespace() || *b == b',' || *b == b'"',
            };
            if boundary_ok {
                best_end = Some(best_end.map_or(end, |prev| prev.max(end)));
            }
            search_from = end;
        }
    }
    if let Some(end) = best_end {
        return input[..end].trim();
    }
    input
}

fn extract_command_executable(command: &str) -> Option<PathBuf> {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return None;
    }
    let raw_path = if let Some(rest) = trimmed.strip_prefix('"') {
        if let Some(close) = rest.find('"') {
            &rest[..close]
        } else {
            strip_trailing_args_after_extension(rest)
        }
    } else {
        let stripped = strip_trailing_args_after_extension(trimmed);
        if stripped.len() < trimmed.len() {
            stripped
        } else {
            trimmed.split_whitespace().next().unwrap_or(trimmed)
        }
    };
    let expanded = expand_env_vars(raw_path.trim().trim_matches('"').trim());
    let expanded = expanded.trim();
    if expanded.is_empty() {
        return None;
    }
    Some(PathBuf::from(expanded))
}

pub fn expand_env_vars(input: &str) -> String {
    #[cfg(windows)]
    {
        if input.contains('%')
            && let Some(expanded) = win32::expand_environment_strings(input)
        {
            return expanded;
        }
    }
    expand_env_vars_portable(input)
}

fn expand_env_vars_portable(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after_start = &rest[start + 1..];
        if let Some(end) = after_start.find('%') {
            let var_name = &after_start[..end];
            if !var_name.is_empty()
                && let Some(val) = lookup_env_case_insensitive(var_name)
            {
                out.push_str(&val);
                rest = &after_start[end + 1..];
                continue;
            }
            out.push('%');
            out.push_str(var_name);
            out.push('%');
            rest = &after_start[end + 1..];
        } else {
            out.push('%');
            rest = after_start;
            break;
        }
    }
    out.push_str(rest);
    out
}

fn lookup_env_case_insensitive(name: &str) -> Option<String> {
    if let Ok(val) = std::env::var(name) {
        return Some(val);
    }
    std::env::vars_os().find_map(|(k, v)| {
        k.to_str()
            .filter(|s| s.eq_ignore_ascii_case(name))
            .and_then(|_| v.into_string().ok())
    })
}

/// Finds a fallback `.exe` (or `.ico` when no suitable `.exe` exists) inside `install_location`
/// searching root + depth 1–2 subdirectories (e.g. `bin`, `Application`, `current`, `app-*`, `Resources`).
pub fn find_fallback_exe(
    install_location: &str,
    display_name: &str,
    exe_names: &[String],
) -> Option<PathBuf> {
    let cleaned = install_location.trim().trim_matches('"').trim();
    if cleaned.is_empty() {
        return None;
    }
    let expanded = expand_env_vars(cleaned);
    let root = Path::new(expanded.trim());
    if root.is_file() {
        if (is_exe_path(root) || has_extension_ignore_case(root, "ico"))
            && !is_generic_stub_path(root)
        {
            return Some(root.to_path_buf());
        }
        return None;
    }
    if !root.is_dir() {
        return None;
    }

    let mut exe_candidates: Vec<(usize, String, PathBuf)> = Vec::new();
    let mut ico_candidates: Vec<(usize, String, PathBuf)> = Vec::new();
    collect_install_candidates(root, 0, &mut exe_candidates, &mut ico_candidates);

    exe_candidates.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    ico_candidates.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

    // 1. Prefer an executable explicitly referenced by the app entry (excluding uninstallers/helpers).
    for exe in exe_names {
        let exe_stem = Path::new(exe)
            .file_stem()
            .and_then(|s| s.to_str())
            .map(str::to_ascii_lowercase);
        if let Some(target) = exe_stem
            && !is_skipped_exe_stem(&target)
            && let Some((_, _, path)) = exe_candidates.iter().find(|(_, stem, _)| stem == &target)
        {
            return Some(path.clone());
        }
    }

    // 2. Prefer an executable whose stem matches the normalized display name.
    let norm_name = normalize_token(display_name);
    if !norm_name.is_empty() {
        if let Some((_, _, path)) = exe_candidates
            .iter()
            .find(|(_, stem, _)| !is_skipped_exe_stem(stem) && normalize_token(stem) == norm_name)
        {
            return Some(path.clone());
        }
        if let Some((_, _, path)) = exe_candidates.iter().find(|(_, stem, _)| {
            if is_skipped_exe_stem(stem) {
                return false;
            }
            let norm_stem = normalize_token(stem);
            norm_stem.len() >= 3
                && (norm_name.contains(&norm_stem) || norm_stem.contains(&norm_name))
        }) {
            return Some(path.clone());
        }
    }

    // 3. Fall back to the first non-skipped executable in shallowest deterministic order.
    if let Some((_, _, path)) = exe_candidates
        .iter()
        .find(|(_, stem, _)| !is_skipped_exe_stem(stem))
    {
        return Some(path.clone());
    }

    // 4. Fall back to `.ico` files (`app.ico`, `icon.ico`, `<name>.ico`, or first `.ico`).
    if !ico_candidates.is_empty() {
        if !norm_name.is_empty()
            && let Some((_, _, path)) = ico_candidates
                .iter()
                .find(|(_, stem, _)| normalize_token(stem) == norm_name)
        {
            return Some(path.clone());
        }
        if let Some((_, _, path)) = ico_candidates
            .iter()
            .find(|(_, stem, _)| matches!(stem.as_str(), "app" | "icon" | "main" | "logo"))
        {
            return Some(path.clone());
        }
        return ico_candidates.into_iter().next().map(|(_, _, path)| path);
    }

    None
}

fn collect_install_candidates(
    dir: &Path,
    depth: usize,
    exe_out: &mut Vec<(usize, String, PathBuf)>,
    ico_out: &mut Vec<(usize, String, PathBuf)>,
) {
    if depth > MAX_INSTALL_SEARCH_DEPTH || exe_out.len() + ico_out.len() >= MAX_INSTALL_DIR_ENTRIES
    {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut subdirs: Vec<(u8, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        if exe_out.len() + ico_out.len() >= MAX_INSTALL_DIR_ENTRIES {
            break;
        }
        let path = entry.path();
        if path.is_dir() {
            if depth < MAX_INSTALL_SEARCH_DEPTH {
                let priority = subdir_priority(&path);
                subdirs.push((priority, path));
            }
            continue;
        }
        if !path.is_file() {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let stem_lower = stem.to_ascii_lowercase();
        if is_exe_path(&path) {
            exe_out.push((depth, stem_lower, path));
        } else if has_extension_ignore_case(&path, "ico") {
            ico_out.push((depth, stem_lower, path));
        }
    }
    subdirs.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    for (_, subdir) in subdirs {
        if exe_out.len() + ico_out.len() >= MAX_INSTALL_DIR_ENTRIES {
            break;
        }
        collect_install_candidates(&subdir, depth + 1, exe_out, ico_out);
    }
}

fn subdir_priority(path: &Path) -> u8 {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return 2;
    };
    let lower = name.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "bin" | "application" | "current" | "resources" | "app" | "x64" | "win64"
    ) || lower.starts_with("app-")
    {
        0
    } else {
        1
    }
}

fn is_exe_path(path: &Path) -> bool {
    has_extension_ignore_case(path, "exe")
}

fn has_extension_ignore_case(path: &Path, expected: &str) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case(expected))
}

fn is_generic_launcher_path(path: &Path) -> bool {
    let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let lower = file_name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "msiexec.exe"
            | "rundll32.exe"
            | "cmd.exe"
            | "powershell.exe"
            | "pwsh.exe"
            | "wscript.exe"
            | "cscript.exe"
    )
}

fn is_generic_stub_path(path: &Path) -> bool {
    if is_generic_launcher_path(path) {
        return true;
    }
    let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let lower = file_name.to_ascii_lowercase();
    if matches!(lower.as_str(), "uninstall.exe" | "uninst.exe") {
        return true;
    }
    lower.starts_with("unins") && lower.ends_with(".exe")
}

fn is_skipped_exe_stem(stem_lower: &str) -> bool {
    stem_lower.starts_with("unins")
        || stem_lower.contains("uninstall")
        || stem_lower.contains("uninst")
        || stem_lower.starts_with("setup")
        || stem_lower.starts_with("update")
        || stem_lower.starts_with("crashpad")
        || stem_lower.starts_with("elevate")
        || matches!(
            stem_lower,
            "msiexec"
                | "rundll32"
                | "cmd"
                | "powershell"
                | "pwsh"
                | "wscript"
                | "cscript"
                | "squirrel"
                | "createdump"
                | "notification_helper"
        )
}

fn is_skipped_shortcut_stem(stem: &str) -> bool {
    let lower = stem.to_ascii_lowercase();
    lower.starts_with("uninstall")
        || lower.contains("uninstall")
        || lower.starts_with("卸载")
        || lower.contains("卸载")
        || lower.starts_with("readme")
        || lower.starts_with("help")
        || lower.contains("release notes")
}

fn normalize_token(input: &str) -> String {
    input
        .chars()
        .filter(|ch| ch.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn is_system_directory(dir: &Path) -> bool {
    let lower = dir.to_string_lossy().to_ascii_lowercase();
    let trimmed = lower.trim_end_matches(['\\', '/']);
    if let Some(sysroot) = lookup_env_case_insensitive("SystemRoot") {
        let sys_lower = sysroot.to_ascii_lowercase();
        let sys_trimmed = sys_lower.trim_end_matches(['\\', '/']);
        if trimmed == sys_trimmed
            || trimmed == format!(r"{sys_trimmed}\system32")
            || trimmed == format!(r"{sys_trimmed}\syswow64")
        {
            return true;
        }
    }
    trimmed.ends_with(r":\windows")
        || trimmed.ends_with(r":\windows\system32")
        || trimmed.ends_with(r":\windows\syswow64")
}

fn candidate_exe_filenames(entry: &AppEntry) -> Vec<String> {
    let mut out = Vec::new();
    let mut push_unique = |raw: &str| {
        let name = Path::new(raw)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(raw)
            .trim();
        if name.is_empty() {
            return;
        }
        let with_ext = if name.to_ascii_lowercase().ends_with(".exe") {
            name.to_owned()
        } else {
            format!("{name}.exe")
        };
        let stem = Path::new(&with_ext)
            .file_stem()
            .and_then(|s| s.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        if stem.is_empty() || is_skipped_exe_stem(&stem) {
            return;
        }
        if !out
            .iter()
            .any(|existing: &String| existing.eq_ignore_ascii_case(&with_ext))
        {
            out.push(with_ext);
        }
    };

    for exe in &entry.exe_names {
        push_unique(exe);
    }

    let trimmed_name = entry.display_name.trim();
    if !trimmed_name.is_empty()
        && !trimmed_name.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|'])
        && (trimmed_name.to_ascii_lowercase().ends_with(".exe")
            || !trimmed_name.contains(char::is_whitespace))
    {
        push_unique(trimmed_name);
    }

    out
}

fn read_registry_string(
    backend: &dyn RegistryReader,
    path: &CanonicalPath,
    value_name: &str,
) -> Option<String> {
    let raw_name: Vec<u16> = value_name.encode_utf16().collect();
    let value = backend.read_value(path, &raw_name).ok()?;
    match value.data {
        RegValueData::Sz(units) | RegValueData::ExpandSz(units) => {
            let trimmed_units = match units.iter().position(|&u| u == 0) {
                Some(pos) => &units[..pos],
                None => &units[..],
            };
            let decoded = String::from_utf16_lossy(trimmed_units);
            let trimmed = decoded.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        }
        _ => None,
    }
}

fn lookup_app_paths_or_system(
    entry: &AppEntry,
    backend: Option<&dyn RegistryReader>,
) -> Option<PathBuf> {
    let candidates = candidate_exe_filenames(entry);
    if candidates.is_empty() {
        return None;
    }

    // Tier 3a: HKLM / HKCU App Paths\<exe>
    if let Some(backend) = backend {
        let mut roots = vec![CanonicalRoot::Hklm];
        if let Some(uninstall) = &entry.uninstall_key
            && matches!(uninstall.root, CanonicalRoot::Hku(_))
        {
            roots.push(uninstall.root.clone());
        } else if let Ok(local) = regis_backend::AppScanRoots::local_default()
            && let Some(user_root) = local.user_root
        {
            roots.push(user_root);
        }
        for exe in &candidates {
            let subkey = format!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\{exe}");
            let subkey_utf16: Vec<u16> = subkey.encode_utf16().collect();
            for root in &roots {
                if let Ok(path) =
                    CanonicalPath::new(root.clone(), RegView::Bits64, subkey_utf16.clone())
                    && let Some(raw) = read_registry_string(backend, &path, "")
                    && let Some(exe_path) = extract_command_executable(&raw)
                    && !is_generic_stub_path(&exe_path)
                    && exe_path.is_file()
                {
                    return Some(exe_path);
                }
            }
        }
    }

    // Tier 3b: %SystemRoot%\System32\<exe> and %SystemRoot%\<exe>
    if let Some(sysroot) = lookup_env_case_insensitive("SystemRoot") {
        let sysroot_path = PathBuf::from(sysroot);
        let system32 = sysroot_path.join("System32");
        for exe in &candidates {
            let p1 = system32.join(exe);
            if p1.is_file() {
                return Some(p1);
            }
            let p2 = sysroot_path.join(exe);
            if p2.is_file() {
                return Some(p2);
            }
        }
    }

    // Tier 3c: PATH lookup
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            if !dir.is_dir() {
                continue;
            }
            for exe in &candidates {
                let candidate = dir.join(exe);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }

    None
}

fn lookup_uninstall_dir_fallback(
    entry: &AppEntry,
    backend: Option<&dyn RegistryReader>,
) -> Option<PathBuf> {
    let backend = backend?;
    let uninstall_key = entry.uninstall_key.as_ref()?;
    let mut keys = vec![uninstall_key.clone()];
    let alt_view = match uninstall_key.view {
        RegView::Bits64 => RegView::Bits32,
        RegView::Bits32 => RegView::Bits64,
    };
    if let Ok(alt_key) = CanonicalPath::new(
        uninstall_key.root.clone(),
        alt_view,
        uninstall_key.subkey.clone(),
    ) {
        keys.push(alt_key);
    }

    for key in &keys {
        for value_name in ["UninstallString", "QuietUninstallString"] {
            let Some(cmd) = read_registry_string(backend, key, value_name) else {
                continue;
            };
            let Some(exe_path) = extract_command_executable(&cmd) else {
                continue;
            };
            // Skip generic OS launchers (msiexec, rundll32, etc.) but KEEP app-local
            // uninstallers (`uninstall.exe`, `unins000.exe`) so we can inspect their parent dir.
            if is_generic_launcher_path(&exe_path) {
                continue;
            }
            let Some(parent) = exe_path.parent() else {
                continue;
            };
            if parent.as_os_str().is_empty() || is_system_directory(parent) || !parent.is_dir() {
                continue;
            }
            if let Some(found) = find_fallback_exe(
                &parent.to_string_lossy(),
                &entry.display_name,
                &entry.exe_names,
            ) {
                return Some(found);
            }
        }
    }
    None
}

pub fn resolve_icon_spec(entry: &AppEntry) -> Option<IconSpec> {
    resolve_icon_spec_with(entry, None, None)
}

pub fn resolve_icon_spec_with(
    entry: &AppEntry,
    backend: Option<&dyn RegistryReader>,
    start_menu: Option<&StartMenuIndex>,
) -> Option<IconSpec> {
    // Tier 1: DisplayIcon (indirect @, arg stripping, env expansion, stub skipping)
    if let Some(raw) = entry.display_icon.as_deref()
        && let Some(spec) = parse_display_icon(raw)
    {
        if spec.path.is_file() {
            return Some(spec);
        }
        // If DisplayIcon points to a stale executable (e.g. `bin\studio.exe` when only
        // `bin\studio64.exe` / `bin\studio.ico` exist), search its parent directory.
        if let Some(parent) = spec.path.parent()
            && !parent.as_os_str().is_empty()
            && !is_system_directory(parent)
            && parent.is_dir()
            && let Some(found) = find_fallback_exe(
                &parent.to_string_lossy(),
                &entry.display_name,
                &entry.exe_names,
            )
        {
            return Some(IconSpec {
                path: found,
                index: 0,
            });
        }
    }

    // Tier 2: Depth-2 subdirectory search in install_location (.exe + .ico fallback)
    if let Some(loc) = entry.install_location.as_deref()
        && let Some(found) = find_fallback_exe(loc, &entry.display_name, &entry.exe_names)
    {
        return Some(IconSpec {
            path: found,
            index: 0,
        });
    }

    // Tier 3: App Paths & System32 / PATH lookup
    if let Some(found) = lookup_app_paths_or_system(entry, backend) {
        return Some(IconSpec {
            path: found,
            index: 0,
        });
    }

    // Tier 4: UninstallString / QuietUninstallString directory fallback
    if let Some(found) = lookup_uninstall_dir_fallback(entry, backend) {
        return Some(IconSpec {
            path: found,
            index: 0,
        });
    }

    // Tier 5: Start Menu `.lnk` shortcut index
    if let Some(menu) = start_menu
        && let Some(lnk_path) = menu.find(&entry.display_name, &entry.exe_names)
        && lnk_path.is_file()
    {
        return Some(IconSpec {
            path: lnk_path.to_path_buf(),
            index: 0,
        });
    }

    None
}

pub fn extract_app_icon(entry: &AppEntry) -> Option<AppIconBitmap> {
    extract_app_icon_with(entry, None, None)
}

pub fn extract_app_icon_with(
    entry: &AppEntry,
    backend: Option<&dyn RegistryReader>,
    start_menu: Option<&StartMenuIndex>,
) -> Option<AppIconBitmap> {
    let spec = resolve_icon_spec_with(entry, backend, start_menu)?;
    extract_icon_from_spec(&spec)
}

#[cfg(windows)]
pub fn extract_icon_from_spec(spec: &IconSpec) -> Option<AppIconBitmap> {
    win32::extract_icon_bitmap(spec)
}

#[cfg(not(windows))]
pub fn extract_icon_from_spec(_spec: &IconSpec) -> Option<AppIconBitmap> {
    None
}

#[cfg(windows)]
mod win32 {
    use super::IconSpec;
    use regis_d2d::ui::state::AppIconBitmap;
    use std::ffi::OsStr;
    use std::mem::{size_of, zeroed};
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;
    use windows_sys::Win32::Graphics::Gdi::{
        BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC,
        DeleteObject, GetDC, GetDIBits, GetObjectW, HDC, HGDIOBJ, ReleaseDC,
    };
    use windows_sys::Win32::System::Environment::ExpandEnvironmentStringsW;
    use windows_sys::Win32::UI::Shell::{
        ExtractIconExW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGetFileInfoW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DestroyIcon, GetIconInfo, HICON, ICONINFO, IMAGE_ICON, LR_DEFAULTSIZE, LR_LOADFROMFILE,
        LoadImageW,
    };

    const TARGET_ICON_SIZE: i32 = 32;
    const MAX_ICON_DIM: i32 = 256;

    struct OwnedIcon(HICON);
    impl Drop for OwnedIcon {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: `self.0` is an owned HICON returned by LoadImageW, ExtractIconExW, or SHGetFileInfoW.
                unsafe {
                    DestroyIcon(self.0);
                }
            }
        }
    }

    struct OwnedGdiObject(HGDIOBJ);
    impl Drop for OwnedGdiObject {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: `self.0` is an owned GDI bitmap returned by GetIconInfo.
                unsafe {
                    DeleteObject(self.0);
                }
            }
        }
    }

    struct ScreenDc(HDC);
    impl Drop for ScreenDc {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: `self.0` was obtained from GetDC(NULL).
                unsafe {
                    ReleaseDC(ptr::null_mut(), self.0);
                }
            }
        }
    }

    struct MemoryDc(HDC);
    impl Drop for MemoryDc {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: `self.0` was created with CreateCompatibleDC.
                unsafe {
                    DeleteDC(self.0);
                }
            }
        }
    }

    fn to_wide(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    pub(super) fn expand_environment_strings(input: &str) -> Option<String> {
        let wide = to_wide(OsStr::new(input));
        // SAFETY: `wide` is null-terminated; passing null output queries required length.
        let required = unsafe { ExpandEnvironmentStringsW(wide.as_ptr(), ptr::null_mut(), 0) };
        if required == 0 || required > 32_768 {
            return None;
        }
        let mut buf = vec![0u16; required as usize];
        // SAFETY: `buf` has capacity `required` UTF-16 code units.
        let written =
            unsafe { ExpandEnvironmentStringsW(wide.as_ptr(), buf.as_mut_ptr(), required) };
        if written == 0 || written > required {
            return None;
        }
        let len = (written as usize).saturating_sub(1);
        String::from_utf16(&buf[..len]).ok()
    }

    fn load_hicon_via_shell(wide: &[u16]) -> Option<OwnedIcon> {
        // SAFETY: Zeroed SHFILEINFOW is valid; SHGetFileInfoW populates hIcon on success.
        let mut shfi: SHFILEINFOW = unsafe { zeroed() };
        let ok = unsafe {
            SHGetFileInfoW(
                wide.as_ptr(),
                0,
                &mut shfi,
                size_of::<SHFILEINFOW>() as u32,
                SHGFI_ICON | SHGFI_LARGEICON,
            )
        };
        if ok != 0 && !shfi.hIcon.is_null() {
            return Some(OwnedIcon(shfi.hIcon));
        }
        None
    }

    fn load_hicon(spec: &IconSpec) -> Option<OwnedIcon> {
        let wide = to_wide(spec.path.as_os_str());
        let ext = spec
            .path
            .extension()
            .and_then(|ext| ext.to_str())
            .map(str::to_ascii_lowercase);

        if ext.as_deref() == Some("lnk") {
            return load_hicon_via_shell(&wide);
        }

        if ext.as_deref() == Some("ico") {
            // SAFETY: `wide` is null-terminated; LoadImageW loads an owned HICON from disk.
            let handle = unsafe {
                LoadImageW(
                    ptr::null_mut(),
                    wide.as_ptr(),
                    IMAGE_ICON,
                    TARGET_ICON_SIZE,
                    TARGET_ICON_SIZE,
                    LR_LOADFROMFILE | LR_DEFAULTSIZE,
                )
            };
            if !handle.is_null() {
                return Some(OwnedIcon(handle as HICON));
            }
        }

        let mut large: HICON = ptr::null_mut();
        // SAFETY: `wide` is null-terminated; `large` receives an owned HICON when count > 0.
        let count =
            unsafe { ExtractIconExW(wide.as_ptr(), spec.index, &mut large, ptr::null_mut(), 1) };
        if count > 0 && !large.is_null() {
            return Some(OwnedIcon(large));
        }

        load_hicon_via_shell(&wide)
    }

    fn query_bitmap_dims(hbm: HGDIOBJ) -> Option<(i32, i32)> {
        // SAFETY: Zeroed BITMAP is valid for GetObjectW.
        let mut bmp: BITMAP = unsafe { zeroed() };
        let written = unsafe {
            GetObjectW(
                hbm,
                size_of::<BITMAP>() as i32,
                (&mut bmp as *mut BITMAP).cast(),
            )
        };
        if written == 0 {
            return None;
        }
        Some((bmp.bmWidth, bmp.bmHeight.abs()))
    }

    fn read_dib_bgra(dc: HDC, hbm: HGDIOBJ, width: i32, height: i32) -> Option<Vec<u8>> {
        if width <= 0 || height <= 0 || width > MAX_ICON_DIM || height > MAX_ICON_DIM * 2 {
            return None;
        }
        let byte_len = (width as usize)
            .checked_mul(height as usize)?
            .checked_mul(4)?;
        let mut buf = vec![0u8; byte_len];
        // SAFETY: Zeroed BITMAPINFO is valid; fields specify top-down 32-bit BI_RGB BGRA.
        let mut bmi: BITMAPINFO = unsafe { zeroed() };
        bmi.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..bmi.bmiHeader
        };
        // SAFETY: `buf` has exact size `width * height * 4` for `height` scanlines.
        let lines = unsafe {
            GetDIBits(
                dc,
                hbm,
                0,
                height as u32,
                buf.as_mut_ptr().cast(),
                &mut bmi,
                DIB_RGB_COLORS,
            )
        };
        if lines == 0 {
            return None;
        }
        Some(buf)
    }

    pub(super) fn extract_icon_bitmap(spec: &IconSpec) -> Option<AppIconBitmap> {
        let icon = load_hicon(spec)?;

        // SAFETY: Zeroed ICONINFO is valid; GetIconInfo populates hbmColor and hbmMask.
        let mut info: ICONINFO = unsafe { zeroed() };
        if unsafe { GetIconInfo(icon.0, &mut info) } == 0 {
            return None;
        }
        let color_bm = OwnedGdiObject(info.hbmColor);
        let mask_bm = OwnedGdiObject(info.hbmMask);

        // SAFETY: GetDC(NULL) returns screen DC; wrapped immediately in ScreenDc.
        let screen_dc = ScreenDc(unsafe { GetDC(ptr::null_mut()) });
        if screen_dc.0.is_null() {
            return None;
        }
        // SAFETY: CreateCompatibleDC creates a memory DC; wrapped immediately in MemoryDc.
        let mem_dc = MemoryDc(unsafe { CreateCompatibleDC(screen_dc.0) });
        if mem_dc.0.is_null() {
            return None;
        }

        if !color_bm.0.is_null() {
            let (width, height) = query_bitmap_dims(color_bm.0)?;
            if width <= 0 || height <= 0 || width > MAX_ICON_DIM || height > MAX_ICON_DIM {
                return None;
            }
            let mut bgra = read_dib_bgra(mem_dc.0, color_bm.0, width, height)?;

            let has_alpha = bgra.as_chunks::<4>().0.iter().any(|px| px[3] != 0);
            if !has_alpha {
                if !mask_bm.0.is_null()
                    && let Some(mask) = read_dib_bgra(mem_dc.0, mask_bm.0, width, height)
                {
                    for (px, mask_px) in bgra
                        .as_chunks_mut::<4>()
                        .0
                        .iter_mut()
                        .zip(mask.as_chunks::<4>().0)
                    {
                        if mask_px[0] == 0 {
                            px[3] = 255;
                        } else {
                            px.copy_from_slice(&[0, 0, 0, 0]);
                        }
                    }
                } else {
                    for px in bgra.as_chunks_mut::<4>().0 {
                        px[3] = 255;
                    }
                }
            }

            // Direct2D expects premultiplied BGRA (D2D1_ALPHA_MODE_PREMULTIPLIED).
            for px in bgra.as_chunks_mut::<4>().0 {
                let a = u16::from(px[3]);
                px[0] = ((u16::from(px[0]) * a + 127) / 255) as u8;
                px[1] = ((u16::from(px[1]) * a + 127) / 255) as u8;
                px[2] = ((u16::from(px[2]) * a + 127) / 255) as u8;
            }

            return AppIconBitmap::from_bgra(width as u32, height as u32, bgra.into());
        }

        // Pure monochrome icon: hbmColor is null and hbmMask holds AND (top) + XOR (bottom).
        if !mask_bm.0.is_null() {
            let (width, total_height) = query_bitmap_dims(mask_bm.0)?;
            let height = total_height / 2;
            if width <= 0 || height <= 0 || width > MAX_ICON_DIM || height > MAX_ICON_DIM {
                return None;
            }
            let mask = read_dib_bgra(mem_dc.0, mask_bm.0, width, height * 2)?;
            let half = (width as usize) * (height as usize) * 4;
            let (and_plane, xor_plane) = mask.split_at(half);
            let mut bgra = Vec::with_capacity(half);
            for (and_px, xor_px) in and_plane
                .as_chunks::<4>()
                .0
                .iter()
                .zip(xor_plane.as_chunks::<4>().0)
            {
                let and_set = and_px[0] != 0;
                let xor_set = xor_px[0] != 0;
                if !and_set {
                    if xor_set {
                        bgra.extend_from_slice(&[255, 255, 255, 255]);
                    } else {
                        bgra.extend_from_slice(&[0, 0, 0, 255]);
                    }
                } else {
                    bgra.extend_from_slice(&[0, 0, 0, 0]);
                }
            }
            return AppIconBitmap::from_bgra(width as u32, height as u32, bgra.into());
        }

        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use regis_core::AppScope;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!(
            "regis-app-icons-{label}-{}-{nanos}",
            std::process::id()
        ));
        let _ = fs::create_dir_all(&dir);
        dir
    }

    #[test]
    fn parse_quoted_path_with_zero_index() {
        let spec = parse_display_icon(r#""C:\Program Files\Demo\demo.exe",0"#);
        assert_eq!(
            spec,
            Some(IconSpec {
                path: PathBuf::from(r"C:\Program Files\Demo\demo.exe"),
                index: 0,
            })
        );
    }

    #[test]
    fn parse_negative_resource_id() {
        let spec = parse_display_icon(r"C:\Windows\System32\shell32.dll,-101");
        assert_eq!(
            spec,
            Some(IconSpec {
                path: PathBuf::from(r"C:\Windows\System32\shell32.dll"),
                index: -101,
            })
        );
    }

    #[test]
    fn parse_indirect_at_prefix_with_negative_resource_id() {
        let spec = parse_display_icon(r"@C:\Windows\System32\imageres.dll,-101");
        assert_eq!(
            spec,
            Some(IconSpec {
                path: PathBuf::from(r"C:\Windows\System32\imageres.dll"),
                index: -101,
            })
        );
        let quoted = parse_display_icon(r#""@C:\App\res.dll",-42"#);
        assert_eq!(
            quoted,
            Some(IconSpec {
                path: PathBuf::from(r"C:\App\res.dll"),
                index: -42,
            })
        );
    }

    #[test]
    fn parse_strips_trailing_command_line_args() {
        let spec = parse_display_icon(r"C:\Program Files\Demo\demo.exe --silent /tray");
        assert_eq!(
            spec,
            Some(IconSpec {
                path: PathBuf::from(r"C:\Program Files\Demo\demo.exe"),
                index: 0,
            })
        );
        let quoted = parse_display_icon(r#""C:\Program Files\Demo\demo.exe" --flag"#);
        assert_eq!(
            quoted,
            Some(IconSpec {
                path: PathBuf::from(r"C:\Program Files\Demo\demo.exe"),
                index: 0,
            })
        );
    }

    #[test]
    fn parse_skips_generic_installer_stubs() {
        assert_eq!(
            parse_display_icon(r"C:\Windows\System32\msiexec.exe /I {1234-5678}"),
            None
        );
        assert_eq!(
            parse_display_icon(r"C:\Windows\System32\rundll32.exe,0"),
            None
        );
        assert_eq!(
            parse_display_icon(r"C:\Program Files\Demo\unins000.exe,0"),
            None
        );
        assert_eq!(
            parse_display_icon(r#""C:\Program Files\Demo\uninstall.exe""#),
            None
        );
    }

    #[test]
    fn parse_ico_path_without_index() {
        let spec = parse_display_icon(r#"  "C:\Tools\My App\app.ico"  "#);
        assert_eq!(
            spec,
            Some(IconSpec {
                path: PathBuf::from(r"C:\Tools\My App\app.ico"),
                index: 0,
            })
        );
    }

    #[test]
    fn parse_expands_system_root_env_var() {
        let spec = parse_display_icon(r"%SystemRoot%\System32\notepad.exe,0");
        let Some(spec) = spec else {
            panic!("expected IconSpec");
        };
        assert_eq!(spec.index, 0);
        let rendered = spec.path.to_string_lossy();
        assert!(
            !rendered.contains("%SystemRoot%"),
            "expected %SystemRoot% to expand, got: {rendered}"
        );
        assert!(
            rendered
                .to_ascii_lowercase()
                .ends_with(r"\system32\notepad.exe"),
            "unexpected expanded path: {rendered}"
        );
    }

    #[test]
    fn fallback_exe_prefers_app_name_and_skips_uninstaller() {
        let dir = unique_temp_dir("fallback");
        let _ = fs::write(dir.join("unins000.exe"), b"stub");
        let _ = fs::write(dir.join("helper.exe"), b"stub");
        let _ = fs::write(dir.join("MyApp.exe"), b"stub");

        let found = find_fallback_exe(&dir.to_string_lossy(), "My App", &[]);
        assert_eq!(found, Some(dir.join("MyApp.exe")));

        let fallback_non_uninst = find_fallback_exe(&dir.to_string_lossy(), "Unrelated Name", &[]);
        assert_eq!(fallback_non_uninst, Some(dir.join("helper.exe")));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn fallback_discovers_depth_two_bin_exe_and_skips_helpers() {
        let dir = unique_temp_dir("depth2");
        let bin_dir = dir.join("bin");
        let nested_dir = dir.join("app-1.2.3").join("bin");
        let _ = fs::create_dir_all(&bin_dir);
        let _ = fs::create_dir_all(&nested_dir);
        let _ = fs::write(dir.join("uninstall.exe"), b"stub");
        let _ = fs::write(dir.join("crashpad_handler.exe"), b"stub");
        let _ = fs::write(bin_dir.join("studio64.exe"), b"stub");
        let _ = fs::write(nested_dir.join("deep.exe"), b"stub");

        let found = find_fallback_exe(
            &dir.to_string_lossy(),
            "Android Studio",
            &["studio64.exe".into()],
        );
        assert_eq!(found, Some(bin_dir.join("studio64.exe")));

        let _ = fs::remove_file(bin_dir.join("studio64.exe"));
        let deep = find_fallback_exe(&dir.to_string_lossy(), "Deep App", &[]);
        assert_eq!(deep, Some(nested_dir.join("deep.exe")));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn fallback_uses_ico_when_only_uninstaller_exe_exists() {
        let dir = unique_temp_dir("ico");
        let res_dir = dir.join("Resources");
        let _ = fs::create_dir_all(&res_dir);
        let _ = fs::write(dir.join("unins000.exe"), b"stub");
        let _ = fs::write(res_dir.join("app.ico"), b"ico");

        let found = find_fallback_exe(&dir.to_string_lossy(), "Clash Party", &[]);
        assert_eq!(found, Some(res_dir.join("app.ico")));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn start_menu_index_matches_normalized_display_name_and_skips_uninstall() {
        let dir = unique_temp_dir("startmenu");
        let nested = dir.join("Clash Party");
        let _ = fs::create_dir_all(&nested);
        let uninstall_lnk = nested.join("Uninstall Clash Party.lnk");
        let app_lnk = nested.join("Clash Party.lnk");
        let _ = fs::write(&uninstall_lnk, b"lnk");
        let _ = fs::write(&app_lnk, b"lnk");

        let index = StartMenuIndex::from_roots(std::slice::from_ref(&dir));
        assert_eq!(index.find("Clash Party", &[]), Some(app_lnk.as_path()));

        let entry = AppEntry {
            id: "test:clash".into(),
            display_name: "Clash Party".into(),
            publisher: None,
            version: None,
            install_location: None,
            display_icon: Some(r"C:\Windows\System32\msiexec.exe /I {0000}".into()),
            uninstall_key: None,
            reg_view: RegView::Bits64,
            scope: AppScope::User,
            exe_names: vec![],
            footprint_count: 0,
        };
        let resolved = resolve_icon_spec_with(&entry, None, Some(&index));
        assert_eq!(
            resolved,
            Some(IconSpec {
                path: app_lnk,
                index: 0,
            })
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tier4_uninstall_exe_parent_dir_discovers_studio64_exe() {
        use regis_backend::MemoryBackend;
        use regis_core::{RegBackend, tx::RawValue};

        let dir = unique_temp_dir("android_studio_tier4");
        let bin_dir = dir.join("bin");
        let _ = fs::create_dir_all(&bin_dir);
        let uninstall_exe = dir.join("uninstall.exe");
        let studio64_exe = bin_dir.join("studio64.exe");
        let _ = fs::write(&uninstall_exe, b"stub");
        let _ = fs::write(&studio64_exe, b"stub");

        let backend = MemoryBackend::new();
        let mut prefix = CanonicalPath::new(CanonicalRoot::Hklm, RegView::Bits64, vec![]).unwrap();
        for seg in [
            "Software",
            "Microsoft",
            "Windows",
            "CurrentVersion",
            "Uninstall",
            "Android Studio",
        ] {
            prefix = prefix
                .join(&seg.encode_utf16().collect::<Vec<u16>>())
                .unwrap();
            let _ = backend.create_key(&prefix);
        }
        let key = prefix;
        backend
            .set_value(
                &key,
                &RawValue {
                    name: "UninstallString".encode_utf16().collect(),
                    data: RegValueData::string(&uninstall_exe.to_string_lossy()),
                },
            )
            .unwrap();

        let entry = AppEntry {
            id: "machine:64:android-studio".into(),
            display_name: "Android Studio".into(),
            publisher: Some("Google LLC".into()),
            version: None,
            install_location: None,
            display_icon: None,
            uninstall_key: Some(key),
            reg_view: RegView::Bits64,
            scope: AppScope::Machine,
            exe_names: vec![],
            footprint_count: 0,
        };

        let resolved = resolve_icon_spec_with(&entry, Some(&backend), None);
        assert_eq!(
            resolved,
            Some(IconSpec {
                path: studio64_exe,
                index: 0,
            })
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn extract_real_notepad_icon_produces_non_empty_bitmap() {
        let Some(spec) = parse_display_icon(r"%SystemRoot%\System32\notepad.exe,0") else {
            panic!("expected notepad IconSpec");
        };
        if !spec.path.is_file() {
            return;
        }
        let bitmap = extract_icon_from_spec(&spec);
        assert!(bitmap.is_some(), "expected bitmap for notepad.exe");
        if let Some(bmp) = bitmap {
            assert!(bmp.width > 0 && bmp.height > 0);
            assert_eq!(bmp.bgra.len(), (bmp.width * bmp.height * 4) as usize);
            assert!(
                bmp.bgra.as_chunks::<4>().0.iter().any(|px| px[3] > 0),
                "expected at least one opaque/translucent pixel"
            );
        }
    }
}
