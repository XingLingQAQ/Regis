use super::*;
use regis_core::{
    CanonicalPath, RegValue,
    decoder::{replace_string_value_data, unique_copy_name},
    path::{canonical_fold, escape_utf16, parse_escaped_utf16},
    reg_format::{RegDocument, RegOperation, export_reg_v5_utf16},
    tx::{CapturedState, RawValue, WriteOperation},
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug)]
pub(super) enum InternalClipboard {
    Key {
        source_root: CanonicalPath,
        source_leaf: String,
        captured: Box<CapturedState>,
    },
    Values(Vec<RawValue>),
}

impl AppController<'_> {
    pub(super) fn persist_undo_batches(&self) {
        if self.overlay.is_some() || self.journal_unavailable {
            return;
        }
        let _ = persistence::save_undo_batches(&self.directory, &self.writes.undo_batches);
    }

    pub(super) fn locate_file(&mut self, state: &mut UiState, raw_path: &str) -> AppResult<()> {
        let expanded = regis_core::decoder::expand_env_preview(raw_path.trim(), |name| {
            std::env::var(name).ok()
        })
        .text;
        let path = std::path::Path::new(&expanded);
        if path.exists() {
            self.host_actions.push(HostAction::RevealInExplorer {
                path: expanded,
                select: true,
            });
            return Ok(());
        }
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
            && parent.exists()
        {
            let parent_str = parent.to_string_lossy().into_owned();
            self.host_actions.push(HostAction::RevealInExplorer {
                path: parent_str.clone(),
                select: false,
            });
            self.toast(
                state,
                format!("目标文件不存在，已打开所在目录：{parent_str}"),
                false,
            );
            return Ok(());
        }
        self.toast(
            state,
            format!("目标文件及所在目录均不存在：{expanded}"),
            false,
        );
        Ok(())
    }

    pub(super) fn batch_delete_search_results(
        &mut self,
        state: &mut UiState,
        items: &[SearchSelectionItem],
    ) -> AppResult<()> {
        if items.is_empty() {
            return Ok(());
        }
        if self.writes.pipeline.is_read_only() {
            return Err(RegError::ReadOnlyLocked.into());
        }
        let mut key_deletes: Vec<CanonicalPath> = Vec::new();
        let mut value_deletes: Vec<(CanonicalPath, Vec<u16>)> = Vec::new();
        for item in items {
            let reg_path = RegPath::parse(&item.path)?;
            let canonical = self.backend.resolve(&reg_path)?;
            match &item.value_name {
                None => {
                    if !key_deletes.contains(&canonical) {
                        key_deletes.push(canonical);
                    }
                }
                Some(name) => {
                    let wide = parse_escaped_utf16(name)?;
                    let folded = canonical_fold(&wide);
                    if !value_deletes
                        .iter()
                        .any(|(p, n)| *p == canonical && canonical_fold(n) == folded)
                    {
                        value_deletes.push((canonical, wide));
                    }
                }
            }
        }
        // Remove keys subsumed by an ancestor key deletion.
        key_deletes.sort();
        let all_keys = key_deletes.clone();
        key_deletes.retain(|p| !all_keys.iter().any(|a| a != p && p.is_within(a)));
        // Skip value deletions under any key being deleted.
        value_deletes.retain(|(p, _)| !key_deletes.iter().any(|k| p.is_within(k)));

        let mut operations = Vec::with_capacity(value_deletes.len() + key_deletes.len());
        for (path, name) in value_deletes {
            if self.backend.raw.read_value(&path, &name).is_ok() {
                operations.push(WriteOperation::DeleteValue { path, name });
            }
        }
        // Delete deeper keys first.
        key_deletes.sort_by(|a, b| b.subkey.len().cmp(&a.subkey.len()).then_with(|| a.cmp(b)));
        for path in key_deletes {
            if self.backend.raw.get_key_meta(&path).is_ok() {
                operations.push(WriteOperation::DeleteKey { path });
            }
        }
        if operations.is_empty() {
            self.toast(state, "选中的注册表项已不存在".into(), false);
            self.sync_search_results_after_write(state);
            return Ok(());
        }
        self.request_operations(state, operations, CallerKind::Gui)
    }

    pub fn build_search_export_reg(&self, items: &[SearchSelectionItem]) -> AppResult<Vec<u8>> {
        if items.is_empty() {
            return Err(AppError::Operation("未选中任何搜索结果".into()));
        }
        let mut operations = Vec::new();
        let mut exported_keys: BTreeSet<String> = BTreeSet::new();
        let mut exported_values: BTreeSet<(String, Vec<u16>)> = BTreeSet::new();

        for item in items {
            let reg_path = RegPath::parse(&item.path)?;
            match &item.value_name {
                None => {
                    self.collect_key_export_ops(
                        &reg_path,
                        &mut operations,
                        &mut exported_keys,
                        &mut exported_values,
                    )?;
                }
                Some(name) => {
                    let canonical = self.backend.resolve(&reg_path)?;
                    let wide = parse_escaped_utf16(name)?;
                    let key_id = reg_path.to_string().to_ascii_lowercase();
                    let val_key = (key_id, canonical_fold(&wide));
                    if !exported_values.insert(val_key) {
                        continue;
                    }
                    let raw = self.backend.raw.read_value(&canonical, &wide)?;
                    operations.push(RegOperation::SetValue {
                        path: reg_path,
                        value: RegValue::new(escape_utf16(&raw.name), raw.data),
                    });
                }
            }
        }
        if operations.is_empty() {
            return Err(AppError::Operation("选中的搜索结果无可导出内容".into()));
        }
        Ok(export_reg_v5_utf16(&RegDocument { operations })?)
    }

    fn collect_key_export_ops(
        &self,
        root: &RegPath,
        operations: &mut Vec<RegOperation>,
        exported_keys: &mut BTreeSet<String>,
        exported_values: &mut BTreeSet<(String, Vec<u16>)>,
    ) -> AppResult<()> {
        let mut stack = vec![root.clone()];
        while let Some(path) = stack.pop() {
            let key_id = path.to_string().to_ascii_lowercase();
            if !exported_keys.insert(key_id.clone()) {
                continue;
            }
            operations.push(RegOperation::CreateKey { path: path.clone() });
            for value in self.backend.list_values(&path)? {
                let wide = parse_escaped_utf16(&value.name)?;
                if exported_values.insert((key_id.clone(), canonical_fold(&wide))) {
                    operations.push(RegOperation::SetValue {
                        path: path.clone(),
                        value,
                    });
                }
            }
            let mut subkeys = self.backend.list_subkeys(&path)?;
            subkeys.reverse();
            for sub in subkeys {
                stack.push(sub.path);
            }
        }
        Ok(())
    }

    pub(super) fn batch_export_search_results(
        &mut self,
        state: &mut UiState,
        items: &[SearchSelectionItem],
    ) -> AppResult<()> {
        let contents = self.build_search_export_reg(items)?;
        self.host_actions.push(HostAction::Save {
            suggested_name: "regis-search-export.reg".into(),
            contents,
        });
        self.toast(
            state,
            format!("已生成 {} 项搜索结果的 .reg 导出文件", items.len()),
            false,
        );
        Ok(())
    }

    pub(super) fn compute_find_replace(
        &self,
        find: &str,
        replace: &str,
        case_sensitive: bool,
        targets: &[SearchSelectionItem],
    ) -> AppResult<(Vec<ReplacePreviewItem>, Vec<WriteOperation>)> {
        if find.is_empty() {
            return Ok((Vec::new(), Vec::new()));
        }
        let mut previews = Vec::new();
        let mut operations = Vec::new();
        let mut seen: BTreeSet<(CanonicalPath, Vec<u16>)> = BTreeSet::new();

        for item in targets {
            let Some(name) = &item.value_name else {
                continue;
            };
            let Ok(reg_path) = RegPath::parse(&item.path) else {
                continue;
            };
            let Ok(canonical) = self.backend.resolve(&reg_path) else {
                continue;
            };
            let Ok(wide) = parse_escaped_utf16(name) else {
                continue;
            };
            let dedup_key = (canonical.clone(), canonical_fold(&wide));
            if !seen.insert(dedup_key) {
                continue;
            }
            let Ok(raw) = self.backend.raw.read_value(&canonical, &wide) else {
                continue;
            };
            let Some(updated_data) =
                replace_string_value_data(&raw.data, find, replace, case_sensitive)
            else {
                continue;
            };
            let before = regis_d2d::ui::presentation::value_preview(&raw.data);
            let after = regis_d2d::ui::presentation::value_preview(&updated_data);
            previews.push(ReplacePreviewItem {
                path: item.path.clone(),
                value_name: name.clone(),
                reg_type: raw.data.reg_type(),
                before,
                after,
            });
            operations.push(WriteOperation::SetValue {
                path: canonical,
                value: RawValue {
                    name: raw.name,
                    data: updated_data,
                },
            });
        }
        Ok((previews, operations))
    }

    pub(super) fn preview_find_replace(
        &mut self,
        state: &mut UiState,
        find: &str,
        replace: &str,
        case_sensitive: bool,
        targets: &[SearchSelectionItem],
    ) -> AppResult<()> {
        let (previews, _) = self.compute_find_replace(find, replace, case_sensitive, targets)?;
        state.find_replace.preview = previews;
        state.find_replace.error = None;
        Ok(())
    }

    pub(super) fn apply_find_replace(
        &mut self,
        state: &mut UiState,
        find: &str,
        replace: &str,
        case_sensitive: bool,
        targets: &[SearchSelectionItem],
    ) -> AppResult<()> {
        if self.writes.pipeline.is_read_only() {
            return Err(RegError::ReadOnlyLocked.into());
        }
        let (previews, operations) =
            self.compute_find_replace(find, replace, case_sensitive, targets)?;
        state.find_replace.preview = previews;
        if operations.is_empty() {
            self.toast(state, "没有可替换的字符串值".into(), false);
            return Ok(());
        }
        self.request_operations(state, operations, CallerKind::Gui)
    }

    pub(super) fn copy_subkey(&mut self, state: &mut UiState, path: &str) -> AppResult<()> {
        let reg_path = RegPath::parse(path)?;
        if reg_path.subkey().is_empty() {
            return Err(RegError::InvalidPath("不能复制根配置单元".into()).into());
        }
        let canonical = self.backend.resolve(&reg_path)?;
        let captured = regis_core::RegBackend::capture(
            self.router.as_ref(),
            std::slice::from_ref(&canonical),
        )?;
        let key_count = captured.keys.len();
        let val_count: usize = captured.keys.iter().map(|k| k.values.len()).sum();
        let leaf = reg_path.leaf().to_owned();
        self.internal_clipboard = Some(InternalClipboard::Key {
            source_root: canonical,
            source_leaf: leaf.clone(),
            captured: Box::new(captured),
        });
        state.internal_clipboard = Some(ClipboardItemKind::Key);
        self.host_actions.push(HostAction::Copy(path.to_owned()));
        self.toast(
            state,
            format!("已复制子键「{leaf}」（{key_count} 个键，{val_count} 个值）"),
            false,
        );
        Ok(())
    }

    pub(super) fn copy_values(
        &mut self,
        state: &mut UiState,
        path: &str,
        names: &[String],
    ) -> AppResult<()> {
        if names.is_empty() {
            return Ok(());
        }
        let reg_path = RegPath::parse(path)?;
        let canonical = self.backend.resolve(&reg_path)?;
        let mut raw_values = Vec::with_capacity(names.len());
        let mut text_lines = Vec::with_capacity(names.len());
        for name in names {
            let wide = parse_escaped_utf16(name)?;
            let raw = self.backend.raw.read_value(&canonical, &wide)?;
            let preview = regis_d2d::ui::presentation::value_preview(&raw.data);
            text_lines.push(preview);
            raw_values.push(raw);
        }
        let count = raw_values.len();
        self.internal_clipboard = Some(InternalClipboard::Values(raw_values));
        state.internal_clipboard = Some(ClipboardItemKind::Values(count));
        self.host_actions
            .push(HostAction::Copy(text_lines.join("\r\n")));
        self.toast(state, format!("已复制 {count} 个值到剪贴板"), false);
        Ok(())
    }

    pub(super) fn paste_to_key(&mut self, state: &mut UiState, target_path: &str) -> AppResult<()> {
        if self.writes.pipeline.is_read_only() {
            return Err(RegError::ReadOnlyLocked.into());
        }
        let Some(clipboard) = self.internal_clipboard.clone() else {
            self.toast(state, "剪贴板为空，请先复制子键或值".into(), false);
            return Ok(());
        };
        let target_reg = RegPath::parse(target_path)?;
        let target_canonical = self.backend.resolve(&target_reg)?;

        let operations = match clipboard {
            InternalClipboard::Key {
                source_root,
                source_leaf,
                captured,
            } => {
                let existing: BTreeSet<Vec<u16>> = self
                    .backend
                    .list_subkeys(&target_reg)?
                    .into_iter()
                    .filter_map(|node| parse_escaped_utf16(node.path.leaf()).ok())
                    .map(|u| canonical_fold(&u))
                    .collect();
                let dest_leaf = unique_copy_name(&source_leaf, |cand| {
                    let units: Vec<u16> = cand.encode_utf16().collect();
                    existing.contains(&canonical_fold(&units))
                });
                let dest_root =
                    target_canonical.join(&dest_leaf.encode_utf16().collect::<Vec<_>>())?;
                let mut ops = Vec::new();
                // captured.keys is canonically sorted parent-before-child.
                for key_img in &captured.keys {
                    let suffix = &key_img.path.subkey[source_root.subkey.len()..];
                    let new_path = CanonicalPath {
                        subkey: [dest_root.subkey.as_slice(), suffix].concat(),
                        ..dest_root.clone()
                    };
                    ops.push(WriteOperation::CreateKey {
                        path: new_path.clone(),
                    });
                    for value in &key_img.values {
                        ops.push(WriteOperation::SetValue {
                            path: new_path.clone(),
                            value: value.clone(),
                        });
                    }
                }
                ops
            }
            InternalClipboard::Values(raw_values) => {
                let mut existing: BTreeSet<Vec<u16>> = self
                    .backend
                    .list_values(&target_reg)?
                    .into_iter()
                    .filter_map(|v| parse_escaped_utf16(&v.name).ok())
                    .map(|u| canonical_fold(&u))
                    .collect();
                let mut ops = Vec::with_capacity(raw_values.len());
                for raw in raw_values {
                    let base = escape_utf16(&raw.name);
                    let dest_name = unique_copy_name(&base, |cand| {
                        let units: Vec<u16> = cand.encode_utf16().collect();
                        existing.contains(&canonical_fold(&units))
                    });
                    let dest_wide: Vec<u16> = dest_name.encode_utf16().collect();
                    existing.insert(canonical_fold(&dest_wide));
                    ops.push(WriteOperation::SetValue {
                        path: target_canonical.clone(),
                        value: RawValue {
                            name: dest_wide,
                            data: raw.data,
                        },
                    });
                }
                ops
            }
        };

        if operations.is_empty() {
            return Ok(());
        }
        self.request_operations(state, operations, CallerKind::Gui)
    }

    pub(super) fn sync_search_results_after_write(&self, state: &mut UiState) {
        if state.search_results.is_empty() {
            return;
        }
        let mut new_results = Vec::with_capacity(state.search_results.len());
        let mut new_keys = BTreeSet::new();
        let mut new_checked = BTreeSet::new();
        let mut old_to_new: BTreeMap<usize, usize> = BTreeMap::new();

        for (old_idx, mut row) in state.search_results.drain(..).enumerate() {
            let is_key = state.search_key_results.contains(&old_idx);
            let Ok(reg_path) = RegPath::parse(&row.path) else {
                continue;
            };
            let Ok(canonical) = self.backend.resolve(&reg_path) else {
                continue;
            };
            if is_key {
                if self.backend.raw.get_key_meta(&canonical).is_err() {
                    continue;
                }
            } else {
                let Ok(wide) = parse_escaped_utf16(&row.name) else {
                    continue;
                };
                let Ok(raw) = self.backend.raw.read_value(&canonical, &wide) else {
                    continue;
                };
                row.reg_type = raw.data.reg_type();
                row.preview = regis_d2d::ui::presentation::value_preview(&raw.data);
            }
            let new_idx = new_results.len();
            old_to_new.insert(old_idx, new_idx);
            if is_key {
                new_keys.insert(new_idx);
            }
            if state.search_checked.contains(&old_idx) {
                new_checked.insert(new_idx);
            }
            new_results.push(row);
        }
        state.search_results = new_results;
        state.search_key_results = new_keys;
        state.search_checked = new_checked;
        state.search_selected = state
            .search_selected
            .and_then(|old| old_to_new.get(&old).copied());
        state.search_anchor = state
            .search_anchor
            .and_then(|old| old_to_new.get(&old).copied());
    }
}
