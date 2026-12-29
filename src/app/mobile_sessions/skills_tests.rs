use super::*;
use crate::app::mobile_sessions::tests::chat;

fn command(name: &str, source: SlashCommandSource) -> SlashCommand {
    SlashCommand {
        name: name.into(),
        description: Some("Review changes".into()),
        source,
    }
}

#[test]
fn matching_catalog_uses_the_desktop_aliases_and_excludes_non_skills() {
    use SlashCommandSource::{Extension, Prompt, Skill};
    let project = Path::new("/work");
    let snapshot = RuntimeSnapshot {
        project: project.into(),
        harness: Some(Backend::Codex),
        profile_id: Some("work".into()),
        commands: vec![
            command("skill:commit", Skill),
            command("review", Prompt),
            command("skill:review", Skill),
            command("skill:review", Skill),
            command("skill:check", Skill),
            command("not a token", Skill),
            command("compact", Extension),
        ],
        ..Default::default()
    };
    let skills = known(&snapshot, project, Backend::Codex, Some("work")).expect("matching catalog");
    assert_eq!(
        skills
            .iter()
            .filter_map(|s| s.alias.as_deref())
            .collect::<Vec<_>>(),
        ["skill:commit", "skill:review", "check"]
    );
    let leading = choices(Backend::Pi, &snapshot.commands);
    assert_eq!(leading[0].command, "skill:commit");
    assert!(leading.iter().all(|skill| skill.alias.is_none()));
    for (path, harness, profile) in [
        (project, Backend::Codex, None),
        (project, Backend::Pi, Some("work")),
        (Path::new("/elsewhere"), Backend::Codex, Some("work")),
    ] {
        assert!(known(&snapshot, path, harness, profile).is_none());
    }
}

#[test]
fn skill_list_caps_count_and_description_bytes_without_splitting_unicode() {
    let mut commands = (0..1025)
        .map(|index| command(&format!("skill:entry-{index}"), SlashCommandSource::Skill))
        .collect::<Vec<_>>();
    let prefix = "a".repeat(511);
    commands[0].description = Some(format!("{prefix}🎯"));
    let skills = choices(Backend::Codex, &commands);
    assert_eq!(skills.len(), 1024);
    assert_eq!(skills[0].description.as_ref(), Some(&prefix));
    assert_eq!(skills[1023].alias.as_deref(), Some("entry-1023"));
}

#[cfg(unix)]
const CODEX_FIXTURE: &str = r#"#!/usr/bin/env python3
import json, sys
for line in sys.stdin:
    request = json.loads(line)
    if "id" not in request:
        continue
    if request["method"] == "initialize":
        result = dict(userAgent="fixture", codexHome="/fixture", platformFamily="unix", platformOs="macos")
    else:
        assert request["method"] == "skills/list"
        result = dict(data=[dict(cwd=request["params"]["cwds"][0], skills=[
            dict(name="cold", path="/private/cold/SKILL.md", description="Cold skill", enabled=True)])])
    print(json.dumps(dict(id=request["id"], result=result)), flush=True)
"#;

#[cfg(unix)]
#[gpui::test]
fn skills_use_a_trusted_profile_or_the_requested_session(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::skills_use_a_trusted_profile_or_the_requested_session"
        ),
        cx,
        |cx, app, runtime, project| {
            cx.update(|_, cx| {
                app.update(cx, |app, cx| {
                    check_skill_requests(app, cx, runtime, project);
                });
            });
        },
    );
}

#[cfg(unix)]
fn check_skill_requests(
    app: &mut FarcasterApp,
    cx: &mut Context<FarcasterApp>,
    runtime: &crate::app::runtime::TestRuntime,
    project: &Path,
) {
    use crate::app::mobile_sessions::tests::finish_setup;
    use std::os::unix::fs::PermissionsExt;

    let fixture = project.join("fixture");
    fs::write(&fixture, CODEX_FIXTURE).expect("write test executable");
    fs::set_permissions(&fixture, fs::Permissions::from_mode(0o700)).expect("set permissions");
    let profile = uuid::Uuid::new_v4().to_string();
    app.settings
        .harness_profiles
        .replace(vec![crate::agents::HarnessProfile {
            id: profile.clone(),
            name: "Fixture".into(),
            backend: Backend::Codex,
            executable: fixture,
            data_directory: None,
        }])
        .expect("install fixture profile");
    app.project.registered = vec![project.into()];
    let device = DeviceKey::generate().public();
    let mut row = chat(project, 42, false);
    row.harness = Backend::Codex;
    row.profile_id = Some(profile.clone());
    app.sessions.all = vec![row.clone()].into();
    let request = || Request::SetupChat {
        project: mobile_project_id(project),
        setup: link::ChatSetup::Skills {
            directory: None,
            backend: Backend::Codex.as_str().into(),
            profile: Some(profile.clone()),
        },
    };
    assert!(matches!(
        finish_setup(app, device, request(), cx),
        Work::Ready(Response::Rejected(_))
    ));
    assert!(matches!(
        app.mobile_skills(42),
        Work::Ready(Response::Rejected(_))
    ));
    trust::apply(project, crate::projects::TrustChoice::TrustProject).expect("trust test project");
    let Work::Ready(Response::Skills(skills)) = finish_setup(app, device, request(), cx) else {
        panic!("no project skills")
    };
    assert_eq!(skills[0].alias.as_deref(), Some("cold"));
    assert_eq!(skills[0].description.as_deref(), Some("Cold skill"));

    // A different chat is active on desktop, even though its profile matches.
    let resident = RuntimeSnapshot {
        project: project.into(),
        harness: Some(row.harness),
        profile_id: Some(profile),
        commands: vec![command("skill:resident", SlashCommandSource::Skill)],
        ..Default::default()
    };
    app.snapshot = Arc::new(RuntimeSnapshot {
        selected_session: Some(project.join("other")),
        commands: vec![command("skill:unrelated", SlashCommandSource::Skill)],
        ..resident.clone()
    });
    while runtime.try_recv_command().is_some() {}
    let inspect = |work: Work| {
        let Some(RuntimeCommand::InspectSession { session, reply }) = runtime.try_recv_command()
        else {
            panic!("expected a session inspection")
        };
        assert_eq!(session.app_session_id, 42);
        reply
            .try_send((Some(Arc::new(resident.clone())), None))
            .expect("send resident snapshot");
        futures::executor::block_on(work.finish())
    };
    let Response::Skills(skills) =
        inspect(app.prepare_mobile_request(device, Request::Skills { session: 42 }, cx))
    else {
        panic!("no session skills")
    };
    assert_eq!(skills[0].alias.as_deref(), Some("resident"));
    let Response::SessionInfo { controls, .. } =
        inspect(app.prepare_mobile_request(device, Request::SessionInfo { session: 42 }, cx))
    else {
        panic!("no session controls")
    };
    assert_eq!(controls.skills, Some(skills));
}
