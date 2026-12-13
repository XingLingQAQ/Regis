#![deny(unsafe_op_in_unsafe_fn)]

pub mod app_icons;
pub mod backend;
pub mod cli;
pub mod controller;
mod deadline;
pub mod error;
#[cfg(windows)]
pub mod gui;
pub mod import;
pub mod journal;
pub mod platform;
pub mod reader;
pub mod reg_file;
pub mod service;
pub mod stdio;
pub mod wake;

pub use error::{AppError, AppResult};
