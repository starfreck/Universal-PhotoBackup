use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, TitleBar};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, ClickEvent, IntoElement, ParentElement as _, Styled as _, Window, div, px,
};

/// Renders an OS-native titlebar wrapping `gpui-kit`'s `TitleBar`.
///
/// - macOS: preserves the left traffic-light safe area (76-80px) with no duplicate controls.
/// - Windows: renders native-style min/max/close controls flush top-right.
/// - Linux: supports hiding window controls via `hide_window_controls` for tiling WMs.
pub fn render_titlebar(
    title: impl Into<gpui_kit::SharedString>,
    hide_window_controls: bool,
    on_toggle_sidebar: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let show_controls = if cfg!(target_os = "linux") {
        !hide_window_controls
    } else {
        true
    };

    TitleBar::new()
        .window_controls(show_controls)
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .h_full()
                // On macOS, TitleBar already reserves left space for traffic lights;
                // add a modest gap on Windows/Linux so the sidebar toggle sits cleanly.
                .when(cfg!(not(target_os = "macos")), |el| el.pl(px(8.0)))
                .child(
                    Button::new("toggle-sidebar")
                        .ghost()
                        .xsmall()
                        .icon(IconName::PanelLeft)
                        .on_click(on_toggle_sidebar),
                )
                .child(
                    div()
                        .text_xs()
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .text_color(theme.foreground)
                        .child(title.into()),
                ),
        )
}
