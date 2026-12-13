use super::*;
use regis_backend::session::{PatchDirection, SessionPatch};
use std::io::Write;

#[derive(serde::Serialize, serde::Deserialize)]
struct SavedRecording {
    started_ms: u64,
    duration_ms: u64,
    patch: SessionPatch,
}
impl SavedRecording {
    fn view(&self) -> Recording {
        let mut changes: Vec<_> = self
            .patch
            .diff
            .operations
            .iter()
            .map(|op| background::snapshot_change(&self.patch.before, op))
            .collect();
        changes.extend(
            self.patch
                .diff
                .metadata
                .iter()
                .filter(|m| m.before.is_some() && m.after.is_some())
                .map(|m| PreviewChange {
                    target: Some(ResultTarget::key(&m.path)),
                    path: m.path.to_string(),
                    name: "元数据".into(),
                    before: m.before.as_ref().map(|k| format!("{:?}", k.acl)),
                    after: m.after.as_ref().map(|k| format!("{:?}", k.acl)),
                    tier: Shield::new().assess_all([&m.path]).tier,
                }),
        );
        Recording {
            time: regis_core::decoder::decode_filetime(
                self.started_ms
                    .saturating_add(11_644_473_600_000)
                    .saturating_mul(10_000),
            ),
            duration_ms: self.duration_ms,
            changes,
        }
    }
}
impl AppController<'_> {
    pub(super) fn open_recordings(&mut self, state: &mut UiState) -> AppResult<()> {
        let directory = self.directory.join("recordings");
        std::fs::create_dir_all(&directory)?;
        let mut recordings = Vec::new();
        let mut skipped = 0;
        for entry in std::fs::read_dir(directory)? {
            let Ok(entry) = entry else {
                skipped += 1;
                continue;
            };
            let path = entry.path();
            if !path.extension().is_some_and(|e| e == "json") {
                continue;
            }
            let saved = entry
                .file_type()
                .ok()
                .filter(|t| t.is_file())
                .and_then(|_| std::fs::read(&path).ok())
                .and_then(|bytes| serde_json::from_slice::<SavedRecording>(&bytes).ok())
                .filter(|saved| {
                    saved
                        .started_ms
                        .checked_add(11_644_473_600_000)
                        .and_then(|ms| ms.checked_mul(10_000))
                        .is_some()
                });
            if let Some(saved) = saved {
                recordings.push((entry.file_name(), saved));
            } else {
                skipped += 1;
            }
        }
        if skipped > 0 {
            self.toast(
                state,
                format!("已跳过 {skipped} 份损坏或无法读取的录制"),
                false,
            );
        }
        recordings.sort_by(|a, b| {
            b.1.started_ms
                .cmp(&a.1.started_ms)
                .then_with(|| b.0.cmp(&a.0))
        });
        state.recordings = recordings.iter().map(|(_, saved)| saved.view()).collect();
        state.recording_selected = None;
        state.open_modal(ActiveModal::Recordings);
        Ok(())
    }

    /// Manual stop and window shutdown share the same final snapshot and commit.
    /// Keep the recorder and clock intact until the file has been durably written.
    pub(super) fn persist_recording(&mut self) -> AppResult<()> {
        if let Some(recorder) = &mut self.recorder {
            #[cfg(windows)]
            {
                self.recording_generation = self.recording_generation.wrapping_add(1);
                for watcher in self.recording_watchers.drain(..) {
                    watcher.stop()?;
                }
            }
            // A queued notification may still be in the UI channel after stop.
            // Observe *all* roots here instead of relying on delivery order.
            for root in recorder.snapshot().roots.clone() {
                recorder.observe(&root)?;
            }
            let (started_ms, started) = self
                .recording_started
                .ok_or_else(|| AppError::Operation("Active recording clock missing".into()))?;
            let saved = SavedRecording {
                started_ms,
                duration_ms: started.elapsed().as_millis() as u64,
                patch: recorder.patch(PatchDirection::Extract)?,
            };
            let directory = self.directory.join("recordings");
            std::fs::create_dir_all(&directory)?;
            let nonce = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(std::io::Error::other)?
                .as_nanos();
            let path = directory.join(format!("{started_ms}-{nonce}.json"));
            let temporary = path.with_extension("tmp");
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temporary)?;
            let write = (|| -> AppResult<()> {
                file.write_all(&serde_json::to_vec_pretty(&saved)?)?;
                file.sync_all()?;
                drop(file);
                std::fs::rename(&temporary, &path)?;
                Ok(())
            })();
            if let Err(error) = write {
                let _ = std::fs::remove_file(&temporary);
                return Err(error);
            }
            self.recorder = None;
            self.recording_started = None;
        }
        Ok(())
    }

    pub(super) fn toggle_record(&mut self, state: &mut UiState) -> AppResult<()> {
        if self.recorder.is_some() {
            self.persist_recording()?;
            state.recording = false;
            if let Err(error) = self.open_recordings(state) {
                self.toast(state, format!("录制已保存，但无法刷新列表：{error}"), false);
            } else if !state.recordings.is_empty() {
                state.recording_selected = Some(0);
            }
        } else {
            let root = self.backend.resolve(&RegPath::parse(state.path())?)?;
            let recorder = SessionRecorder::baseline(
                self.backend.raw.clone(),
                std::slice::from_ref(&root),
                vec![],
                CancellationToken::new(),
            )?;
            #[cfg(windows)]
            if self.windows_watch && self.overlay.is_none() && self.remote.is_none() {
                self.recording_generation = self.recording_generation.wrapping_add(1);
                let generation = self.recording_generation;
                let (tx, rx) = mpsc::channel();
                let watcher = regis_backend::KeyWatcher::start(root, tx)?;
                self.spawn(move |sender| {
                    for event in rx {
                        background::deliver(
                            &sender,
                            BackgroundEvent::Watch(event, generation, true),
                        );
                    }
                })?;
                self.recording_watchers.push(watcher);
            }
            let started_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(std::io::Error::other)?
                .as_millis() as u64;
            self.recording_started = Some((started_ms, std::time::Instant::now()));
            self.recorder = Some(recorder);
            state.recording = true;
        }
        Ok(())
    }
}
