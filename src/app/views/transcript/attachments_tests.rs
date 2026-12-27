use super::*;
use crate::conversation::ConversationState;
use serde_json::json;

#[gpui::test]
fn image_thumbnails_only_load_the_expected_local_snapshot(cx: &mut gpui::TestAppContext) {
    use gpui::Asset as _;
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::image_thumbnails_only_load_the_expected_local_snapshot"
        ),
        cx,
        |cx, _, _, project| {
            let png = include_bytes!("../../../../assets/icons/app/icon_16x16.png");
            let source = project.join("image.png");
            std::fs::write(&source, png).expect("image fixture");
            let snapshot = crate::app::composer::ComposerFile::import(&source).expect("snapshot");
            let size = png.len() as u64;
            cx.update(|_, cx| {
                let mut load = |path, size| {
                    futures::executor::block_on(SnapshotPreview::load((path, size), cx))
                };
                assert!(load(source, size).is_err());
                assert!(load(snapshot.path.clone(), size + 1).is_err());
                assert!(load(snapshot.path, size).is_ok());
            });
        },
    );
}

#[test]
fn image_captions_use_context_without_inspecting_scripts() {
    for (args, metadata, expected) in [
        (
            json!({"title":"  Inspect appearance settings  ","code":"irrelevant"}),
            json!({"title":"js"}),
            "Inspect appearance settings",
        ),
        (
            json!({"title":"  "}),
            json!({"title":"App screenshot"}),
            "App screenshot",
        ),
        (
            json!({"path":"/tmp/composer.png"}),
            json!({"title":"js"}),
            "composer.png",
        ),
        (
            json!({}),
            json!({"targets":["/tmp/settings.png"]}),
            "settings.png",
        ),
        (
            json!({"code":"await capture('invented title')"}),
            json!({"title":"js"}),
            "js",
        ),
    ] {
        let mut state = ConversationState::default();
        state.reduce(&json!({"type":"tool_execution_start", "toolCallId":"capture", "toolName":"js", "args":args, "toolMetadata":metadata}));
        assert_eq!(image_caption(&state.items[0]), expected);
    }
}
