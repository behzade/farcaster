use std::{path::Path, process::Command};

use gpui::{AnyWindowHandle, Entity, TestAppContext, VisualTestContext};

use super::{FarcasterApp, runtime::TestRuntime, ui::theme::install_component_theme};

const ISOLATED_APP_TEST: &str = "FARCASTER_OFFLINE_APP_TEST_CHILD";
const INHERITED_ENV: &[&str] = &[
    "DEBUG",
    "FARCASTER_PERF_TRACE",
    "FARCASTER_TEST_CODEX_PROGRAM",
    "FARCASTER_TEST_CODEX_HOME",
    "FARCASTER_TEST_FULL_HISTORY_ONLY",
    "FARCASTER_TEST_REOPEN_SAVED",
    "FARCASTER_TEST_CODEX_THREAD",
];

pub(crate) const PNG: &[u8] = include_bytes!("../../assets/icons/app/icon_16x16.png");

pub(crate) fn image_attachment() -> super::composer::ComposerFile {
    super::composer::ComposerFile::store("image.png", PNG).expect("test image")
}

pub(crate) fn trusted_checkout(path: &Path, remote: &str) {
    std::fs::create_dir(path).unwrap();
    let git = |args: &[&str]| {
        let status = Command::new("git")
            .current_dir(path)
            .args(args)
            .status()
            .unwrap();
        assert!(status.success());
    };
    git(&["init", "-q"]);
    git(&["remote", "add", "origin", remote]);
    super::project::trust::apply(path, crate::projects::TrustChoice::TrustProject).unwrap();
}

pub(crate) fn with_offline_app(
    test_name: &str,
    cx: &mut TestAppContext,
    test: impl FnOnce(&mut VisualTestContext, &Entity<FarcasterApp>, &TestRuntime, &Path),
) {
    with_prepared_offline_app(test_name, cx, |_| {}, test);
}

pub(crate) fn with_prepared_offline_app(
    test_name: &str,
    cx: &mut TestAppContext,
    prepare: impl FnOnce(&Path),
    test: impl FnOnce(&mut VisualTestContext, &Entity<FarcasterApp>, &TestRuntime, &Path),
) {
    let (runtime, test_runtime) = super::runtime::RuntimeHandle::offline_for_test();
    with_app(
        test_name,
        cx,
        prepare,
        move |_| runtime,
        move |cx, app, project| test(cx, app, &test_runtime, project),
    );
}

pub(crate) fn with_runtime_app(
    test_name: &str,
    cx: &mut TestAppContext,
    runtime: impl FnOnce(&Path) -> super::runtime::RuntimeHandle,
    test: impl FnOnce(&mut VisualTestContext, &Entity<FarcasterApp>, &Path),
) {
    with_app(test_name, cx, |_| {}, runtime, test);
}

fn with_app(
    test_name: &str,
    cx: &mut TestAppContext,
    prepare: impl FnOnce(&Path),
    runtime: impl FnOnce(&Path) -> super::runtime::RuntimeHandle,
    test: impl FnOnce(&mut VisualTestContext, &Entity<FarcasterApp>, &Path),
) {
    if isolated_test_output(test_name, &[]).is_some() {
        return;
    }

    let project = tempfile::tempdir().expect("isolated app project");
    let project_path = project.path().to_path_buf();
    prepare(&project_path);
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        crate::app::ui::primitives::init_tooltips(cx);
        install_component_theme(cx);
        cx.bind_keys(super::ui::keybindings::bindings(cx));
    });
    let (workgraph_updates, workgraph_rx) = async_channel::unbounded();
    let (worker_updates, worker_rx) = async_channel::unbounded();
    let runtime = runtime(&project_path);
    let window = cx.add_window(|window, cx| {
        FarcasterApp::new_offline_for_test(
            project_path.clone(),
            runtime,
            workgraph_rx,
            worker_rx,
            window,
            cx,
        )
    });
    let app = window.root(cx).expect("offline app root");
    let window: AnyWindowHandle = window.into();
    let cx = VisualTestContext::from_window(window, cx).into_mut();
    let _updates = (workgraph_updates, worker_updates);
    cx.run_until_parked();
    test(cx, &app, project.path());
}

/// The parent runs this test in a clean data directory. Only the child gets `None`.
#[allow(clippy::print_stderr)]
pub(crate) fn isolated_test_output(
    test_name: &str,
    env: &[(&str, &str)],
) -> Option<std::process::Output> {
    let test_name = test_name
        .split_once("::")
        .map_or(test_name, |(_, test_name)| test_name);
    if std::env::var(ISOLATED_APP_TEST).as_deref() == Ok(test_name) {
        return None;
    }
    let sandbox = tempfile::tempdir().expect("isolated app test directory");
    let mut command = Command::new(std::env::current_exe().expect("current test executable"));
    command
        .args(["--exact", test_name, "--nocapture", "--include-ignored"])
        .env_clear()
        .env(ISOLATED_APP_TEST, test_name)
        .env("FARCASTER_DATA_DIR", sandbox.path().join("data"))
        .env("HOME", sandbox.path())
        .env("PATH", "/usr/bin:/bin")
        .env("SHELL", "/bin/sh")
        .current_dir(sandbox.path());
    for name in INHERITED_ENV {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    let output = command
        .envs(env.iter().copied())
        .output()
        .expect("run isolated app test");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "isolated app test failed:\n{}\n{}",
        stdout,
        stderr,
    );
    assert!(
        stdout.contains("1 passed") || stderr.contains("1 passed"),
        "isolated app filter did not run exactly one test:\n{stdout}\n{stderr}",
    );
    let trace = std::env::var("FARCASTER_PERF_TRACE").ok();
    if super::infrastructure::performance::trace_from_env(trace.as_deref()) {
        eprint!("{stdout}{stderr}");
    }
    Some(output)
}

impl FarcasterApp {
    pub(crate) fn transcript_list(
        &self,
        cx: &gpui::App,
    ) -> farcaster_chat_ui::list::TranscriptListState {
        self.views.transcript.read(cx).list.clone()
    }

    pub(crate) fn scroll_transcript_to_row(&self, index: usize, cx: &mut gpui::Context<Self>) {
        self.transcript_list(cx).scroll_to(gpui::ListOffset {
            item_ix: index,
            offset_in_item: gpui::px(0.0),
        });
        self.notify_transcript(cx);
    }
}
