mod app;
mod settings;
mod supervisor;
mod theme;
mod titlebar;

use gpui_kit::component::TitleBar;
use gpui_kit::{App, AppContext as _, Bounds, WindowBounds, WindowOptions, px, size};

use crate::app::{AppShell, register_keybindings};
use crate::supervisor::load_app_prefs;
use crate::theme::init_os_theme;

fn main() {
    let demo_mode = std::env::args().any(|a| a == "--demo");

    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx: &mut App| {
            gpui_kit::init(cx);
            let prefs = load_app_prefs();
            init_os_theme(prefs.theme_override, cx);
            register_keybindings(cx);
            cx.activate(true);

            let bounds = Bounds::centered(None, size(px(1120.0), px(740.0)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..TitleBar::window_options()
            };

            gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| AppShell::new(demo_mode, window, cx))
            })
            .detach();
        });
}
