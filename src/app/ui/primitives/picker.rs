use std::{cell::RefCell, ops::Range, rc::Rc};

use gpui::{
    App, Context, InteractiveElement as _, Keystroke, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Window, div,
};
use gpui_component::{
    IndexPath,
    kbd::Kbd,
    list::{ListDelegate, ListItem, ListState},
};

use crate::{
    app::RemoveProject,
    app::ui::assets::AppIcon,
    app::ui::primitives::{AppIconSize, app_icon, icon_control},
    app::ui::theme::theme,
};

#[derive(Clone)]
pub(crate) struct PickerRow {
    pub(crate) id: String,
    pub(crate) icon: AppIcon,
    pub(crate) label: String,
    pub(crate) detail: Option<String>,
    pub(crate) section: &'static str,
    opens_page: bool,
    shortcut_keys: Vec<String>,
    removable_project: Option<std::path::PathBuf>,
    disabled: bool,
    search: String,
}

impl PickerRow {
    pub(crate) fn new(
        id: impl Into<String>,
        icon: AppIcon,
        label: impl Into<String>,
        detail: Option<String>,
        shortcut: Option<String>,
        keywords: &str,
    ) -> Self {
        let label = label.into();
        let search = format!(
            "{label} {} {keywords}",
            detail.as_deref().unwrap_or_default()
        )
        .to_lowercase();
        let shortcut_keys = shortcut
            .as_deref()
            .map(|shortcut| shortcut.split_whitespace().map(str::to_owned).collect())
            .unwrap_or_default();
        Self {
            id: id.into(),
            icon,
            label,
            detail,
            section: "",
            opens_page: false,
            shortcut_keys,
            removable_project: None,
            disabled: false,
            search,
        }
    }

    pub(crate) fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub(crate) fn section(mut self, section: &'static str) -> Self {
        self.section = section;
        self
    }

    pub(crate) fn opens_page(mut self, opens_page: bool) -> Self {
        self.opens_page = opens_page;
        self
    }

    pub(crate) fn removable_project(mut self, project: std::path::PathBuf) -> Self {
        self.removable_project = Some(project);
        self
    }

    fn matches(&self, query: &str) -> bool {
        query
            .split_whitespace()
            .all(|term| self.search.contains(&term.to_lowercase()))
    }
}

type SearchHandler =
    Box<dyn Fn(&str, &mut Window, &mut Context<ListState<PickerDelegate>>) -> gpui::Task<()>>;

pub(crate) struct PickerDelegate {
    search_handler: Option<SearchHandler>,
    search_task: Option<gpui::Task<()>>,
    all_rows: Vec<PickerRow>,
    visible_rows: Vec<PickerRow>,
    sections: Vec<Range<usize>>,
    selected_index: Option<IndexPath>,
    searching: bool,
    confirmed_id: Rc<RefCell<Option<String>>>,
    query: Rc<RefCell<String>>,
}

pub(crate) struct PickerHandles {
    pub(crate) confirmed_id: Rc<RefCell<Option<String>>>,
    pub(crate) query: Rc<RefCell<String>>,
}

impl PickerDelegate {
    pub(crate) fn new(rows: Vec<PickerRow>) -> (Self, PickerHandles) {
        let confirmed_id = Rc::new(RefCell::new(None));
        let query = Rc::new(RefCell::new(String::new()));
        let mut delegate = Self {
            search_handler: None,
            search_task: None,
            visible_rows: Vec::new(),
            sections: Vec::new(),
            all_rows: rows,
            selected_index: None,
            searching: false,
            confirmed_id: Rc::clone(&confirmed_id),
            query: Rc::clone(&query),
        };
        delegate.filter_rows("");
        (
            delegate,
            PickerHandles {
                confirmed_id,
                query,
            },
        )
    }

    pub(crate) fn on_search(&mut self, handler: SearchHandler) {
        self.search_handler = Some(handler);
    }

    pub(crate) fn row_count(&self) -> usize {
        self.all_rows.len()
    }

    pub(crate) fn replace_rows(&mut self, rows: Vec<PickerRow>) -> Option<IndexPath> {
        let selected_id = self
            .selected_index
            .and_then(|index| self.row(index))
            .map(|row| row.id.clone());
        self.all_rows = rows;
        let query = self.query.borrow().clone();
        self.filter_rows(if self.search_handler.is_some() {
            ""
        } else {
            query.trim()
        });
        self.selected_index = self.preferred_index(
            selected_id.and_then(|id| self.visible_rows.iter().position(|row| row.id == id)),
        );
        self.selected_index
    }

    fn filter_rows(&mut self, query: &str) {
        self.visible_rows = self
            .all_rows
            .iter()
            .filter(|row| row.matches(query))
            .cloned()
            .collect();
        if !query.is_empty() {
            let terms = query.to_lowercase();
            self.visible_rows.sort_by_key(|row| {
                let label = row.label.to_lowercase();
                (
                    row.disabled,
                    !terms.split_whitespace().all(|term| label.contains(term)),
                )
            });
        }
        self.sections.clear();
        for (index, row) in self.visible_rows.iter().enumerate() {
            if index == 0
                || (query.is_empty() && row.section != self.visible_rows[index - 1].section)
            {
                self.sections.push(index..index + 1);
            } else if let Some(section) = self.sections.last_mut() {
                section.end = index + 1;
            }
        }
        self.selected_index = self.preferred_index(None);
    }

    fn row(&self, index: IndexPath) -> Option<&PickerRow> {
        let range = self.sections.get(index.section)?;
        (index.row < range.len()).then(|| &self.visible_rows[range.start + index.row])
    }

    fn index(&self, flat: usize) -> Option<IndexPath> {
        self.sections
            .iter()
            .enumerate()
            .find_map(|(section, range)| {
                range.contains(&flat).then(|| IndexPath {
                    section,
                    row: flat - range.start,
                    ..Default::default()
                })
            })
    }

    pub(crate) fn preferred_index(&self, preferred: Option<usize>) -> Option<IndexPath> {
        preferred
            .filter(|index| {
                self.visible_rows
                    .get(*index)
                    .is_some_and(|row| !row.disabled)
            })
            .or_else(|| self.visible_rows.iter().position(|row| !row.disabled))
            .and_then(|flat| self.index(flat))
    }
}

impl ListDelegate for PickerDelegate {
    type Item = ListItem;

    fn perform_search(
        &mut self,
        query: &str,
        window: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> gpui::Task<()> {
        *self.query.borrow_mut() = query.to_owned();
        if let Some(handler) = &self.search_handler {
            // ListState remembers the query only once perform_search completes.
            // Keep the cancellable task here so backspacing can repeat a prior query.
            self.search_task = (!query.is_empty()).then(|| handler(query, window, cx));
            let label = if query.is_empty() {
                "Type to search messages"
            } else {
                "Searching…"
            };
            let status = PickerRow::new("waiting", AppIcon::MagnifyingGlass, label, None, None, "");
            self.replace_rows(vec![status.disabled(true)]);
        } else {
            self.filter_rows(query.trim());
        }
        self.searching = true;
        gpui::Task::ready(())
    }

    fn sections_count(&self, _: &App) -> usize {
        self.sections.len().max(1)
    }

    fn items_count(&self, section: usize, _: &App) -> usize {
        self.sections.get(section).map_or(0, Range::len)
    }

    fn render_section_header(
        &mut self,
        section: usize,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) -> Option<impl gpui::IntoElement> {
        let row = self.row(IndexPath {
            section,
            row: 0,
            ..Default::default()
        })?;
        (self.query.borrow().trim().is_empty() && !row.section.is_empty()).then(|| {
            div()
                .h(theme().controls.icon_button)
                .px(theme().space.sm)
                .flex()
                .items_center()
                .text_size(theme().type_scale.caption)
                .text_color(theme().colors.muted)
                .child(row.section)
        })
    }

    fn render_item(
        &mut self,
        index: IndexPath,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Option<Self::Item> {
        let row = self.row(index)?;
        Some(
            ListItem::new(format!("picker-row:{}", row.id))
                .disabled(row.disabled)
                .h(theme().controls.utility_row)
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(theme().space.sm)
                        .child(
                            crate::app::ui::grid::icon_slot()
                                .child(app_icon(row.icon, AppIconSize::Control)),
                        )
                        .child(
                            div()
                                .id("picker-row-label")
                                .role(gpui::Role::Label)
                                .aria_value(match &row.detail {
                                    Some(detail) => format!("{} · {detail}", row.label),
                                    None => row.label.clone(),
                                })
                                .min_w_0()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .child(row.label.clone()),
                                )
                                .children(row.detail.as_deref().map(|detail| {
                                    div()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .text_size(theme().type_scale.caption)
                                        .text_color(theme().colors.subtle)
                                        .child(detail.to_owned())
                                })),
                        )
                        .children((!row.shortcut_keys.is_empty()).then(|| {
                            div()
                                .flex()
                                .flex_none()
                                .items_center()
                                .gap(theme().space.xs)
                                .children(row.shortcut_keys.iter().map(|key| {
                                    Kbd::new(
                                        Keystroke::parse_with_os(key, cx.platform_info().os)
                                            .expect("picker shortcut must parse"),
                                    )
                                    .outline()
                                }))
                        }))
                        .children(
                            row.opens_page
                                .then(|| app_icon(AppIcon::CaretRight, AppIconSize::Control)),
                        )
                        .children(row.removable_project.as_ref().map(|project| {
                            let project = project.clone();
                            icon_control(
                                format!("remove-picker-project:{}", row.id),
                                format!("Remove {}", row.label),
                            )
                            .hover(|button| button.bg(theme().colors.highlight))
                            .child(app_icon(AppIcon::X, AppIconSize::Control))
                            .on_click(move |_, window, cx| {
                                cx.stop_propagation();
                                window.dispatch_action(
                                    Box::new(RemoveProject {
                                        path: project.clone(),
                                    }),
                                    cx,
                                );
                            })
                        })),
                ),
        )
    }

    fn render_empty(
        &mut self,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) -> impl gpui::IntoElement {
        div()
            .p(theme().space.md)
            .text_color(theme().colors.subtle)
            .child(if self.query.borrow().trim().is_empty() {
                "No choices available".to_owned()
            } else {
                format!("No matches for “{}”", self.query.borrow().trim())
            })
    }

    fn set_selected_index(
        &mut self,
        index: Option<IndexPath>,
        window: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) {
        let corrected = index.and_then(|index| {
            let range = self.sections.get(index.section)?;
            if index.row >= range.len() {
                return None;
            }
            let flat = range.start + index.row;
            let previous = self.selected_index.and_then(|index| {
                self.sections
                    .get(index.section)
                    .map(|range| range.start + index.row)
            });
            let len = self.visible_rows.len();
            let backwards = !self.searching
                && previous.is_some_and(|previous| {
                    flat == (previous + len - 1) % len && flat != (previous + 1) % len
                });
            (0..len).find_map(|step| {
                let next = if backwards {
                    (flat + len - step) % len
                } else {
                    (flat + step) % len
                };
                (!self.visible_rows[next].disabled)
                    .then(|| self.index(next))
                    .flatten()
            })
        });
        self.searching = false;
        self.selected_index = corrected;
        if corrected != index {
            cx.defer_in(window, move |list, window, cx| {
                list.set_selected_index(corrected, window, cx);
                list.scroll_to_selected_item(window, cx);
                cx.notify();
            });
        }
    }

    fn confirm(&mut self, _: bool, _: &mut Window, _: &mut Context<ListState<Self>>) {
        *self.confirmed_id.borrow_mut() = self
            .selected_index
            .and_then(|index| self.row(index))
            .filter(|row| !row.disabled)
            .map(|row| row.id.clone());
    }
}

#[cfg(test)]
#[path = "picker_tests.rs"]
mod tests;
