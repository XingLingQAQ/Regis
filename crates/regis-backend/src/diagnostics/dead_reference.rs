use crate::{
    CancellationToken, RegistryReader,
    traversal::{self, SkippedScanEntry},
    util::{fold, poisoned},
};
use regis_core::{
    CanonicalPath, CanonicalRoot, RegError, RegResult, RegValueData, RegView, model::TargetStatus,
    tx::RawValue,
};
use std::sync::Mutex;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeadReferenceStatus {
    ConfirmedDead,
    SuspectedDead,
    Unknown,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileStatus {
    Exists,
    Missing,
    Offline,
    Inaccessible,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeadReference {
    pub path: CanonicalPath,
    pub value_name: Vec<u16>,
    pub reference: String,
    pub status: DeadReferenceStatus,
    pub cleanup_allowed: bool,
    pub reason: String,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeadReferenceScanReport {
    pub issues: Vec<DeadReference>,
    pub skipped_count: usize,
    pub skipped_errors: Vec<SkippedScanEntry>,
}
pub trait ReferenceEnvironment: Sync {
    fn variable(&self, name: &str) -> RegResult<Option<String>>;
    fn probe(&self, path: &str) -> RegResult<FileStatus>;
}
pub struct HostEnvironment;
impl ReferenceEnvironment for HostEnvironment {
    fn variable(&self, name: &str) -> RegResult<Option<String>> {
        match std::env::var(name) {
            Ok(v) => Ok(Some(v)),
            Err(std::env::VarError::NotPresent) => Ok(None),
            Err(e) => Err(RegError::Unsupported(e.to_string())),
        }
    }
    fn probe(&self, path: &str) -> RegResult<FileStatus> {
        let mut network = path.starts_with(r"\\");
        #[cfg(windows)]
        if path.as_bytes().get(1) == Some(&b':') {
            let root = crate::windows::wide(&format!("{}\\", &path[..2]))?;
            network |=
                unsafe { windows_sys::Win32::Storage::FileSystem::GetDriveTypeW(root.as_ptr()) }
                    == 4;
        }
        match std::fs::metadata(path) {
            Ok(_) => Ok(FileStatus::Exists),
            Err(e) if traversal::is_invalid_path_io_error(&e) => Err(RegError::InvalidPath(
                format!("invalid filesystem path syntax: {path} ({e})"),
            )),
            Err(e) if network => match e.kind() {
                std::io::ErrorKind::NotFound
                | std::io::ErrorKind::NotConnected
                | std::io::ErrorKind::TimedOut => Ok(FileStatus::Offline),
                std::io::ErrorKind::PermissionDenied => Ok(FileStatus::Inaccessible),
                _ => Err(e.into()),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(FileStatus::Missing),
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                Ok(FileStatus::Inaccessible)
            }
            Err(e) => Err(e.into()),
        }
    }
}
pub struct DeadReferenceLinter<'a> {
    backend: &'a dyn RegistryReader,
}
impl<'a> DeadReferenceLinter<'a> {
    pub fn new(backend: &'a dyn RegistryReader) -> Self {
        Self { backend }
    }
    pub fn scan_roots(
        &self,
        roots: &[CanonicalPath],
        cancel: &CancellationToken,
        progress: &(impl Fn(&CanonicalPath) + Sync),
    ) -> RegResult<Vec<DeadReference>> {
        Ok(self.scan_roots_with_report(roots, cancel, progress)?.issues)
    }

    pub fn scan_roots_with_report(
        &self,
        roots: &[CanonicalPath],
        cancel: &CancellationToken,
        progress: &(impl Fn(&CanonicalPath) + Sync),
    ) -> RegResult<DeadReferenceScanReport> {
        struct TargetEnvironment;
        impl ReferenceEnvironment for TargetEnvironment {
            fn variable(&self, _: &str) -> RegResult<Option<String>> {
                Ok(None)
            }
            fn probe(&self, _: &str) -> RegResult<FileStatus> {
                Ok(FileStatus::Offline)
            }
        }
        let issues = Mutex::new(Vec::new());
        let value_skips = Mutex::new(Vec::new());
        let mut skipped_errors =
            traversal::walk_readable_with_skips(self.backend, roots, cancel, &|path, values| {
                let env: &dyn ReferenceEnvironment = if matches!(
                    path.root,
                    CanonicalRoot::Remote { .. } | CanonicalRoot::OfflineHive(_)
                ) {
                    &TargetEnvironment
                } else {
                    &HostEnvironment
                };
                for value in values {
                    cancel.check()?;
                    if command_location(path, value) {
                        match scan_command(path, value, env, cancel) {
                            Ok(found) => issues
                                .lock()
                                .map_err(|_| poisoned("DeadReferenceLinter"))?
                                .extend(found),
                            Err(err) if traversal::is_skippable_entry_error(&err) => value_skips
                                .lock()
                                .map_err(|_| poisoned("DeadReferenceLinter"))?
                                .push(SkippedScanEntry {
                                    path: path.clone(),
                                    reason: err.to_string(),
                                }),
                            Err(err) => return Err(err),
                        }
                    }
                }
                progress(path);
                Ok(())
            })?;
        skipped_errors.extend(
            value_skips
                .into_inner()
                .map_err(|_| poisoned("DeadReferenceLinter"))?,
        );
        let mut issues = issues
            .into_inner()
            .map_err(|_| poisoned("DeadReferenceLinter"))?;
        issues.sort_by(|a, b| {
            a.path
                .cmp(&b.path)
                .then_with(|| a.value_name.cmp(&b.value_name))
        });
        let skipped_count = skipped_errors.len();
        Ok(DeadReferenceScanReport {
            issues,
            skipped_count,
            skipped_errors,
        })
    }

    pub fn scan(
        &self,
        root: &CanonicalPath,
        cancel: &CancellationToken,
    ) -> RegResult<Vec<DeadReference>> {
        self.scan_with_progress(root, cancel, &|| {})
    }

    pub fn scan_with_progress(
        &self,
        root: &CanonicalPath,
        cancel: &CancellationToken,
        progress: &(impl Fn() + Sync),
    ) -> RegResult<Vec<DeadReference>> {
        cancel.check()?;
        if matches!(
            root.root,
            regis_core::CanonicalRoot::Remote { .. } | regis_core::CanonicalRoot::OfflineHive(_)
        ) {
            return Err(RegError::Unsupported(
                "remote/offline references require a target-specific ReferenceEnvironment".into(),
            ));
        }
        self.scan_with_environment_and_progress(root, &HostEnvironment, cancel, progress)
    }
    pub fn scan_with_environment(
        &self,
        root: &CanonicalPath,
        env: &dyn ReferenceEnvironment,
        cancel: &CancellationToken,
    ) -> RegResult<Vec<DeadReference>> {
        self.scan_with_environment_and_progress(root, env, cancel, &|| {})
    }

    pub fn scan_with_environment_and_progress(
        &self,
        root: &CanonicalPath,
        env: &dyn ReferenceEnvironment,
        cancel: &CancellationToken,
        progress: &(impl Fn() + Sync),
    ) -> RegResult<Vec<DeadReference>> {
        let issues = Mutex::new(Vec::new());
        traversal::walk(
            self.backend,
            std::slice::from_ref(root),
            cancel,
            &|path, values| {
                for value in values {
                    cancel.check()?;
                    if !command_location(path, value) {
                        continue;
                    }
                    let mut found = scan_command(path, value, env, cancel)?;
                    issues
                        .lock()
                        .map_err(|_| poisoned("DeadReferenceLinter"))?
                        .append(&mut found);
                }
                progress();
                Ok(())
            },
        )?;
        let mut issues = issues
            .into_inner()
            .map_err(|_| poisoned("DeadReferenceLinter"))?;
        issues.sort_by(|a, b| {
            a.path
                .cmp(&b.path)
                .then_with(|| a.value_name.cmp(&b.value_name))
                .then_with(|| a.reference.cmp(&b.reference))
        });
        Ok(issues)
    }
}
fn command_location(path: &CanonicalPath, value: &RawValue) -> bool {
    path.components().any(|p| {
        [
            "Run",
            "RunOnce",
            "RunOnceEx",
            "Services",
            "Shell",
            "InprocServer32",
            "LocalServer32",
            "App Paths",
            "Uninstall",
        ]
        .iter()
        .any(|n| fold(p) == fold(&n.encode_utf16().collect::<Vec<_>>()))
    }) || [
        "Shell",
        "Userinit",
        "ImagePath",
        "ServiceDll",
        "UninstallString",
    ]
    .iter()
    .any(|n| fold(&value.name) == fold(&n.encode_utf16().collect::<Vec<_>>()))
}
fn scan_command(
    path: &CanonicalPath,
    value: &RawValue,
    env: &dyn ReferenceEnvironment,
    cancel: &CancellationToken,
) -> RegResult<Vec<DeadReference>> {
    let report_only = path
        .components()
        .any(|p| fold(p) == "SERVICES".encode_utf16().collect::<Vec<_>>());
    let issue = |reference: String, status, reason: &str| DeadReference {
        path: path.clone(),
        value_name: value.name.clone(),
        cleanup_allowed: status == DeadReferenceStatus::ConfirmedDead
            && !report_only
            && !reference.to_ascii_lowercase().ends_with(".sys"),
        reference,
        status,
        reason: reason.into(),
    };
    let units = match &value.data {
        RegValueData::Sz(u) | RegValueData::ExpandSz(u) => u,
        RegValueData::Raw { .. } => {
            return Ok(vec![issue(
                value.data.display_escaped(),
                DeadReferenceStatus::Unknown,
                "malformed command data",
            )]);
        }
        _ => return Ok(vec![]),
    };
    let command = match String::from_utf16(units.strip_suffix(&[0]).unwrap_or(units)) {
        Ok(s) if !s.contains('\0') => s,
        _ => {
            return Ok(vec![issue(
                value.data.display_escaped(),
                DeadReferenceStatus::Unknown,
                "invalid UTF-16 or embedded NUL",
            )]);
        }
    };
    let Some(command) = expand(&command, env)? else {
        return Ok(vec![issue(
            command,
            DeadReferenceStatus::Unknown,
            "unresolved environment variable",
        )]);
    };
    let arguments = command_line_args(&command)?;
    if arguments.is_empty() {
        return Ok(vec![issue(
            command,
            DeadReferenceStatus::Unknown,
            "empty command",
        )]);
    }
    let quoted = command.trim_start().starts_with('"');
    let mut candidates = if quoted {
        vec![arguments[0].clone()]
    } else {
        executable_candidates(command.trim())
    };
    let mut secondary = Vec::new();
    let launcher = arguments[0]
        .rsplit(['\\', '/'])
        .next()
        .expect("split")
        .to_ascii_lowercase();
    if matches!(
        launcher.as_str(),
        "rundll32" | "rundll32.exe" | "regsvr32" | "regsvr32.exe"
    ) {
        for arg in arguments.iter().skip(1).filter(|s| !s.starts_with('/')) {
            let dll = arg.split(',').next().expect("split");
            if dll.to_ascii_lowercase().ends_with(".dll") {
                secondary.push(dll.to_owned());
                break;
            }
        }
        candidates.clear();
    }
    let ambiguous = candidates.len() > 1;
    let mut result = Vec::new();
    if !candidates.is_empty() {
        let mut failures = Vec::new();
        let mut exists = false;
        for candidate in candidates {
            cancel.check()?;
            match classify(&candidate, path.view, report_only, env)? {
                None => {
                    exists = true;
                    break;
                }
                Some((reference, status, reason)) => failures.push(issue(
                    reference,
                    if ambiguous && status == DeadReferenceStatus::ConfirmedDead {
                        DeadReferenceStatus::SuspectedDead
                    } else {
                        status
                    },
                    reason,
                )),
            }
        }
        if !exists {
            result.extend(failures);
        }
    }
    for candidate in secondary {
        cancel.check()?;
        if let Some((reference, status, reason)) =
            classify(&candidate, path.view, report_only, env)?
        {
            result.push(issue(reference, status, reason));
        }
    }
    Ok(result)
}
fn classify(
    input: &str,
    view: RegView,
    driver: bool,
    env: &dyn ReferenceEnvironment,
) -> RegResult<Option<(String, DeadReferenceStatus, &'static str)>> {
    let mut path = input.strip_prefix(r"\??\").unwrap_or(input).to_owned();
    if path.starts_with(r"UNC\") {
        path = format!(r"\\{}", &path[4..]);
    }
    if path
        .get(..12)
        .is_some_and(|p| p.eq_ignore_ascii_case(r"\SystemRoot\"))
    {
        let Some(root) = env.variable("SystemRoot")? else {
            return Ok(Some((
                path,
                DeadReferenceStatus::Unknown,
                "SystemRoot unavailable",
            )));
        };
        path = format!(r"{}\{}", root.trim_end_matches('\\'), &path[12..]);
    }
    if path.to_ascii_lowercase().contains(r"\windowsapps\") {
        return Ok(Some((
            path,
            DeadReferenceStatus::Unknown,
            "WindowsApps package/alias resolution requires package context",
        )));
    }
    let absolute = (path.as_bytes().get(1) == Some(&b':')
        && matches!(path.as_bytes().get(2), Some(b'\\' | b'/')))
        || path.starts_with(r"\\");
    if !absolute {
        return Ok(Some((
            path,
            DeadReferenceStatus::Unknown,
            "relative executable needs the launch directory and search path",
        )));
    }
    Ok(match probe_for_view(&path, view, driver, env)? {
        FileStatus::Exists => None,
        FileStatus::Missing => Some((
            path,
            DeadReferenceStatus::ConfirmedDead,
            "referenced file is missing",
        )),
        FileStatus::Offline => Some((
            path,
            DeadReferenceStatus::Unknown,
            "network drive or share is offline",
        )),
        FileStatus::Inaccessible => {
            Some((path, DeadReferenceStatus::Unknown, "file access denied"))
        }
    })
}
/// Registry view is not evidence of the consumer's process architecture.
/// Preserve the original spelling and only report a definite absence when
/// every plausible candidate is missing. Never redirect a driver or a
/// documented System32 exemption (Microsoft: File System Redirector).
fn probe_for_view(
    path: &str,
    view: RegView,
    driver: bool,
    env: &dyn ReferenceEnvironment,
) -> RegResult<FileStatus> {
    let direct = env.probe(path)?;
    if direct == FileStatus::Exists || driver || view != RegView::Bits32 {
        return Ok(direct);
    }
    let normalized = path.replace('/', r"\");
    if !normalized.to_ascii_lowercase().contains(r"\system32\") {
        return Ok(direct);
    }
    let Some(root) = env.variable("SystemRoot")? else {
        return Ok(FileStatus::Inaccessible);
    };
    let base = root.trim_end_matches(['\\', '/']);
    let prefix = format!(r"{base}\System32\");
    if !normalized
        .get(..prefix.len())
        .is_some_and(|s| s.eq_ignore_ascii_case(&prefix))
    {
        return Ok(direct);
    }
    let suffix = &normalized[prefix.len()..];
    let lower = suffix.to_ascii_lowercase();
    if [
        "catroot",
        "catroot2",
        "driverstore",
        r"drivers\etc",
        "logfiles",
        "spool",
    ]
    .iter()
    .any(|name| {
        lower == *name
            || lower
                .strip_prefix(name)
                .is_some_and(|rest| rest.starts_with('\\'))
    }) {
        return Ok(direct);
    }
    let alternative = env.probe(&format!(r"{base}\SysWOW64\{suffix}"))?;
    Ok(match (direct, alternative) {
        (_, FileStatus::Exists) => FileStatus::Exists,
        (FileStatus::Missing, other) => other,
        (other, _) => other,
    })
}

fn expand(command: &str, env: &dyn ReferenceEnvironment) -> RegResult<Option<String>> {
    let mut result = String::new();
    let mut rest = command;
    while let Some(start) = rest.find('%') {
        result.push_str(&rest[..start]);
        let tail = &rest[start + 1..];
        let Some(end) = tail.find('%') else {
            return Ok(None);
        };
        let Some(value) = env.variable(&tail[..end])? else {
            return Ok(None);
        };
        result.push_str(&value);
        rest = &tail[end + 1..];
    }
    result.push_str(rest);
    Ok(Some(result))
}
/// CreateProcess tests whitespace-delimited prefixes of an unquoted module name.
pub fn executable_candidates(command: &str) -> Vec<String> {
    let mut candidates = Vec::new();
    for (index, ch) in command.char_indices().chain([(command.len(), ' ')]) {
        if !ch.is_whitespace() || index == 0 {
            continue;
        }
        let prefix = command[..index].trim_end();
        if candidates
            .last()
            .is_some_and(|s: &String| s.trim_end_matches(".exe") == prefix)
        {
            continue;
        }
        let lower = prefix.to_ascii_lowercase();
        let extension = lower.ends_with(".exe")
            || lower.ends_with(".com")
            || lower.ends_with(".dll")
            || lower.ends_with(".sys");
        candidates.push(if extension {
            prefix.into()
        } else {
            format!("{prefix}.exe")
        });
        if extension {
            break;
        }
    }
    candidates
}
#[cfg(windows)]
pub fn command_line_args(command: &str) -> RegResult<Vec<String>> {
    if command.trim().is_empty() {
        return Ok(vec![]);
    }
    let command = crate::windows::wide(command)?;
    let mut count = 0;
    let argv =
        unsafe { windows_sys::Win32::UI::Shell::CommandLineToArgvW(command.as_ptr(), &mut count) };
    if argv.is_null() {
        return Err(crate::windows::error("CommandLineToArgvW", unsafe {
            windows_sys::Win32::Foundation::GetLastError()
        }));
    }
    let _allocation = crate::windows::LocalAllocation(argv.cast());
    let mut args = Vec::new();
    for ptr in unsafe { std::slice::from_raw_parts(argv, count as usize) } {
        let mut len = 0;
        while unsafe { *ptr.add(len) } != 0 {
            len += 1;
        }
        args.push(
            String::from_utf16(unsafe { std::slice::from_raw_parts(*ptr, len) })
                .map_err(|e| RegError::Unsupported(e.to_string()))?,
        );
    }
    Ok(args)
}
#[cfg(not(windows))]
pub fn command_line_args(command: &str) -> RegResult<Vec<String>> {
    let chars: Vec<_> = command.chars().collect();
    let mut i = 0;
    let mut args = Vec::new();
    while i < chars.len() {
        while i < chars.len() && chars[i].is_whitespace() {
            i += 1;
        }
        if i == chars.len() {
            break;
        }
        let mut arg = String::new();
        let mut quoted = false;
        while i < chars.len() && (quoted || !chars[i].is_whitespace()) {
            let mut slashes = 0;
            while i < chars.len() && chars[i] == '\\' {
                slashes += 1;
                i += 1;
            }
            if i < chars.len() && chars[i] == '"' {
                arg.extend(std::iter::repeat_n('\\', slashes / 2));
                if slashes % 2 == 1 {
                    arg.push('"');
                } else {
                    quoted = !quoted;
                }
                i += 1;
            } else {
                arg.extend(std::iter::repeat_n('\\', slashes));
                if i < chars.len() {
                    arg.push(chars[i]);
                    i += 1;
                }
            }
        }
        args.push(arg);
    }
    Ok(args)
}

/// Resolved filesystem path extracted from a registry value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedFileTarget {
    pub path: String,
    pub status: TargetStatus,
}

/// Resolve a filesystem target from a registry value under a local key.
/// Remote and offline hive paths never probe the host filesystem.
pub fn resolve_local_value_file_target(
    path: &CanonicalPath,
    data: &RegValueData,
) -> RegResult<Option<ResolvedFileTarget>> {
    if matches!(
        path.root,
        CanonicalRoot::Remote { .. } | CanonicalRoot::OfflineHive(_)
    ) {
        return Ok(None);
    }
    resolve_value_file_target(data, path.view, &HostEnvironment)
}

/// Resolve a filesystem path from a single registry value (`REG_SZ` / `REG_EXPAND_SZ`).
pub fn resolve_value_file_target(
    data: &RegValueData,
    view: RegView,
    env: &dyn ReferenceEnvironment,
) -> RegResult<Option<ResolvedFileTarget>> {
    let units = match data {
        RegValueData::Sz(u) | RegValueData::ExpandSz(u) => u,
        _ => return Ok(None),
    };
    let text = match String::from_utf16(units.strip_suffix(&[0]).unwrap_or(units)) {
        Ok(s) if !s.contains('\0') => s,
        _ => return Ok(None),
    };
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let Some(expanded) = expand(trimmed, env)? else {
        return Ok(None);
    };
    let expanded = expanded.trim();
    if expanded.is_empty() {
        return Ok(None);
    }

    if expanded.starts_with('"') {
        let args = command_line_args(expanded)?;
        let Some(first) = args.first() else {
            return Ok(None);
        };
        let candidate = strip_icon_index(first);
        return resolve_local_candidate(candidate, view, env);
    }

    let direct = strip_icon_index(expanded);
    let direct_resolved = resolve_local_candidate(direct, view, env)?;
    if direct_resolved
        .as_ref()
        .is_some_and(|t| t.status == TargetStatus::Exists)
    {
        return Ok(direct_resolved);
    }

    if expanded.chars().any(char::is_whitespace) {
        let mut fallback = direct_resolved;
        for candidate in executable_candidates(expanded) {
            if let Some(resolved) = resolve_local_candidate(&candidate, view, env)? {
                if resolved.status == TargetStatus::Exists {
                    return Ok(Some(resolved));
                }
                if fallback.is_none() || resolved.status == TargetStatus::Missing {
                    fallback = Some(resolved);
                }
            }
        }
        return Ok(fallback);
    }

    Ok(direct_resolved)
}

/// Classify whether a registry value under a local key points to an existing,
/// missing, or indeterminate filesystem target (file or directory).
/// Remote and offline hive paths never probe the host filesystem.
pub fn classify_local_value_target(
    path: &CanonicalPath,
    data: &RegValueData,
) -> RegResult<TargetStatus> {
    Ok(resolve_local_value_file_target(path, data)?
        .map_or(TargetStatus::Unknown, |target| target.status))
}

/// Classify whether a single registry value (`REG_SZ` / `REG_EXPAND_SZ`) points
/// to an existing, missing, or indeterminate filesystem target (file or directory).
pub fn classify_value_target(
    data: &RegValueData,
    view: RegView,
    env: &dyn ReferenceEnvironment,
) -> RegResult<TargetStatus> {
    Ok(resolve_value_file_target(data, view, env)?
        .map_or(TargetStatus::Unknown, |target| target.status))
}

fn strip_icon_index(input: &str) -> &str {
    match input.rsplit_once(',') {
        Some((left, right)) if right.trim().parse::<i32>().is_ok() => left.trim(),
        _ => input.trim(),
    }
}

fn resolve_local_candidate(
    input: &str,
    view: RegView,
    env: &dyn ReferenceEnvironment,
) -> RegResult<Option<ResolvedFileTarget>> {
    let mut path = input
        .strip_prefix(r"\??\")
        .or_else(|| input.strip_prefix(r"\\?\"))
        .unwrap_or(input)
        .to_owned();
    if path.starts_with(r"UNC\") {
        path = format!(r"\\{}", &path[4..]);
    }
    if path
        .get(..12)
        .is_some_and(|p| p.eq_ignore_ascii_case(r"\SystemRoot\"))
    {
        let Some(root) = env.variable("SystemRoot")? else {
            return Ok(None);
        };
        path = format!(r"{}\{}", root.trim_end_matches('\\'), &path[12..]);
    }
    if path.to_ascii_lowercase().contains(r"\windowsapps\") {
        return Ok(None);
    }
    let is_drive_abs = path.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        && path.as_bytes().get(1) == Some(&b':')
        && matches!(path.as_bytes().get(2), Some(b'\\' | b'/'));
    let is_unc = path.starts_with(r"\\");
    if !(is_drive_abs || is_unc) {
        return Ok(None);
    }
    let status = match probe_for_view(&path, view, false, env) {
        Ok(FileStatus::Exists) => TargetStatus::Exists,
        Ok(FileStatus::Missing) => TargetStatus::Missing,
        Ok(FileStatus::Offline | FileStatus::Inaccessible) | Err(RegError::InvalidPath(_)) => {
            TargetStatus::Unknown
        }
        Err(RegError::Io(io_err)) if traversal::is_invalid_path_io_error(&io_err) => {
            TargetStatus::Unknown
        }
        Err(err) => return Err(err),
    };
    Ok(Some(ResolvedFileTarget { path, status }))
}
