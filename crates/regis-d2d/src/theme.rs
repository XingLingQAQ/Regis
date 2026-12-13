#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Color {
    pub const fn from_hex(rgb: u32) -> Self {
        Self {
            r: ((rgb >> 16) & 255) as f32 / 255.0,
            g: ((rgb >> 8) & 255) as f32 / 255.0,
            b: (rgb & 255) as f32 / 255.0,
            a: 1.0,
        }
    }

    pub const fn with_alpha(self, a: f32) -> Self {
        Self { a, ..self }
    }

    #[cfg(windows)]
    pub const fn to_d2d(self) -> windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F {
        windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F {
            r: self.r,
            g: self.g,
            b: self.b,
            a: self.a,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeMode {
    Light,
    Dark,
    HighContrast,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThemePalette {
    pub mica: Color,
    pub base: Color,
    pub card: Color,
    pub layer2: Color,
    pub stroke_card: Color,
    pub div: Color,
    pub div_soft: Color,
    pub ctrl: Color,
    pub ctrl_h: Color,
    pub ctrl_p: Color,
    pub ctrl_d: Color,
    pub ctrl_st: Color,
    pub ctrl_st_b: Color,
    pub field_b: Color,
    pub subtle_h: Color,
    pub subtle_p: Color,
    pub tx: Color,
    pub tx2: Color,
    pub tx3: Color,
    pub tx_d: Color,
    pub ac: Color,
    pub ac_h: Color,
    pub ac_p: Color,
    pub on_ac: Color,
    pub ac_d: Color,
    pub sel: Color,
    pub sel_h: Color,
    pub mark: Color,
    pub focus: Color,
    pub ok: Color,
    pub ok_bg: Color,
    pub warn: Color,
    pub warn_bg: Color,
    pub bad: Color,
    pub bad_bg: Color,
    pub info_bg: Color,
    pub t_str: Color,
    pub t_num: Color,
    pub t_bin: Color,
    pub t_sp: Color,
    pub tok_env: Color,
    pub tok_arg: Color,
    pub tok_q: Color,
    pub smoke: Color,
}

impl ThemePalette {
    pub const LIGHT: Self = Self {
        mica: Color::from_hex(0xE9ECF1),
        base: Color::from_hex(0xF7F7F7),
        card: Color::from_hex(0xFFFFFF),
        layer2: Color::from_hex(0xFBFBFB),
        stroke_card: Color::from_hex(0xE5E5E5),
        div: Color::from_hex(0xEAEAEA),
        div_soft: Color::from_hex(0xF2F2F2),
        ctrl: Color::from_hex(0xFFFFFF),
        ctrl_h: Color::from_hex(0xF9F9F9),
        ctrl_p: Color::from_hex(0xF5F5F5),
        ctrl_d: Color::from_hex(0xF5F5F5),
        ctrl_st: Color::from_hex(0x000000).with_alpha(0.075),
        ctrl_st_b: Color::from_hex(0x000000).with_alpha(0.18),
        field_b: Color::from_hex(0x868686),
        subtle_h: Color::from_hex(0x000000).with_alpha(0.045),
        subtle_p: Color::from_hex(0x000000).with_alpha(0.028),
        tx: Color::from_hex(0x1B1B1B),
        tx2: Color::from_hex(0x5D5D5D),
        tx3: Color::from_hex(0x6E6E6E),
        tx_d: Color::from_hex(0xA0A0A0),
        ac: Color::from_hex(0x005FB8),
        ac_h: Color::from_hex(0x196EBF),
        ac_p: Color::from_hex(0x3383CD),
        on_ac: Color::from_hex(0xFFFFFF),
        ac_d: Color::from_hex(0x000000).with_alpha(0.22),
        sel: Color::from_hex(0xE6EEF7),
        sel_h: Color::from_hex(0xDCE7F3),
        mark: Color::from_hex(0x005fb8).with_alpha(0.16),
        focus: Color::from_hex(0x1B1B1B),
        ok: Color::from_hex(0x0F7B0F),
        ok_bg: Color::from_hex(0xDFF6DD),
        warn: Color::from_hex(0x9D5D00),
        warn_bg: Color::from_hex(0xFFF4CE),
        bad: Color::from_hex(0xC42B1C),
        bad_bg: Color::from_hex(0xFDE7E9),
        info_bg: Color::from_hex(0xF6F6F6),
        t_str: Color::from_hex(0x005FB8),
        t_num: Color::from_hex(0x0F7B6C),
        t_bin: Color::from_hex(0x8764B8),
        t_sp: Color::from_hex(0x8A8A8A),
        tok_env: Color::from_hex(0x005FB8),
        tok_arg: Color::from_hex(0x5D5D5D),
        tok_q: Color::from_hex(0x8A8A8A),
        smoke: Color::from_hex(0x000000).with_alpha(0.3),
    };
    pub const DARK: Self = Self {
        mica: Color::from_hex(0x202020),
        base: Color::from_hex(0x1C1C1C),
        card: Color::from_hex(0x282828),
        layer2: Color::from_hex(0x2C2C2C),
        stroke_card: Color::from_hex(0x333333),
        div: Color::from_hex(0x353535),
        div_soft: Color::from_hex(0x303030),
        ctrl: Color::from_hex(0x2D2D2D),
        ctrl_h: Color::from_hex(0x323232),
        ctrl_p: Color::from_hex(0x272727),
        ctrl_d: Color::from_hex(0x2A2A2A),
        ctrl_st: Color::from_hex(0xffffff).with_alpha(0.09),
        ctrl_st_b: Color::from_hex(0xffffff).with_alpha(0.05),
        field_b: Color::from_hex(0x9A9A9A),
        subtle_h: Color::from_hex(0xffffff).with_alpha(0.06),
        subtle_p: Color::from_hex(0xffffff).with_alpha(0.04),
        tx: Color::from_hex(0xFFFFFF),
        tx2: Color::from_hex(0xCFCFCF),
        tx3: Color::from_hex(0xA8A8A8),
        tx_d: Color::from_hex(0x6E6E6E),
        ac: Color::from_hex(0x60CDFF),
        ac_h: Color::from_hex(0x5AB9E6),
        ac_p: Color::from_hex(0x50A5CE),
        on_ac: Color::from_hex(0x000000),
        ac_d: Color::from_hex(0xffffff).with_alpha(0.16),
        sel: Color::from_hex(0x2C3A45),
        sel_h: Color::from_hex(0x32424F),
        mark: Color::from_hex(0x60cdff).with_alpha(0.24),
        focus: Color::from_hex(0xFFFFFF),
        ok: Color::from_hex(0x6CCB5F),
        ok_bg: Color::from_hex(0x393D1B),
        warn: Color::from_hex(0xFCE100),
        warn_bg: Color::from_hex(0x433519),
        bad: Color::from_hex(0xFF99A4),
        bad_bg: Color::from_hex(0x442726),
        info_bg: Color::from_hex(0x2B2B2B),
        t_str: Color::from_hex(0x60CDFF),
        t_num: Color::from_hex(0x4CC2AE),
        t_bin: Color::from_hex(0xB69BE0),
        t_sp: Color::from_hex(0x9A9A9A),
        tok_env: Color::from_hex(0x60CDFF),
        tok_arg: Color::from_hex(0xB8B8B8),
        tok_q: Color::from_hex(0x8A8A8A),
        smoke: Color::from_hex(0x000000).with_alpha(0.5),
    };

    #[cfg(windows)]
    pub fn for_mode(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Light => Self::LIGHT,
            ThemeMode::Dark => Self::DARK,
            ThemeMode::HighContrast => Self::high_contrast(),
        }
    }

    #[cfg(windows)]
    pub fn system(preferred: ThemeMode) -> crate::Result<(ThemeMode, Self)> {
        let mode = if high_contrast_enabled()? {
            ThemeMode::HighContrast
        } else {
            preferred
        };
        Ok((mode, Self::for_mode(mode)))
    }

    #[cfg(windows)]
    pub fn high_contrast() -> Self {
        use windows::Win32::Graphics::Gdi::*;
        let color = |index| {
            let rgb = unsafe { GetSysColor(index) };
            Color::from_hex(((rgb & 255) << 16) | (rgb & 0xff00) | ((rgb >> 16) & 255))
        };
        let window = color(COLOR_WINDOW);
        let text = color(COLOR_WINDOWTEXT);
        let button = color(COLOR_BTNFACE);
        let button_text = color(COLOR_BTNTEXT);
        let disabled = color(COLOR_GRAYTEXT);
        let accent = color(COLOR_HIGHLIGHT);
        let on_accent = color(COLOR_HIGHLIGHTTEXT);
        Self {
            mica: window,
            base: window,
            card: window,
            layer2: window,
            stroke_card: button_text,
            div: button_text,
            div_soft: button_text,
            ctrl: button,
            ctrl_h: button,
            ctrl_p: button,
            ctrl_d: button,
            ctrl_st: button_text,
            ctrl_st_b: button_text,
            field_b: button_text,
            subtle_h: button,
            subtle_p: button,
            tx: text,
            tx2: text,
            tx3: text,
            tx_d: disabled,
            ac: accent,
            ac_h: accent,
            ac_p: accent,
            on_ac: on_accent,
            ac_d: disabled,
            sel: accent,
            sel_h: accent,
            mark: accent,
            focus: text,
            ok: text,
            ok_bg: window,
            warn: text,
            warn_bg: window,
            bad: text,
            bad_bg: window,
            info_bg: window,
            t_str: text,
            t_num: text,
            t_bin: text,
            t_sp: text,
            tok_env: text,
            tok_arg: text,
            tok_q: text,
            smoke: window.with_alpha(0.0),
        }
    }
}

#[cfg(windows)]
pub(crate) struct SystemTheme {
    preferred: ThemeMode,
    pub current: (ThemeMode, ThemePalette),
}

#[cfg(windows)]
impl SystemTheme {
    pub fn new(preferred: ThemeMode) -> crate::Result<Self> {
        Ok(Self {
            preferred,
            current: ThemePalette::system(preferred)?,
        })
    }

    pub fn preference_changed(&self, requested: ThemeMode) -> bool {
        requested != self.current.0 && requested != self.preferred
    }

    pub fn refresh(&mut self, requested: ThemeMode) -> crate::Result<bool> {
        Ok(self.resolve(requested, high_contrast_enabled()?))
    }

    fn resolve(&mut self, requested: ThemeMode, high_contrast: bool) -> bool {
        // Handlers may echo the effective high-contrast mode as their preference.
        if requested != self.current.0 {
            self.preferred = requested;
        }
        let mode = if high_contrast {
            ThemeMode::HighContrast
        } else {
            self.preferred
        };
        let next = (mode, ThemePalette::for_mode(mode));
        let changed = next != self.current;
        self.current = next;
        changed
    }
}

#[cfg(windows)]
pub fn high_contrast_enabled() -> crate::Result<bool> {
    use windows::Win32::UI::{
        Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW},
        WindowsAndMessaging::*,
    };
    let mut contrast = HIGHCONTRASTW {
        cbSize: size_of::<HIGHCONTRASTW>() as u32,
        ..Default::default()
    };
    unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            contrast.cbSize,
            Some((&mut contrast as *mut HIGHCONTRASTW).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )?;
    }
    Ok(contrast.dwFlags.contains(HCF_HIGHCONTRASTON))
}

pub const R_CTRL: f32 = 4.0;
pub const R_CARD: f32 = 8.0;
pub const R_TAB: f32 = 8.0;
pub const R_PILL: f32 = 12.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThemeShadow {
    pub offset_y: f32,
    pub blur: f32,
    pub spread: f32,
    pub color: Color,
}

const fn shadow(offset_y: f32, blur: f32, spread: f32, rgb: u32, alpha: f32) -> ThemeShadow {
    ThemeShadow {
        offset_y,
        blur,
        spread,
        color: Color::from_hex(rgb).with_alpha(alpha),
    }
}

impl ThemeMode {
    pub const fn flyout_shadow(self) -> &'static [ThemeShadow] {
        match self {
            Self::Light => const { &[shadow(8.0, 16.0, 0.0, 0, 0.14)] },
            Self::Dark => const { &[shadow(8.0, 16.0, 0.0, 0, 0.26)] },
            Self::HighContrast => &[],
        }
    }

    pub const fn dialog_shadow(self) -> &'static [ThemeShadow] {
        match self {
            Self::Light => {
                const {
                    &[
                        shadow(6.0, 18.0, 0.0, 0, 0.12),
                        shadow(1.5, 6.0, 0.0, 0, 0.07),
                    ]
                }
            }
            Self::Dark => {
                const {
                    &[
                        shadow(6.0, 20.0, 0.0, 0, 0.28),
                        shadow(1.5, 6.0, 0.0, 0, 0.16),
                    ]
                }
            }
            Self::HighContrast => &[],
        }
    }

    pub const fn window_shadow(self) -> &'static [ThemeShadow] {
        match self {
            Self::Light => {
                const {
                    &[
                        shadow(0.0, 0.0, 1.0, 0, 0.08),
                        shadow(28.0, 70.0, 0.0, 0x1e293b, 0.22),
                        shadow(6.0, 16.0, 0.0, 0x1e293b, 0.08),
                    ]
                }
            }
            Self::Dark => {
                const {
                    &[
                        shadow(0.0, 0.0, 1.0, 0xffffff, 0.08),
                        shadow(34.0, 90.0, 0.0, 0, 0.6),
                    ]
                }
            }
            Self::HighContrast => &[],
        }
    }
}

// Static light aliases for pages awaiting Phase 2B palette injection.
pub const BG_CANVAS: Color = ThemePalette::LIGHT.card;
pub const BG_CHROME: Color = ThemePalette::LIGHT.mica;
pub const BG_SIDEBAR: Color = ThemePalette::LIGHT.base;
pub const BG_RECESSED: Color = ThemePalette::LIGHT.layer2;
pub const BG_HOVER: Color = ThemePalette::LIGHT.ctrl_h;
pub const BG_ACTIVE: Color = ThemePalette::LIGHT.ctrl_p;
pub const BG_SELECTED: Color = ThemePalette::LIGHT.sel;
pub const BG_SELECTED_STRONG: Color = ThemePalette::LIGHT.sel_h;
pub const BORDER: Color = ThemePalette::LIGHT.div;
pub const BORDER_SUBTLE: Color = ThemePalette::LIGHT.div_soft;
pub const BORDER_STRONG: Color = ThemePalette::LIGHT.ctrl_st_b;
pub const GRID_INDEX: Color = ThemePalette::LIGHT.layer2;
pub const GRID_HOVER: Color = ThemePalette::LIGHT.ctrl_h;
pub const GRID_CELL_BORDER: Color = ThemePalette::LIGHT.div_soft;
pub const BADGE_INK: Color = ThemePalette::LIGHT.tx2;
pub const BACKDROP: Color = ThemePalette::LIGHT.smoke;
pub const SHADOW_COLOR: Color = Color::from_hex(0x000000);
pub const TREE_ROW_H: f32 = 26.0;
pub const VALUE_ROW_H: f32 = 31.0;
pub const TREE_GUIDE: Color = ThemePalette::LIGHT.div_soft;
pub const INK: Color = ThemePalette::LIGHT.tx;
pub const INK_HOVER: Color = ThemePalette::LIGHT.tx2;
pub const INK_ACTIVE: Color = ThemePalette::LIGHT.tx;
pub const INK_2: Color = ThemePalette::LIGHT.tx2;
pub const INK_3: Color = ThemePalette::LIGHT.tx3;
pub const INK_MUTED: Color = ThemePalette::LIGHT.tx_d;
pub const FOCUS_RING: Color = ThemePalette::LIGHT.focus;
pub const EMERALD: Color = ThemePalette::LIGHT.ok;
pub const EMERALD_BG: Color = ThemePalette::LIGHT.ok_bg;
pub const EMERALD_BD: Color = ThemePalette::LIGHT.ok_bg;
pub const AMBER: Color = ThemePalette::LIGHT.warn;
pub const AMBER_BG: Color = ThemePalette::LIGHT.warn_bg;
pub const AMBER_BD: Color = ThemePalette::LIGHT.warn_bg;
pub const RED: Color = ThemePalette::LIGHT.bad;
pub const RED_BG: Color = ThemePalette::LIGHT.bad_bg;
pub const RED_BD: Color = ThemePalette::LIGHT.bad_bg;

pub const FONT_SANS: &[&str] = &["Segoe UI Variable Text", "Segoe UI", "Microsoft YaHei UI"];
pub const FONT_DISPLAY: &[&str] = &[
    "Segoe UI Variable Display",
    "Segoe UI",
    "Microsoft YaHei UI",
];
pub const FONT_MONO: &[&str] = &["Cascadia Mono", "Consolas", "Microsoft YaHei UI"];
pub const FONT_ICONS: &[&str] = &["Segoe Fluent Icons", "Segoe MDL2 Assets"];

pub const R_XS: f32 = R_CTRL;
pub const R_SM: f32 = R_CTRL;
pub const R_MD: f32 = R_CARD;
pub const R_LG: f32 = R_CARD;
pub const R_XL: f32 = R_PILL;
pub const TOPBAR_H: f32 = 40.0;
pub const CLIPBOARD_BANNER_H: f32 = 36.0;
pub const TABBAR_H: f32 = 32.0;
pub const PATHBAR_H: f32 = 48.0;
pub const STATUSBAR_H: f32 = 28.0;
pub const LEFT_DEFAULT_W: f32 = 260.0;
pub const RIGHT_DEFAULT_W: f32 = 320.0;
pub const LEFT_MIN_W: f32 = 200.0;
pub const LEFT_MAX_W: f32 = 440.0;
pub const RIGHT_MIN_W: f32 = 310.0;
pub const RIGHT_MAX_W: f32 = 560.0;
pub const CENTER_MIN_W: f32 = 340.0;
pub const DOCK_DEFAULT_H: f32 = 205.0;
pub const DOCK_MIN_H: f32 = 110.0;
pub const DOCK_HEAD_H: f32 = 36.0;
pub const META_H: f32 = 108.0;
pub const TABLE_HEAD_H: f32 = 32.0;
pub const SPLITTER_W: f32 = 1.0;
pub const SPLITTER_HIT_W: f32 = 10.0;
pub const TABLE_COL_NAME_DEFAULT: f32 = 196.0;
pub const TABLE_COL_NAME_MIN: f32 = 100.0;
pub const TABLE_COL_NAME_MAX: f32 = 420.0;
pub const TABLE_COL_TYPE_DEFAULT: f32 = 142.0;
pub const TABLE_COL_TYPE_MIN: f32 = 96.0;
pub const TABLE_COL_TYPE_MAX: f32 = 240.0;
pub const TABLE_COL_TARGET_DEFAULT: f32 = 88.0;
pub const TABLE_COL_TARGET_MIN: f32 = 56.0;
pub const TABLE_COL_TARGET_MAX: f32 = 200.0;
pub const TABLE_COL_DATA_MIN: f32 = 120.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transition {
    pub milliseconds: u32,
    pub bezier: [f32; 4],
}

pub const EASE: Transition = Transition {
    milliseconds: 150,
    bezier: [0.22, 1.0, 0.36, 1.0],
};
pub const EASE_FAST: Transition = Transition {
    milliseconds: 100,
    ..EASE
};
pub const EASE_SPRING: Transition = Transition {
    milliseconds: 240,
    bezier: [0.18, 0.9, 0.28, 1.0],
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShadowLayer {
    pub offset_y: f32,
    pub blur: f32,
    pub alpha: f32,
}

pub const SHADOW_XS: &[ShadowLayer] = &[ShadowLayer {
    offset_y: 1.0,
    blur: 2.0,
    alpha: 0.03,
}];
pub const SHADOW_SM: &[ShadowLayer] = &[
    ShadowLayer {
        offset_y: 2.0,
        blur: 6.0,
        alpha: 0.05,
    },
    ShadowLayer {
        offset_y: 1.0,
        blur: 2.0,
        alpha: 0.03,
    },
];
pub const SHADOW_MD: &[ShadowLayer] = &[
    ShadowLayer {
        offset_y: 10.0,
        blur: 28.0,
        alpha: 0.08,
    },
    ShadowLayer {
        offset_y: 2.0,
        blur: 6.0,
        alpha: 0.04,
    },
];
pub const SHADOW_LG: &[ShadowLayer] = &[
    ShadowLayer {
        offset_y: 22.0,
        blur: 54.0,
        alpha: 0.13,
    },
    ShadowLayer {
        offset_y: 6.0,
        blur: 16.0,
        alpha: 0.05,
    },
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Elevation {
    Xs,
    Sm,
    Md,
    Lg,
}

impl Elevation {
    pub const fn layers(self) -> &'static [ShadowLayer] {
        match self {
            Self::Xs => SHADOW_XS,
            Self::Sm => SHADOW_SM,
            Self::Md => SHADOW_MD,
            Self::Lg => SHADOW_LG,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DESIGN_TOKENS: &str = r#":root{
  --mica:#E9ECF1;--base:#F7F7F7;--card:#FFFFFF;--layer2:#FBFBFB;--stroke-card:#E5E5E5;
  --div:#EAEAEA;--div-soft:#F2F2F2;
  --ctrl:#FFFFFF;--ctrl-h:#F9F9F9;--ctrl-p:#F5F5F5;--ctrl-d:#F5F5F5;
  --ctrl-st:rgba(0,0,0,.075);--ctrl-st-b:rgba(0,0,0,.18);--field-b:#868686;
  --subtle-h:rgba(0,0,0,.045);--subtle-p:rgba(0,0,0,.028);
  --tx:#1B1B1B;--tx2:#5D5D5D;--tx3:#6E6E6E;--tx-d:#A0A0A0;
  --ac:#005FB8;--ac-h:#196EBF;--ac-p:#3383CD;--on-ac:#FFFFFF;--ac-d:rgba(0,0,0,.22);
  --sel:#E6EEF7;--sel-h:#DCE7F3;--mark:rgba(0,95,184,.16);
  --focus:#1B1B1B;
  --ok:#0F7B0F;--ok-bg:#DFF6DD;--warn:#9D5D00;--warn-bg:#FFF4CE;--bad:#C42B1C;--bad-bg:#FDE7E9;--info-bg:#F6F6F6;
  --t-str:#005FB8;--t-num:#0F7B6C;--t-bin:#8764B8;--t-sp:#8A8A8A;
  --tok-env:#005FB8;--tok-arg:#5D5D5D;--tok-q:#8A8A8A;
  --smoke:rgba(0,0,0,.3);
}
html[data-theme="dark"]{
  --mica:#202020;--base:#1C1C1C;--card:#282828;--layer2:#2C2C2C;--stroke-card:#333333;
  --div:#353535;--div-soft:#303030;
  --ctrl:#2D2D2D;--ctrl-h:#323232;--ctrl-p:#272727;--ctrl-d:#2A2A2A;
  --ctrl-st:rgba(255,255,255,.09);--ctrl-st-b:rgba(255,255,255,.05);--field-b:#9A9A9A;
  --subtle-h:rgba(255,255,255,.06);--subtle-p:rgba(255,255,255,.04);
  --tx:#FFFFFF;--tx2:#CFCFCF;--tx3:#A8A8A8;--tx-d:#6E6E6E;
  --ac:#60CDFF;--ac-h:#5AB9E6;--ac-p:#50A5CE;--on-ac:#000000;--ac-d:rgba(255,255,255,.16);
  --sel:#2C3A45;--sel-h:#32424F;--mark:rgba(96,205,255,.24);
  --focus:#FFFFFF;
  --ok:#6CCB5F;--ok-bg:#393D1B;--warn:#FCE100;--warn-bg:#433519;--bad:#FF99A4;--bad-bg:#442726;--info-bg:#2B2B2B;
  --t-str:#60CDFF;--t-num:#4CC2AE;--t-bin:#B69BE0;--t-sp:#9A9A9A;
  --tok-env:#60CDFF;--tok-arg:#B8B8B8;--tok-q:#8A8A8A;
  --smoke:rgba(0,0,0,.5);
}"#;

    fn css_color(value: &str) -> Color {
        if let Some(hex) = value.strip_prefix('#') {
            return Color::from_hex(u32::from_str_radix(hex, 16).unwrap());
        }
        let parts: Vec<f32> = value
            .strip_prefix("rgba(")
            .unwrap()
            .trim_end_matches(')')
            .split(',')
            .map(|v| v.parse().unwrap())
            .collect();
        Color {
            r: parts[0] / 255.0,
            g: parts[1] / 255.0,
            b: parts[2] / 255.0,
            a: parts[3],
        }
    }

    #[test]
    fn all_mica_colors_match_design_including_alpha() {
        for (selector, palette) in [
            (":root{", ThemePalette::LIGHT),
            ("html[data-theme=\"dark\"]{", ThemePalette::DARK),
        ] {
            let css = DESIGN_TOKENS
                .split_once(selector)
                .unwrap()
                .1
                .split('}')
                .next()
                .unwrap();
            let tokens = [
                ("mica", palette.mica),
                ("base", palette.base),
                ("card", palette.card),
                ("layer2", palette.layer2),
                ("stroke-card", palette.stroke_card),
                ("div", palette.div),
                ("div-soft", palette.div_soft),
                ("ctrl", palette.ctrl),
                ("ctrl-h", palette.ctrl_h),
                ("ctrl-p", palette.ctrl_p),
                ("ctrl-d", palette.ctrl_d),
                ("ctrl-st", palette.ctrl_st),
                ("ctrl-st-b", palette.ctrl_st_b),
                ("field-b", palette.field_b),
                ("subtle-h", palette.subtle_h),
                ("subtle-p", palette.subtle_p),
                ("tx", palette.tx),
                ("tx2", palette.tx2),
                ("tx3", palette.tx3),
                ("tx-d", palette.tx_d),
                ("ac", palette.ac),
                ("ac-h", palette.ac_h),
                ("ac-p", palette.ac_p),
                ("on-ac", palette.on_ac),
                ("ac-d", palette.ac_d),
                ("sel", palette.sel),
                ("sel-h", palette.sel_h),
                ("mark", palette.mark),
                ("focus", palette.focus),
                ("ok", palette.ok),
                ("ok-bg", palette.ok_bg),
                ("warn", palette.warn),
                ("warn-bg", palette.warn_bg),
                ("bad", palette.bad),
                ("bad-bg", palette.bad_bg),
                ("info-bg", palette.info_bg),
                ("t-str", palette.t_str),
                ("t-num", palette.t_num),
                ("t-bin", palette.t_bin),
                ("t-sp", palette.t_sp),
                ("tok-env", palette.tok_env),
                ("tok-arg", palette.tok_arg),
                ("tok-q", palette.tok_q),
                ("smoke", palette.smoke),
            ];
            for (name, actual) in tokens {
                let token = format!("--{name}:");
                let value = css.split_once(&token).unwrap().1.split(';').next().unwrap();
                assert_eq!(actual, css_color(value), "{selector} {name}");
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn high_contrast_override_does_not_replace_the_user_preference() {
        let mut state = SystemTheme {
            preferred: ThemeMode::Dark,
            current: (ThemeMode::Dark, ThemePalette::DARK),
        };
        assert!(state.resolve(ThemeMode::Dark, true));
        assert_eq!(state.current.0, ThemeMode::HighContrast);
        assert!(!state.preference_changed(ThemeMode::HighContrast));
        assert!(!state.preference_changed(ThemeMode::Dark));
        assert!(state.resolve(ThemeMode::HighContrast, false));
        assert_eq!(state.current, (ThemeMode::Dark, ThemePalette::DARK));
        state.resolve(ThemeMode::Dark, true);
        state.resolve(ThemeMode::Light, true);
        state.resolve(ThemeMode::HighContrast, false);
        assert_eq!(state.current, (ThemeMode::Light, ThemePalette::LIGHT));
    }

    #[test]
    fn typography_radii_and_elevation_follow_mica() {
        assert_eq!(FONT_SANS[0], "Segoe UI Variable Text");
        assert_eq!(FONT_MONO[0], "Cascadia Mono");
        assert_eq!(FONT_ICONS, ["Segoe Fluent Icons", "Segoe MDL2 Assets"]);
        assert_eq!((R_CTRL, R_CARD, R_TAB, R_PILL), (4.0, 8.0, 8.0, 12.0));
        assert_eq!(ThemeMode::Light.dialog_shadow()[0].offset_y, 6.0);
        assert_eq!(ThemeMode::Light.dialog_shadow()[0].color.a, 0.12);
        assert_eq!(ThemeMode::Dark.dialog_shadow()[0].offset_y, 6.0);
        assert_eq!(ThemeMode::Dark.dialog_shadow()[0].color.a, 0.28);
        assert_eq!(
            ThemeMode::Light.window_shadow()[1].color,
            Color::from_hex(0x1e293b).with_alpha(0.22)
        );
        assert!(ThemeMode::HighContrast.window_shadow().is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn high_contrast_uses_live_system_colors() -> crate::Result<()> {
        use windows::Win32::Graphics::Gdi::*;
        let p = ThemePalette::high_contrast();
        let native = unsafe { GetSysColor(COLOR_HIGHLIGHT) };
        assert_eq!(p.ac.r, (native & 255) as f32 / 255.0);
        assert_eq!(p.ac.b, ((native >> 16) & 255) as f32 / 255.0);
        assert_eq!(p.sel, p.ac);
        high_contrast_enabled()?;
        Ok(())
    }
}
