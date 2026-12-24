use std::collections::HashMap;

use backup_core::device::ConnectedDevice;
use gpui_kit::component::button::{Button, ButtonGroup, ButtonVariants as _};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _};
use gpui_kit::{
    App, ClickEvent, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};

use crate::supervisor::{AppPrefs, DeviceConfig};
use crate::theme::ThemeOverride;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsCategory {
    General,
    Appearance,
    Shortcuts,
    About,
}

impl SettingsCategory {
    pub fn label(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Appearance => "Appearance",
            Self::Shortcuts => "Shortcuts",
            Self::About => "About",
        }
    }

    pub fn icon(self) -> IconName {
        match self {
            Self::General => IconName::Settings,
            Self::Appearance => IconName::Palette,
            Self::Shortcuts => IconName::SquareTerminal,
            Self::About => IconName::Info,
        }
    }
}

/// Platform-appropriate shortcut display string.
pub fn shortcut_label(mac: &'static str, other: &'static str) -> &'static str {
    if cfg!(target_os = "macos") {
        mac
    } else {
        other
    }
}

pub struct SettingsCallbacks {
    pub on_back: Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>,
    pub on_select_category: Box<dyn Fn(SettingsCategory, &mut Window, &mut App)>,
    pub on_theme_change: Box<dyn Fn(ThemeOverride, &mut Window, &mut App)>,
    pub on_toggle_compact: Box<dyn Fn(bool, &mut Window, &mut App)>,
    pub on_toggle_hide_controls: Box<dyn Fn(bool, &mut Window, &mut App)>,
    pub on_pick_folder: Box<dyn Fn(String, &mut Window, &mut App)>,
    pub on_toggle_auto_backup: Box<dyn Fn(String, bool, &mut Window, &mut App)>,
    pub on_toggle_videos: Box<dyn Fn(String, bool, &mut Window, &mut App)>,
    pub on_toggle_aae: Box<dyn Fn(String, bool, &mut Window, &mut App)>,
    pub on_toggle_prune_aae: Box<dyn Fn(String, bool, &mut Window, &mut App)>,
}

/// Renders the dedicated two-column Settings page (max-width 680px content area).
pub fn render_settings_page(
    category: SettingsCategory,
    prefs: &AppPrefs,
    devices: &[ConnectedDevice],
    configs: &HashMap<String, DeviceConfig>,
    cb: SettingsCallbacks,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let SettingsCallbacks {
        on_back,
        on_select_category,
        on_theme_change,
        on_toggle_compact,
        on_toggle_hide_controls,
        on_pick_folder,
        on_toggle_auto_backup,
        on_toggle_videos,
        on_toggle_aae,
        on_toggle_prune_aae,
    } = cb;

    let on_select = std::rc::Rc::new(on_select_category);

    let categories = [
        SettingsCategory::General,
        SettingsCategory::Appearance,
        SettingsCategory::Shortcuts,
        SettingsCategory::About,
    ];

    let mut rail = div()
        .flex()
        .flex_col()
        .w(px(192.0))
        .flex_shrink_0()
        .gap(px(4.0))
        .p(px(12.0))
        .border_r_1()
        .border_color(theme.border);

    for cat in categories {
        let active = cat == category;
        let handler = on_select.clone();
        let btn = Button::new(("settings-cat", cat as usize))
            .compact()
            .icon(cat.icon())
            .label(cat.label())
            .on_click(move |_, w, cx| handler(cat, w, cx));
        let btn = if active { btn.secondary() } else { btn.ghost() };
        rail = rail.child(div().w_full().child(btn));
    }

    let mut content = div()
        .flex()
        .flex_col()
        .w_full()
        .max_w(px(680.0))
        .gap(px(20.0));

    match category {
        SettingsCategory::General => {
            let mut known: Vec<(String, String)> = devices
                .iter()
                .map(|d| (d.udid.clone(), d.name.clone()))
                .collect();
            for udid in configs.keys() {
                if !known.iter().any(|(u, _)| u == udid) {
                    known.push((udid.clone(), "Offline iPhone".to_string()));
                }
            }

            if known.is_empty() {
                content = content.child(setting_group(
                    "Devices",
                    vec![
                        div()
                            .p(px(16.0))
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child("Plug in an iPhone over USB to configure its dedicated backup folder and preferences.")
                            .into_any_element(),
                    ],
                    cx,
                ));
            } else {
                let on_pick = std::rc::Rc::new(on_pick_folder);
                let on_auto = std::rc::Rc::new(on_toggle_auto_backup);
                let on_vid = std::rc::Rc::new(on_toggle_videos);
                let on_aae = std::rc::Rc::new(on_toggle_aae);
                let on_prune = std::rc::Rc::new(on_toggle_prune_aae);

                for (idx, (udid, name)) in known.into_iter().enumerate() {
                    let cfg = configs.get(&udid);
                    let folder_str = cfg
                        .map(|c| c.backup_dir.display().to_string())
                        .unwrap_or_else(|| "Not selected".to_string());
                    let auto_on = cfg.map(|c| c.auto_backup).unwrap_or(false);
                    let videos_on = cfg.map(|c| c.include_videos).unwrap_or(true);
                    let aae_on = cfg.map(|c| c.include_aae).unwrap_or(false);
                    let prune_on = cfg.map(|c| c.prune_orphan_aae).unwrap_or(true);

                    let u1 = udid.clone();
                    let u2 = udid.clone();
                    let u3 = udid.clone();
                    let u4 = udid.clone();
                    let u5 = udid.clone();

                    let h_pick = on_pick.clone();
                    let h_auto = on_auto.clone();
                    let h_vid = on_vid.clone();
                    let h_aae = on_aae.clone();
                    let h_prune = on_prune.clone();

                    let rows = vec![
                        setting_row(
                            "Dedicated Backup Folder",
                            folder_str,
                            Button::new(("pick-folder", idx))
                                .compact()
                                .small()
                                .secondary()
                                .icon(IconName::Folder)
                                .label("Choose...")
                                .on_click(move |_, w, cx| h_pick(u1.clone(), w, cx))
                                .into_any_element(),
                            cx,
                        ),
                        setting_row(
                            "Auto-Backup on Connect",
                            "Start incremental backup automatically when this iPhone plugs in.",
                            Switch::new(("sw-auto", idx))
                                .small()
                                .checked(auto_on)
                                .on_click(move |v, w, cx| h_auto(u2.clone(), *v, w, cx))
                                .into_any_element(),
                            cx,
                        ),
                        setting_row(
                            "Include Videos (.MOV / .MP4)",
                            "Back up Live Photo clips and videos alongside raw photos.",
                            Switch::new(("sw-vid", idx))
                                .small()
                                .checked(videos_on)
                                .on_click(move |v, w, cx| h_vid(u3.clone(), *v, w, cx))
                                .into_any_element(),
                            cx,
                        ),
                        setting_row(
                            "Include .AAE Edit Sidecars",
                            "Copy iOS non-destructive edit metadata files with photos.",
                            Switch::new(("sw-aae", idx))
                                .small()
                                .checked(aae_on)
                                .on_click(move |v, w, cx| h_aae(u4.clone(), *v, w, cx))
                                .into_any_element(),
                            cx,
                        ),
                        setting_row(
                            "Prune Orphan .AAE Sidecars",
                            "Remove dangling .AAE files when their original photo is deleted from disk.",
                            Switch::new(("sw-prune", idx))
                                .small()
                                .checked(prune_on)
                                .on_click(move |v, w, cx| h_prune(u5.clone(), *v, w, cx))
                                .into_any_element(),
                            cx,
                        ),
                    ];

                    content = content.child(setting_group(
                        format!("{name} ({udid})"),
                        rows,
                        cx,
                    ));
                }
            }
        }
        SettingsCategory::Appearance => {
            let on_theme = std::rc::Rc::new(on_theme_change);
            let h_sys = on_theme.clone();
            let h_light = on_theme.clone();
            let h_dark = on_theme.clone();

            let btn_sys = Button::new("theme-sys")
                .small()
                .label("System")
                .on_click(move |_, w, cx| h_sys(ThemeOverride::System, w, cx));
            let btn_sys = if prefs.theme_override == ThemeOverride::System {
                btn_sys.primary()
            } else {
                btn_sys.ghost()
            };

            let btn_light = Button::new("theme-light")
                .small()
                .icon(IconName::Sun)
                .label("Light")
                .on_click(move |_, w, cx| h_light(ThemeOverride::Light, w, cx));
            let btn_light = if prefs.theme_override == ThemeOverride::Light {
                btn_light.primary()
            } else {
                btn_light.ghost()
            };

            let btn_dark = Button::new("theme-dark")
                .small()
                .icon(IconName::Moon)
                .label("Dark")
                .on_click(move |_, w, cx| h_dark(ThemeOverride::Dark, w, cx));
            let btn_dark = if prefs.theme_override == ThemeOverride::Dark {
                btn_dark.primary()
            } else {
                btn_dark.ghost()
            };

            let theme_control = ButtonGroup::new("theme-mode-group")
                .compact()
                .child(btn_sys)
                .child(btn_light)
                .child(btn_dark);

            let mut rows = vec![
                setting_row(
                    "Theme Mode",
                    "Sync with the host OS theme or override Light / Dark mode.",
                    theme_control.into_any_element(),
                    cx,
                ),
                setting_row(
                    "Compact Interface Density",
                    "Tighten spacing across the sidebar and photo grid.",
                    Switch::new("sw-compact")
                        .small()
                        .checked(prefs.compact_density)
                        .on_click(move |v, w, cx| on_toggle_compact(*v, w, cx))
                        .into_any_element(),
                    cx,
                ),
            ];

            if cfg!(target_os = "linux") {
                rows.push(setting_row(
                    "Hide Window Controls (Tiling WMs)",
                    "Hide min/max/close buttons in the titlebar for Hyprland, Sway, or i3.",
                    Switch::new("sw-hide-ctrls")
                        .small()
                        .checked(prefs.hide_window_controls)
                        .on_click(move |v, w, cx| on_toggle_hide_controls(*v, w, cx))
                        .into_any_element(),
                    cx,
                ));
            }

            content = content.child(setting_group("Appearance", rows, cx));
        }
        SettingsCategory::Shortcuts => {
            let rows = vec![
                shortcut_row(
                    "Open / Toggle Settings",
                    shortcut_label("⌘,", "Ctrl+,"),
                    cx,
                ),
                shortcut_row(
                    "Close Overlay / Exit Settings",
                    "Esc",
                    cx,
                ),
                shortcut_row(
                    "Previous / Next Photo in Inspector",
                    "← / →",
                    cx,
                ),
            ];
            content = content.child(setting_group("Keyboard Shortcuts", rows, cx));
        }
        SettingsCategory::About => {
            let rows = vec![
                setting_row(
                    "iPhone: Keep Originals",
                    "On iPhone: Settings → Photos → Transfer to Mac or PC → Keep Originals (disables conversion).",
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child("Recommended")
                        .into_any_element(),
                    cx,
                ),
                setting_row(
                    "Universal PhotoBackup",
                    "Cross-platform incremental raw media backup built with Rust, GPUI, and idevice.",
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child("v0.1.0")
                        .into_any_element(),
                    cx,
                ),
                setting_row(
                    "Storage & Verification",
                    "1-iPhone-1-Folder lock via .iphone-backup/udid and BLAKE3 integrity hashing.",
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child("BLAKE3 + SQLite")
                        .into_any_element(),
                    cx,
                ),
            ];
            content = content.child(setting_group("About", rows, cx));
        }
    }

    div()
        .flex()
        .flex_col()
        .size_full()
        .bg(theme.background)
        .text_color(theme.foreground)
        // Clean 46px header with Back button
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .h(px(46.0))
                .px(px(16.0))
                .border_b_1()
                .border_color(theme.border)
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            Button::new("settings-back")
                                .ghost()
                                .small()
                                .icon(IconName::ArrowLeft)
                                .label("Back")
                                .on_click(on_back),
                        )
                        .child(
                            div()
                                .text_sm()
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .child("Settings"),
                        ),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(format!("Esc or {} to close", shortcut_label("⌘,", "Ctrl+,"))),
                ),
        )
        // Two-column body: 192px category rail + scrollable 680px content area
        .child(
            div()
                .flex()
                .flex_row()
                .flex_1()
                .min_h_0()
                .child(rail)
                .child(
                    div()
                        .id("settings-scroll")
                        .flex_1()
                        .overflow_y_scroll()
                        .p(px(24.0))
                        .child(content),
                ),
        )
}

fn setting_group(
    title: impl Into<SharedString>,
    rows: Vec<gpui_kit::AnyElement>,
    cx: &App,
) -> gpui_kit::AnyElement {
    let theme = cx.theme();
    let mut card = div()
        .flex()
        .flex_col()
        .rounded(px(6.0))
        .border_1()
        .border_color(theme.border)
        .bg(theme.secondary);

    let count = rows.len();
    for (idx, row) in rows.into_iter().enumerate() {
        card = card.child(row);
        if idx + 1 < count {
            card = card.child(div().h(px(1.0)).w_full().bg(theme.border));
        }
    }

    div()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            div()
                .text_xs()
                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                .text_color(theme.muted_foreground)
                .child(title.into()),
        )
        .child(card)
        .into_any_element()
}

fn setting_row(
    label: impl Into<SharedString>,
    description: impl Into<SharedString>,
    control: gpui_kit::AnyElement,
    cx: &App,
) -> gpui_kit::AnyElement {
    let theme = cx.theme();
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(16.0))
        .px(px(16.0))
        .py(px(12.0))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(2.0))
                .child(
                    div()
                        .text_sm()
                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                        .text_color(theme.foreground)
                        .child(label.into()),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .truncate()
                        .child(description.into()),
                ),
        )
        .child(div().flex_shrink_0().child(control))
        .into_any_element()
}

fn shortcut_row(
    label: &'static str,
    keys: &'static str,
    cx: &App,
) -> gpui_kit::AnyElement {
    let theme = cx.theme();
    setting_row(
        label,
        "Global keyboard shortcut",
        div()
            .px(px(8.0))
            .py(px(4.0))
            .rounded(px(4.0))
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .text_xs()
            .text_color(theme.foreground)
            .child(keys)
            .into_any_element(),
        cx,
    )
}
