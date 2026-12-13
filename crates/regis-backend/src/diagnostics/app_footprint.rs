use std::collections::{BTreeMap, BTreeSet, HashSet};

use regis_core::{
    AppEntry, AppFilterTarget, AppFootprintCategory, AppFootprintItem, AppScanProgress, AppScope,
    CanonicalPath, CanonicalRoot, MatchConfidence, RegError, RegResult, RegValueData, RegView,
    path::escape_utf16, shield::Shield, tx::RawValue,
};

use crate::{CancellationToken, RegistryReader, diagnostics::command_line_args, util::fold};

pub(super) const UNINSTALL_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";
pub(super) const UNINSTALL_WOW64_SUBKEY: &str =
    r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall";
pub(super) const APP_PATHS_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\App Paths";
pub(super) const APP_PATHS_WOW64_SUBKEY: &str =
    r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\App Paths";

pub(super) const STARTUP_SUBKEYS: &[&str] = &[
    r"Software\Microsoft\Windows\CurrentVersion\Run",
    r"Software\Microsoft\Windows\CurrentVersion\RunOnce",
    r"Software\Microsoft\Windows\CurrentVersion\RunOnceEx",
];
pub(super) const STARTUP_WOW64_SUBKEYS: &[&str] = &[
    r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Run",
    r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\RunOnce",
    r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\RunOnceEx",
];
pub(super) const STARTUP_APPROVED_SUBKEYS: &[&str] = &[
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run",
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run32",
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\StartupFolder",
];
pub(super) const SERVICES_SUBKEY: &str = r"SYSTEM\CurrentControlSet\Services";
pub(super) const CLASSES_SUBKEY: &str = r"Software\Classes";

pub(super) const APPCOMPAT_LAYERS_SUBKEY: &str =
    r"Software\Microsoft\Windows NT\CurrentVersion\AppCompatFlags\Layers";
pub(super) const APPCOMPAT_STORE_SUBKEY: &str =
    r"Software\Microsoft\Windows NT\CurrentVersion\AppCompatFlags\Compatibility Assistant\Store";
pub(super) const MUICACHE_SUBKEY: &str =
    r"Software\Classes\Local Settings\Software\Microsoft\Windows\Shell\MuiCache";
pub(super) const FIREWALL_RULES_SUBKEY: &str =
    r"SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy\FirewallRules";

const GENERIC_LAUNCHERS: &[&str] = &[
    "cmd.exe",
    "cscript.exe",
    "explorer.exe",
    "msiexec.exe",
    "powershell.exe",
    "pwsh.exe",
    "regsvr32.exe",
    "rundll32.exe",
    "wscript.exe",
];

const PREVIEW_MAX_CHARS: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppScanRoots {
    pub machine_root: Option<CanonicalRoot>,
    pub user_root: Option<CanonicalRoot>,
}

impl AppScanRoots {
    pub fn new(machine_root: Option<CanonicalRoot>, user_root: Option<CanonicalRoot>) -> Self {
        Self {
            machine_root,
            user_root,
        }
    }

    pub fn with_user_sid(sid: impl Into<String>) -> Self {
        Self {
            machine_root: Some(CanonicalRoot::Hklm),
            user_root: Some(CanonicalRoot::Hku(sid.into())),
        }
    }

    pub fn local_default() -> RegResult<Self> {
        #[cfg(windows)]
        let user_root = Some(crate::Win32Backend::current_user_root(RegView::Bits64)?.root);
        #[cfg(not(windows))]
        let user_root = None;
        Ok(Self {
            machine_root: Some(CanonicalRoot::Hklm),
            user_root,
        })
    }

    pub(super) fn scoped_roots(&self) -> Vec<(&CanonicalRoot, AppScope)> {
        let mut roots = Vec::with_capacity(2);
        if let Some(root) = &self.machine_root {
            roots.push((root, AppScope::Machine));
        }
        if let Some(root) = &self.user_root {
            roots.push((root, AppScope::User));
        }
        roots
    }
}

pub struct AppCatalog;

impl AppCatalog {
    pub fn discover(
        backend: &dyn RegistryReader,
        cancel: &CancellationToken,
    ) -> RegResult<Vec<AppEntry>> {
        let roots = AppScanRoots::local_default()?;
        Self::discover_with_roots(backend, &roots, cancel)
    }

    pub fn discover_with_roots(
        backend: &dyn RegistryReader,
        roots: &AppScanRoots,
        cancel: &CancellationToken,
    ) -> RegResult<Vec<AppEntry>> {
        cancel.check()?;
        let mut entries: Vec<AppEntry> = Vec::new();
        let mut visited_uninstall = HashSet::new();

        for (root, scope) in roots.scoped_roots() {
            for (view, subkey, effective_view) in [
                (RegView::Bits64, UNINSTALL_SUBKEY, RegView::Bits64),
                (RegView::Bits32, UNINSTALL_SUBKEY, RegView::Bits32),
                (RegView::Bits64, UNINSTALL_WOW64_SUBKEY, RegView::Bits32),
            ] {
                cancel.check()?;
                let base = canonical_path(root, view, subkey)?;
                let Some(subkeys) = read_subkey_names(backend, &base, cancel)? else {
                    continue;
                };
                for child in subkeys {
                    cancel.check()?;
                    let key_path = base.join(&child)?;
                    if !visited_uninstall.insert(key_path.clone()) {
                        continue;
                    }
                    let Some(values) = read_values_if_accessible(backend, &key_path, cancel)?
                    else {
                        continue;
                    };
                    if let Some(entry) =
                        parse_uninstall_entry(&key_path, &values, effective_view, scope)?
                    {
                        entries.push(entry);
                    }
                }
            }
        }

        let mut visited_app_paths = HashSet::new();
        for (root, scope) in roots.scoped_roots() {
            for (view, subkey, effective_view) in [
                (RegView::Bits64, APP_PATHS_SUBKEY, RegView::Bits64),
                (RegView::Bits32, APP_PATHS_SUBKEY, RegView::Bits32),
                (RegView::Bits64, APP_PATHS_WOW64_SUBKEY, RegView::Bits32),
            ] {
                cancel.check()?;
                let base = canonical_path(root, view, subkey)?;
                let Some(subkeys) = read_subkey_names(backend, &base, cancel)? else {
                    continue;
                };
                for child in subkeys {
                    cancel.check()?;
                    let key_path = base.join(&child)?;
                    if !visited_app_paths.insert(key_path.clone()) {
                        continue;
                    }
                    let Some(values) = read_values_if_accessible(backend, &key_path, cancel)?
                    else {
                        continue;
                    };
                    merge_app_path_entry(&mut entries, &child, &values, effective_view, scope)?;
                }
            }
        }

        for entry in &mut entries {
            normalize_exe_names(&mut entry.exe_names);
            entry.id = build_app_id(entry);
        }

        entries.sort_by(|a, b| {
            a.display_name
                .to_lowercase()
                .cmp(&b.display_name.to_lowercase())
                .then_with(|| a.display_name.cmp(&b.display_name))
                .then_with(|| a.scope.cmp(&b.scope))
                .then_with(|| a.reg_view.cmp(&b.reg_view))
                .then_with(|| a.id.cmp(&b.id))
        });

        Ok(entries)
    }
}

pub struct AppFootprintCollector;

impl AppFootprintCollector {
    pub fn collect(
        backend: &dyn RegistryReader,
        target: &AppFilterTarget,
        cancel: &CancellationToken,
        progress_cb: impl Fn(AppScanProgress) + Sync,
    ) -> RegResult<Vec<AppFootprintItem>> {
        let roots = AppScanRoots::local_default()?;
        let shield = Shield::new();
        Self::collect_with_roots(backend, &roots, &shield, target, cancel, progress_cb)
    }

    pub fn collect_with_roots(
        backend: &dyn RegistryReader,
        roots: &AppScanRoots,
        shield: &Shield,
        target: &AppFilterTarget,
        cancel: &CancellationToken,
        progress_cb: impl Fn(AppScanProgress) + Sync,
    ) -> RegResult<Vec<AppFootprintItem>> {
        cancel.check()?;
        let matcher = TargetMatcher::from_target(target)?;
        let mut state = CollectorState::new(shield, &progress_cb);

        collect_software_config(backend, roots, &matcher, cancel, &mut state)?;
        collect_uninstall_and_app_paths(backend, roots, &matcher, cancel, &mut state)?;
        collect_startup_and_services(backend, roots, &matcher, cancel, &mut state)?;
        collect_associations_and_shell(backend, roots, &matcher, cancel, &mut state)?;
        collect_system_traces(backend, roots, &matcher, cancel, &mut state)?;

        let mut items: Vec<AppFootprintItem> = state.items.into_values().collect();
        items.sort_by(|a, b| {
            a.category
                .cmp(&b.category)
                .then_with(|| a.confidence.cmp(&b.confidence))
                .then_with(|| a.risk_tier.cmp(&b.risk_tier))
                .then_with(|| a.path.cmp(&b.path))
                .then_with(|| a.value_name.cmp(&b.value_name))
        });
        Ok(items)
    }
}

struct CollectorState<'a, F: Fn(AppScanProgress) + Sync> {
    shield: &'a Shield,
    progress_cb: &'a F,
    scanned_keys: u64,
    items: BTreeMap<(CanonicalPath, Option<String>), AppFootprintItem>,
}

impl<'a, F: Fn(AppScanProgress) + Sync> CollectorState<'a, F> {
    fn new(shield: &'a Shield, progress_cb: &'a F) -> Self {
        Self {
            shield,
            progress_cb,
            scanned_keys: 0,
            items: BTreeMap::new(),
        }
    }

    fn record_scan(&mut self, category: AppFootprintCategory, path: &CanonicalPath) {
        self.scanned_keys += 1;
        (self.progress_cb)(AppScanProgress {
            category,
            scanned_keys: self.scanned_keys,
            matched_items: self.items.len() as u64,
            current_path: Some(path.clone()),
        });
    }

    fn emit(
        &mut self,
        path: CanonicalPath,
        value_name: Option<String>,
        value_preview: Option<String>,
        category: AppFootprintCategory,
        confidence: MatchConfidence,
        match_reason: impl Into<String>,
    ) {
        let key = (path.clone(), value_name.clone());
        let risk_tier = self.shield.assess(&path).tier;
        let candidate = AppFootprintItem {
            path,
            value_name,
            value_preview,
            category,
            confidence,
            risk_tier,
            match_reason: match_reason.into(),
        };
        match self.items.get_mut(&key) {
            Some(existing) => {
                if candidate.confidence < existing.confidence {
                    *existing = candidate;
                }
            }
            None => {
                self.items.insert(key, candidate);
            }
        }
    }
}

struct TargetMatcher {
    display_name_lower: Option<String>,
    publisher_lower: Option<String>,
    install_location_norm: Option<String>,
    uninstall_key: Option<CanonicalPath>,
    exe_names_lower: Vec<String>,
    exe_stems_lower: Vec<String>,
    keyword_lower: Option<String>,
}

impl TargetMatcher {
    fn from_target(target: &AppFilterTarget) -> RegResult<Self> {
        match target {
            AppFilterTarget::Installed(entry) => {
                let display_name = entry.display_name.trim();
                if display_name.is_empty() {
                    return Err(RegError::InvalidPath(
                        "installed app display_name cannot be empty".into(),
                    ));
                }
                let exe_names_lower: Vec<String> = entry
                    .exe_names
                    .iter()
                    .map(|n| n.trim().to_ascii_lowercase())
                    .filter(|n| !n.is_empty() && !is_generic_launcher(n))
                    .collect();
                let exe_stems_lower: Vec<String> = exe_names_lower
                    .iter()
                    .filter_map(|exe| exe.strip_suffix(".exe"))
                    .filter(|stem| stem.len() >= 3)
                    .map(str::to_owned)
                    .collect();
                Ok(Self {
                    display_name_lower: Some(display_name.to_ascii_lowercase()),
                    publisher_lower: entry
                        .publisher
                        .as_deref()
                        .map(str::trim)
                        .filter(|p| !p.is_empty())
                        .map(str::to_ascii_lowercase),
                    install_location_norm: entry
                        .install_location
                        .as_deref()
                        .and_then(normalize_windows_dir),
                    uninstall_key: entry.uninstall_key.clone(),
                    exe_names_lower,
                    exe_stems_lower,
                    keyword_lower: None,
                })
            }
            AppFilterTarget::Keyword(raw) => {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    return Err(RegError::InvalidPath(
                        "app filter keyword cannot be empty".into(),
                    ));
                }
                let lower = trimmed.to_ascii_lowercase();
                let mut exe_names_lower = Vec::new();
                let mut exe_stems_lower = Vec::new();
                if lower.ends_with(".exe") {
                    if let Some(stem) = lower.strip_suffix(".exe")
                        && stem.len() >= 3
                    {
                        exe_stems_lower.push(stem.to_owned());
                    }
                    exe_names_lower.push(lower.clone());
                }
                Ok(Self {
                    display_name_lower: None,
                    publisher_lower: None,
                    install_location_norm: None,
                    uninstall_key: None,
                    exe_names_lower,
                    exe_stems_lower,
                    keyword_lower: Some(lower),
                })
            }
        }
    }

    fn matches_install_location(&self, text: &str) -> bool {
        let Some(install_dir) = self.install_location_norm.as_deref() else {
            return false;
        };
        text_references_dir(text, install_dir)
    }

    fn matches_exact_exe(&self, name: &str) -> bool {
        let lower = name.trim().to_ascii_lowercase();
        self.exe_names_lower.iter().any(|exe| exe == &lower)
    }

    fn matches_exact_publisher_app(&self, vendor: &str, app: &str) -> bool {
        let Some(publisher) = self.publisher_lower.as_deref() else {
            return false;
        };
        let Some(display) = self.display_name_lower.as_deref() else {
            return false;
        };
        vendor.trim().eq_ignore_ascii_case(publisher) && app.trim().eq_ignore_ascii_case(display)
    }

    fn matches_publisher(&self, vendor: &str) -> bool {
        self.publisher_lower
            .as_deref()
            .is_some_and(|publisher| vendor.trim().eq_ignore_ascii_case(publisher))
    }

    fn matches_heuristic_text(&self, text: &str) -> bool {
        let lower = text.to_ascii_lowercase();
        if let Some(keyword) = self.keyword_lower.as_deref()
            && lower.contains(keyword)
        {
            return true;
        }
        if let Some(display) = self.display_name_lower.as_deref()
            && lower.contains(display)
        {
            return true;
        }
        if self.exe_names_lower.iter().any(|exe| lower.contains(exe)) {
            return true;
        }
        if self
            .exe_stems_lower
            .iter()
            .any(|stem| contains_token_boundary(&lower, stem))
        {
            return true;
        }
        false
    }
}

fn collect_software_config<F: Fn(AppScanProgress) + Sync>(
    backend: &dyn RegistryReader,
    roots: &AppScanRoots,
    matcher: &TargetMatcher,
    cancel: &CancellationToken,
    state: &mut CollectorState<'_, F>,
) -> RegResult<()> {
    let mut visited = HashSet::new();
    for (root, _) in roots.scoped_roots() {
        for (view, subkey) in [
            (RegView::Bits64, "Software"),
            (RegView::Bits64, r"Software\WOW6432Node"),
        ] {
            cancel.check()?;
            let base = canonical_path(root, view, subkey)?;
            let Some(vendors) = read_subkey_names(backend, &base, cancel)? else {
                continue;
            };
            for vendor_units in vendors {
                cancel.check()?;
                let vendor_name = escape_utf16(&vendor_units);
                if vendor_name.eq_ignore_ascii_case("Classes")
                    || vendor_name.eq_ignore_ascii_case("WOW6432Node")
                {
                    continue;
                }
                let vendor_path = base.join(&vendor_units)?;
                if !visited.insert(vendor_path.clone()) {
                    continue;
                }
                let Some(vendor_values) = read_values_if_accessible(backend, &vendor_path, cancel)?
                else {
                    continue;
                };
                state.record_scan(AppFootprintCategory::SoftwareConfig, &vendor_path);

                let mut vendor_exact = false;
                for value in &vendor_values {
                    cancel.check()?;
                    if value_matches_install_location(value, matcher) {
                        vendor_exact = true;
                        state.emit(
                            vendor_path.clone(),
                            Some(escape_utf16(&value.name)),
                            Some(value_preview(&value.data)),
                            AppFootprintCategory::SoftwareConfig,
                            MatchConfidence::Exact,
                            "software config value path under install_location",
                        );
                    }
                }
                if !vendor_exact && matcher.matches_heuristic_text(&vendor_name) {
                    state.emit(
                        vendor_path.clone(),
                        None,
                        None,
                        AppFootprintCategory::SoftwareConfig,
                        MatchConfidence::Heuristic,
                        "heuristic software config key match",
                    );
                }

                let is_microsoft = vendor_name.eq_ignore_ascii_case("Microsoft");
                let should_inspect_children = matcher.matches_publisher(&vendor_name)
                    || matcher.keyword_lower.is_some()
                    || matcher.install_location_norm.is_some()
                    || !is_microsoft;

                if !should_inspect_children {
                    continue;
                }

                let Some(children) = read_subkey_names(backend, &vendor_path, cancel)? else {
                    continue;
                };
                for child_units in children {
                    cancel.check()?;
                    let child_name = escape_utf16(&child_units);
                    if is_microsoft && child_name.eq_ignore_ascii_case("Windows") {
                        continue;
                    }
                    let child_path = vendor_path.join(&child_units)?;
                    if !visited.insert(child_path.clone()) {
                        continue;
                    }
                    let Some(child_values) =
                        read_values_if_accessible(backend, &child_path, cancel)?
                    else {
                        continue;
                    };
                    state.record_scan(AppFootprintCategory::SoftwareConfig, &child_path);

                    if matcher.matches_exact_publisher_app(&vendor_name, &child_name) {
                        state.emit(
                            child_path.clone(),
                            None,
                            None,
                            AppFootprintCategory::SoftwareConfig,
                            MatchConfidence::Exact,
                            "exact <Publisher>\\<App> software config key",
                        );
                        continue;
                    }

                    let mut child_exact = false;
                    for value in &child_values {
                        cancel.check()?;
                        if value_matches_install_location(value, matcher) {
                            child_exact = true;
                            state.emit(
                                child_path.clone(),
                                Some(escape_utf16(&value.name)),
                                Some(value_preview(&value.data)),
                                AppFootprintCategory::SoftwareConfig,
                                MatchConfidence::Exact,
                                "software config value path under install_location",
                            );
                        }
                    }

                    if !child_exact && matcher.matches_heuristic_text(&child_name) {
                        state.emit(
                            child_path.clone(),
                            None,
                            None,
                            AppFootprintCategory::SoftwareConfig,
                            MatchConfidence::Heuristic,
                            "heuristic software config subkey match",
                        );
                    }
                }
            }
        }
    }
    Ok(())
}

fn collect_uninstall_and_app_paths<F: Fn(AppScanProgress) + Sync>(
    backend: &dyn RegistryReader,
    roots: &AppScanRoots,
    matcher: &TargetMatcher,
    cancel: &CancellationToken,
    state: &mut CollectorState<'_, F>,
) -> RegResult<()> {
    let mut visited = HashSet::new();

    for (root, _) in roots.scoped_roots() {
        for (view, subkey) in [
            (RegView::Bits64, UNINSTALL_SUBKEY),
            (RegView::Bits32, UNINSTALL_SUBKEY),
            (RegView::Bits64, UNINSTALL_WOW64_SUBKEY),
        ] {
            cancel.check()?;
            let base = canonical_path(root, view, subkey)?;
            let Some(children) = read_subkey_names(backend, &base, cancel)? else {
                continue;
            };
            for child_units in children {
                cancel.check()?;
                let key_path = base.join(&child_units)?;
                if !visited.insert(key_path.clone()) {
                    continue;
                }
                let Some(values) = read_values_if_accessible(backend, &key_path, cancel)? else {
                    continue;
                };
                state.record_scan(AppFootprintCategory::UninstallAndAppPaths, &key_path);

                if matcher.uninstall_key.as_ref() == Some(&key_path) {
                    state.emit(
                        key_path,
                        None,
                        None,
                        AppFootprintCategory::UninstallAndAppPaths,
                        MatchConfidence::Exact,
                        "exact uninstall key",
                    );
                    continue;
                }

                let mut matched_exact = false;
                for value in &values {
                    cancel.check()?;
                    if value_matches_install_location(value, matcher) {
                        matched_exact = true;
                        state.emit(
                            key_path.clone(),
                            Some(escape_utf16(&value.name)),
                            Some(value_preview(&value.data)),
                            AppFootprintCategory::UninstallAndAppPaths,
                            MatchConfidence::Exact,
                            "uninstall value path under install_location",
                        );
                    }
                }
                if matched_exact {
                    continue;
                }

                let display_name = find_string_value(&values, "DisplayName");
                let publisher = find_string_value(&values, "Publisher");
                if let (Some(dn), Some(target_dn)) = (
                    display_name.as_deref(),
                    matcher.display_name_lower.as_deref(),
                ) && dn.trim().eq_ignore_ascii_case(target_dn)
                    && publishers_compatible(
                        publisher.as_deref(),
                        matcher.publisher_lower.as_deref(),
                    )
                {
                    state.emit(
                        key_path,
                        Some("DisplayName".into()),
                        Some(dn.to_owned()),
                        AppFootprintCategory::UninstallAndAppPaths,
                        MatchConfidence::Exact,
                        "exact uninstall display name match",
                    );
                    continue;
                }

                let leaf_name = escape_utf16(&child_units);
                if matcher.matches_heuristic_text(&leaf_name)
                    || display_name
                        .as_deref()
                        .is_some_and(|dn| matcher.matches_heuristic_text(dn))
                    || find_string_value(&values, "UninstallString")
                        .as_deref()
                        .is_some_and(|u| matcher.matches_heuristic_text(u))
                {
                    state.emit(
                        key_path,
                        display_name.as_ref().map(|_| "DisplayName".into()),
                        display_name,
                        AppFootprintCategory::UninstallAndAppPaths,
                        MatchConfidence::Heuristic,
                        "heuristic uninstall key match",
                    );
                }
            }
        }

        for (view, subkey) in [
            (RegView::Bits64, APP_PATHS_SUBKEY),
            (RegView::Bits32, APP_PATHS_SUBKEY),
            (RegView::Bits64, APP_PATHS_WOW64_SUBKEY),
        ] {
            cancel.check()?;
            let base = canonical_path(root, view, subkey)?;
            let Some(children) = read_subkey_names(backend, &base, cancel)? else {
                continue;
            };
            for child_units in children {
                cancel.check()?;
                let key_path = base.join(&child_units)?;
                if !visited.insert(key_path.clone()) {
                    continue;
                }
                let Some(values) = read_values_if_accessible(backend, &key_path, cancel)? else {
                    continue;
                };
                state.record_scan(AppFootprintCategory::UninstallAndAppPaths, &key_path);

                let exe_name = escape_utf16(&child_units);
                let mut matched_exact = false;
                for value in &values {
                    cancel.check()?;
                    if value_matches_install_location(value, matcher) {
                        matched_exact = true;
                        state.emit(
                            key_path.clone(),
                            Some(escape_utf16(&value.name)),
                            Some(value_preview(&value.data)),
                            AppFootprintCategory::UninstallAndAppPaths,
                            MatchConfidence::Exact,
                            "App Paths target under install_location",
                        );
                    }
                }
                if matched_exact {
                    continue;
                }

                if matcher.keyword_lower.is_none() && matcher.matches_exact_exe(&exe_name) {
                    let preview = find_string_value(&values, "");
                    state.emit(
                        key_path,
                        preview.as_ref().map(|_| String::new()),
                        preview,
                        AppFootprintCategory::UninstallAndAppPaths,
                        MatchConfidence::Exact,
                        "exact App Paths executable match",
                    );
                    continue;
                }

                if matcher.matches_heuristic_text(&exe_name)
                    || values.iter().any(|v| value_matches_heuristic(v, matcher))
                {
                    let preview = find_string_value(&values, "");
                    state.emit(
                        key_path,
                        preview.as_ref().map(|_| String::new()),
                        preview,
                        AppFootprintCategory::UninstallAndAppPaths,
                        MatchConfidence::Heuristic,
                        "heuristic App Paths match",
                    );
                }
            }
        }
    }
    Ok(())
}

fn collect_startup_and_services<F: Fn(AppScanProgress) + Sync>(
    backend: &dyn RegistryReader,
    roots: &AppScanRoots,
    matcher: &TargetMatcher,
    cancel: &CancellationToken,
    state: &mut CollectorState<'_, F>,
) -> RegResult<()> {
    let mut visited = HashSet::new();

    for (root, _) in roots.scoped_roots() {
        for subkey in STARTUP_SUBKEYS {
            for view in [RegView::Bits64, RegView::Bits32] {
                cancel.check()?;
                let path = canonical_path(root, view, subkey)?;
                if !visited.insert(path.clone()) {
                    continue;
                }
                scan_startup_key(backend, &path, matcher, cancel, state)?;
            }
        }
        for subkey in STARTUP_WOW64_SUBKEYS {
            cancel.check()?;
            let path = canonical_path(root, RegView::Bits64, subkey)?;
            if !visited.insert(path.clone()) {
                continue;
            }
            scan_startup_key(backend, &path, matcher, cancel, state)?;
        }
        for subkey in STARTUP_APPROVED_SUBKEYS {
            cancel.check()?;
            let path = canonical_path(root, RegView::Bits64, subkey)?;
            if !visited.insert(path.clone()) {
                continue;
            }
            scan_startup_key(backend, &path, matcher, cancel, state)?;
        }
    }

    if let Some(machine_root) = &roots.machine_root {
        let services_root = canonical_path(machine_root, RegView::Bits64, SERVICES_SUBKEY)?;
        if let Some(services) = read_subkey_names(backend, &services_root, cancel)? {
            for service_units in services {
                cancel.check()?;
                let service_path = services_root.join(&service_units)?;
                let Some(values) = read_values_if_accessible(backend, &service_path, cancel)?
                else {
                    continue;
                };
                state.record_scan(AppFootprintCategory::StartupAndServices, &service_path);

                let service_name = escape_utf16(&service_units);
                let mut matched_exact = false;
                for value in &values {
                    cancel.check()?;
                    if value_matches_install_location(value, matcher) {
                        matched_exact = true;
                        state.emit(
                            service_path.clone(),
                            Some(escape_utf16(&value.name)),
                            Some(value_preview(&value.data)),
                            AppFootprintCategory::StartupAndServices,
                            MatchConfidence::Exact,
                            "service image path under install_location",
                        );
                    }
                }

                let params_path = service_path.join(&utf16("Parameters"))?;
                if let Some(param_values) =
                    read_values_if_accessible(backend, &params_path, cancel)?
                {
                    state.record_scan(AppFootprintCategory::StartupAndServices, &params_path);
                    for value in &param_values {
                        cancel.check()?;
                        if value_matches_install_location(value, matcher) {
                            matched_exact = true;
                            state.emit(
                                params_path.clone(),
                                Some(escape_utf16(&value.name)),
                                Some(value_preview(&value.data)),
                                AppFootprintCategory::StartupAndServices,
                                MatchConfidence::Exact,
                                "service parameter path under install_location",
                            );
                        }
                    }
                }

                if matched_exact {
                    continue;
                }

                let display_name = find_string_value(&values, "DisplayName");
                let image_path = find_string_value(&values, "ImagePath");
                if matcher.matches_heuristic_text(&service_name)
                    || display_name
                        .as_deref()
                        .is_some_and(|d| matcher.matches_heuristic_text(d))
                    || image_path
                        .as_deref()
                        .is_some_and(|p| matcher.matches_heuristic_text(p))
                {
                    let (vname, preview) = match image_path {
                        Some(img) => (Some("ImagePath".into()), Some(img)),
                        None => (
                            display_name.as_ref().map(|_| "DisplayName".into()),
                            display_name,
                        ),
                    };
                    state.emit(
                        service_path,
                        vname,
                        preview,
                        AppFootprintCategory::StartupAndServices,
                        MatchConfidence::Heuristic,
                        "heuristic service match",
                    );
                }
            }
        }
    }

    Ok(())
}

fn scan_startup_key<F: Fn(AppScanProgress) + Sync>(
    backend: &dyn RegistryReader,
    path: &CanonicalPath,
    matcher: &TargetMatcher,
    cancel: &CancellationToken,
    state: &mut CollectorState<'_, F>,
) -> RegResult<()> {
    let Some(values) = read_values_if_accessible(backend, path, cancel)? else {
        return Ok(());
    };
    state.record_scan(AppFootprintCategory::StartupAndServices, path);
    for value in &values {
        cancel.check()?;
        let name_str = escape_utf16(&value.name);
        if value_matches_install_location(value, matcher) {
            state.emit(
                path.clone(),
                Some(name_str),
                Some(value_preview(&value.data)),
                AppFootprintCategory::StartupAndServices,
                MatchConfidence::Exact,
                "startup command under install_location",
            );
        } else if matcher.matches_heuristic_text(&name_str)
            || value_matches_heuristic(value, matcher)
        {
            state.emit(
                path.clone(),
                Some(name_str),
                Some(value_preview(&value.data)),
                AppFootprintCategory::StartupAndServices,
                MatchConfidence::Heuristic,
                "heuristic startup entry match",
            );
        }
    }
    Ok(())
}

pub(super) const MAX_CLASSES_DEPTH: usize = 5;

pub(super) fn is_skipped_classes_top_key(name: &str) -> bool {
    name.eq_ignore_ascii_case("CLSID")
        || name.eq_ignore_ascii_case("Interface")
        || name.eq_ignore_ascii_case("TypeLib")
        || name.eq_ignore_ascii_case("WOW6432Node")
        || name.eq_ignore_ascii_case("Installer")
        || name.eq_ignore_ascii_case("PackagedCom")
        || name.eq_ignore_ascii_case("ActivatableClasses")
        || name.eq_ignore_ascii_case("AppID")
        || name.eq_ignore_ascii_case("DirectShow")
        || name.eq_ignore_ascii_case("Media Type")
        || name.eq_ignore_ascii_case("MediaFoundation")
        || name.eq_ignore_ascii_case("MIME")
        || name.eq_ignore_ascii_case("Component Categories")
        || name.eq_ignore_ascii_case("Record")
        || name.eq_ignore_ascii_case("Extensions")
        || name.eq_ignore_ascii_case("Local Settings")
        || name.eq_ignore_ascii_case("VirtualStore")
        || name.eq_ignore_ascii_case("Component Based Servicing")
}

fn collect_associations_and_shell<F: Fn(AppScanProgress) + Sync>(
    backend: &dyn RegistryReader,
    roots: &AppScanRoots,
    matcher: &TargetMatcher,
    cancel: &CancellationToken,
    state: &mut CollectorState<'_, F>,
) -> RegResult<()> {
    let mut visited = HashSet::new();
    let mui_suffix = fold(&utf16(
        r"Local Settings\Software\Microsoft\Windows\Shell\MuiCache",
    ));

    for (root, _) in roots.scoped_roots() {
        cancel.check()?;
        let classes_root = canonical_path(root, RegView::Bits64, CLASSES_SUBKEY)?;
        let Some(top_children) = read_subkey_names(backend, &classes_root, cancel)? else {
            continue;
        };

        let mut stack: Vec<(CanonicalPath, usize)> = Vec::with_capacity(top_children.len());
        for child in top_children {
            let top_name = escape_utf16(&child);
            if is_skipped_classes_top_key(&top_name) {
                continue;
            }
            stack.push((classes_root.join(&child)?, 1));
        }

        while let Some((path, depth)) = stack.pop() {
            cancel.check()?;
            if !visited.insert(path.clone()) {
                continue;
            }
            if fold(&path.subkey).ends_with(&mui_suffix) {
                continue;
            }
            let Some(values) = read_values_if_accessible(backend, &path, cancel)? else {
                continue;
            };
            state.record_scan(AppFootprintCategory::AssociationsAndShell, &path);

            let rel_components: Vec<String> = path
                .components()
                .skip(2) // skip Software, Classes
                .map(escape_utf16)
                .collect();

            if matcher.keyword_lower.is_none()
                && rel_components.len() == 2
                && rel_components[0].eq_ignore_ascii_case("Applications")
                && matcher.matches_exact_exe(&rel_components[1])
            {
                state.emit(
                    path.clone(),
                    None,
                    None,
                    AppFootprintCategory::AssociationsAndShell,
                    MatchConfidence::Exact,
                    "exact Applications shell registration",
                );
            }

            let is_exec_key = rel_components.last().is_some_and(|leaf| {
                leaf.eq_ignore_ascii_case("command")
                    || leaf.eq_ignore_ascii_case("DefaultIcon")
                    || leaf.eq_ignore_ascii_case("LocalServer32")
                    || leaf.eq_ignore_ascii_case("InprocServer32")
            });

            for value in &values {
                cancel.check()?;
                if value_matches_install_location(value, matcher) {
                    state.emit(
                        path.clone(),
                        Some(escape_utf16(&value.name)),
                        Some(value_preview(&value.data)),
                        AppFootprintCategory::AssociationsAndShell,
                        MatchConfidence::Exact,
                        "shell/association path under install_location",
                    );
                } else if (is_exec_key || value_looks_like_executable_ref(value))
                    && value_matches_heuristic(value, matcher)
                {
                    state.emit(
                        path.clone(),
                        Some(escape_utf16(&value.name)),
                        Some(value_preview(&value.data)),
                        AppFootprintCategory::AssociationsAndShell,
                        MatchConfidence::Heuristic,
                        "heuristic shell/association executable reference",
                    );
                }
            }

            if depth < MAX_CLASSES_DEPTH
                && let Some(children) = read_subkey_names(backend, &path, cancel)?
            {
                for child in children {
                    stack.push((path.join(&child)?, depth + 1));
                }
            }
        }
    }
    Ok(())
}

fn collect_system_traces<F: Fn(AppScanProgress) + Sync>(
    backend: &dyn RegistryReader,
    roots: &AppScanRoots,
    matcher: &TargetMatcher,
    cancel: &CancellationToken,
    state: &mut CollectorState<'_, F>,
) -> RegResult<()> {
    let mut trace_paths = Vec::new();
    if let Some(user_root) = &roots.user_root {
        trace_paths.push(canonical_path(
            user_root,
            RegView::Bits64,
            APPCOMPAT_LAYERS_SUBKEY,
        )?);
        trace_paths.push(canonical_path(
            user_root,
            RegView::Bits64,
            APPCOMPAT_STORE_SUBKEY,
        )?);
        trace_paths.push(canonical_path(user_root, RegView::Bits64, MUICACHE_SUBKEY)?);
    }
    if let Some(machine_root) = &roots.machine_root {
        trace_paths.push(canonical_path(
            machine_root,
            RegView::Bits64,
            APPCOMPAT_LAYERS_SUBKEY,
        )?);
        trace_paths.push(canonical_path(
            machine_root,
            RegView::Bits64,
            FIREWALL_RULES_SUBKEY,
        )?);
    }

    for path in trace_paths {
        cancel.check()?;
        let Some(values) = read_values_if_accessible(backend, &path, cancel)? else {
            continue;
        };
        state.record_scan(AppFootprintCategory::SystemTraces, &path);

        for value in &values {
            cancel.check()?;
            let name_str = escape_utf16(&value.name);
            let name_exact = matcher.matches_install_location(&name_str);
            let data_exact = value_matches_install_location(value, matcher);
            if name_exact || data_exact {
                state.emit(
                    path.clone(),
                    Some(name_str),
                    Some(value_preview(&value.data)),
                    AppFootprintCategory::SystemTraces,
                    MatchConfidence::Exact,
                    "system trace path under install_location",
                );
            } else if matcher.matches_heuristic_text(&name_str)
                || value_matches_heuristic(value, matcher)
            {
                state.emit(
                    path.clone(),
                    Some(name_str),
                    Some(value_preview(&value.data)),
                    AppFootprintCategory::SystemTraces,
                    MatchConfidence::Heuristic,
                    "heuristic system trace match",
                );
            }
        }
    }
    Ok(())
}

fn parse_uninstall_entry(
    key_path: &CanonicalPath,
    values: &[RawValue],
    reg_view: RegView,
    scope: AppScope,
) -> RegResult<Option<AppEntry>> {
    if find_dword_value(values, "SystemComponent") == Some(1) {
        return Ok(None);
    }
    let Some(display_name) = find_string_value(values, "DisplayName")
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
    else {
        return Ok(None);
    };

    let publisher = find_string_value(values, "Publisher")
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let version = find_string_value(values, "DisplayVersion")
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let install_location = find_string_value(values, "InstallLocation")
        .map(|s| s.trim().trim_matches('"').to_owned())
        .filter(|s| !s.is_empty());
    let display_icon = find_string_value(values, "DisplayIcon")
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());

    let mut exe_names = Vec::new();
    if let Some(icon) = display_icon.as_deref()
        && let Some(exe) = extract_exe_from_icon(icon)
    {
        exe_names.push(exe);
    }
    for field in ["UninstallString", "QuietUninstallString"] {
        if let Some(cmd) = find_string_value(values, field)
            && let Some(exe) = extract_exe_from_command(&cmd)?
        {
            exe_names.push(exe);
        }
    }
    normalize_exe_names(&mut exe_names);

    Ok(Some(AppEntry {
        id: String::new(),
        display_name,
        publisher,
        version,
        install_location,
        display_icon,
        uninstall_key: Some(key_path.clone()),
        reg_view,
        scope,
        exe_names,
        footprint_count: 0,
    }))
}

fn is_windows_system_app_path(path: &str) -> bool {
    let Some(norm) = normalize_windows_dir(path) else {
        return false;
    };
    let matches_sub = |root: &str| -> bool {
        for sub in ["system32", "syswow64", "winsxs", "microsoft.net"] {
            let prefix = format!(r"{root}\{sub}");
            if norm == prefix || norm.starts_with(&format!(r"{prefix}\")) {
                return true;
            }
        }
        false
    };
    if matches_sub("%systemroot%") || matches_sub("%windir%") {
        return true;
    }
    if let Ok(sysroot) = std::env::var("SystemRoot")
        && let Some(sys_norm) = normalize_windows_dir(&sysroot)
        && matches_sub(&sys_norm)
    {
        return true;
    }
    let bytes = norm.as_bytes();
    if bytes.len() >= 11
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && norm[2..].starts_with(r"\windows\")
    {
        let drive_win = &norm[..10];
        if matches_sub(drive_win) {
            return true;
        }
    }
    false
}

fn app_path_matches_entry(
    entry: &AppEntry,
    exe_lower: &str,
    default_exe_path: Option<&str>,
    path_dir: Option<&str>,
) -> bool {
    if entry
        .exe_names
        .iter()
        .any(|name| name.eq_ignore_ascii_case(exe_lower))
    {
        return true;
    }
    let norm_path_dir = path_dir.and_then(normalize_windows_dir);
    if let Some(loc) = entry.install_location.as_deref()
        && let Some(norm_loc) = normalize_windows_dir(loc)
        && (default_exe_path.is_some_and(|p| text_references_dir(p, &norm_loc))
            || path_dir.is_some_and(|d| text_references_dir(d, &norm_loc))
            || norm_path_dir
                .as_deref()
                .is_some_and(|d| text_references_dir(&norm_loc, d)))
    {
        return true;
    }
    if let Some(icon) = entry.display_icon.as_deref() {
        if extract_exe_from_icon(icon)
            .is_some_and(|icon_exe| icon_exe.eq_ignore_ascii_case(exe_lower))
        {
            return true;
        }
        if let Some(icon_dir) = windows_parent_dir(icon.trim().trim_matches('"'))
            && let Some(norm_icon_dir) = normalize_windows_dir(icon_dir)
            && (default_exe_path.is_some_and(|p| text_references_dir(p, &norm_icon_dir))
                || path_dir.is_some_and(|d| text_references_dir(d, &norm_icon_dir)))
        {
            return true;
        }
    }
    let exe_stem = exe_lower.strip_suffix(".exe").unwrap_or(exe_lower);
    if exe_stem.len() >= 4 {
        let display_lower = entry.display_name.to_ascii_lowercase();
        if contains_token_boundary(&display_lower, exe_stem) {
            if entry.install_location.is_none() {
                return true;
            }
            let path_haystack = default_exe_path
                .or(path_dir)
                .map(str::to_ascii_lowercase)
                .unwrap_or_default();
            if entry
                .publisher
                .as_deref()
                .map(str::trim)
                .filter(|p| p.len() >= 3)
                .is_some_and(|p| path_haystack.contains(&p.to_ascii_lowercase()))
                || display_lower
                    .split(|c: char| !c.is_ascii_alphanumeric())
                    .filter(|tok| tok.len() >= 4)
                    .any(|tok| path_haystack.contains(tok))
            {
                return true;
            }
        }
    }
    false
}

fn merge_app_path_entry(
    entries: &mut Vec<AppEntry>,
    child_units: &[u16],
    values: &[RawValue],
    reg_view: RegView,
    scope: AppScope,
) -> RegResult<()> {
    let exe_raw = escape_utf16(child_units);
    let exe_lower = exe_raw.trim().to_ascii_lowercase();
    if exe_lower.is_empty() || is_generic_launcher(&exe_lower) || exe_lower.ends_with(".dll") {
        return Ok(());
    }
    let default_exe_path = find_string_value(values, "")
        .map(|s| s.trim().trim_matches('"').to_owned())
        .filter(|s| !s.is_empty());
    let path_dir = find_string_value(values, "Path")
        .map(|s| s.trim().trim_matches('"').to_owned())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            default_exe_path
                .as_deref()
                .and_then(windows_parent_dir)
                .map(str::to_owned)
        });

    if default_exe_path
        .as_deref()
        .is_some_and(is_windows_system_app_path)
        || path_dir.as_deref().is_some_and(is_windows_system_app_path)
    {
        return Ok(());
    }

    let matched_idx = entries
        .iter()
        .position(|entry| {
            entry.scope == scope
                && entry.reg_view == reg_view
                && app_path_matches_entry(
                    entry,
                    &exe_lower,
                    default_exe_path.as_deref(),
                    path_dir.as_deref(),
                )
        })
        .or_else(|| {
            entries.iter().position(|entry| {
                entry.scope == scope
                    && app_path_matches_entry(
                        entry,
                        &exe_lower,
                        default_exe_path.as_deref(),
                        path_dir.as_deref(),
                    )
            })
        });
    if let Some(idx) = matched_idx {
        let existing = &mut entries[idx];
        existing.exe_names.push(exe_lower);
        if existing.install_location.is_none() {
            existing.install_location = path_dir;
        }
        if existing.display_icon.is_none() {
            existing.display_icon = default_exe_path;
        }
        return Ok(());
    }

    let display_name = exe_raw
        .trim()
        .strip_suffix(".exe")
        .or_else(|| exe_raw.trim().strip_suffix(".EXE"))
        .unwrap_or(exe_raw.trim())
        .to_owned();
    if display_name.is_empty() {
        return Ok(());
    }

    entries.push(AppEntry {
        id: String::new(),
        display_name,
        publisher: None,
        version: None,
        install_location: path_dir,
        display_icon: default_exe_path,
        uninstall_key: None,
        reg_view,
        scope,
        exe_names: vec![exe_lower],
        footprint_count: 0,
    });
    Ok(())
}

pub(super) fn publishers_compatible(a: Option<&str>, b: Option<&str>) -> bool {
    match (a.map(str::trim), b.map(str::trim)) {
        (Some(left), Some(right)) if !left.is_empty() && !right.is_empty() => {
            left.eq_ignore_ascii_case(right)
        }
        _ => true,
    }
}

fn build_app_id(entry: &AppEntry) -> String {
    let scope = match entry.scope {
        AppScope::Machine => "machine",
        AppScope::User => "user",
    };
    let view = match entry.reg_view {
        RegView::Bits64 => "64",
        RegView::Bits32 => "32",
    };
    // Installation identity comes from its source, never a lossy ASCII display slug.
    // App-Paths-only entries have no uninstall key; their executable/location
    // tuple identifies the source without conflating unlike publishers.
    let source = match &entry.uninstall_key {
        Some(path) => format!("uninstall:{path}"),
        None => format!(
            "path:{:?}:{:?}:{:?}",
            entry.display_name, entry.install_location, entry.exe_names
        ),
    };
    format!("{scope}:{view}:{source}")
}

fn read_subkey_names(
    backend: &dyn RegistryReader,
    path: &CanonicalPath,
    cancel: &CancellationToken,
) -> RegResult<Option<Vec<Vec<u16>>>> {
    cancel.check()?;
    match backend.is_link(path) {
        Ok(true) => return Ok(None),
        Ok(false) => {}
        Err(RegError::NotFound(_) | RegError::AccessDenied(_)) => return Ok(None),
        Err(err) if crate::traversal::is_intermediate_link_error(&err) => return Ok(None),
        Err(err) => return Err(err),
    }
    match backend.subkey_names(path, cancel) {
        Ok(names) => Ok(Some(names)),
        Err(RegError::NotFound(_) | RegError::AccessDenied(_)) => Ok(None),
        Err(err) if crate::traversal::is_intermediate_link_error(&err) => Ok(None),
        Err(err) => Err(err),
    }
}

fn read_values_if_accessible(
    backend: &dyn RegistryReader,
    path: &CanonicalPath,
    cancel: &CancellationToken,
) -> RegResult<Option<Vec<RawValue>>> {
    cancel.check()?;
    match backend.is_link(path) {
        Ok(true) => return Ok(None),
        Ok(false) => {}
        Err(RegError::NotFound(_) | RegError::AccessDenied(_)) => return Ok(None),
        Err(err) if crate::traversal::is_intermediate_link_error(&err) => return Ok(None),
        Err(err) => return Err(err),
    }
    match backend.list_values(path) {
        Ok(values) => Ok(Some(values)),
        Err(RegError::NotFound(_) | RegError::AccessDenied(_)) => Ok(None),
        Err(err) if crate::traversal::is_intermediate_link_error(&err) => Ok(None),
        Err(err) => Err(err),
    }
}

pub(super) fn canonical_path(
    root: &CanonicalRoot,
    view: RegView,
    subkey: &str,
) -> RegResult<CanonicalPath> {
    CanonicalPath::new(root.clone(), view, utf16(subkey))
}

pub(super) fn utf16(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn find_value<'a>(values: &'a [RawValue], name: &str) -> Option<&'a RawValue> {
    let target = fold(&utf16(name));
    values.iter().find(|v| fold(&v.name) == target)
}

pub(super) fn find_string_value(values: &[RawValue], name: &str) -> Option<String> {
    let value = find_value(values, name)?;
    decode_string(&value.data)
}

fn find_dword_value(values: &[RawValue], name: &str) -> Option<u32> {
    match find_value(values, name)?.data {
        RegValueData::Dword(v) => Some(v),
        _ => None,
    }
}

fn decode_string(data: &RegValueData) -> Option<String> {
    match data {
        RegValueData::Sz(units) | RegValueData::ExpandSz(units) => {
            let trimmed = units.strip_suffix(&[0]).unwrap_or(units);
            String::from_utf16(trimmed).ok()
        }
        _ => None,
    }
}

pub(super) fn value_strings(data: &RegValueData) -> Vec<String> {
    match data {
        RegValueData::Sz(units) | RegValueData::ExpandSz(units) => {
            let trimmed = units.strip_suffix(&[0]).unwrap_or(units);
            String::from_utf16(trimmed).into_iter().collect()
        }
        RegValueData::MultiSz(parts) => parts
            .iter()
            .filter_map(|u| String::from_utf16(u).ok())
            .collect(),
        _ => Vec::new(),
    }
}

fn value_matches_install_location(value: &RawValue, matcher: &TargetMatcher) -> bool {
    value_strings(&value.data)
        .iter()
        .any(|s| matcher.matches_install_location(s))
}

fn value_matches_heuristic(value: &RawValue, matcher: &TargetMatcher) -> bool {
    value_strings(&value.data)
        .iter()
        .any(|s| matcher.matches_heuristic_text(s))
}

fn value_looks_like_executable_ref(value: &RawValue) -> bool {
    value_strings(&value.data).iter().any(|s| {
        let lower = s.to_ascii_lowercase();
        lower.contains(".exe") || lower.contains(".dll") || lower.contains(".com")
    })
}

pub(super) fn value_preview(data: &RegValueData) -> String {
    let escaped = data.display_escaped();
    let mut chars = escaped.chars();
    let preview: String = chars.by_ref().take(PREVIEW_MAX_CHARS).collect();
    if chars.next().is_some() {
        format!("{preview}...")
    } else {
        preview
    }
}

pub(super) fn normalize_windows_dir(input: &str) -> Option<String> {
    let mut s = input.trim().trim_matches('"').replace('/', "\\");
    if let Some(rest) = s.strip_prefix(r"\\?\") {
        s = rest.to_owned();
    } else if let Some(rest) = s.strip_prefix(r"\??\") {
        s = rest.to_owned();
    }
    let trimmed = s.trim_end_matches('\\').to_ascii_lowercase();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

fn text_references_dir(text: &str, normalized_dir: &str) -> bool {
    let normalized_text = text.replace('/', "\\").to_ascii_lowercase();
    for (idx, _) in normalized_text.match_indices(normalized_dir) {
        let before_ok = idx == 0
            || matches!(
                normalized_text.as_bytes()[idx - 1],
                b'"' | b'\'' | b'=' | b' ' | b'\t' | b'|' | b';' | b',' | b'\\'
            );
        let after_idx = idx + normalized_dir.len();
        let after_ok = after_idx == normalized_text.len()
            || matches!(
                normalized_text.as_bytes()[after_idx],
                b'\\' | b'"' | b'\'' | b' ' | b'\t' | b'|' | b';' | b','
            );
        if before_ok && after_ok {
            return true;
        }
    }
    false
}

pub(super) fn contains_token_boundary(haystack: &str, needle: &str) -> bool {
    for (idx, _) in haystack.match_indices(needle) {
        let before_ok = idx == 0 || !haystack.as_bytes()[idx - 1].is_ascii_alphanumeric();
        let after_idx = idx + needle.len();
        let after_ok =
            after_idx == haystack.len() || !haystack.as_bytes()[after_idx].is_ascii_alphanumeric();
        if before_ok && after_ok {
            return true;
        }
    }
    false
}

fn extract_exe_from_icon(icon: &str) -> Option<String> {
    let trimmed = icon.trim();
    let without_index = match trimmed.rsplit_once(',') {
        Some((left, right)) if right.trim().parse::<i32>().is_ok() => left.trim(),
        _ => trimmed,
    };
    let clean = without_index.trim_matches('"');
    extract_exe_basename(clean)
}

fn extract_exe_from_command(command: &str) -> RegResult<Option<String>> {
    let args = command_line_args(command)?;
    let Some(first) = args.first() else {
        return Ok(None);
    };
    Ok(extract_exe_basename(first))
}

fn extract_exe_basename(path: &str) -> Option<String> {
    let file_name = path.rsplit(['\\', '/']).next()?.trim();
    let lower = file_name.to_ascii_lowercase();
    if lower.ends_with(".exe") && !is_generic_launcher(&lower) {
        Some(lower)
    } else {
        None
    }
}

fn windows_parent_dir(path: &str) -> Option<&str> {
    let idx = path.rfind(['\\', '/'])?;
    let parent = &path[..idx];
    if parent.is_empty() {
        None
    } else {
        Some(parent)
    }
}

pub(super) fn is_generic_launcher(exe_lower: &str) -> bool {
    GENERIC_LAUNCHERS.contains(&exe_lower)
}

fn normalize_exe_names(names: &mut Vec<String>) {
    let unique: BTreeSet<String> = names
        .drain(..)
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty() && !is_generic_launcher(s))
        .collect();
    names.extend(unique);
}
