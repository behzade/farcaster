mod editor;
mod shell;
mod surface_switcher;
mod terminal;

pub(super) use shell::new_session_button;

#[cfg(test)]
#[path = "toolbar_tests.rs"]
mod toolbar_tests;
