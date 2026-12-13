//! Canonical, lossless registry adapters. Application writes belong in WritePipeline.
//! Captures are live reads, not atomic snapshots. Cancellation never implies rollback.
#![deny(unsafe_op_in_unsafe_fn)]

pub mod cancel;
pub mod capture;
pub mod diagnostics;
pub mod memory;
pub mod offline;
pub mod overlay;
pub mod reader;
pub use reader::RegistryReader;
#[cfg(windows)]
pub mod native_nt;
#[cfg(windows)]
pub mod remote;
pub mod search;
mod security;
pub mod session;
mod traversal;
mod util;
#[cfg(windows)]
pub mod watcher;
#[cfg(windows)]
pub mod win32;
#[cfg(windows)]
mod windows;

pub use cancel::CancellationToken;
pub use diagnostics::{
    AppCatalog, AppFootprintCollector, AppScanRoots, BloatAnalyzer, BloatScanReport,
    DeadReferenceLinter, DeadReferenceScanReport, IndexMeta, IndexPhase, IndexProgress,
    IndexedKeyEntry, REGISTRY_INDEX_DB_SCHEMA_VERSION, REGISTRY_INDEX_SCHEMA_VERSION,
    RegistryIndex, RegistryIndexDb, RegistryIndexer, ResolvedFileTarget, SkippedScanEntry,
    classify_local_value_target, classify_value_target, default_index_cache_path,
    default_index_db_path, remove_legacy_json_cache, resolve_local_value_file_target,
    resolve_value_file_target,
};
pub use memory::{KeyFlags, MemoryBackend};
#[cfg(windows)]
pub use native_nt::NativeNtBackend;
pub use offline::{HiveParser, HiveRole, OfflineHiveBackend, RegfParser};
pub use overlay::OverlayBackend;
#[cfg(windows)]
pub use remote::RemoteBackend;
pub use search::{ParallelSearcher, SearchSummary};
pub use session::SessionRecorder;
#[cfg(windows)]
pub use watcher::KeyWatcher;
#[cfg(windows)]
pub use win32::{
    BackupPrivileges, Win32Backend, detect_privilege_level, try_detect_privilege_level,
};
