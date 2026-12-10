use super::*;
use crate::app::{file_status::FileHint, name_match::NameQuery};
use crate::components::UiTextExt;
use crate::typography::ui_px;
use gpui::{AnyElement, MouseButton, div, prelude::*, px, rgb};

impl WorkspaceWindow {
    pub(super) fn quick_picker_view(
        &self,
        p: &Picker,
        entity: Entity<Self>,
        close: AnyElement,
        cx: &App,
    ) -> AnyElement {
        let theme = crate::theme::current_theme();
        let headings = p.input.read(cx).text.trim_start().starts_with('@');
        let query = p.input.read(cx).text.trim();
        let matcher = NameQuery::new(if headings {
            query.trim_start_matches('@').trim()
        } else {
            query
        });
        let narrow = self.buffers.available < 480.;
        let items = self.buffer_candidates(cx);
        let total = items.len();
        let scope = if headings {
            self.document_session()
                .map(|s| s.read(cx).display_name())
                .unwrap_or_default()
        } else {
            self.buffer_text("已打开 + 最近", "Open + Recent")
                .to_owned()
        };
        let home = std::env::var_os("HOME");
        let mut rows = Vec::new();
        for (index, item) in items.into_iter().enumerate() {
            let entity = entity.clone();
            let state = &item.status;
            let label = state.label(&item.name, self.language);
            let (line, detail) =
                if let picker::PickerTarget::Heading { entry, breadcrumb } = &item.target {
                    (
                        Some(format!("{} {}", self.buffer_text("行", "Ln"), entry.line)),
                        breadcrumb.clone(),
                    )
                } else {
                    let parent = item.path().and_then(Path::parent).unwrap_or(Path::new(""));
                    (
                        None,
                        home.as_ref()
                            .and_then(|home| {
                                parent
                                    .strip_prefix(home)
                                    .ok()
                                    .map(|p| format!("~/{}", p.display()))
                            })
                            .unwrap_or_else(|| parent.display().to_string()),
                    )
                };
            rows.push(
                div()
                    .id(("quick-open-row", index))
                    .debug_selector(move || format!("quick-open-row-{index}"))
                    .h(ui_px(34.))
                    .flex_none()
                    .px(px(10.))
                    .rounded(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .cursor_pointer()
                    .role(gpui::Role::ListBoxOption)
                    .aria_selected(index == p.selected)
                    .aria_label(label.clone())
                    .tooltip(move |_, cx| cx.new(|_| FileHint(label.clone())).into())
                    .when(index == p.selected, |row| row.bg(rgb(theme.accent_bg)))
                    .hover(|row| row.bg(rgb(theme.hover)))
                    .child(
                        div()
                            .w(px(18.))
                            .flex_none()
                            .text_size(ui_px(12.))
                            .text_color(rgb(theme.accent))
                            .child(if index < 10 {
                                ((index + 1) % 10).to_string()
                            } else {
                                String::new()
                            }),
                    )
                    .when(!headings, |row| row.child(state.check()))
                    .child(
                        div().flex_1().min_w_0().text_size(ui_px(13.)).child(
                            state.filename(matcher.styled_name(item.name.into()), !headings),
                        ),
                    )
                    .when(!narrow, |row| {
                        row.child(
                            div()
                                .w(px(200.))
                                .min_w_0()
                                .truncate()
                                .text_size(ui_px(11.))
                                .text_color(rgb(theme.foreground_muted))
                                .child_text(detail),
                        )
                    })
                    .when_some(line, |row, line| {
                        row.child(
                            div()
                                .text_size(ui_px(11.))
                                .text_color(rgb(theme.foreground_dim))
                                .child_text(line),
                        )
                    })
                    .when(!headings, |row| row.children(state.badge(None)))
                    .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                        cx.stop_propagation();
                        entity.update(cx, |w, cx| {
                            if let Some(Panel::Picker(p)) = &mut w.buffers.panel {
                                p.selected = index;
                            }
                            w.accept_buffer_picker(cx);
                        });
                    }),
            );
        }
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(ui_px(40.))
                    .flex_none()
                    .px(px(14.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .text_size(ui_px(12.))
                    .text_color(rgb(theme.foreground_dim))
                    .child_text(if headings {
                        self.buffer_text("当前文档标题", "Document headings")
                    } else {
                        self.buffer_text("快速打开", "Quick open")
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_right()
                            .text_color(rgb(theme.foreground_muted))
                            .child_text(scope),
                    )
                    .child(close),
            )
            .child(
                div()
                    .id("quick-open-candidates")
                    .flex_1()
                    .min_h_0()
                    .px(px(8.))
                    .overflow_y_scroll()
                    .track_scroll(&self.buffers.scroll)
                    .on_scroll(|_, _, cx| cx.stop_propagation())
                    .when(total == 0, |list| {
                        list.child(
                            div()
                                .h(px(120.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(ui_px(12.))
                                .text_color(rgb(theme.foreground_muted))
                                .child_text(if headings {
                                    self.buffer_text("没有匹配的标题", "No matching headings")
                                } else {
                                    self.buffer_text("没有匹配的文档", "No matching documents")
                                }),
                        )
                    })
                    .children(rows),
            )
            .child(
                div()
                    .h(ui_px(28.))
                    .flex_none()
                    .px(px(14.))
                    .flex()
                    .items_center()
                    .text_size(ui_px(10.))
                    .text_color(rgb(theme.foreground_muted))
                    .child_text(self.buffer_text(
                        "↑↓ 选择 · ↵ 确认 · ⌘1–9 / ⌘0 快选 · Esc 取消",
                        "↑↓ Select · ↵ Confirm · ⌘1–9 / ⌘0 Pick · Esc Cancel",
                    )),
            )
            .child(
                div()
                    .h(ui_px(48.))
                    .flex_none()
                    .px(px(14.))
                    .border_t_1()
                    .border_color(rgb(theme.floating_border))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        div()
                            .debug_selector(|| "quick-open-input-label".into())
                            .h(ui_px(22.))
                            .line_height(ui_px(22.))
                            .flex_none()
                            .text_size(ui_px(13.))
                            .text_color(rgb(theme.accent))
                            .child_text(if headings {
                                self.buffer_text("跳转", "Go")
                            } else {
                                self.buffer_text("打开", "Open")
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h(ui_px(34.))
                            .flex()
                            .items_center()
                            .child(p.input.clone()),
                    ),
            )
            .into_any_element()
    }

    pub(crate) fn navigation_status_width(&self, pane: crate::app::PaneSide, cx: &App) -> f32 {
        if pane != self.document_workspace.active_pane
            || !self.navigation_can_go(false, cx) && !self.navigation_can_go(true, cx)
        {
            return 0.;
        }
        60.
    }

    pub(crate) fn with_navigation_status(
        &self,
        content: gpui::AnyElement,
        pane: crate::app::PaneSide,
        entity: Entity<Self>,
        cx: &App,
    ) -> gpui::AnyElement {
        let width = self.navigation_status_width(pane, cx);
        if width == 0. {
            return content;
        }
        let theme = crate::theme::current_theme();
        let mut controls = div()
            .w(px(width))
            .flex_none()
            .flex()
            .items_center()
            .pl(px(4.));
        for forward in [false, true] {
            let enabled = self.navigation_can_go(forward, cx);
            let entity = entity.clone();
            controls = controls.child(
                div()
                    .id(if forward {
                        "navigation-forward"
                    } else {
                        "navigation-back"
                    })
                    .debug_selector(move || {
                        if forward {
                            "navigation-forward"
                        } else {
                            "navigation-back"
                        }
                        .into()
                    })
                    .size(px(28.))
                    .flex_none()
                    .rounded(px(5.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(rgb(theme.foreground_dim).opacity(if enabled { 1. } else { 0.3 }))
                    .text_size(ui_px(16.))
                    .when(enabled, |button| {
                        button.cursor_pointer().hover(|s| s.bg(rgb(theme.hover)))
                    })
                    .child_text(if forward { "→" } else { "←" })
                    .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                        cx.stop_propagation();
                        if enabled {
                            entity.update(cx, |w, cx| w.navigate_history(forward, cx));
                        }
                    }),
            );
        }
        div()
            .size_full()
            .flex()
            .items_center()
            .child(controls)
            .child(div().flex_1().min_w_0().child(content))
            .into_any_element()
    }
}
