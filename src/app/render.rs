use crate::components::UiTextExt;
use crate::typography::{ui_font, ui_px};
use std::time::Instant;

use gpui::{
    Context, CursorStyle, ExternalPaths, IntoElement, MouseButton, Render, Window, div, prelude::*,
    px, rgb, svg,
};

use crate::{
    app::{WorkspaceLoadState, WorkspaceWindow},
    editor::Copy,
    preview::{
        CycleThemeMode, DOCUMENT_WORKSPACE_KEY_CONTEXT, DecreaseContentFontSize,
        EXPORT_DOCUMENT_COMMAND, EditConfiguration, ExportDocument, IncreaseContentFontSize,
        OpenDocument, OpenFileManager, QUIT_APPLICATION_COMMAND, QuitApplication,
        RELOAD_DOCUMENT_COMMAND, ReloadDocument, ResetContentFontSize, ReturnToDocument,
        SAVE_DOCUMENT_AS_COMMAND, SAVE_DOCUMENT_COMMAND, SHOW_HOME_COMMAND, SaveDocument,
        SaveDocumentAs, ShowEditor, ShowHome, ShowReading, ShowSplit, ToggleMinimap, ToggleSidebar,
        ToggleSoftWrap, UseChinese, UseEnglish,
    },
    theme::{ThemeMode, current_theme},
};

use super::export_ui::render_export_panel;
use super::overlays::dired_help_window;

const TITLEBAR_BUTTON_SIZE: f32 = 32.;

pub(super) fn titlebar_button(id: &'static str) -> gpui::Stateful<gpui::Div> {
    let theme = current_theme();
    div()
        .id(id)
        .debug_selector(move || id.to_owned())
        .size(px(TITLEBAR_BUTTON_SIZE))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(rgb(theme.background_alt))
        .cursor_pointer()
        .hover(move |style| style.bg(rgb(theme.code_active_background)))
}

fn titlebar_icon(id: &'static str, data: &'static [u8], color: u32) -> gpui::Svg {
    svg()
        .debug_selector(move || id.to_owned())
        .data(data)
        .w(px(19.))
        .h(px(16.))
        .text_color(rgb(color))
}

fn theme_icon(mode: ThemeMode, color: u32) -> gpui::Svg {
    let data: &'static [u8] = match mode {
        ThemeMode::Auto => include_bytes!("assets/theme-auto.svg"),
        ThemeMode::Light => include_bytes!("assets/theme-light.svg"),
        ThemeMode::Dark => include_bytes!("assets/theme-dark.svg"),
    };
    svg()
        .debug_selector(|| "document-titlebar-theme-icon".to_owned())
        .data(data)
        // Square: the 24x24 icon grid must scale uniformly to stay recognizable.
        .size(px(16.0))
        .text_color(rgb(color))
}

/// Window-chrome theme switch shared by the document titlebar and the agenda
/// toolbar: one mode is always in effect, so the icon is always painted with
/// the active foreground color.
pub(crate) fn theme_toggle_button(
    workspace: gpui::Entity<WorkspaceWindow>,
    mode: ThemeMode,
) -> gpui::Stateful<gpui::Div> {
    let theme = current_theme();
    titlebar_button("document-titlebar-theme-toggle")
        .child(theme_icon(mode, theme.foreground))
        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
            cx.stop_propagation();
            workspace.update(cx, |this, cx| this.cycle_theme_mode(cx));
        })
}

/// Window controls share the title row until they would squeeze out the path field.
#[derive(Clone, Copy)]
pub(super) struct TitlebarLayout {
    width: f32,
    leading: f32,
}

impl TitlebarLayout {
    fn controls_inset(self) -> f32 {
        (self.leading + 2. * TITLEBAR_BUTTON_SIZE)
            .max(super::TITLEBAR_TRAILING_INSET + 4. * TITLEBAR_BUTTON_SIZE)
    }

    fn compact(self) -> bool {
        self.width - 2. * self.controls_inset() < 204.
    }

    /// The list can extend below the traffic lights; only the input needs their inset.
    pub(super) fn location_geometry(self) -> (f32, f32, f32) {
        let margin = if self.compact() {
            8.
        } else {
            self.controls_inset() + 12.
        };
        let width = (self.width - 2. * margin).max(0.);
        (margin, width, (self.leading - margin).clamp(0., width))
    }
}

fn document_titlebar(
    view: &WorkspaceWindow,
    workspace: gpui::Entity<WorkspaceWindow>,
    layout: TitlebarLayout,
    cx: &gpui::App,
) -> gpui::Div {
    let sidebar_visible = view.sidebar_visible();
    let minimap_visible = view.minimap_visible();
    let export_open = view.export.is_open();
    let theme_mode = view.theme_mode();
    let title = if view.file_overview_is_open() {
        String::new()
    } else {
        view.window_title(cx)
    };
    let title_available = view.document_name_available(cx);
    let theme = current_theme();
    let title_inset = layout.controls_inset() + if layout.compact() { 2. } else { 12. };
    let bar = div()
        .debug_selector(|| "document-titlebar".to_owned())
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .h(px(crate::app::TITLEBAR_HEIGHT))
        .pr(px(crate::app::TITLEBAR_TRAILING_INSET))
        .flex()
        .items_center()
        .bg(rgb(theme.background))
        .border_b_1()
        .border_color(rgb(theme.border));
    if layout.compact() && view.location_is_open() {
        return bar;
    }
    let button =
        |id,
         icon_id,
         data: &'static [u8],
         highlighted: Option<bool>,
         action: fn(&mut WorkspaceWindow, &mut Context<WorkspaceWindow>)| {
            let workspace = workspace.clone();
            let ink = if highlighted == Some(false) {
                theme.quote
            } else {
                theme.foreground
            };
            titlebar_button(id)
                .when(highlighted == Some(true), |button| {
                    button.bg(rgb(theme.code_active_background))
                })
                .child(titlebar_icon(icon_id, data, ink))
                .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                    cx.stop_propagation();
                    workspace.update(cx, action);
                })
        };
    bar.pl(px(layout.leading))
        .child(button(
            "document-titlebar-sidebar-toggle",
            "document-titlebar-sidebar-icon",
            include_bytes!("assets/sidebar.svg"),
            Some(sidebar_visible),
            WorkspaceWindow::toggle_sidebar,
        ))
        .child(button(
            "document-titlebar-agenda-toggle",
            "document-titlebar-agenda-icon",
            include_bytes!("assets/agenda.svg"),
            None,
            WorkspaceWindow::open_agenda,
        ))
        .child(div().flex_1())
        .child(button(
            "document-titlebar-export-toggle",
            "document-titlebar-export-icon",
            include_bytes!("assets/export.svg"),
            Some(export_open),
            WorkspaceWindow::show_export_panel,
        ))
        .child(button(
            "document-titlebar-minimap-toggle",
            "document-titlebar-minimap-icon",
            include_bytes!("assets/minimap.svg"),
            Some(minimap_visible),
            WorkspaceWindow::toggle_minimap,
        ))
        .child(super::file_overview::toolbar_button(workspace.clone()))
        .child(theme_toggle_button(workspace.clone(), theme_mode))
        .when(!view.location_is_open(), |bar| {
            bar.child(
                div()
                    .absolute()
                    .top_0()
                    .left(px(title_inset))
                    .right(px(title_inset))
                    .h_full()
                    .min_w_0()
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .id("document-titlebar-filename")
                            .debug_selector(|| "document-titlebar-filename".to_owned())
                            .min_w_0()
                            .truncate()
                            .text_size(ui_px(13.0))
                            .text_color(rgb(theme.foreground))
                            .child_text(title)
                            .when(title_available, |title| {
                                let anchor_workspace = workspace.clone();
                                title
                                    .role(gpui::Role::Button)
                                    .aria_label(format!(
                                        "{} — {}",
                                        if view
                                            .document_session()
                                            .is_some_and(|s| s.read(cx).is_draft())
                                        {
                                            view.language.text("command.document_name")
                                        } else {
                                            view.language.text("command.document_location")
                                        },
                                        view.window_title(cx)
                                    ))
                                    .cursor_pointer()
                                    .px(px(5.))
                                    .py(px(3.))
                                    .rounded(px(4.))
                                    .hover(|style| style.bg(rgb(theme.background_alt)))
                                    .child(
                                        gpui::canvas(
                                            |_, _, _| (),
                                            move |bounds, _, _, cx| {
                                                anchor_workspace.update(cx, |this, _| {
                                                    this.document_name.anchor = bounds
                                                });
                                            },
                                        )
                                        .absolute()
                                        .inset_0(),
                                    )
                                    .on_click(move |_, window, cx| {
                                        workspace.update(cx, |this, cx| {
                                            this.open_title_input(window, cx)
                                        });
                                    })
                            }),
                    ),
            )
        })
}

impl Render for WorkspaceWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        profiling::scope!("WorkspaceWindow::render");
        self.install_close_guard(window, cx);
        self.ensure_document_subscription(cx);
        self.ensure_agenda_runtime(cx);
        self.file_overview_tick(window, cx);
        self.document_name_tick(cx);
        self.document_location_tick(window, cx);
        self.cursor_spotlight_tick(window, cx);
        // Fullscreen hides the traffic lights, so the titlebar buttons slide
        // to the left edge; windowed mode reserves their slot again.
        let titlebar_inset = if window.is_fullscreen() {
            0.0
        } else {
            crate::app::TITLEBAR_LEADING_INSET
        };
        if std::mem::take(&mut self.agenda.state.search_focus_pending)
            && let Some(input) = &self.agenda.search_input
        {
            let focus = input.read(cx).focus.clone();
            window.focus(&focus, cx);
        }
        let viewport = window.viewport_size();
        let titlebar_layout = TitlebarLayout {
            width: viewport.width.as_f32(),
            leading: titlebar_inset,
        };
        let viewport_key = (
            f32::from(viewport.width).to_bits(),
            f32::from(viewport.height).to_bits(),
        );
        let mut viewport_changed = false;
        for panel in self
            .visible_panes()
            .filter_map(|pane| self.reading_panel_for(pane))
        {
            viewport_changed |= panel.update(cx, |panel, _| {
                panel.retain_visible_media();
                panel.note_viewport(viewport_key)
            });
        }
        if viewport_changed {
            self.cancel_sidebar_resize();
            self.cancel_split_resize();
        }
        let focus_handle = self
            .focus_handle
            .get_or_insert_with(|| {
                let handle = cx.focus_handle();
                window.focus(&handle, cx);
                handle
            })
            .clone();
        if self.keyboard.pending_keys().is_none() && !self.file_overview_is_open() {
            self.restore_key_focus_after_command(window, cx);
        }
        if self.focus_workspace_on_render {
            self.focus_workspace_on_render = false;
            window.focus(&focus_handle, cx);
        }
        if self.focus_lost_subscription.is_none() {
            self.focus_lost_subscription = Some(cx.on_focus_lost(window, |this, window, cx| {
                this.dismiss_cursor_spotlight(cx);
                this.file_overview_focus_lost(window, cx);
                if this.cancel_minimap_interaction(cx)
                    || this.cancel_sidebar_resize()
                    || this.cancel_split_resize()
                {
                    cx.notify();
                }
            }));
        }
        if !self.file_overview_is_open() || self.buffers.review().is_some() {
            self.buffer_tick(window, cx);
        }
        if !self.file_overview_is_open() {
            self.command_line_tick(window, cx);
            self.search_render_tick(window, cx);
        }
        self.status_shell_tick(window, cx);
        window.set_window_title(&self.window_title(cx));
        self.prepare_file_tree(window, cx);
        if self.scroll_benchmark.is_some() && !self.minimap_visible {
            window.request_animation_frame();
        }
        if matches!(self.state, WorkspaceLoadState::Ready { .. })
            && self.first_frame_scheduled != Some(self.generation)
        {
            let generation = self.generation;
            let opened_at = self.opened_at.unwrap_or_else(Instant::now);
            self.first_frame_scheduled = Some(generation);
            cx.on_next_frame(window, move |this, window, cx| {
                let elapsed = opened_at.elapsed();
                eprintln!(
                    "org_preview_first_readable_frame generation={} elapsed_ms={:.3} display_id={:?} display_bounds={:?}",
                    generation,
                    elapsed.as_secs_f64() * 1000.0,
                    window.display(cx).map(|display| display.id()),
                    window.display(cx).map(|display| display.bounds()),
                );
                // The list viewport is only known after the first layout pass. Render once
                // more so pane-local status (notably bottom-edge progress) uses real bounds.
                cx.notify();
                // Font discovery is process-wide, independent of document size. Prepare it
                // after the first readable frame so a later minimap toggle only draws rows.
                // Low priority keeps document loading and interaction ahead of this work.
                if generation == 1 {
                    cx.background_executor()
                        .spawn_with_priority(gpui::Priority::Low, async {
                            crate::editor::prewarm_minimap_text_rasterizer();
                            crate::preview::minimap::prewarm_text_rasterizer();
                        })
                        .detach();
                }
                if generation == 1
                    && std::env::var_os("ORG_STUDIO_RELOAD_BENCH").is_some()
                    && matches!(this.state, WorkspaceLoadState::Ready { .. })
                {
                    this.reload_current(cx);
                    return;
                }
                if this.scroll_benchmark.is_some() {
                    window.activate_window();
                    if let Some(benchmark) = this.scroll_benchmark.as_mut() {
                        benchmark.last_frame = Instant::now();
                    }
                    this.schedule_scroll_sample(window, cx);
                } else if std::env::var_os("ORG_STUDIO_EXIT_AFTER_FIRST_FRAME").is_some() {
                    cx.quit();
                }
            });
        }
        let entity = cx.entity();
        let echo_message = self.displayed_echo_message(cx);
        let dired_help_visible = self.file_manager.help_visible();
        let command_window_width = f32::from(window.viewport_size().width);
        let resizing_sidebar = self.file_manager.is_resizing_sidebar();
        let resizing_split = self.split_resize.is_some();
        let export_panel = self.export.panel().cloned();
        let export_status = self.export.status().cloned();
        let show_echo_area = !self.prefix_hint_visible()
            && !matches!(self.content_route, crate::app::ContentRoute::Agenda)
            && !matches!(self.content_route, crate::app::ContentRoute::Image)
            && !(self.content_route == crate::app::ContentRoute::Document
                && self.state.ready().is_some());
        // The agenda route draws its own toolbar into the titlebar row, so it
        // does not reserve space for a separate titlebar.
        let show_agenda = matches!(self.content_route, crate::app::ContentRoute::Agenda);
        let show_document_titlebar =
            matches!(self.content_route, crate::app::ContentRoute::Document)
                && self.state.ready().is_some();
        let minimap_visible = self.minimap_visible();
        let minimap_transitioning = self.minimap_visibility_animation.is_some();
        let (minimap_reveal, minimap_animating) =
            self.minimap_reveal_at(cx.background_executor().now());
        if minimap_animating {
            window.request_animation_frame();
        } else {
            self.minimap_visibility_animation = None;
        }
        if minimap_transitioning {
            let editors = self
                .state
                .ready()
                .into_iter()
                .flat_map(|document| [&document.editors.left, &document.editors.right])
                .flatten()
                .cloned()
                .collect::<Vec<_>>();
            let minimap_width = self.minimap_width;
            for editor in editors {
                editor.update(cx, |editor, cx| {
                    editor.set_minimap_presentation(
                        minimap_visible,
                        minimap_width,
                        minimap_reveal,
                        cx,
                    );
                });
            }
        }
        let content_font_size_actions_enabled = self.content_font_size_command_available();
        let resize_entity = entity.clone();
        let finish_resize_entity = entity.clone();
        let split_resize_entity = entity.clone();
        let finish_split_resize_entity = entity.clone();
        div()
            .relative()
            .track_focus(&focus_handle)
            .size_full()
            .bg(rgb(current_theme().background))
            .text_color(rgb(current_theme().foreground))
            .font(ui_font("Menlo"))
            .text_size(ui_px(14.0))
            .capture_pinch(cx.listener(|this, event, window, cx| {
                if this.mysql.confirmation.is_none() && this.babel_confirmation.is_none() {
                    this.file_overview_pinch(event, window, cx);
                }
            }))
            .when(content_font_size_actions_enabled, |view| {
                view.key_context(DOCUMENT_WORKSPACE_KEY_CONTEXT)
            })
            .capture_any_mouse_down(cx.listener(|this, _, _, cx| {
                this.dismiss_cursor_spotlight(cx);
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.status.dismiss_popover() {
                        cx.notify();
                    }
                }),
            )
            .on_action(cx.listener(|this, _: &crate::app::FindDocument, _, cx| {
                this.open_search(false, false, false, cx)
            }))
            .on_action(cx.listener(|this, _: &super::LocateCursor, window, cx| {
                this.locate_cursor(window, cx);
            }))
            .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                if this.code_confirmation_capture_key(event, window, cx) {
                    return;
                }
                if this.mysql_confirmation_capture_key(event, window, cx) {
                    return;
                }
                if this.location_is_open() {
                    if event.keystroke.key != "escape" {
                        this.finish_location_opening(cx);
                    }
                    return;
                }
                if this.document_name_capture_key(event, window, cx) {
                    return;
                }
                if this.buffer_review_capture_key(event, window, cx) {
                    return;
                }
                if this.file_overview_is_open() {
                    this.file_overview_capture_key(event, window, cx);
                    return;
                }
                if this.content_route == crate::app::ContentRoute::Image {
                    let key = event.keystroke.key.as_str();
                    let modifiers = event.keystroke.modifiers;
                    let platform_key = modifiers.platform && !modifiers.alt && !modifiers.control;
                    let handled = if platform_key {
                        match key {
                            "+" | "=" => {
                                this.zoom_image(1.25, None, window, cx);
                                true
                            }
                            "-" => {
                                this.zoom_image(0.8, None, window, cx);
                                true
                            }
                            "0" => {
                                this.reset_image_zoom(cx);
                                true
                            }
                            "o" => {
                                this.choose_file(window, cx);
                                true
                            }
                            "q" => {
                                this.request_quit(window, cx);
                                true
                            }
                            _ => false,
                        }
                    } else if key == "escape" && modifiers == gpui::Modifiers::default() {
                        this.close_image_viewer(cx);
                        true
                    } else {
                        false
                    };
                    if handled {
                        cx.stop_propagation();
                    }
                    return;
                }
                if this.command_line_capture(event, cx) {
                    return;
                }
                let m = event.keystroke.modifiers;
                if this.keyboard.pending_keys().is_some()
                    && ((event.keystroke.key == "escape" && m == gpui::Modifiers::default())
                        || (event.keystroke.key == "g" && m.control && !m.alt && !m.platform))
                {
                    this.cancel_prefix_input(window, cx);
                    cx.stop_propagation();
                    return;
                }
                if this.search_is_open()
                    && !this.search_input_composing(cx)
                    && this.buffers.panel.is_none()
                    && (event.keystroke.modifiers.control && event.keystroke.key == "x"
                        || this.keyboard.pending_keys().is_some())
                {
                    this.key_down(event, window, cx);
                    return;
                }
                if this.buffers.panel.is_none() {
                    this.search_capture(event, window, cx);
                }
            }))
            .on_key_down(cx.listener(|this, event, window, cx| {
                if !this.search_is_open()
                    && !this.command_line_is_open()
                    && this.buffers.panel.is_none()
                    && !this.file_overview_is_open()
                    && !this.document_name.is_open()
                    && !this.location_is_open()
                {
                    this.key_down(event, window, cx);
                }
            }))
            .on_action(cx.listener(
                |this, action: &crate::editor::ActivateReadOnlyLine, _, cx| {
                    this.activate_generated_line(action.line, cx);
                },
            ))
            .when(
                self.document_name_available(cx)
                    && self.mysql.confirmation.is_none()
                    && self.babel_confirmation.is_none(),
                |view| {
                    view.on_action(cx.listener(
                        |this, _: &super::ShowDocumentLocation, window, cx| {
                            if !this.document_name.is_open() {
                                this.open_title_input(window, cx);
                            }
                        },
                    ))
                },
            )
            .on_action(
                cx.listener(|this, _: &OpenDocument, window, cx| this.choose_file(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &EditConfiguration, _, cx| this.edit_configuration(cx)),
            )
            .on_action(cx.listener(|this, _: &ShowHome, window, cx| {
                this.dispatch_command(SHOW_HOME_COMMAND, window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &crate::app::FileOverview, window, cx| {
                    this.open_file_overview(window, cx);
                }),
            )
            .on_action(cx.listener(|this, _: &ReloadDocument, window, cx| {
                this.dispatch_command(RELOAD_DOCUMENT_COMMAND, window, cx)
            }))
            .on_action(cx.listener(|this, _: &SaveDocument, window, cx| {
                this.dispatch_command(SAVE_DOCUMENT_COMMAND, window, cx)
            }))
            .on_action(cx.listener(|this, _: &SaveDocumentAs, window, cx| {
                this.dispatch_command(SAVE_DOCUMENT_AS_COMMAND, window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &crate::app::buffers::NewDraft, window, cx| {
                    if this.content_route == crate::app::ContentRoute::Agenda {
                        this.dispatch_agenda_intent(crate::app::agenda::UiIntent::OpenCapture, cx);
                    } else {
                        this.new_draft(window, cx);
                    }
                }),
            )
            .on_action(
                cx.listener(|this, _: &crate::app::buffers::NewDocument, _, cx| {
                    this.open_buffer_picker(crate::app::buffers::PickerIntent::New, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &crate::app::buffers::SwitchBuffer, _, cx| {
                    this.open_buffer_picker(crate::app::buffers::PickerIntent::Switch, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &crate::app::buffers::NavigateBack, _, cx| {
                    this.navigate_history(false, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &crate::app::buffers::NavigateForward, _, cx| {
                    this.navigate_history(true, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &crate::app::buffers::CloseBuffer, _, cx| {
                    this.open_buffer_picker(crate::app::buffers::PickerIntent::Close, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &crate::app::buffers::SaveBuffers, _, cx| {
                    this.begin_buffer_review(crate::app::buffers::ReviewKind::Save, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &ExportDocument, window, cx| {
                this.dispatch_command(EXPORT_DOCUMENT_COMMAND, window, cx)
            }))
            .on_action(cx.listener(|this, _: &QuitApplication, window, cx| {
                this.dispatch_command(QUIT_APPLICATION_COMMAND, window, cx)
            }))
            .on_action(cx.listener(|this, _: &OpenFileManager, _, cx| this.choose_directory(cx)))
            .on_action(cx.listener(|this, _: &ReturnToDocument, _, cx| this.return_to_document(cx)))
            .on_action(cx.listener(|this, _: &ToggleSidebar, _, cx| this.toggle_sidebar(cx)))
            .on_action(
                cx.listener(|this, _: &crate::preview::FocusFiles, window, cx| {
                    this.dispatch_file_tree_command(
                        crate::command::FileTreeCommand::Focus,
                        window,
                        cx,
                    );
                }),
            )
            .on_action(cx.listener(
                |this, _: &crate::preview::OpenWorkspaceFolder, window, cx| {
                    if this.content_route != crate::app::ContentRoute::Document {
                        this.return_to_document(cx);
                    }
                    if !this.sidebar_visible() {
                        this.toggle_sidebar(cx);
                    }
                    this.focus_sidebar(cx);
                    this.dispatch_file_tree_command(
                        crate::command::FileTreeCommand::ChangeRoot,
                        window,
                        cx,
                    );
                },
            ))
            .on_action(
                cx.listener(|this, action: &super::menus::SetTableStyle, _, cx| {
                    this.select_editor_table_style(action.0, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &ToggleMinimap, _, cx| this.toggle_minimap(cx)))
            .on_action(cx.listener(|this, _: &ShowEditor, _, cx| this.show_editor(cx)))
            .on_action(cx.listener(|this, _: &ShowReading, _, cx| this.show_reading(cx)))
            .on_action(cx.listener(|this, _: &ShowSplit, _, cx| this.show_split(cx)))
            .on_action(
                cx.listener(|this, _: &super::menus::ToggleRainbowBrackets, _, cx| {
                    this.toggle_rainbow_brackets(cx)
                }),
            )
            .on_action(cx.listener(|this, _: &ToggleSoftWrap, _, cx| this.toggle_soft_wrap(cx)))
            .on_action(
                cx.listener(|this, _: &crate::editor::RunSourceBlock, window, cx| {
                    this.execute_source_block(window, cx)
                }),
            )
            .on_action(cx.listener(
                |this, action: &crate::editor::RunSourceBlockAt, window, cx| {
                    this.execute_source_block_at(action.source_offset, window, cx)
                },
            ))
            .on_action(cx.listener(|this, _: &IncreaseContentFontSize, _, cx| {
                this.increase_content_font_size(cx)
            }))
            .on_action(cx.listener(|this, _: &DecreaseContentFontSize, _, cx| {
                this.decrease_content_font_size(cx)
            }))
            .on_action(
                cx.listener(|this, _: &ResetContentFontSize, _, cx| {
                    this.reset_content_font_size(cx)
                }),
            )
            .on_action(cx.listener(|this, _: &UseEnglish, _, cx| {
                this.set_language(crate::i18n::Language::English, cx)
            }))
            .on_action(cx.listener(|this, _: &UseChinese, _, cx| {
                this.set_language(crate::i18n::Language::Chinese, cx)
            }))
            .on_action(cx.listener(|this, _: &CycleThemeMode, _, cx| this.cycle_theme_mode(cx)))
            .on_action(cx.listener(|this, _: &Copy, _, cx| {
                this.copy_reading_selection(cx);
            }))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                this.open_dropped_paths(paths, window, cx)
            }))
            .when(show_document_titlebar, |view| {
                view.child(document_titlebar(self, entity.clone(), titlebar_layout, cx))
            })
            .child(
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .when(
                                !show_agenda
                                    && self.content_route != crate::app::ContentRoute::Image,
                                |body| body.pt(px(crate::app::TITLEBAR_HEIGHT)),
                            )
                            .child(if let Some(spotlight) = &self.cursor_spotlight {
                                spotlight
                                    .read(cx)
                                    .document
                                    .clone()
                                    .cached(gpui::StyleRefinement::default().size_full())
                                    .into_any_element()
                            } else {
                                self.workspace_body(
                                    entity.clone(),
                                    command_window_width,
                                    minimap_reveal,
                                    window,
                                    cx,
                                    titlebar_inset,
                                )
                                .into_any_element()
                            }),
                    )
                    .when(show_echo_area, |workspace| {
                        workspace.child(crate::app::echo_area::render_echo_area(
                            echo_message,
                            entity.clone(),
                            self.keyboard.pending_keys(),
                            self.language,
                        ))
                    }),
            )
            .when(
                (self.content_route != crate::app::ContentRoute::Document
                    || self.state.ready().is_none())
                    && (self.prefix_hint_visible()
                        || self.buffers.panel.is_some()
                        || self.buffers.returning()),
                |view| {
                    if self.prefix_hint_visible() {
                        view.children(self.prefix_hint_panel(
                            self.document_workspace.active_pane,
                            command_window_width,
                            None,
                            entity.clone(),
                            cx,
                        ))
                    } else {
                        view.children(self.buffer_panel(
                            self.buffers.pane,
                            entity.clone(),
                            command_window_width,
                            None,
                            cx,
                        ))
                    }
                },
            )
            .when(resizing_sidebar, |view| {
                view.child(
                    div()
                        .id("file-sidebar-resize-overlay")
                        .absolute()
                        .top_0()
                        .right_0()
                        .bottom_0()
                        .left_0()
                        .cursor(CursorStyle::ResizeLeftRight)
                        .on_mouse_move(move |event, _, cx| {
                            if event.dragging() {
                                resize_entity.update(cx, |this, cx| {
                                    this.update_sidebar_resize(
                                        f32::from(event.position.x),
                                        command_window_width,
                                        cx,
                                    );
                                });
                            }
                        })
                        .on_mouse_up(MouseButton::Left, move |_, _, cx| {
                            finish_resize_entity
                                .update(cx, |this, cx| this.finish_sidebar_resize(cx));
                        }),
                )
            })
            .when(resizing_split, |view| {
                view.child(
                    div()
                        .id("split-resize-overlay")
                        .absolute()
                        .top_0()
                        .right_0()
                        .bottom_0()
                        .left_0()
                        .cursor(CursorStyle::ResizeLeftRight)
                        .on_mouse_move(move |event, _, cx| {
                            if event.dragging() {
                                split_resize_entity.update(cx, |this, cx| {
                                    this.update_split_resize(f32::from(event.position.x), cx);
                                });
                            }
                        })
                        .on_mouse_up(MouseButton::Left, move |_, _, cx| {
                            finish_split_resize_entity
                                .update(cx, |this, cx| this.finish_split_resize(cx));
                        }),
                )
            })
            .when(dired_help_visible, |view| {
                view.child(dired_help_window(
                    std::sync::Arc::new(crate::preview::dired_command_items(&self.commands)),
                    command_window_width,
                ))
            })
            .when_some(export_panel, |view, panel| {
                view.child(render_export_panel(
                    entity.clone(),
                    panel,
                    export_status,
                    self.language,
                ))
            })
            .child(self.overview_presented_marker(cx))
            .children(self.render_overview_preparation(entity.clone(), window, cx))
            .children(self.render_file_overview(window, cx))
            .children(self.render_document_name(window, cx))
            .children(self.render_document_location(titlebar_layout, window, cx))
            .children(self.cursor_spotlight.clone())
            .children(self.render_mysql_confirmation(window, cx))
            .children(self.render_code_confirmation(window, cx))
    }
}

impl WorkspaceWindow {
    fn ensure_document_subscription(&mut self, cx: &mut Context<Self>) {
        let Some(document) = self.state.ready() else {
            self.document_subscription = None;
            self.editor_subscriptions.clear();
            self.subscribed_document = None;
            return;
        };
        let session = document.session.clone();
        let editors = document.editors.clone();
        let document_id = session.read(cx).id();
        if self.subscribed_document != Some(document_id) {
            self.subscribed_document = Some(document_id);
            self.document_subscription = Some(cx.subscribe(
                &session,
                |this, _, event: &crate::document::DocumentEvent, cx| {
                    match event {
                        crate::document::DocumentEvent::Edited { delta, .. }
                        | crate::document::DocumentEvent::Reloaded { delta, .. } => {
                            this.schedule_derived_update_with_delta(Some(delta.clone()), cx);
                        }
                        crate::document::DocumentEvent::PathChanged { .. } => {
                            this.schedule_derived_update(cx);
                        }
                        crate::document::DocumentEvent::ResourceChanged { path, .. } => {
                            gpui::ImageSource::from(path.clone()).remove_asset(cx);
                            this.invalidate_file_overview_frames(cx);
                            this.schedule_derived_resource_update(cx);
                        }
                        crate::document::DocumentEvent::Saved { .. } => {
                            this.flush_agenda_clock(cx);
                        }
                        crate::document::DocumentEvent::NameChanged { .. } => {
                            if this
                                .document_session()
                                .is_some_and(|s| s.read(cx).file_path().is_some())
                            {
                                this.schedule_derived_update(cx);
                            }
                        }
                        crate::document::DocumentEvent::DiskChanged { .. } => {}
                    }
                    this.sync_agenda_document(cx);
                    cx.notify();
                },
            ));
        }
        let editors = [&editors.left, &editors.right]
            .into_iter()
            .flatten()
            .cloned()
            .collect::<Vec<_>>();
        if self.editor_subscriptions.len() != editors.len() {
            self.editor_subscriptions.clear();
            for editor in editors {
                let width = cx.subscribe(
                    &editor,
                    |this, _, event: &crate::editor::EditorMinimapWidthEvent, cx| {
                        this.change_minimap_width(
                            crate::preview::minimap::MinimapWidthChange::Commit(event.0),
                            cx,
                        );
                    },
                );
                let link = cx.subscribe(
                    &editor,
                    |this, _, event: &crate::editor::EditorOpenFileEvent, cx| {
                        if crate::preview::is_supported_image(&event.path) {
                            this.open(event.path.clone(), cx);
                        } else {
                            this.open_document_link(event.path.clone(), event.anchor.clone(), cx);
                        }
                    },
                );
                self.editor_subscriptions.push((width, link));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::Modifiers;

    struct TitlebarHarness(gpui::Entity<WorkspaceWindow>);

    struct ExportPanelHarness(gpui::Entity<WorkspaceWindow>);

    impl Render for TitlebarHarness {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            document_titlebar(
                self.0.read(cx),
                self.0.clone(),
                TitlebarLayout {
                    width: window.viewport_size().width.as_f32(),
                    leading: crate::app::TITLEBAR_LEADING_INSET,
                },
                cx,
            )
        }
    }

    impl Render for ExportPanelHarness {
        fn render(&mut self, _: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            render_export_panel(
                self.0.clone(),
                super::super::export_ui::ExportPanelState::default(),
                None,
                crate::i18n::Language::English,
            )
        }
    }

    #[gpui::test]
    fn document_titlebar_places_working_sidebar_and_minimap_controls(
        cx: &mut gpui::TestAppContext,
    ) {
        let workspace = cx.new(|_| WorkspaceWindow::with_split_layout(false));
        workspace.update(cx, |workspace, cx| {
            workspace.create_buffer(
                "Project notes and reference material for the next release.org".into(),
                None,
                cx,
            );
        });
        let workspace_for_view = workspace.clone();
        let (_, cx) = cx.add_window_view(move |_, _| TitlebarHarness(workspace_for_view));

        let bar = cx
            .debug_bounds("document-titlebar")
            .expect("document titlebar should be rendered");
        let button = cx
            .debug_bounds("document-titlebar-sidebar-toggle")
            .expect("sidebar toggle should be rendered");
        let minimap_button = cx
            .debug_bounds("document-titlebar-minimap-toggle")
            .expect("minimap toggle should be rendered");
        let export_button = cx
            .debug_bounds("document-titlebar-export-toggle")
            .expect("export toggle should be rendered");
        let agenda_button = cx
            .debug_bounds("document-titlebar-agenda-toggle")
            .expect("agenda toggle should be rendered");
        assert!(
            button.right() <= agenda_button.left(),
            "agenda toggle must sit to the right of the sidebar toggle"
        );
        assert!(
            export_button.right() <= minimap_button.left(),
            "export toggle must sit to the left of the minimap toggle"
        );
        assert!(minimap_button.right() <= bar.right());

        cx.simulate_mouse_move(button.center(), None, Modifiers::default());
        cx.simulate_click(button.center(), Modifiers::default());
        assert!(workspace.read_with(cx, |workspace, _| workspace.sidebar_visible()));

        let minimap_was_visible =
            workspace.read_with(cx, |workspace, _| workspace.minimap_visible());
        cx.simulate_mouse_move(minimap_button.center(), None, Modifiers::default());
        cx.simulate_click(minimap_button.center(), Modifiers::default());
        assert_ne!(
            workspace.read_with(cx, |workspace, _| workspace.minimap_visible()),
            minimap_was_visible
        );

        for width in [900., 390.] {
            cx.simulate_resize(gpui::size(px(width), px(600.)));
            cx.run_until_parked();
            let bar = cx.debug_bounds("document-titlebar").unwrap();
            let title = cx.debug_bounds("document-titlebar-filename").unwrap();
            let left = cx.debug_bounds("document-titlebar-agenda-toggle").unwrap();
            let right = cx.debug_bounds("document-titlebar-export-toggle").unwrap();
            assert!((f32::from(title.center().x - bar.center().x)).abs() < 1.);
            assert!((f32::from(title.center().y - bar.center().y)).abs() < 1.);
            assert!(
                title.size.height <= bar.size.height,
                "the draft title must fit on one titlebar row"
            );
            assert!(title.left() >= left.right() && title.right() <= right.left());
        }
    }

    #[gpui::test]
    fn titlebar_theme_toggle_cycles_modes(cx: &mut gpui::TestAppContext) {
        let _guard = crate::theme::THEME_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        crate::theme::set_theme_mode(crate::theme::ThemeMode::Auto);
        let workspace = cx.new(|_| WorkspaceWindow::with_split_layout(false));
        let workspace_for_view = workspace.clone();
        let (_, cx) = cx.add_window_view(move |_, _| TitlebarHarness(workspace_for_view));

        let button = cx
            .debug_bounds("document-titlebar-theme-toggle")
            .expect("theme toggle should be rendered");
        // Fixed three-state rotation: Auto -> Light -> Dark -> Auto. On a
        // light test system the Auto->Light step changes only the icon (the
        // palette is identical), which is the documented trade-off.
        for expected in [
            crate::theme::ThemeMode::Light,
            crate::theme::ThemeMode::Dark,
            crate::theme::ThemeMode::Auto,
        ] {
            cx.simulate_mouse_move(button.center(), None, Modifiers::default());
            cx.simulate_click(button.center(), Modifiers::default());
            assert_eq!(
                workspace.read_with(cx, |workspace, _| workspace.theme_mode()),
                expected
            );
        }
        crate::theme::set_theme_mode(crate::theme::ThemeMode::Auto);
    }

    #[gpui::test]
    fn titlebar_export_toggle_opens_the_export_panel(cx: &mut gpui::TestAppContext) {
        let workspace = cx.new(|_| WorkspaceWindow::with_split_layout(false));
        let path =
            std::env::temp_dir().join(format!("org-studio-titlebar-{}.md", std::process::id()));
        std::fs::write(&path, "# Title\n").unwrap();
        let loaded = crate::preview::load_document(path.clone()).unwrap();
        let _ = std::fs::remove_file(&path);
        workspace.update(cx, |workspace, cx| {
            assert!(workspace.apply_load_result(0, Ok(loaded), cx));
        });

        let workspace_for_view = workspace.clone();
        let (_, cx) = cx.add_window_view(move |_, _| TitlebarHarness(workspace_for_view));

        let export_button = cx
            .debug_bounds("document-titlebar-export-toggle")
            .expect("export toggle should be rendered");
        assert!(
            !workspace.read_with(cx, |workspace, _| workspace.export.is_open()),
            "export panel starts closed"
        );
        cx.simulate_mouse_move(export_button.center(), None, Modifiers::default());
        cx.simulate_click(export_button.center(), Modifiers::default());
        cx.run_until_parked();
        assert!(
            workspace.read_with(cx, |workspace, _| workspace.export.is_open()),
            "clicking the titlebar export toggle must open the export panel"
        );
        let panel_workspace = workspace.clone();
        let (_, cx) = cx.add_window_view(move |_, _| ExportPanelHarness(panel_workspace));
        let panel = cx
            .debug_bounds("export-panel-card")
            .expect("export panel should render after opening");
        let preview = cx
            .debug_bounds("export-preview-stage")
            .expect("redesigned export panel should render its preview stage");
        let settings = cx
            .debug_bounds("export-settings-panel")
            .expect("redesigned export panel should render its settings column");
        assert!(preview.size.width > px(300.0));
        assert!(settings.size.width > px(300.0));
        assert!(panel.size.width > preview.size.width + settings.size.width);
    }

    #[gpui::test]
    fn titlebar_agenda_toggle_opens_the_agenda_route(cx: &mut gpui::TestAppContext) {
        let workspace = cx.new(|_| WorkspaceWindow::with_split_layout(false));
        let workspace_for_view = workspace.clone();
        let (_, cx) = cx.add_window_view(move |_, _| TitlebarHarness(workspace_for_view));

        let agenda_button = cx
            .debug_bounds("document-titlebar-agenda-toggle")
            .expect("agenda toggle should be rendered");
        cx.simulate_mouse_move(agenda_button.center(), None, Modifiers::default());
        cx.simulate_click(agenda_button.center(), Modifiers::default());
        assert_eq!(
            workspace.read_with(cx, |workspace, _| workspace.content_route),
            crate::app::ContentRoute::Agenda,
            "clicking the titlebar agenda toggle must enter the agenda route"
        );
    }
}
