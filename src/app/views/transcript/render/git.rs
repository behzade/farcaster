use std::path::{Path, PathBuf};

use gpui::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, Styled as _, WeakEntity,
    Window, div,
};

use crate::{
    app::{
        FarcasterApp,
        ui::{
            primitives::{ButtonTone, button},
            theme::theme,
        },
    },
    conversation::GitActions,
    repository::{BackendPreference, GitPreview, RepositoryBackend},
};

const STAGED: &str = "Current staged diff";

pub(super) fn controls(
    key: usize,
    git: &GitActions,
    entity: WeakEntity<FarcasterApp>,
) -> impl IntoElement {
    let mut row = div()
        .flex()
        .flex_wrap()
        .gap(theme().space.xs)
        .mt(theme().space.xs);
    let action = |id: String, label: String, preview: GitPreview| {
        let entity = entity.clone();
        let cwd = git.cwd.clone();
        button(
            id.clone(),
            label,
            ButtonTone::Neutral,
            true,
            move |window, cx| {
                let _ = entity.update(cx, |app, cx| {
                    app.open_git_preview(cwd.clone(), preview.clone(), window, cx);
                });
            },
        )
        .debug_selector(move || id.clone())
    };
    if git.staged {
        row = row.child(action(
            format!("git-staged-{key}"),
            STAGED.into(),
            GitPreview::Staged,
        ));
    }
    if let Some(commits) = &git.commits {
        if commits.is_empty() {
            return row.child(button(
                format!("git-commit-{key}"),
                "Commit ID unavailable",
                ButtonTone::Neutral,
                false,
                |_, _| {},
            ));
        }
        row = row.children(commits.iter().enumerate().map(|(index, id)| {
            action(
                format!("git-commit-{key}-{index}"),
                format!("Commit {id}"),
                GitPreview::Commit(id.clone()),
            )
        }));
    }
    row
}

fn load_preview(project: &Path, cwd: &Path, preview: &GitPreview) -> Result<String, String> {
    let backend = RepositoryBackend::discover(project, BackendPreference::Git)
        .map_err(|e| e.to_string())?
        .ok_or("No Git repository in this project.")?;
    if !cwd.is_absolute()
        || cwd.canonicalize().as_ref().ok() != Some(&backend.location().project_root)
    {
        return Err("This reply refers to a different project directory.".into());
    }
    let text = backend.git_preview(preview).map_err(|e| e.to_string())?;
    if !text.is_empty() {
        return Ok(text);
    }
    match preview {
        GitPreview::Staged => Ok("No changes are staged in this project.".into()),
        GitPreview::Commit(_) => Err("No commit details available for this project.".into()),
    }
}

impl FarcasterApp {
    pub(in crate::app) fn open_git_preview(
        &mut self,
        cwd: PathBuf,
        preview: GitPreview,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = match preview {
            GitPreview::Staged => STAGED,
            GitPreview::Commit(_) => "Commit details",
        };
        let project = self.workspace_project();
        if !self.project.repository.allows_execution_in(&project) {
            self.notify_workspace_error(
                title,
                "Trust this project before opening Git details.".into(),
                cx,
            );
            return;
        }
        let target = self.composer.sessions.current_target().to_owned();
        let root = project.clone();
        let task = cx
            .background_executor()
            .spawn(async move { load_preview(&root, &cwd, &preview) });
        cx.spawn_in(window, async move |weak, cx| {
            let result = task.await;
            let _ = weak.update_in(cx, |app, window, cx| {
                if app.workspace_project() != project
                    || app.composer.sessions.current_target() != target
                    || !app.project.repository.allows_execution_in(&project)
                    || app.native_workspace_covered_by_overlay()
                {
                    return;
                }
                match result {
                    Ok(text) => {
                        let cwd = project.display().to_string().into();
                        app.open_text_detail(title, text, Some(cwd), window, cx);
                    }
                    Err(error) => app.notify_workspace_error(title, error, cx),
                }
            });
        })
        .detach();
    }
}
