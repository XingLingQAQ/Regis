#[derive(Debug, thiserror::Error)]
pub enum D2dError {
    #[cfg(windows)]
    #[error("D2D_SYS_001: Windows graphics operation failed: {0}")]
    Windows(#[from] windows::core::Error),
    #[cfg(windows)]
    #[error("D2D_SYS_002: {stage} initialization failed: {source}")]
    Initialization {
        stage: &'static str,
        #[source]
        source: windows::core::Error,
    },
    #[cfg(windows)]
    #[error("D2D_SYS_003: both default ({default}) and software ({software}) targets failed")]
    RenderTarget {
        default: windows::core::Error,
        #[source]
        software: windows::core::Error,
    },
    #[cfg(windows)]
    #[error("D2D_SYS_006: drawing failed ({drawing}); EndDraw also failed ({end_draw})")]
    Frame {
        drawing: Box<D2dError>,
        #[source]
        end_draw: windows::core::Error,
    },
    #[error("D2D_SYS_007: no installed font from the {0} font stack")]
    MissingFont(&'static str),
    #[error("D2D_SYS_008: DirectWrite did not return the system font collection")]
    MissingFontCollection,
    #[error("D2D_VAL_001: surface dimensions and DPI must be positive and finite")]
    InvalidSurfaceSize,
    #[error("D2D_VAL_002: text style is not in the Regis font scale")]
    UnsupportedTextStyle,
    #[error("D2D_VAL_003: clip stack is unbalanced")]
    UnbalancedClips,
    #[error("D2D_VAL_004: PNG export requires a WIC offscreen surface")]
    NotOffscreen,
    #[error("D2D_VAL_006: invalid icon path at byte {0}")]
    InvalidIconPath(usize),
    #[error("D2D_VAL_005: a Windows string contains an interior NUL")]
    InteriorNul,
    #[error("D2D_SYS_009: {primary}; cleanup also failed: {cleanup}")]
    Cleanup {
        primary: Box<D2dError>,
        #[source]
        cleanup: Box<D2dError>,
    },
    #[error("D2D_SYS_004: WIC did not return a PNG frame")]
    MissingEncoderFrame,
    #[error("D2D_SYS_005: window callback panicked: {0}")]
    CallbackPanic(String),
}

pub type Result<T> = std::result::Result<T, D2dError>;

#[cfg(windows)]
pub(crate) fn merge_results(primary: Result<()>, cleanup: Result<()>) -> Result<()> {
    match (primary, cleanup) {
        (Ok(()), result) | (result, Ok(())) => result,
        (Err(primary), Err(cleanup)) => Err(D2dError::Cleanup {
            primary: Box::new(primary),
            cleanup: Box::new(cleanup),
        }),
    }
}
