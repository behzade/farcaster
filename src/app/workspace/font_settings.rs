use super::*;
use crate::{
    app::ui::theme::{FontRole, install_component_theme},
    storage::FontFamilies,
};
use gpui::{App, SharedString, TextSystem, font, px};
use gpui_component::{
    IndexPath,
    select::{SearchableVec, SelectEvent, SelectState},
};

pub(in crate::app) struct FontSettings {
    saved: FontFamilies,
    pickers: Option<[FontPicker; 2]>,
    pub(in crate::app) loading: Option<Task<()>>,
    pub(in crate::app) error: Option<String>,
}

type FontList = SearchableVec<FontOption>;

struct FontPicker {
    state: Entity<SelectState<FontList>>,
    _subscription: Subscription,
}

#[derive(Clone)]
pub(in crate::app) struct FontOption {
    pub(in crate::app) family: SharedString,
    pub(in crate::app) title: SharedString,
}

const SYSTEM_UI: &str = ".SystemUIFont";

impl FontOption {
    fn new(role: FontRole, family: SharedString) -> Self {
        let title = match family.as_ref() {
            SYSTEM_UI if cfg!(target_os = "macos") => "System UI (SF Pro)".into(),
            SYSTEM_UI => "System UI".into(),
            name if name == role.default_family() => format!("{name} (default)").into(),
            _ => family.clone(),
        };
        Self { family, title }
    }
}

impl FontSettings {
    pub(in crate::app) fn new(saved: Result<FontFamilies, String>, cx: &App) -> Self {
        let (saved, error) = match saved {
            Ok(saved) => (saved, None),
            Err(error) => (FontFamilies::default(), Some(error)),
        };
        let settings = Self {
            saved,
            error,
            pickers: None,
            loading: None,
        };
        // Avoid enumerating system fonts at startup for the bundled defaults.
        let mut installed = None;
        for role in FontRole::ALL {
            let family = settings.preference(role).filter(|name| {
                if *name == SYSTEM_UI {
                    return role == FontRole::Interface;
                }
                installed
                    .get_or_insert_with(|| cx.text_system().all_font_names())
                    .iter()
                    .any(|family| family == name)
                    && is_monospaced(cx.text_system(), name)
                        .is_some_and(|mono| role == FontRole::Interface || mono)
            });
            role.set_family(
                family.map_or_else(|| role.default_family().into(), |s| s.to_owned().into()),
            );
        }
        settings
    }

    pub(in crate::app) fn picker(&self, role: FontRole) -> Option<&Entity<SelectState<FontList>>> {
        self.pickers
            .as_ref()
            .map(|pickers| &pickers[role as usize].state)
    }

    fn preference(&self, role: FontRole) -> Option<&str> {
        match role {
            FontRole::Interface => self.saved.interface.as_deref(),
            FontRole::Monospace => self.saved.monospace.as_deref(),
        }
    }

    pub(in crate::app) fn missing(&self, role: FontRole) -> Option<&str> {
        self.preference(role)
            .filter(|name| *name != role.family().as_ref())
    }
}

// GPUI can resolve a missing family to a fallback. Check the original family
// and glyphs before offering it, and compare advances in the actual renderer.
fn is_monospaced(text: &TextSystem, name: &str) -> Option<bool> {
    let descriptor = font(name.to_owned());
    let id = text.resolve_font(&descriptor);
    if text.get_font_for_id(id)?.family != descriptor.family {
        return None;
    }
    let width = |ch| text.advance(id, px(16.), ch).ok().map(|size| size.width);
    let em = width('m').filter(|w| *w > px(0.))?;
    let mut mono = true;
    for ch in ['i', 'W', '0', ' '] {
        mono &= width(ch)? == em;
    }
    Some(mono)
}

fn font_options(text: &TextSystem) -> [Vec<FontOption>; 2] {
    let mut options = FontRole::ALL.map(|role| {
        let mut items = vec![FontOption::new(role, role.default_family().into())];
        if role == FontRole::Interface {
            items.push(FontOption::new(role, SYSTEM_UI.into()));
        }
        items
    });
    for name in text.all_font_names() {
        if name.starts_with('.') {
            continue;
        }
        let Some(mono) = is_monospaced(text, &name) else {
            continue;
        };
        let family = SharedString::from(name);
        for role in FontRole::ALL {
            if family != role.default_family() && (role == FontRole::Interface || mono) {
                options[role as usize].push(FontOption::new(role, family.clone()));
            }
        }
    }
    options
}

impl FontPicker {
    fn new(role: FontRole, window: &mut Window, cx: &mut Context<FarcasterApp>) -> Self {
        let current = FontOption::new(role, role.family());
        let state = cx.new(|cx| {
            let items = FontList::new(vec![current]);
            SelectState::new(items, Some(IndexPath::new(0)), window, cx).searchable(true)
        });
        let subscription = cx.subscribe_in(
            &state,
            window,
            move |app, state, event: &SelectEvent<FontList>, window, cx| {
                let SelectEvent::Confirm(Some(name)) = event else {
                    return;
                };
                if let Err(error) = app.select_font(role, name, cx) {
                    app.settings.fonts.error = Some(error);
                    state.update(cx, |state, cx| {
                        state.set_selected_value(&role.family(), window, cx)
                    });
                }
                cx.notify();
            },
        );
        Self {
            state,
            _subscription: subscription,
        }
    }
}

impl FarcasterApp {
    pub(in crate::app) fn prepare_font_settings(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let fonts = &mut self.settings.fonts;
        if fonts.pickers.is_some() {
            return;
        }
        fonts.pickers = Some(FontRole::ALL.map(|role| FontPicker::new(role, window, cx)));
        let text = cx.text_system().clone();
        let options = cx
            .background_executor()
            .spawn(async move { font_options(&text) });
        fonts.loading = Some(cx.spawn_in(window, async move |this, cx| {
            let options = options.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let fonts = &mut this.settings.fonts;
                if let Some(pickers) = &fonts.pickers {
                    for (picker, items) in pickers.iter().zip(options) {
                        picker.state.update(cx, |state, cx| {
                            state.set_items(FontList::new(items), window, cx);
                        });
                    }
                }
                fonts.loading = None;
                cx.notify();
            });
        }));
    }

    fn select_font(
        &mut self,
        role: FontRole,
        family: &SharedString,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let mut saved = self.settings.fonts.saved.clone();
        let selection = (family != role.default_family()).then(|| family.to_string());
        match role {
            FontRole::Interface => saved.interface = selection,
            FontRole::Monospace => saved.monospace = selection,
        }
        crate::app::persistence::open()?.save_font_families(&saved)?;
        self.settings.fonts.saved = saved;
        self.settings.fonts.error = None;
        role.set_family(family.clone());
        install_component_theme(cx);
        self.notify_appearance(cx);
        cx.refresh_windows();
        Ok(())
    }
}
