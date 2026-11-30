use std::{
    ffi::c_void,
    path::PathBuf,
    sync::{LazyLock, mpsc},
    time::Duration,
};

use android_activity::AndroidApp;
use gpui::component::Root;
use gpui::{App, AppContext, Application, Edges, Pixels, WindowOptions, px};
use gpui_mobile::{StatusBarContentStyle, SystemChromeStyle, android::jni};

use crate::app::SessionScreen;
use crate::views::assets::{MobileAssets, load_fonts};
use crate::views::theme::{MobileTheme, default_theme, rgba_to_rgb24};

pub(crate) fn reset_composer_ime() {
    jni::reset_keyboard_composition();
}

pub(crate) fn refresh_ime_context() {
    jni::refresh_ime_context();
}

static WINDOW_INSETS: LazyLock<(
    async_channel::Sender<Edges<i32>>,
    async_channel::Receiver<Edges<i32>>,
)> = LazyLock::new(async_channel::unbounded);

enum ActivityEvent {
    Foreground(bool),
    FlushDrafts(mpsc::SyncSender<()>),
}

static ACTIVITY_EVENTS: LazyLock<(
    async_channel::Sender<ActivityEvent>,
    async_channel::Receiver<ActivityEvent>,
)> = LazyLock::new(async_channel::unbounded);

static VOICE_PLAYBACK: LazyLock<(
    async_channel::Sender<(i64, bool)>,
    async_channel::Receiver<(i64, bool)>,
)> = LazyLock::new(async_channel::unbounded);

#[unsafe(no_mangle)]
extern "system" fn Java_io_github_behzade_farcaster_mobile_FarcasterActivity_nativeVoicePlaybackFinished(
    _env: *mut c_void,
    _class: *mut c_void,
    token: i64,
    failed: ::jni::sys::jboolean,
) {
    let _ = VOICE_PLAYBACK.0.try_send((token, failed));
}

#[unsafe(no_mangle)]
extern "system" fn Java_io_github_behzade_farcaster_mobile_FarcasterActivity_nativeScrollTracing(
    _env: *mut c_void,
    _class: *mut c_void,
    enabled: u8,
) {
    crate::app::scroll_trace::ENABLED.store(enabled != 0, std::sync::atomic::Ordering::Relaxed);
}

#[unsafe(no_mangle)]
extern "system" fn Java_io_github_behzade_farcaster_mobile_FarcasterActivity_nativeForeground(
    _env: *mut c_void,
    _class: *mut c_void,
    foreground: u8,
) {
    let _ = ACTIVITY_EVENTS
        .0
        .try_send(ActivityEvent::Foreground(foreground != 0));
}

#[unsafe(no_mangle)]
extern "system" fn Java_io_github_behzade_farcaster_mobile_FarcasterActivity_nativeFlushDrafts(
    _env: *mut c_void,
    _class: *mut c_void,
) {
    let (done, completion) = mpsc::sync_channel(1);
    if ACTIVITY_EVENTS
        .0
        .try_send(ActivityEvent::FlushDrafts(done))
        .is_ok()
        && completion.recv_timeout(Duration::from_millis(500)).is_err()
    {
        log::warn!("Mobile draft flush did not finish before the activity stopped");
    }
}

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
        let activity_screen = weak_screen.clone();
        let playback_screen = weak_screen.clone();
        let attachment_screen = weak_screen.clone();
        cx.spawn(async move |cx| {
            while let Ok((session, result)) = KEYBOARD_ATTACHMENTS.1.recv().await {
                if attachment_screen
                    .update(cx, |screen, cx| {
                        screen.receive_attachment(session, result, cx)
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |cx| {
            while let Ok((token, failed)) = VOICE_PLAYBACK.1.recv().await {
                if playback_screen
                    .update(cx, |screen, cx| {
                        screen.voice_playback_finished(token, failed, cx)
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |cx| {
            while let Ok(event) = ACTIVITY_EVENTS.1.recv().await {
                if activity_screen
                    .update(cx, |screen, cx| match event {
                        ActivityEvent::Foreground(foreground) => {
                            screen.set_foreground(foreground, cx)
                        }
                        ActivityEvent::FlushDrafts(done) => screen.flush_drafts(done, cx),
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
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

pub(crate) fn apply_system_chrome(theme: &MobileTheme) {
    gpui_mobile::set_system_chrome(&SystemChromeStyle {
        status_bar_color: Some(rgba_to_rgb24(theme.colors.composer)),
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

type ScanResult = Result<Option<String>, String>;
pub(crate) type AttachmentResult = Result<Option<(Option<String>, Vec<u8>)>, String>;

type AttachmentChannel = (
    async_channel::Sender<(i64, AttachmentResult)>,
    async_channel::Receiver<(i64, AttachmentResult)>,
);

static PICKED_ATTACHMENTS: LazyLock<AttachmentChannel> =
    LazyLock::new(|| async_channel::bounded(4));
static KEYBOARD_ATTACHMENTS: LazyLock<AttachmentChannel> =
    LazyLock::new(|| async_channel::bounded(4));

pub(crate) async fn choose_attachment() -> AttachmentResult {
    use std::sync::atomic::{AtomicI64, Ordering};
    static PICKER_ID: AtomicI64 = AtomicI64::new(0);
    let id = PICKER_ID.fetch_add(1, Ordering::Relaxed);
    jni::with_env(|env| {
        let activity = jni::activity(env)?;
        env.call_method(
            &activity,
            ::jni::jni_str!("chooseAttachment"),
            ::jni::jni_sig!("(J)V"),
            &[::jni::objects::JValue::Long(id)],
        )
        .map_err(|_| {
            env.exception_clear();
            "Could not open the file picker.".to_string()
        })?;
        Ok(())
    })?;
    while let Ok((result_id, result)) = PICKED_ATTACHMENTS.1.recv().await {
        if result_id == id {
            return result;
        }
    }
    Ok(None)
}

pub(crate) fn set_composer_image_target(session: Option<i64>) {
    let _ = jni::with_env(|env| {
        let activity = jni::activity(env)?;
        env.call_method(
            &activity,
            ::jni::jni_str!("setComposerImageTarget"),
            ::jni::jni_sig!("(J)V"),
            &[::jni::objects::JValue::Long(session.unwrap_or_default())],
        )
        .map_err(|error| {
            env.exception_clear();
            error.to_string()
        })?;
        Ok(())
    });
}

#[unsafe(no_mangle)]
extern "system" fn Java_io_github_behzade_farcaster_mobile_FarcasterActivity_nativeAttachmentResult<
    'local,
>(
    mut env: ::jni::EnvUnowned<'local>,
    _class: ::jni::objects::JClass<'local>,
    id: i64,
    from_keyboard: ::jni::sys::jboolean,
    name: ::jni::objects::JString<'local>,
    content: ::jni::objects::JByteArray<'local>,
    error: ::jni::objects::JString<'local>,
) {
    env.with_env(|env| -> ::jni::errors::Result<()> {
        let result = if !error.is_null() {
            Err(error.to_string())
        } else if content.is_null() {
            Ok(None)
        } else {
            let name = (!name.is_null()).then(|| name.to_string());
            env.convert_byte_array(&content)
                .map(|bytes| Some((name, bytes)))
                .map_err(|_| "Could not read this attachment.".to_string())
        };
        let sender = if from_keyboard {
            &KEYBOARD_ATTACHMENTS.0
        } else {
            &PICKED_ATTACHMENTS.0
        };
        let _ = sender.try_send((id, result));
        Ok(())
    })
    .resolve::<::jni::errors::LogErrorAndDefault>();
}

pub(crate) fn play_voice_message(path: &std::path::Path, token: i64) -> Result<(), String> {
    jni::with_env(|env| {
        let activity = jni::activity(env)?;
        let path = env
            .new_string(path.to_string_lossy())
            .map_err(|error| error.to_string())?;
        env.call_method(
            &activity,
            ::jni::jni_str!("playVoiceMessage"),
            ::jni::jni_sig!("(Ljava/lang/String;J)V"),
            &[
                ::jni::objects::JValue::Object(path.as_ref()),
                ::jni::objects::JValue::Long(token),
            ],
        )
        .map_err(|error| {
            env.exception_clear();
            error.to_string()
        })?;
        Ok(())
    })
}

pub(crate) fn stop_voice_message() {
    let _ = jni::with_env(|env| {
        let activity = jni::activity(env)?;
        env.call_method(
            &activity,
            ::jni::jni_str!("stopVoiceMessage"),
            ::jni::jni_sig!("()V"),
            &[],
        )
        .map_err(|error| {
            env.exception_clear();
            error.to_string()
        })?;
        Ok(())
    });
}

type DictationResult = Result<(), String>;

static DICTATION_EVENTS: std::sync::Mutex<Option<(i64, async_channel::Sender<DictationResult>)>> =
    std::sync::Mutex::new(None);

pub(crate) struct DictationCapture {
    id: i64,
    events: async_channel::Receiver<DictationResult>,
}

impl DictationCapture {
    pub(crate) fn start(directory: &std::path::Path) -> Result<Self, String> {
        use std::sync::atomic::{AtomicI64, Ordering};
        static NEXT_ID: AtomicI64 = AtomicI64::new(0);
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let (sender, events) = async_channel::bounded(1);
        *DICTATION_EVENTS
            .lock()
            .map_err(|_| "Could not open the microphone.")? = Some((id, sender));
        let capture = Self { id, events };
        jni::with_env(|env| {
            let activity = jni::activity(env)?;
            let path = env
                .new_string(directory.to_string_lossy())
                .map_err(|e| e.to_string())?;
            env.call_method(
                &activity,
                ::jni::jni_str!("startDictation"),
                ::jni::jni_sig!("(JLjava/lang/String;I)V"),
                &[
                    ::jni::objects::JValue::Long(id),
                    ::jni::objects::JValue::Object(path.as_ref()),
                    ::jni::objects::JValue::Int(
                        farcaster_pairing::sessions::VOICE_PART_BYTES as i32,
                    ),
                ],
            )
            .map_err(|error| {
                env.exception_clear();
                error.to_string()
            })?;
            Ok(())
        })?;
        Ok(capture)
    }

    pub(crate) async fn result(&self) -> DictationResult {
        self.events
            .recv()
            .await
            .unwrap_or_else(|_| Err("Microphone disconnected.".into()))
    }
}

impl Drop for DictationCapture {
    fn drop(&mut self) {
        if let Ok(mut current) = DICTATION_EVENTS.lock()
            && current.as_ref().is_some_and(|(id, _)| *id == self.id)
        {
            *current = None;
        }
        let _ = jni::with_env(|env| {
            let activity = jni::activity(env)?;
            env.call_method(
                &activity,
                ::jni::jni_str!("cancelDictation"),
                ::jni::jni_sig!("(J)V"),
                &[::jni::objects::JValue::Long(self.id)],
            )
            .map_err(|error| {
                env.exception_clear();
                error.to_string()
            })?;
            Ok(())
        });
    }
}

pub(crate) fn finish_dictation() {
    let _ = jni::with_env(|env| {
        let activity = jni::activity(env)?;
        env.call_method(
            &activity,
            ::jni::jni_str!("finishDictation"),
            ::jni::jni_sig!("()V"),
            &[],
        )
        .map_err(|error| {
            env.exception_clear();
            error.to_string()
        })?;
        Ok(())
    });
}

#[unsafe(no_mangle)]
extern "system" fn Java_io_github_behzade_farcaster_mobile_FarcasterActivity_nativeDictationResult<
    'local,
>(
    mut env: ::jni::EnvUnowned<'local>,
    _class: ::jni::objects::JClass<'local>,
    id: i64,
    error: ::jni::objects::JString<'local>,
) {
    env.with_env(|_env| -> ::jni::errors::Result<()> {
        let result = if error.is_null() {
            Ok(())
        } else {
            Err(error.to_string())
        };
        if let Ok(current) = DICTATION_EVENTS.lock()
            && let Some((active_id, sender)) = current.as_ref()
            && *active_id == id
        {
            let _ = sender.try_send(result);
        }
        Ok(())
    })
    .resolve::<::jni::errors::LogErrorAndDefault>();
}

static SCANS: LazyLock<(
    async_channel::Sender<(i64, ScanResult)>,
    async_channel::Receiver<(i64, ScanResult)>,
)> = LazyLock::new(|| async_channel::bounded(4));

pub(crate) async fn scan_pairing_qr() -> ScanResult {
    use std::sync::atomic::{AtomicI64, Ordering};

    static SCAN_ID: AtomicI64 = AtomicI64::new(0);
    let id = SCAN_ID.fetch_add(1, Ordering::Relaxed);
    jni::with_env(|env| {
        let activity = jni::activity(env)?;
        env.call_method(
            &activity,
            ::jni::jni_str!("scanPairingQr"),
            ::jni::jni_sig!("(J)V"),
            &[::jni::objects::JValue::Long(id)],
        )
        .map_err(|error| {
            env.exception_clear();
            error.to_string()
        })?;
        Ok(())
    })?;

    while let Ok((result_id, result)) = SCANS.1.recv().await {
        if result_id == id {
            return result;
        }
    }
    Ok(None)
}

#[unsafe(no_mangle)]
extern "system" fn Java_io_github_behzade_farcaster_mobile_FarcasterActivity_nativePairingScanResult<
    'local,
>(
    mut env: ::jni::EnvUnowned<'local>,
    _class: ::jni::objects::JClass<'local>,
    id: i64,
    uri: ::jni::objects::JString<'local>,
    error: ::jni::objects::JString<'local>,
) {
    env.with_env(|_| -> ::jni::errors::Result<()> {
        let result = if !error.is_null() {
            Err(error.to_string())
        } else if uri.is_null() {
            Ok(None)
        } else {
            Ok(Some(uri.to_string()))
        };
        let _ = SCANS.0.try_send((id, result));
        Ok(())
    })
    .resolve::<::jni::errors::LogErrorAndDefault>();
}

#[unsafe(no_mangle)]
extern "system" fn Java_io_github_behzade_farcaster_mobile_PairingScannerActivity_nativeDecodePairingQr<
    'local,
>(
    mut env: ::jni::EnvUnowned<'local>,
    _class: ::jni::objects::JClass<'local>,
    frame: ::jni::objects::JByteArray<'local>,
    width: i32,
    height: i32,
) -> ::jni::objects::JString<'local> {
    use ::jni::objects::JString;
    use std::cell::RefCell;

    thread_local! {
        static QR_DECODER: RefCell<quircs::Quirc> = RefCell::default();
    }

    env.with_env(|env| -> ::jni::errors::Result<JString<'local>> {
        if width <= 0 || height <= 0 || i64::from(width) * i64::from(height) > 1280 * 960 {
            return Ok(JString::default());
        }
        let bytes = env.convert_byte_array(&frame)?;
        let Some(luma) = bytes.get(..width as usize * height as usize) else {
            return Ok(JString::default());
        };
        let uri = QR_DECODER.with_borrow_mut(|decoder| {
            decoder
                .identify(width as usize, height as usize, luma)
                .filter_map(|code| code.ok()?.decode().ok())
                .filter_map(|decoded| String::from_utf8(decoded.payload).ok())
                .find(|text| farcaster_pairing::Invite::from_uri(text).is_ok())
        });
        match uri {
            Some(uri) => env.new_string(uri),
            None => Ok(JString::default()),
        }
    })
    .resolve::<::jni::errors::LogErrorAndDefault>()
}
