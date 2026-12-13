mod app_footprint;
mod bloat;
mod dead_reference;
mod registry_index;
mod registry_index_db;
pub use app_footprint::{AppCatalog, AppFootprintCollector, AppScanRoots};
pub use bloat::{BloatAnalyzer, BloatEntry, BloatScanReport};
pub use crate::traversal::SkippedScanEntry;
pub use dead_reference::{
    DeadReference, DeadReferenceLinter, DeadReferenceScanReport, DeadReferenceStatus, FileStatus,
    HostEnvironment, ReferenceEnvironment, ResolvedFileTarget, classify_local_value_target,
    classify_value_target, command_line_args, executable_candidates,
    resolve_local_value_file_target, resolve_value_file_target,
};
pub use registry_index::{
    IndexPhase, IndexProgress, IndexedKeyEntry, REGISTRY_INDEX_SCHEMA_VERSION, RegistryIndex,
    RegistryIndexer, default_index_cache_path,
};
pub use registry_index_db::{
    IndexMeta, REGISTRY_INDEX_DB_SCHEMA_VERSION, RegistryIndexDb, default_index_db_path,
    remove_legacy_json_cache, replace_db_file,
};
