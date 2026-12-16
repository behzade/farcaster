use std::cell::RefCell;

use gpui::SharedString;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum FontRole {
    Interface,
    Monospace,
}

pub(crate) const UI_FONT_FAMILY: FontRole = FontRole::Interface;
pub(crate) const MONO_FONT_FAMILY: FontRole = FontRole::Monospace;

// GPUI builds the view tree on the UI thread. Resolve each role when a view
// asks for its font so a settings change also reaches already-open views.
thread_local! {
    static FAMILIES: RefCell<[SharedString; 2]> =
        RefCell::new(FontRole::ALL.map(|role| role.default_family().into()));
}

impl FontRole {
    pub(crate) const ALL: [Self; 2] = [Self::Interface, Self::Monospace];

    pub(crate) fn default_family(self) -> &'static str {
        match self {
            Self::Interface => "Source Sans 3",
            Self::Monospace => "Lilex",
        }
    }

    pub(crate) fn family(self) -> SharedString {
        FAMILIES.with_borrow(|families| families[self as usize].clone())
    }

    pub(crate) fn set_family(self, family: SharedString) {
        FAMILIES.with_borrow_mut(|families| families[self as usize] = family);
    }
}

impl From<FontRole> for SharedString {
    fn from(role: FontRole) -> Self {
        role.family()
    }
}
