#[cfg(windows)]
pub mod app_filter_view;
#[cfg(windows)]
pub mod app_view;
#[cfg(windows)]
pub mod bottom_dock;
#[cfg(windows)]
pub mod clipboard_banner;
mod command_palette;
#[cfg(windows)]
mod confirmation_view;
#[cfg(windows)]
mod diagnostic_views;
pub mod draft;
#[cfg(windows)]
mod drawer_views;
#[cfg(windows)]
use widgets::empty_state;
#[cfg(windows)]
pub mod inspector;
pub mod interaction;
#[cfg(windows)]
pub mod mcp_pane;
#[cfg(windows)]
mod modal_views;
pub mod motion;
#[cfg(windows)]
pub mod navbar;
#[cfg(windows)]
pub mod overlays;
pub mod presentation;
#[cfg(windows)]
mod preview_views;
#[cfg(windows)]
use widgets::painter as primitives;
pub mod sample;
#[cfg(windows)]
pub mod sidebar;
pub mod state;
#[cfg(windows)]
pub mod status_bar;
pub use widgets::text_input;
#[cfg(windows)]
pub mod titlebar;
pub use widgets::tooltip;
#[cfg(windows)]
mod key_header;
#[cfg(windows)]
mod recording_view;
#[cfg(windows)]
mod search_view;
#[cfg(windows)]
pub mod value_table;
pub mod widgets;

#[cfg(windows)]
pub use app_view::{RegisView, render};
pub use draft::*;
#[cfg(windows)]
pub use primitives::FontStyle;
pub use state::*;

#[cfg(test)]
mod tests;
