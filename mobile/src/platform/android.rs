use std::{ffi::c_void, path::PathBuf, sync::LazyLock};

use android_activity::AndroidApp;
use gpui::component::Root;
use gpui::{App, AppContext, Application, Edges, Pixels, WindowOptions, px};
use gpui_mobile::{StatusBarContentStyle, SystemChromeStyle, android::jni};

use crate::app::SessionScreen;
use crate::views::assets::{MobileAssets, load_fonts};
use crate::views::theme::{MobileTheme, default_theme, rgba_to_rgb24};

static WINDOW_INSETS: LazyLock<(
    async_channel::Sender<Edges<i32>>,
    async_channel::Receiver<Edges<i32>>,
)> = LazyLock::new(async_channel::unbounded);

#[unsafe(no_mangle)]
extern "system" fn Java_io_github_behzade_farcaster_mobile_FarcasterActivity_nativeInsets(
    _env: *mut c_void,
    _class: *mut c_void,
    top: i32,
    right: i32,
    bottom: i32,
    left: i32,
) {
    let _ = WINDOW_INSETS.0.try_send(Edges {
        top,
        right,
        bottom,
        left,
    });
}

// The android-activity NativeActivity bridge calls this entry point on its app thread.
#[unsafe(no_mangle)]
fn android_main(app: AndroidApp) {
    android_logger::init_once(
        android_logger::Config::default()
            .with_tag("FarcasterMobile")
            .with_max_level(log::LevelFilter::Info),
    );
    jni::install_panic_hook();
    let checkpoint_path = app
        .internal_data_path()
        .map(|path| path.join("replay.json"));
    jni::init_platform(&app);
    let Some(platform) = jni::shared_platform() else {
        log::error!("Could not initialize the Android GPUI platform");
        return;
    };
    Application::with_platform(platform.into_rc())
        .with_assets(MobileAssets)
        .run(move |cx| open_window(checkpoint_path, cx));
}

fn open_window(checkpoint_path: Option<PathBuf>, cx: &mut App) {
    gpui::init(cx);
    if let Err(error) = load_fonts(cx) {
        log::warn!("Could not load bundled Farcaster fonts: {error:#}");
    }
    default_theme().install(cx);

    let result = cx.open_window(WindowOptions::default(), move |window, cx| {
        let screen = cx.new(|cx| SessionScreen::new(checkpoint_path, window, cx));
        let weak_screen = screen.downgrade();
        cx.spawn(async move |cx| {
            while let Ok(insets) = WINDOW_INSETS.1.recv().await {
                if weak_screen
                    .update(cx, |screen, cx| screen.set_android_insets(insets, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        cx.new(|cx| Root::new(screen, window, cx))
    });
    match result {
        Ok(_) => log::info!("Farcaster mobile window opened"),
        Err(error) => log::error!("Could not open the Farcaster mobile window: {error:#}"),
    }
}

pub(crate) fn hide_keyboard() {
    jni::hide_keyboard_android();
}

pub(crate) fn apply_system_chrome(theme: &MobileTheme) {
    gpui_mobile::set_system_chrome(&SystemChromeStyle {
        status_bar_color: Some(rgba_to_rgb24(theme.colors.panel)),
        status_bar_style: if theme.is_dark() {
            StatusBarContentStyle::Light
        } else {
            StatusBarContentStyle::Dark
        },
        navigation_bar_color: Some(rgba_to_rgb24(theme.colors.canvas)),
    });
}

pub(crate) fn with_content_insets(mut insets: Edges<Pixels>) -> Edges<Pixels> {
    if let Some(window) = jni::platform().and_then(|platform| platform.primary_window()) {
        // This GPUI Mobile revision reports the Android content rectangle through
        // its window API, outside the generic GPUI WindowInsets implementation.
        let content = window.safe_area_insets_logical();
        insets.top = insets.top.max(px(content.top));
        insets.left = insets.left.max(px(content.left));
        insets.right = insets.right.max(px(content.right));
        insets.bottom = insets.bottom.max(px(content.bottom));
    }
    insets
}
