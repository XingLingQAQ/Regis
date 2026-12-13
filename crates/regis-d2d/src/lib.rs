// windows::core::implement expands to ::windows_core paths. Re-export the
// existing ABI types rather than introducing a second version of windows-core.
#[cfg(windows)]
extern crate self as windows_core;
#[cfg(windows)]
#[doc(hidden)]
pub use windows::core::{
    AsImpl, ComObject, ComObjectInner, ComObjectInterface, DYNAMIC_CAST_IID, GUID, HRESULT,
    IInspectable, IInspectable_Vtbl, IUnknown, IUnknownImpl, Interface, InterfaceRef,
    StaticComObject, imp,
};

#[cfg(windows)]
pub mod accessibility;
pub mod anim;
pub mod chrome;
pub mod diagnostics;
pub mod error;
pub mod layout;
pub mod theme;
pub mod ui;

#[cfg(windows)]
pub mod d2d;
#[cfg(windows)]
pub mod icons;
#[cfg(windows)]
pub mod window;

#[cfg(windows)]
pub use d2d::{
    D2dResources, DrawCtx, RenderMode, RenderSurface, TextAlign, TextStyle, render_offscreen_png,
};
pub use error::{D2dError, Result};
#[cfg(windows)]
pub use icons::IconKind;
pub use layout::{HitMap, HitRegion, Insets, Point, Rect, Size, WorkspaceLayout, WorkspaceOptions};
#[cfg(windows)]
pub use window::animations_enabled;
