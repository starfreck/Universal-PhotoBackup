use gpui_kit::component::theme::{Theme as GpuiTheme, ThemeMode};
use gpui_kit::{App, WindowAppearance};
use native_theme_gpui::native_theme::{Scheme, Theme as NativeTheme};
use serde::{Deserialize, Serialize};

/// User-selectable theme override stored in app preferences.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeOverride {
    #[default]
    System,
    Light,
    Dark,
}

/// Initializes `gpui-kit` theme from the host OS via `native-theme-gpui`,
/// falling back to a Zed-inspired neutral palette if OS detection is unavailable.
pub fn init_os_theme(override_mode: ThemeOverride, cx: &mut App) {
    let mut applied_native = false;

    if let Ok(native) = NativeTheme::from_system() {
        let os_ctx = native.context().clone();
        let light = native.resolve(&os_ctx.clone().with_scheme(Scheme::Light));
        let _ = native_theme_gpui::apply(&light, cx);
        let dark = native.resolve(&os_ctx.with_scheme(Scheme::Dark));
        let _ = native_theme_gpui::apply(&dark, cx);
        applied_native = true;
    }

    if !applied_native {
        apply_zed_fallback_palette(cx);
    }

    apply_override(override_mode, None, cx);
}

/// Applies the selected `ThemeOverride` (or syncs with `window_appearance` when `System`).
pub fn apply_override(
    override_mode: ThemeOverride,
    window_appearance: Option<WindowAppearance>,
    cx: &mut App,
) {
    match override_mode {
        ThemeOverride::System => {
            if let Some(app) = window_appearance {
                let mode = match app {
                    WindowAppearance::Dark | WindowAppearance::VibrantDark => ThemeMode::Dark,
                    WindowAppearance::Light | WindowAppearance::VibrantLight => ThemeMode::Light,
                };
                GpuiTheme::change(mode, None, cx);
            } else {
                GpuiTheme::sync_system_appearance(None, cx);
            }
        }
        ThemeOverride::Light => GpuiTheme::change(ThemeMode::Light, None, cx),
        ThemeOverride::Dark => GpuiTheme::change(ThemeMode::Dark, None, cx),
    }
}

/// Layer 2 fallback palette (Zed-inspired neutral surfaces) used when `native-theme-gpui`
/// cannot detect a desktop environment theme (e.g. minimal Linux tiling WMs).
fn apply_zed_fallback_palette(cx: &mut App) {
    GpuiTheme::update(cx, |theme| {
        // Dark fallback
        let dark = std::rc::Rc::make_mut(&mut theme.dark_theme);
        dark.colors.sidebar = Some("#18191B".into());
        dark.colors.background = Some("#1E2023".into());
        dark.colors.popover = Some("#26292E".into());
        dark.colors.secondary = Some("#26292E".into());
        dark.colors.secondary_hover = Some("#2E3238".into());
        dark.colors.border = Some("#2A2D33".into());
        dark.colors.foreground = Some("#E6E8EC".into());
        dark.colors.muted_foreground = Some("#9CA3AF".into());
        dark.colors.primary = Some("#4C8DFF".into());
        dark.colors.primary_foreground = Some("#FFFFFF".into());
        dark.colors.accent = Some("#2E3238".into());
        dark.colors.accent_foreground = Some("#E6E8EC".into());

        // Light fallback
        let light = std::rc::Rc::make_mut(&mut theme.light_theme);
        light.colors.sidebar = Some("#F3F4F6".into());
        light.colors.background = Some("#FFFFFF".into());
        light.colors.popover = Some("#FFFFFF".into());
        light.colors.secondary = Some("#F3F4F6".into());
        light.colors.secondary_hover = Some("#E9EBEE".into());
        light.colors.border = Some("#E2E5E9".into());
        light.colors.foreground = Some("#111317".into());
        light.colors.muted_foreground = Some("#525866".into());
        light.colors.primary = Some("#2563EB".into());
        light.colors.primary_foreground = Some("#FFFFFF".into());
        light.colors.accent = Some("#E9EBEE".into());
        light.colors.accent_foreground = Some("#111317".into());
    });
}
