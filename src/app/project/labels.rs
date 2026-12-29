use std::{collections::HashMap, path::Path};

use super::ProjectState;

impl ProjectState {
    pub(in crate::app) fn label(&self, path: &Path) -> String {
        self.names
            .get(self.default_for(path))
            .filter(|name| !name.is_empty())
            .cloned()
            .unwrap_or_else(|| directory_label(path))
    }

    pub(in crate::app) fn detail(&self, path: &Path) -> String {
        format!("{} · {}", self.label(path), path.display())
    }

    pub(in crate::app) fn labels<'a>(
        &self,
        paths: impl IntoIterator<Item = &'a Path>,
    ) -> Vec<String> {
        distinct_labels(paths.into_iter().map(|path| (path, self.label(path))))
    }
}

pub(in crate::app) fn directory_label(path: &Path) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .map_or_else(|| path.display().to_string(), str::to_owned)
}

// Keep the project name visible even when two remotes share a name.
pub(in crate::app) fn distinct_labels<'a>(
    projects: impl IntoIterator<Item = (&'a Path, String)>,
) -> Vec<String> {
    let (paths, labels): (Vec<_>, Vec<_>) = projects.into_iter().unzip();
    let mut counts = HashMap::new();
    for label in &labels {
        *counts.entry(label).or_insert(0) += 1;
    }
    if counts.len() == labels.len() {
        return labels;
    }
    let mut suffixes = HashMap::new();
    for suffix in paths.iter().flat_map(|path| path_suffixes(path)) {
        *suffixes.entry(suffix).or_insert(0) += 1;
    }
    labels
        .iter()
        .zip(paths)
        .map(|(name, path)| {
            if counts[name] == 1 {
                return name.clone();
            }
            let suffix = path_suffixes(path)
                .find(|suffix| suffixes[suffix] == 1)
                .unwrap_or(path)
                .display();
            if path.file_name().and_then(|part| part.to_str()) == Some(name) {
                suffix.to_string()
            } else {
                format!("{name} · {suffix}")
            }
        })
        .collect()
}

fn path_suffixes(path: &Path) -> impl Iterator<Item = &Path> {
    path.ancestors()
        .skip(1)
        .filter_map(|parent| path.strip_prefix(parent).ok())
}
