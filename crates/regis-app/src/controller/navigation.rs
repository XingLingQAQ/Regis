use super::*;
use regis_core::{
    RegResult,
    decoder::{decode_filetime, extract_guids, parse_clsid_jump, parse_registry_path_jump},
    model::{AclSummary, KeyMeta},
};

pub(super) struct LoadedNavigation {
    path: RegPath,
    meta: KeyMeta,
    values: Vec<ValueState>,
    targets: BTreeMap<String, regis_d2d::ui::TargetStatus>,
    acl: RegResult<AclSummary>,
    hkcr_target: Option<String>,
    mirror_available: bool,
    risk: Option<regis_core::shield::RiskAssessment>,
}

pub(super) fn map_key_load_error(error: &AppError) -> KeyLoadError {
    match error {
        AppError::Registry(RegError::NotFound(detail)) => KeyLoadError::NotFound(detail.clone()),
        AppError::Registry(RegError::AccessDenied(detail)) => {
            KeyLoadError::AccessDenied(detail.clone())
        }
        _ => KeyLoadError::classify(&error.to_string()),
    }
}

#[derive(Default, Clone)]
struct EditorCache {
    drafts: BTreeMap<(String, String), InspectorDraft>,
    selected: BTreeMap<String, String>,
}

#[derive(Clone)]
pub(super) struct Navigation {
    paths: Vec<RegPath>,
    position: usize,
    pub(super) view: regis_core::RegView,
    editors: BTreeMap<regis_core::RegView, EditorCache>,
    owner_sddl: String,
}

impl Navigation {
    pub fn new(path: RegPath) -> Self {
        Self {
            paths: vec![path],
            position: 0,
            view: regis_core::RegView::Bits64,
            editors: BTreeMap::new(),
            owner_sddl: String::new(),
        }
    }

    fn has_pending(&self) -> bool {
        self.editors.values().any(|cache| !cache.drafts.is_empty())
    }
}

fn owner_sid(sddl: &str) -> Option<&str> {
    let rest = sddl.strip_prefix("O:")?;
    let sid = rest.strip_prefix("S-")?;
    let digits = sid
        .bytes()
        .take_while(|b| b.is_ascii_digit() || *b == b'-')
        .count();
    (digits > 0).then(|| &rest[..digits + 2])
}

impl AppController<'_> {
    // Each parked tab owns its private editor bank, further partitioned by view.
    fn park_editors(&mut self, state: &mut UiState) {
        let Some(nav) = self.navigation.get_mut(&state.active().id) else {
            return;
        };
        let cache = nav.editors.entry(nav.view).or_default();
        cache.drafts.append(&mut state.drafts);
        if let Some(draft) = state.inspector_draft.take()
            && (draft.dirty || draft.submitting)
        {
            cache
                .selected
                .insert(draft.path.clone(), draft.value.name.clone());
            cache
                .drafts
                .insert((draft.path.clone(), draft.value.name.clone()), draft);
        }
        state.conflicts.clear();
    }

    fn restore_editors(&mut self, state: &mut UiState) -> Option<String> {
        let nav = self.navigation.get_mut(&state.active().id)?;
        let cache = nav.editors.entry(nav.view).or_default();
        let key = state.path().to_owned();
        // Only restore entries for this target. Other paths stay in the bank.
        let keys: Vec<_> = cache
            .drafts
            .keys()
            .filter(|(p, _)| p == &key)
            .cloned()
            .collect();
        for k in keys {
            if let Some(d) = cache.drafts.remove(&k) {
                state.drafts.insert(k, d);
            }
        }
        state.conflicts.clear();
        for ((p, name), draft) in &state.drafts {
            if p == &key
                && !state.current_values.iter().any(|v| {
                    same_name(&v.value.name, name) && draft.original.data.same_bytes(&v.value.data)
                })
            {
                state.conflicts.insert(name.clone());
            }
        }
        cache.selected.remove(&key)
    }

    fn has_unsaved_tab(&self, state: &UiState, id: u64) -> bool {
        (state.active().id == id
            && (!state.drafts.is_empty()
                || state
                    .inspector_draft
                    .as_ref()
                    .is_some_and(|d| d.dirty || d.submitting)))
            || self
                .navigation
                .get(&id)
                .is_some_and(Navigation::has_pending)
    }

    pub(super) fn has_unsaved_navigation(&self, state: &UiState) -> bool {
        state.tabs.iter().any(|t| self.has_unsaved_tab(state, t.id))
    }

    fn stop_old_watch(&mut self) {
        #[cfg(windows)]
        {
            self.watch_generation = self.watch_generation.wrapping_add(1);
            if let Some((_, watcher)) = self.watcher.take()
                && let Err(error) = watcher.stop()
            {
                eprintln!("Regis watcher stop: {error}");
            }
        }
    }

    #[cfg(windows)]
    pub(super) fn watch_event_current(
        &self,
        path: &regis_core::CanonicalPath,
        generation: u64,
        recording: bool,
    ) -> bool {
        if recording {
            generation == self.recording_generation
                && self.recorder.as_ref().is_some_and(|session| {
                    session
                        .snapshot()
                        .roots
                        .iter()
                        .any(|root| path.is_within(root))
                })
        } else {
            generation == self.watch_generation
                && path.view == self.backend.view
                && self.backend.remote.is_none()
                && self.overlay.is_none()
                && self
                    .watcher
                    .as_ref()
                    .is_some_and(|(root, _)| path.is_within(root))
        }
    }

    pub(super) fn invalidate_result_targets(&mut self, state: &mut UiState) {
        self.stop_old_watch();
        state.conflicts.clear();
        for history in self.navigation.values_mut() {
            history.editors.clear();
            history.owner_sddl.clear();
        }
    }

    #[cfg(windows)]
    pub(super) fn reset_remote_navigation(&mut self, state: &mut UiState) {
        self.clear_tab_view(state);
        self.navigation.clear();
        let root = RegPath::root(Hive::Hklm);
        let id = self.id();
        let mut nav = Navigation::new(root.clone());
        nav.view = self.backend.view;
        self.navigation.insert(id, nav);
        state.tabs = vec![TabState::new(id, root.to_string())];
        state.active_tab = 0;
        state.address_input = root.to_string();
        state.values_state = LoadState::Idle;
        state.bookmarks.clear();
        state.search_results.clear();
        state.search_key_results.clear();
        state.search_selected = None;
        self.load_roots(state);
    }

    pub(super) fn activate_view(&mut self, state: &mut UiState, view: regis_core::RegView) {
        state.view_32 = view == regis_core::RegView::Bits32;
        if self.backend.view != view {
            self.stop_old_watch();
            self.navigation_generation = self.navigation_generation.wrapping_add(1);
            self.navigation_selection = None;
            self.tree_requests.clear();
            Arc::make_mut(&mut self.backend).sync_view(view);
            if let Some(native) = self.native.as_mut() {
                Arc::make_mut(native).sync_view(view);
            }
            self.search_cancel.cancel();
            self.search_generation = self.search_generation.wrapping_add(1);
            self.active_search = None;
            state.search_results.clear();
            state.search_key_results.clear();
            state.search_selected = None;
            state.search_state = LoadState::Idle;
            self.invalidate_app_target(state);
            self.clear_tab_view(state);
            state.values_state = LoadState::Idle;
            self.load_roots(state);
        }
    }

    pub(super) fn change_registry_view(
        &mut self,
        state: &mut UiState,
        view: regis_core::RegView,
    ) -> AppResult<()> {
        if self.backend.view != view {
            self.park_editors(state);
            let nav = self
                .navigation
                .get_mut(&state.active().id)
                .ok_or_else(|| AppError::Operation("Tab navigation history missing".into()))?;
            nav.view = view;
            // Back/Forward entries are display paths, never replay them in a different view.
            nav.paths = vec![RegPath::parse(state.path())?];
            nav.position = 0;
            state.tabs[state.active_tab].can_back = false;
            state.tabs[state.active_tab].can_forward = false;
        }
        self.activate_view(state, view);
        Ok(())
    }

    pub(super) fn accept_owner_name(
        &self,
        state: &mut UiState,
        sid: &str,
        name: &str,
        generation: u64,
    ) {
        if self.backend.remote.is_some() || self.navigation_generation != generation {
            return;
        }
        let Some(nav) = self.navigation.get(&state.active().id) else {
            return;
        };
        if state.owner == sid && owner_sid(&nav.owner_sddl) == Some(sid) {
            state.owner = format!("{name} ({sid})");
        }
    }

    pub(super) fn load_roots(&mut self, state: &mut UiState) {
        state.tree_nodes.clear();
        let hklm_locked = state.privilege_level == PrivilegeLevel::Standard;
        for hive in ROOTS {
            let path = RegPath::root(hive);
            let mut node = TreeNode::new(path.to_string(), 0, 0);
            if hive == Hive::Hklm && hklm_locked {
                node.restricted = true;
                node.children_state =
                    LoadState::Error("拒绝访问：当前权限不足，需要管理员权限".into());
                state.tree_nodes.push(node);
                continue;
            }
            match self.backend.get_key_meta(&path) {
                Ok(meta) => node.child_count = meta.subkey_count as usize,
                Err(error) => {
                    node.restricted = matches!(error, RegError::AccessDenied(_));
                    node.children_state = LoadState::Error(error.to_string());
                    // Synthetic roots (notably HKCR) may be absent in this view.
                    // Keep the inline error; only explicit navigation should toast
                    // about a missing target, not a refresh of unrelated roots.
                    if !matches!(error, RegError::AccessDenied(_) | RegError::NotFound(_)) {
                        self.report_error(state, &error);
                    }
                }
            }
            state.tree_nodes.push(node);
        }
    }

    pub(super) fn jump_clsid(&mut self, state: &mut UiState, input: &str) -> AppResult<()> {
        let Some(guid) = extract_guids(input).into_iter().next() else {
            self.toast(state, format!("未能识别有效的 CLSID：{input}"), false);
            return Ok(());
        };
        let candidates = [
            RegPath::parse(&format!(r"HKEY_CLASSES_ROOT\CLSID\{guid}"))?,
            RegPath::parse(&format!(r"HKEY_CLASSES_ROOT\WOW6432Node\CLSID\{guid}"))?,
            RegPath::parse(&format!(
                r"HKEY_LOCAL_MACHINE\SOFTWARE\Classes\CLSID\{guid}"
            ))?,
        ];
        for candidate in &candidates {
            if self.backend.get_key_meta(candidate).is_ok() {
                return self.navigate(state, candidate.clone(), true);
            }
        }
        self.toast(
            state,
            format!("未找到 CLSID 键 {guid}（已检查 HKCR\\CLSID、WOW6432Node 与 HKLM\\SOFTWARE\\Classes\\CLSID）"),
            false,
        );
        Ok(())
    }

    pub(super) fn navigate(
        &mut self,
        state: &mut UiState,
        path: RegPath,
        push: bool,
    ) -> AppResult<()> {
        let same_path = RegPath::parse(state.path())? == path;
        if self.background_navigation {
            return self.queue_navigation(state, path, push, same_path);
        }
        let loaded = Self::load_navigation(self.backend_for(&path)?.as_ref(), path)?;
        self.navigation_generation = self.navigation_generation.wrapping_add(1);
        self.park_editors(state);
        self.apply_navigation(state, loaded, push, same_path)
    }

    fn load_navigation(backend: &DisplayReader, path: RegPath) -> AppResult<LoadedNavigation> {
        Self::load_navigation_checked(backend, path, &CancellationToken::new())
    }

    fn load_navigation_checked(
        backend: &DisplayReader,
        path: RegPath,
        cancel: &CancellationToken,
    ) -> AppResult<LoadedNavigation> {
        cancel.check()?;
        let meta = backend.get_key_meta(&path)?;
        cancel.check()?;
        let canonical = if path.hive() == Hive::NativeNt {
            None
        } else {
            Some(backend.resolve(&path)?)
        };
        let mut targets = BTreeMap::new();
        cancel.check()?;
        let values = backend
            .list_values(&path)?
            .into_iter()
            .map(|value| {
                cancel.check()?;
                let (status, resolved_file) = match &canonical {
                    Some(canonical_path) => {
                        match regis_backend::resolve_local_value_file_target(
                            canonical_path,
                            &value.data,
                        ) {
                            Ok(Some(resolved)) => {
                                let ui_status = match resolved.status {
                                    regis_core::model::TargetStatus::Exists => {
                                        regis_d2d::ui::TargetStatus::Exists
                                    }
                                    regis_core::model::TargetStatus::Missing => {
                                        regis_d2d::ui::TargetStatus::Missing
                                    }
                                    regis_core::model::TargetStatus::Unknown => {
                                        regis_d2d::ui::TargetStatus::Unknown
                                    }
                                };
                                (ui_status, Some(resolved.path))
                            }
                            Ok(None) | Err(RegError::InvalidPath(_)) => {
                                (regis_d2d::ui::TargetStatus::Unknown, None)
                            }
                            Err(error) => return Err(AppError::from(error)),
                        }
                    }
                    None => (regis_d2d::ui::TargetStatus::Unknown, None),
                };
                let mut result = ValueState::new(value);
                targets.insert(result.value.name.clone(), status);
                if let Some(file_path) = resolved_file {
                    result.cards.push(DecodeCard {
                        kind: SemanticKind::FilePath,
                        title: "关联文件".into(),
                        text: file_path.clone(),
                        jump: Some(file_path),
                    });
                }
                if let Some(jump) = parse_clsid_jump(&result.preview) {
                    result.cards.push(DecodeCard {
                        kind: SemanticKind::Clsid,
                        title: "CLSID".into(),
                        text: jump.to_string(),
                        jump: Some(jump.to_string()),
                    });
                }
                if let Some(reg_path) = parse_registry_path_jump(&result.preview) {
                    result.cards.push(DecodeCard {
                        kind: SemanticKind::RegistryPath,
                        title: "注册表路径".into(),
                        text: reg_path.to_string(),
                        jump: Some(reg_path.to_string()),
                    });
                }
                Ok(result)
            })
            .collect::<AppResult<Vec<_>>>()?;
        cancel.check()?;
        let acl = backend.read_acl(&path);
        cancel.check()?;
        let hkcr_target = if path.hive() == Hive::Hkcr {
            Some(backend.resolve(&path)?.to_string())
        } else {
            None
        };
        cancel.check()?;
        let mirror_available = path
            .mirror_hklm_hkcu()
            .is_some_and(|mirror| backend.get_key_meta(&mirror).is_ok());
        Ok(LoadedNavigation {
            path,
            meta,
            values,
            targets,
            acl,
            hkcr_target,
            risk: canonical
                .as_ref()
                .map(|path| regis_core::shield::Shield::new().assess(path)),
            mirror_available,
        })
    }

    fn apply_navigation(
        &mut self,
        state: &mut UiState,
        loaded: LoadedNavigation,
        push: bool,
        same_path: bool,
    ) -> AppResult<()> {
        let LoadedNavigation {
            path,
            meta,
            values,
            targets,
            acl,
            hkcr_target,
            mirror_available,
            risk,
        } = loaded;
        self.mirror_available = mirror_available;
        state.mirror_available = mirror_available;
        state.release_value_focus();
        let selection = same_path
            .then(|| {
                state
                    .selected_value
                    .and_then(|i| state.current_values.get(i))
                    .map(|v| v.value.name.clone())
            })
            .flatten();
        self.park_editors(state);
        let tab = &mut state.tabs[state.active_tab];
        if push {
            let history = self
                .navigation
                .get_mut(&tab.id)
                .ok_or_else(|| AppError::Operation("Tab navigation history missing".into()))?;
            if history.paths[history.position] != path {
                history.paths.truncate(history.position + 1);
                history.paths.push(path.clone());
                history.position += 1;
            }
        }
        tab.path = path.to_string();
        tab.title = path.leaf().into();
        let history = &self.navigation[&tab.id];
        tab.can_back = history.position > 0;
        tab.can_forward = history.position + 1 < history.paths.len();
        state.address_input = path.to_string();
        state.current_values = values;
        state.targets = targets;
        state.subkey_count = meta.subkey_count as usize;
        state.last_write = decode_filetime(meta.last_write_filetime);
        state.hkcr_target = hkcr_target;
        state.key_risk = risk;
        state.key_load_error = None;
        state.values_state = LoadState::Ready;
        state.selected_value = None;
        state.inspector_draft = None;
        state.checked_values.clear();
        if !same_path {
            state.values_scroll = 0.0;
            state.value_filter.clear();
        }
        state.owner.clear();
        state.acl_summary.clear();
        match acl {
            Ok(acl) => {
                if let Some(history) = self.navigation.get_mut(&state.active().id) {
                    history.owner_sddl.clone_from(&acl.sddl);
                }
                if let Some(sid) = owner_sid(&acl.sddl) {
                    state.owner = sid.to_owned();
                    if self.backend.remote.is_none()
                        && let Err(error) = self.resolve_sid(sid.to_owned())
                    {
                        self.report_error(state, &error);
                    }
                } else {
                    state.owner = acl.sddl;
                }
                state.acl_summary = acl.summary;
            }
            Err(error) => {
                if matches!(error, RegError::AccessDenied(_)) {
                    state
                        .acl_summary
                        .push("拒绝访问：当前权限不足，需要管理员权限".into());
                } else {
                    state.acl_summary.push(error.to_string());
                    self.report_error(state, &error);
                }
            }
        }
        let parked = self.restore_editors(state);
        if let Some(name) = selection.or(parked)
            && let Some(index) = state
                .current_values
                .iter()
                .position(|v| same_name(&v.value.name, &name))
        {
            state.select_value(index);
        }
        if !same_path {
            state.text_focus = None;
        }
        Ok(())
    }

    fn clear_tab_view(&mut self, state: &mut UiState) {
        state.conflicts.clear();
        self.mirror_available = false;
        state.mirror_available = false;
        state.release_value_focus();
        state.current_values.clear();
        state.targets.clear();
        state.selected_value = None;
        state.inspector_draft = None;
        state.checked_values.clear();
        state.owner.clear();
        state.acl_summary.clear();
        state.hkcr_target = None;
        state.key_risk = None;
        state.last_write.clear();
        state.subkey_count = 0;
        state.values_scroll = 0.0;
        state.value_filter.clear();
        state.text_focus = None;
    }

    fn queue_navigation(
        &mut self,
        state: &mut UiState,
        path: RegPath,
        push: bool,
        same_path: bool,
    ) -> AppResult<()> {
        let backend = self.backend_for(&path)?;
        self.navigation_generation += 1;
        if !same_path || state.values_state != LoadState::Loading {
            self.navigation_selection = None;
        }
        let generation = self.navigation_generation;
        let tab = state.active().id;
        let request_path = path.clone();
        self.spawn_read(move |sender, cancel| {
            let result = Self::load_navigation_checked(&backend, request_path.clone(), &cancel);
            if cancel.is_cancelled() {
                return;
            }
            background::deliver(
                &sender,
                BackgroundEvent::Navigation {
                    generation,
                    tab,
                    path: request_path,
                    backend,
                    same_path,
                    result,
                },
            );
        })?;
        let history = self
            .navigation
            .get_mut(&tab)
            .ok_or_else(|| AppError::Operation("Tab navigation history missing".into()))?;
        if push && history.paths[history.position] != path {
            history.paths.truncate(history.position + 1);
            history.paths.push(path.clone());
            history.position += 1;
        }
        let tab = &mut state.tabs[state.active_tab];
        tab.path = path.to_string();
        tab.title = path.leaf().into();
        tab.can_back = history.position > 0;
        tab.can_forward = history.position + 1 < history.paths.len();
        state.address_input = path.to_string();
        if !same_path {
            self.park_editors(state);
            self.clear_tab_view(state);
        }
        state.key_load_error = None;
        state.values_state = LoadState::Loading;
        Ok(())
    }

    pub(super) fn finish_navigation(
        &mut self,
        state: &mut UiState,
        loaded: AppResult<LoadedNavigation>,
        same_path: bool,
    ) -> AppResult<()> {
        match loaded {
            Ok(loaded) => {
                self.apply_navigation(state, loaded, false, same_path)?;
                if let Some(name) = self.navigation_selection.take() {
                    self.select_named_value(state, &name)?;
                }
                Ok(())
            }
            Err(error) => {
                self.navigation_selection = None;
                state.key_risk = None;
                state.set_key_load_error(map_key_load_error(&error));
                Err(error)
            }
        }
    }

    pub(super) fn finish_tree(
        &mut self,
        state: &mut UiState,
        path: &RegPath,
        result: AppResult<Vec<regis_core::model::KeyNode>>,
        silent: bool,
    ) -> AppResult<()> {
        let Some(index) = state
            .tree_nodes
            .iter()
            .position(|node| node.path == path.to_string())
        else {
            return Ok(());
        };
        match result {
            Ok(children) => {
                let expanded = state.tree_nodes[index].expanded;
                Self::apply_tree(state, path, index, children);
                state.tree_nodes[index].expanded = expanded;
                Ok(())
            }
            Err(error) => {
                let is_denied = matches!(&error, AppError::Registry(RegError::AccessDenied(_)));
                let is_missing = matches!(&error, AppError::Registry(RegError::NotFound(_)));
                state.tree_nodes[index].restricted = is_denied;
                state.tree_nodes[index].children_state = LoadState::Error(error.to_string());
                if silent && (is_denied || is_missing) {
                    Ok(())
                } else {
                    Err(error)
                }
            }
        }
    }

    pub(super) fn refresh(&mut self, state: &mut UiState) -> AppResult<()> {
        self.navigate(state, RegPath::parse(state.path())?, false)?;
        let expanded: Vec<_> = state
            .tree_nodes
            .iter()
            .filter(|n| n.expanded)
            .map(|n| n.path.clone())
            .collect();
        for path in expanded {
            if state.tree_nodes.iter().any(|n| n.path == path)
                && let Err(error) = self.expand_tree_inner(state, &RegPath::parse(&path)?, true)
            {
                self.report_error(state, &error);
            }
        }
        Ok(())
    }

    pub(super) fn expand_tree(&mut self, state: &mut UiState, path: &RegPath) -> AppResult<()> {
        self.expand_tree_inner(state, path, false)
    }

    fn expand_tree_inner(
        &mut self,
        state: &mut UiState,
        path: &RegPath,
        silent: bool,
    ) -> AppResult<()> {
        let index = state
            .tree_nodes
            .iter()
            .position(|n| n.path == path.to_string())
            .ok_or_else(|| AppError::Operation(format!("Tree node is not loaded: {path}")))?;
        if path.hive() == Hive::Hklm
            && path.subkey().is_empty()
            && state.privilege_level == PrivilegeLevel::Standard
        {
            state.tree_nodes[index].restricted = true;
            state.tree_nodes[index].expanded = false;
            state.tree_nodes[index].children_state =
                LoadState::Error("拒绝访问：当前权限不足，需要管理员权限".into());
            if silent {
                return Ok(());
            }
            return Err(
                RegError::AccessDenied("需要管理员权限才能展开 HKEY_LOCAL_MACHINE".into()).into(),
            );
        }
        let backend = self.backend_for(path)?;
        if self.background_navigation {
            let request = self.id();
            let path = path.clone();
            self.tree_requests.insert(path.to_string(), request);
            self.spawn_read(move |sender, cancel| {
                if cancel.is_cancelled() {
                    return;
                }
                let result = backend.list_subkeys(&path).map_err(Into::into);
                if cancel.is_cancelled() {
                    return;
                }
                background::deliver(
                    &sender,
                    BackgroundEvent::Tree {
                        request,
                        path,
                        backend,
                        result,
                        silent,
                    },
                );
            })?;
            state.tree_nodes[index].expanded = true;
            state.tree_nodes[index].children_state = LoadState::Loading;
            return Ok(());
        }
        let children = match backend.list_subkeys(path) {
            Ok(children) => children,
            Err(error) => {
                let is_denied = matches!(error, RegError::AccessDenied(_));
                let is_missing = matches!(error, RegError::NotFound(_));
                state.tree_nodes[index].children_state = LoadState::Error(error.to_string());
                state.tree_nodes[index].restricted = is_denied;
                if silent && (is_denied || is_missing) {
                    return Ok(());
                }
                return Err(error.into());
            }
        };
        Self::apply_tree(state, path, index, children);
        Ok(())
    }

    fn apply_tree(
        state: &mut UiState,
        path: &RegPath,
        index: usize,
        children: Vec<regis_core::model::KeyNode>,
    ) {
        let depth = state.tree_nodes[index].depth;
        let end = state.tree_nodes[index + 1..]
            .iter()
            .position(|n| n.depth <= depth)
            .map_or(state.tree_nodes.len(), |offset| index + 1 + offset);
        let mut old = std::collections::BTreeMap::new();
        let mut i = index + 1;
        while i < end {
            let next = (i + 1..end)
                .find(|&j| state.tree_nodes[j].depth == depth + 1)
                .unwrap_or(end);
            old.insert(
                state.tree_nodes[i].path.clone(),
                state.tree_nodes[i..next].to_vec(),
            );
            i = next;
        }
        let mut nodes = Vec::new();
        for child in &children {
            if let Some(mut subtree) = old.remove(&child.path.to_string()) {
                subtree[0].child_count = child.meta.subkey_count as usize;
                nodes.extend(subtree);
            } else {
                let mut node = TreeNode::new(
                    child.path.to_string(),
                    depth + 1,
                    child.meta.subkey_count as usize,
                );
                node.pro_only = path.hive() == Hive::NativeNt;
                nodes.push(node);
            }
        }
        state.tree_nodes.splice(index + 1..end, nodes);
        state.tree_nodes[index].restricted = false;
        state.tree_nodes[index].expanded = true;
        state.tree_nodes[index].child_count = children.len();
        state.tree_nodes[index].children_state = LoadState::Ready;
    }

    pub(super) fn select_named_value(&mut self, state: &mut UiState, name: &str) -> AppResult<()> {
        if self.background_navigation && state.values_state == LoadState::Loading {
            self.navigation_selection = Some(name.into());
            return Ok(());
        }
        let index = state
            .current_values
            .iter()
            .position(|v| same_name(&v.value.name, name))
            .ok_or_else(|| RegError::NotFound(format!(r"{}\{name}", state.path())))?;
        state.select_value(index);
        Ok(())
    }

    pub(super) fn travel(&mut self, state: &mut UiState, forward: bool) -> AppResult<()> {
        let id = state.active().id;
        let history = &self.navigation[&id];
        let position = if forward {
            history
                .position
                .checked_add(1)
                .filter(|&p| p < history.paths.len())
        } else {
            history.position.checked_sub(1)
        }
        .ok_or_else(|| AppError::Operation("No navigation entry".into()))?;
        let path = history.paths[position].clone();
        self.navigate(state, path, false)?;
        let history = self
            .navigation
            .get_mut(&id)
            .ok_or_else(|| AppError::Operation("Active tab navigation history missing".into()))?;
        history.position = position;
        state.tabs[state.active_tab].can_back = position > 0;
        state.tabs[state.active_tab].can_forward = position + 1 < history.paths.len();
        Ok(())
    }

    // Restored tabs are identities, not a batch of reads. A stale or inaccessible
    // key must not prevent another tab (or journal recovery) from opening.
    pub(super) fn restore_tab_paths(
        &mut self,
        state: &mut UiState,
        mut active: RegPath,
        tabs: &[String],
    ) -> AppResult<RegPath> {
        for tab in tabs {
            active = RegPath::parse(tab)?;
            let id = self.id();
            state.tabs.push(TabState::new(id, active.to_string()));
            self.navigation.insert(id, Navigation::new(active.clone()));
        }
        if !tabs.is_empty() {
            // Keep the previous last-tab selection. Load only the visible page;
            // switching or retrying uses the same per-tab navigation machinery.
            state.active_tab = state.tabs.len() - 1;
            self.enable_background_navigation();
        }
        Ok(active)
    }

    pub(super) fn open_tab(&mut self, state: &mut UiState, path: String) -> AppResult<()> {
        self.open_tab_in_view(state, RegPath::parse(&path)?, self.backend.view)
    }

    pub(super) fn open_tab_in_view(
        &mut self,
        state: &mut UiState,
        path: RegPath,
        view: regis_core::RegView,
    ) -> AppResult<()> {
        let loaded = if self.background_navigation {
            None
        } else {
            let mut reader = self.backend_for(&path)?.as_ref().clone();
            reader.sync_view(view);
            Some(Self::load_navigation(&reader, path.clone())?)
        };
        self.park_editors(state);
        self.activate_view(state, view);
        let id = self.id();
        state.tabs.push(TabState::new(id, path.to_string()));
        state.active_tab = state.tabs.len() - 1;
        let mut nav = Navigation::new(path.clone());
        nav.view = view;
        self.navigation.insert(id, nav);
        if let Some(loaded) = loaded {
            self.navigation_generation = self.navigation_generation.wrapping_add(1);
            self.apply_navigation(state, loaded, false, false)
        } else {
            self.queue_navigation(state, path, false, false)
        }
    }

    pub(super) fn switch_tab(&mut self, state: &mut UiState, id: u64) -> AppResult<()> {
        if state.active().id == id {
            return Ok(());
        }
        let index = state
            .tabs
            .iter()
            .position(|t| t.id == id)
            .ok_or_else(|| AppError::Operation(format!("Unknown tab: {id}")))?;
        let path = RegPath::parse(&state.tabs[index].path)?;
        let view = self
            .navigation
            .get(&id)
            .map_or(self.backend.view, |n| n.view);
        if self.background_navigation {
            self.park_editors(state);
            self.activate_view(state, view);
            state.active_tab = index;
            if let Err(error) = self.queue_navigation(state, path, false, false) {
                // A restored tab may need a backend that is not enabled in this
                // session. Do not leave the previous tab's values under its path.
                self.clear_tab_view(state);
                state.address_input = state.path().to_owned();
                state.set_key_load_error(map_key_load_error(&error));
                self.report_error(state, &error);
            }
            return Ok(());
        }
        let mut reader = self.backend_for(&path)?.as_ref().clone();
        reader.sync_view(view);
        let loaded = Self::load_navigation(&reader, path)?;
        self.navigation_generation = self.navigation_generation.wrapping_add(1);
        self.park_editors(state);
        self.activate_view(state, view);
        state.active_tab = index;
        self.apply_navigation(state, loaded, false, false)
    }

    pub(super) fn close_tab(&mut self, state: &mut UiState, id: u64) -> AppResult<()> {
        if state.tabs.len() == 1 {
            return Ok(());
        }
        if self.has_unsaved_tab(state, id) {
            return Err(AppError::Operation(
                "该标签仍有未保存的编辑，请先保存或撤销。".into(),
            ));
        }
        let index = state
            .tabs
            .iter()
            .position(|t| t.id == id)
            .ok_or_else(|| AppError::Operation(format!("Unknown tab: {id}")))?;
        let active_id = state.active().id;
        if active_id == id {
            let target = if index == 0 { 1 } else { index - 1 };
            self.switch_tab(state, state.tabs[target].id)?;
        }
        let active_id = state.active().id;
        state.tabs.remove(index);
        self.navigation.remove(&id);
        state.active_tab = state
            .tabs
            .iter()
            .position(|t| t.id == active_id)
            .ok_or_else(|| AppError::Operation("Active tab missing after close".into()))?;
        Ok(())
    }

    pub(super) fn duplicate_tab(&mut self, state: &mut UiState, id: u64) -> AppResult<()> {
        let index = state
            .tabs
            .iter()
            .position(|t| t.id == id)
            .ok_or_else(|| AppError::Operation(format!("Unknown tab: {id}")))?;
        let path = RegPath::parse(&state.tabs[index].path)?;
        let mut history = self
            .navigation
            .get(&id)
            .cloned()
            .unwrap_or_else(|| Navigation::new(path.clone()));
        history.editors.clear();
        history.owner_sddl.clear();
        let new_id = self.id();
        let mut new_tab = TabState::new(new_id, path.to_string());
        new_tab.can_back = history.position > 0;
        new_tab.can_forward = history.position + 1 < history.paths.len();
        let insert_at = index + 1;
        if self.background_navigation {
            self.park_editors(state);
            self.activate_view(state, history.view);
            state.tabs.insert(insert_at, new_tab);
            state.active_tab = insert_at;
            self.navigation.insert(new_id, history);
            return self.queue_navigation(state, path, false, false);
        }
        let mut reader = self.backend_for(&path)?.as_ref().clone();
        reader.sync_view(history.view);
        let loaded = Self::load_navigation(&reader, path)?;
        self.navigation_generation = self.navigation_generation.wrapping_add(1);
        self.park_editors(state);
        self.activate_view(state, history.view);
        state.tabs.insert(insert_at, new_tab);
        state.active_tab = insert_at;
        self.navigation.insert(new_id, history);
        self.apply_navigation(state, loaded, false, false)?;
        Ok(())
    }

    pub(super) fn close_other_tabs(&mut self, state: &mut UiState, id: u64) -> AppResult<()> {
        if !state.tabs.iter().any(|t| t.id == id) {
            return Err(AppError::Operation(format!("Unknown tab: {id}")));
        }
        if state.tabs.len() <= 1 {
            return Ok(());
        }
        if state
            .tabs
            .iter()
            .any(|t| t.id != id && self.has_unsaved_tab(state, t.id))
        {
            return Err(AppError::Operation(
                "其他标签仍有未保存的编辑，请先保存或撤销。".into(),
            ));
        }
        if state.active().id != id {
            self.switch_tab(state, id)?;
        }
        let removed: Vec<u64> = state
            .tabs
            .iter()
            .filter(|t| t.id != id)
            .map(|t| t.id)
            .collect();
        state.tabs.retain(|t| t.id == id);
        for removed_id in removed {
            self.navigation.remove(&removed_id);
        }
        state.active_tab = 0;
        Ok(())
    }

    pub(super) fn close_tabs_to_right(&mut self, state: &mut UiState, id: u64) -> AppResult<()> {
        let index = state
            .tabs
            .iter()
            .position(|t| t.id == id)
            .ok_or_else(|| AppError::Operation(format!("Unknown tab: {id}")))?;
        if index + 1 >= state.tabs.len() {
            return Ok(());
        }
        if state.tabs[index + 1..]
            .iter()
            .any(|t| self.has_unsaved_tab(state, t.id))
        {
            return Err(AppError::Operation(
                "右侧标签仍有未保存的编辑，请先保存或撤销。".into(),
            ));
        }
        if state.active_tab > index {
            self.switch_tab(state, id)?;
        }
        for removed in state.tabs.drain(index + 1..) {
            self.navigation.remove(&removed.id);
        }
        Ok(())
    }
}

fn same_name(a: &str, b: &str) -> bool {
    a.to_uppercase() == b.to_uppercase()
}

#[cfg(test)]
mod owner_identity_tests {
    use super::*;

    #[test]
    fn owner_token_is_not_an_ace_or_a_prefix() {
        let raw = "O:S-1-5-21-123G:SYD:(A;;GA;;;S-1-5-21-12)";
        assert_eq!(owner_sid(raw), Some("S-1-5-21-123"));
        assert_ne!(owner_sid(raw), Some("S-1-5-21-12"));
        assert_eq!(owner_sid("D:(A;;GA;;;S-1-5-21-12)"), None);
    }
}
