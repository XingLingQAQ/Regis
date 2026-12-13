use crate::{
    CancellationToken, RegistryReader,
    capture::capture_read,
    overlay::{MetadataChange, OverlayDiff, diff_states},
    util::fold,
};
use regis_core::{
    CanonicalPath, RegError, RegResult,
    tx::{CapturedState, WriteOperation},
};
use std::{io::Write, sync::Arc};

#[derive(Debug, Clone)]
pub struct NoiseRule {
    pub root: CanonicalPath,
    pub value_prefix: Option<Vec<u16>>,
    pub label: String,
}
impl NoiseRule {
    pub fn windows_defaults(user_root: &CanonicalPath) -> RegResult<Vec<Self>> {
        [
            (
                r"Software\Microsoft\Windows\CurrentVersion\Explorer\UserAssist",
                "UserAssist",
            ),
            (
                r"Software\Microsoft\Windows\CurrentVersion\Explorer\RecentDocs",
                "Recent documents",
            ),
            (
                r"Software\Microsoft\Windows\CurrentVersion\Explorer\ComDlg32",
                "File dialogs",
            ),
            (
                r"Software\Classes\Local Settings\Software\Microsoft\Windows\Shell\MuiCache",
                "MUI cache",
            ),
        ]
        .into_iter()
        .map(|(path, label)| {
            Ok(Self {
                root: user_root.join(&path.encode_utf16().collect::<Vec<_>>())?,
                value_prefix: None,
                label: label.into(),
            })
        })
        .collect()
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedChange {
    pub operation: WriteOperation,
    pub collapsed_by: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedMetadataChange {
    pub change: MetadataChange,
    pub collapsed_by: Option<String>,
}
#[derive(Debug, Clone, Copy)]
pub enum PatchDirection {
    Extract,
    Restore,
}
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SessionPatch {
    pub diff: OverlayDiff,
    pub before: CapturedState,
    pub after: CapturedState,
    pub warnings: Vec<String>,
}
struct CancelWriter<'a, W> {
    inner: W,
    cancel: &'a CancellationToken,
}
impl<W: Write> Write for CancelWriter<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if self.cancel.is_cancelled() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "session export cancelled",
            ));
        }
        self.inner.write(bytes)
    }
    fn write_all(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        if self.cancel.is_cancelled() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "session export cancelled",
            ));
        }
        self.inner.write_all(bytes)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}
pub struct SessionRecorder {
    backend: Arc<dyn RegistryReader>,
    baseline: CapturedState,
    current: CapturedState,
    changes: Vec<RecordedChange>,
    metadata_changes: Vec<RecordedMetadataChange>,
    noise: Vec<NoiseRule>,
    cancel: CancellationToken,
    #[cfg(windows)]
    live: Option<LiveNotifications>,
}
#[cfg(windows)]
struct LiveNotifications {
    watchers: Vec<crate::KeyWatcher>,
    events: std::sync::mpsc::Receiver<crate::watcher::WatchEvent>,
    deleted: std::collections::BTreeSet<CanonicalPath>,
}
impl SessionRecorder {
    pub fn baseline(
        backend: Arc<dyn RegistryReader>,
        roots: &[CanonicalPath],
        noise: Vec<NoiseRule>,
        cancel: CancellationToken,
    ) -> RegResult<Self> {
        let baseline = capture_read(backend.as_ref(), roots, &cancel)?;
        if !baseline.losses.is_empty() {
            return Err(RegError::Unsupported(
                "recording requires a complete baseline".into(),
            ));
        }
        Ok(Self {
            backend,
            current: baseline.clone(),
            baseline,
            changes: vec![],
            metadata_changes: vec![],
            noise,
            cancel,
            #[cfg(windows)]
            live: None,
        })
    }
    #[cfg(windows)]
    pub fn start(
        roots: &[CanonicalPath],
        noise: Vec<NoiseRule>,
        cancel: CancellationToken,
    ) -> RegResult<Self> {
        let (sender, events) = std::sync::mpsc::channel();
        let mut watchers = Vec::new();
        for root in roots {
            cancel.check()?;
            watchers.push(crate::KeyWatcher::start(root.clone(), sender.clone())?);
        }
        drop(sender);
        let backend = Arc::new(crate::Win32Backend::new().with_cancellation(cancel.clone()));
        let mut recorder = Self::baseline(backend, roots, noise, cancel)?;
        recorder.live = Some(LiveNotifications {
            watchers,
            events,
            deleted: Default::default(),
        });
        Ok(recorder)
    }
    #[cfg(windows)]
    pub fn poll(&mut self, timeout: std::time::Duration) -> RegResult<usize> {
        self.cancel.check()?;
        let live = self
            .live
            .as_mut()
            .ok_or_else(|| RegError::Unsupported("recorder has no live notifications".into()))?;
        let mut wait = timeout.min(std::time::Duration::from_millis(100));
        let mut paths = Vec::new();
        let mut disconnected = false;
        loop {
            self.cancel.check()?;
            match live.events.recv_timeout(wait) {
                Ok(event) => {
                    if event.change == crate::watcher::WatchChange::KeyDeleted {
                        live.deleted.insert(event.path.clone());
                    }
                    paths.push(event.path);
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => break,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    disconnected = true;
                    break;
                }
            }
            wait = std::time::Duration::ZERO;
        }
        self.cancel.check()?;
        paths.sort();
        paths.dedup();
        let before = self.changes.len();
        for path in paths {
            self.observe(&path)?;
        }
        let live = self.live.as_mut().expect("live recorder");
        for watcher in &mut live.watchers {
            watcher.check()?;
        }
        if disconnected {
            if live.deleted.len() != self.baseline.roots.len() {
                return Err(RegError::Io(std::io::Error::new(
                    std::io::ErrorKind::BrokenPipe,
                    "registry notification workers disconnected",
                )));
            }
            self.live = None;
        }
        Ok(self.changes.len() - before)
    }
    #[cfg(windows)]
    pub fn stop_notifications(&mut self) -> RegResult<()> {
        if let Some(live) = self.live.take() {
            let mut first_error = None;
            for watcher in live.watchers {
                if let Err(error) = watcher.stop() {
                    first_error.get_or_insert(error);
                }
            }
            let pending: std::collections::BTreeSet<_> =
                live.events.try_iter().map(|event| event.path).collect();
            for path in pending {
                self.observe(&path)?;
            }
            if let Some(error) = first_error {
                return Err(error);
            }
        }
        Ok(())
    }
    /// Notifications are invalidations; transient writes between snapshots are not recoverable.
    pub fn observe(&mut self, path: &CanonicalPath) -> RegResult<()> {
        self.cancel.check()?;
        if !self.baseline.roots.iter().any(|root| path.is_within(root)) {
            return Err(RegError::InvalidPath(
                "notification lies outside the recording roots".into(),
            ));
        }
        let update = capture_read(
            self.backend.as_ref(),
            std::slice::from_ref(path),
            &self.cancel,
        )?;
        if !update.losses.is_empty() {
            return Err(RegError::Unsupported(
                "recording update is incomplete".into(),
            ));
        }
        let mut next = self.current.clone();
        next.keys.retain(|k| !k.path.is_within(path));
        next.keys.extend(update.keys);
        let mut ancestor = path.parent();
        while let Some(parent) = ancestor {
            if let Some(image) = next.keys.iter_mut().find(|k| k.path == parent) {
                self.cancel.check()?;
                let meta = self.backend.get_key_meta(&parent)?;
                image.last_write_time = Some(meta.last_write_filetime);
                image.class_name = meta.class_name;
            }
            ancestor = parent.parent();
        }
        next.normalize()?;
        let diff = diff_states(&self.current, &next)?;
        for operation in diff.operations {
            let collapsed_by = self
                .noise
                .iter()
                .find(|rule| {
                    operation.paths().iter().any(|p| p.is_within(&rule.root))
                        && match (&rule.value_prefix, &operation) {
                            (None, _) => true,
                            (Some(prefix), WriteOperation::SetValue { value, .. }) => {
                                fold(&value.name).starts_with(&fold(prefix))
                            }
                            (Some(prefix), WriteOperation::DeleteValue { name, .. }) => {
                                fold(name).starts_with(&fold(prefix))
                            }
                            _ => false,
                        }
                })
                .map(|r| r.label.clone());
            self.changes.push(RecordedChange {
                operation,
                collapsed_by,
            });
        }
        for change in diff.metadata {
            let collapsed_by = self
                .noise
                .iter()
                .find(|rule| change.path.is_within(&rule.root) && rule.value_prefix.is_none())
                .map(|r| r.label.clone());
            self.metadata_changes.push(RecordedMetadataChange {
                change,
                collapsed_by,
            });
        }
        self.current = next;
        Ok(())
    }
    pub fn changes(&self) -> &[RecordedChange] {
        &self.changes
    }
    pub fn metadata_changes(&self) -> &[RecordedMetadataChange] {
        &self.metadata_changes
    }
    pub fn snapshot(&self) -> &CapturedState {
        &self.current
    }
    pub fn patch(&self, direction: PatchDirection) -> RegResult<SessionPatch> {
        self.cancel.check()?;
        let (before, after) = match direction {
            PatchDirection::Extract => (&self.baseline, &self.current),
            PatchDirection::Restore => (&self.current, &self.baseline),
        };
        let diff = diff_states(before, after)?;
        let mut warnings = Vec::new();
        for path in diff
            .operations
            .iter()
            .flat_map(WriteOperation::paths)
            .chain(diff.metadata.iter().map(|m| &m.path))
        {
            if path.components().any(|p| {
                [
                    "SharedDLLs",
                    "COM",
                    "CLSID",
                    "Interface",
                    "TypeLib",
                    "AppID",
                    "Uninstall",
                ]
                .iter()
                .any(|n| fold(p) == fold(&n.encode_utf16().collect::<Vec<_>>()))
            }) {
                let warning =
                    format!("Shared DLL/COM/Uninstall data may affect other applications: {path}");
                if !warnings.contains(&warning) {
                    warnings.push(warning);
                }
            }
        }
        Ok(SessionPatch {
            diff,
            before: before.clone(),
            after: after.clone(),
            warnings,
        })
    }
    pub fn export(&self, direction: PatchDirection, writer: impl Write) -> RegResult<()> {
        let mut writer = CancelWriter {
            inner: writer,
            cancel: &self.cancel,
        };
        serde_json::to_writer_pretty(&mut writer, &self.patch(direction)?)?;
        writer.flush()?;
        Ok(())
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::{
        MemoryBackend,
        watcher::{WatchChange, WatchEvent},
    };
    use regis_core::{CanonicalRoot, RegView};
    use std::{sync::mpsc, time::Duration};

    #[test]
    fn poll_records_deleted_root_before_normal_close() {
        use regis_core::RegBackend;
        let root = CanonicalPath::new(
            CanonicalRoot::Hklm,
            RegView::Bits64,
            "Fixture".encode_utf16().collect(),
        )
        .unwrap();
        let memory = Arc::new(MemoryBackend::new());
        memory.create_key(&root).unwrap();
        let mut recorder = SessionRecorder::baseline(
            memory.clone(),
            std::slice::from_ref(&root),
            vec![],
            CancellationToken::new(),
        )
        .unwrap();
        memory.delete_key_tree(&root).unwrap();
        let (sender, events) = mpsc::channel();
        sender
            .send(WatchEvent {
                path: root,
                timestamp_filetime: 0,
                change: WatchChange::KeyDeleted,
            })
            .unwrap();
        drop(sender);
        recorder.live = Some(LiveNotifications {
            watchers: vec![],
            events,
            deleted: Default::default(),
        });
        assert_eq!(recorder.poll(Duration::ZERO).unwrap(), 1);
        assert!(recorder.snapshot().keys.is_empty());
        assert!(recorder.stop_notifications().is_ok());
    }

    #[test]
    fn poll_reports_disconnection_even_with_a_queued_event() {
        for queued in [false, true] {
            let root = CanonicalPath::new(CanonicalRoot::Hklm, RegView::Bits64, vec![]).unwrap();
            let mut recorder = SessionRecorder::baseline(
                Arc::new(MemoryBackend::new()),
                std::slice::from_ref(&root),
                vec![],
                CancellationToken::new(),
            )
            .unwrap();
            let (sender, events) = mpsc::channel();
            if queued {
                sender
                    .send(WatchEvent {
                        path: root,
                        timestamp_filetime: 0,
                        change: WatchChange::SubtreeInvalidated,
                    })
                    .unwrap();
            }
            drop(sender);
            recorder.live = Some(LiveNotifications {
                watchers: vec![],
                events,
                deleted: Default::default(),
            });
            assert!(
                matches!(
                    recorder.poll(Duration::ZERO),
                    Err(RegError::Io(error)) if error.kind() == std::io::ErrorKind::BrokenPipe
                ),
                "queued event: {queued}"
            );
            assert!(recorder.changes().is_empty());
        }
    }
}
