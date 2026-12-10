use super::*;
use crate::app::file_status::{FileHint, FileStatus};
use crate::{
    components::{
        UiTextExt,
        icon::{Icon, file_icon, icon},
    },
    theme::{current_theme, navigation_colors},
    typography::{ui_font, ui_px},
};
use gpui::{App, MouseButton, Role, div, prelude::*, px, rgb, uniform_list};

impl WorkspaceWindow {
    pub(in crate::app) fn render_document_location(
        &self,
        layout: crate::app::render::TitlebarLayout,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let s = self.document_location.as_ref()?;
        let viewport = window.viewport_size();
        let (left, width, field_inset) = layout.location_geometry();
        let interactive = !s.closing();
        let (field_reveal, panel_reveal) = s.reveal(cx.background_executor().now());
        let anchor = self.document_name.anchor;
        let field_end = width - field_inset;
        let start_width = f32::from(anchor.size.width).clamp(0., field_end);
        let start_left = (f32::from(anchor.center().x) - left - start_width / 2.)
            .clamp(field_inset, width - start_width);
        let field_left = start_left + (field_inset - start_left) * field_reveal;
        let field_width = start_width + (field_end - start_width) * field_reveal;
        let theme = current_theme();
        let colors = navigation_colors();
        let field_height = px(28.);
        let top = (px(super::super::TITLEBAR_HEIGHT) - field_height) / 2.;
        let field = div()
            .id("document-location-field")
            .h(field_height)
            .ml(px(field_left))
            .w(px(field_width))
            .overflow_hidden()
            .debug_selector(|| "document-location-field".into())
            .flex()
            .items_center()
            .px(px(4.))
            .rounded(px(6.))
            .border_1()
            .border_color(rgb(colors.focus))
            .bg(rgb(theme.background))
            .when(interactive, |field| {
                field
                    .occlude()
                    .role(Role::ComboBox)
                    .aria_label(self.language.text("command.document_location"))
                    .aria_expanded(true)
            })
            .child({
                let up = div()
                    .id("document-location-up")
                    .size(px(22.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.))
                    .child(icon(Icon::ArrowUp, ui_px(13.), colors.secondary, window));
                up.when(interactive, |up| {
                    up.role(Role::Button)
                        .aria_label(self.language.text("files.delete_segment"))
                        .cursor_pointer()
                        .hover(|style| style.bg(rgb(theme.background_alt)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                cx.stop_propagation();
                                this.location_command("h", window, cx);
                            }),
                        )
                })
            })
            .when(interactive, |field| {
                field.child(div().flex_1().min_w_0().child(s.input.clone()))
            })
            .when(!interactive, |field| {
                field.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .child(s.input.read(cx).text_snapshot()),
                )
            })
            .when(field_reveal < 0.45, |field| {
                field.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .bg(rgb(theme.background))
                        .opacity(1. - field_reveal / 0.45)
                        .text_size(ui_px(13.))
                        .child_text(self.window_title(cx)),
                )
            });
        let entries = s.candidates.clone();
        let store = self.file_manager.directories();
        let failure = store.error(&s.directory);
        let message = if let Some(error) = failure {
            Some(error.to_string())
        } else if s.unsupported {
            Some(self.language.text("files.unsupported").into())
        } else if entries.is_empty() {
            Some(
                self.language
                    .text(if store.is_loading(&s.directory) {
                        "files.loading"
                    } else if s.query.is_empty() {
                        "files.empty"
                    } else {
                        "files.no_matches"
                    })
                    .into(),
            )
        } else {
            None
        };
        let files = self.file_rows(cx);
        let matcher = NameQuery::new(&s.query);
        let selected = s.selected;
        let workspace = cx.entity();
        let height =
            (ui_px(28.) * entries.len().min(8)).min((viewport.height - px(88.)).max(px(28.)));
        let panel = div()
            .id("document-location-list")
            .when(interactive, |panel| panel.occlude().role(Role::ListBox))
            .w_full()
            .flex_none()
            .p(px(4.))
            .rounded(px(8.))
            .border_1()
            .border_color(rgb(theme.border))
            .bg(rgb(theme.elevated))
            .shadow_lg()
            .font(ui_font(".SystemUIFont"))
            .text_size(ui_px(13.))
            .when(!entries.is_empty(), |panel| {
                panel.child(
                    uniform_list(
                        "document-location-items",
                        entries.len(),
                        move |range, window, cx| {
                            range
                                .map(|i| {
                                    let entry = &entries[i];
                                    location_row(
                                        Arc::clone(entry),
                                        files.entry(entry),
                                        &matcher,
                                        i == selected,
                                        interactive.then(|| workspace.clone()),
                                        window,
                                        cx,
                                    )
                                })
                                .collect()
                        },
                    )
                    .w_full()
                    .track_scroll(&s.scroll)
                    .when(!interactive, |items| items.overflow_hidden())
                    .h(height),
                )
            })
            .when_some(message, |panel, message: String| {
                panel.child(
                    div()
                        .px(ui_px(8.))
                        .py(ui_px(4.))
                        .text_color(rgb(theme.foreground_dim))
                        .child_text(message),
                )
            })
            .when(failure.is_some(), |panel| {
                panel.child(
                    div()
                        .id("location-retry")
                        .text_color(rgb(colors.accent))
                        .child_text(self.language.text("files.retry_location"))
                        .when(interactive, |retry| {
                            retry.role(Role::Button).cursor_pointer().on_click(
                                cx.listener(|this, _, _, cx| this.load_location_directory(cx)),
                            )
                        }),
                )
            });
        // Measure the full panel even while its parent clips the reveal. This also
        // accounts for wrapped directory errors and the retry action.
        let measured = s.panel_height.clone();
        let panel = div()
            .debug_selector(|| "document-location-list".into())
            .mt(px(6.))
            .w_full()
            .when(panel_reveal < 1., |clip| {
                clip.overflow_hidden().h(measured.get() * panel_reveal)
            })
            .on_children_prepainted(move |bounds, _, _| {
                if let Some(panel) = bounds.first() {
                    measured.set(panel.size.height);
                }
            })
            .child(panel);
        Some(
            div()
                .id("document-location")
                .absolute()
                .top(top)
                .left(px(left))
                .w(px(width))
                .when(interactive, |overlay| {
                    overlay.on_mouse_down_out(
                        cx.listener(|this, _, _, cx| this.dismiss_location(false, cx)),
                    )
                })
                .child(field)
                .child(panel)
                .into_any_element(),
        )
    }
}

fn location_row(
    entry: Arc<FileEntry>,
    state: FileStatus,
    matcher: &NameQuery,
    selected: bool,
    workspace: Option<Entity<WorkspaceWindow>>,
    window: &mut Window,
    cx: &mut App,
) -> gpui::Stateful<gpui::Div> {
    let theme = current_theme();
    let colors = navigation_colors();
    let supported = entry.is_directory() || crate::preview::supports_workspace_path(&entry.path);
    let fg = if selected {
        colors.selected_foreground
    } else if supported {
        theme.foreground
    } else {
        theme.foreground_dim
    };
    let ink = colors.file_icon_color(selected, entry.is_directory() || state.is_current());
    div()
        .id(("location-entry", entry.id.0 as usize))
        .w_full()
        .h(ui_px(28.))
        .px(ui_px(8.))
        .flex()
        .items_center()
        .gap(ui_px(7.))
        .rounded(px(4.))
        .text_color(rgb(fg))
        .when(selected, |row| row.bg(rgb(colors.selected)))
        .when(!selected && workspace.is_some(), |row| {
            row.hover(|style| style.bg(rgb(theme.background_alt)))
        })
        .child(state.check())
        .child(file_icon(&entry, ui_px(16.), ink, selected, window, cx))
        .child(div().flex_1().min_w_0().child(state.filename(
            matcher.styled_name(entry.display_name.to_string().into()),
            true,
        )))
        .children(state.badge(selected.then_some(fg)))
        .when(entry.is_directory(), |row| {
            row.child(icon(Icon::ChevronRight, ui_px(10.), ink, window))
        })
        .when_some(workspace, |row, workspace| {
            let label = state.label(&entry.display_name, workspace.read(cx).language);
            row.role(Role::ListBoxOption)
                .aria_selected(selected)
                .aria_label(label.clone())
                .tooltip(move |_, cx| cx.new(|_| FileHint(label.clone())).into())
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    cx.stop_propagation();
                    workspace.update(cx, |this, cx| {
                        this.activate_location_entry(&entry, window, cx)
                    });
                })
        })
}
