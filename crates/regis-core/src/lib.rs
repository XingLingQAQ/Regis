#![forbid(unsafe_code)]

pub mod app_footprint;
pub mod backend;
pub mod commands;
pub mod decoder;
pub mod error;
pub mod journal;
pub mod model;
pub mod path;
pub mod pipeline;
pub mod recipes;
pub mod reg_format;
pub mod shield;
pub mod snapshot;
pub mod tx;

pub use app_footprint::{
    AppEntry, AppFilterQuery, AppFilterTarget, AppFootprintCategory, AppFootprintItem,
    AppFootprintSummary, AppScanProgress, AppScope, MatchConfidence,
};
pub use backend::{RegBackend, RegReadBackend};
pub use error::{RegError, RegResult};
pub use model::{Hive, RegType, RegValue, RegValueData};
pub use path::{CanonicalPath, CanonicalRoot, RegPath, RegView, RemoteRoot};
