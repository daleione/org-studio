use super::{
    Arc, BlockKind, BlockNode, DocumentFormat, FoldDirection, FoldSegment, FontWeight, Instant,
    PreviewRow, PreviewSnapshot, ReadingActionDispatcher, ReadingInteraction,
    ReadingMinimapWidthDispatcher, ReadingRowContext, ReadingRowHost, div, img, minimap, px,
    render_code_row, render_markdown_block, render_table_row, resolve_image_path, rgb,
    styled_inline_runs,
};
use crate::components::{UiTextExt, image_frame::ImageFrame};
use crate::preview::BlockId;
use crate::preview::{
    CodeRowRole, ReadingPreviewPanel, ReadingRenderState,
    diagram::{DiagramLanguage, DiagramProjection},
    display_map::{DisplayRuns, PreviewLineKind},
    layout::reading_content_width,
    org_line::CheckboxState,
    projection::{ReadingCodeRow, ReadingListMarker, VisualRowKind},
    style::CodeBlockVariant,
};
use crate::typography::{FontRole, role_text};
use gpui::{list, prelude::*};

pub(crate) struct ReadingRenderOptions {
    pub(crate) gutter_width: f32,
    pub(crate) capabilities: super::ReadingCapabilities,
    pub(crate) minimap: Option<ReadingMinimapOptions>,
    pub(crate) pane_width: f32,
    pub(crate) style: super::PreviewStyle,
    pub(crate) dispatch_action: ReadingActionDispatcher,
}

pub(crate) struct ReadingMinimapOptions {
    pub(crate) visible: bool,
    pub(crate) reveal: f32,
    pub(crate) width: f32,
    pub(crate) resize_preview: Option<f32>,
    pub(crate) thumb_visibility: crate::settings::MinimapThumbVisibility,
    pub(crate) generation: u64,
    pub(crate) opened_at: Instant,
    pub(crate) change_minimap_width: ReadingMinimapWidthDispatcher,
}

pub(crate) fn render_reading_document(
    state: ReadingRenderState,
    panel_entity: gpui::Entity<ReadingPreviewPanel>,
    options: ReadingRenderOptions,
) -> gpui::Stateful<gpui::Div> {
    let ReadingRenderOptions {
        gutter_width: gutter,
        capabilities,
        minimap,
        pane_width,
        style,
        dispatch_action,
    } = options;
    let (minimap_layout_width, minimap_visual_width) = minimap.as_ref().map_or((0., 0.), |m| {
        crate::motion::sliding_panel_widths(m.width, m.visible, m.reveal)
    });
    let minimap_resize_preview = minimap.as_ref().and_then(|m| m.resize_preview);
    let available_width = reading_content_width(pane_width - gutter, minimap_layout_width, style);
    let sticky_header = state
        .fold_animation
        .is_none()
        .then(|| crate::preview::table::sticky_header(&state, available_width, gutter, style));
    let ReadingRenderState {
        plot_visible,
        document,
        minimap_state,
        block_scroll_handles,
        list_state,
        visible_rows,
        fold_markers,
        fold_animation,
        geometry_revision,
        zoom,
        action_states,
        copy_feedback,
        search_ranges,
        search_current,
        text_selection,
    } = state;
    if minimap_visual_width <= 0.0 {
        minimap_state.clear_plot_demands();
    }
    let minimap_interactive = minimap
        .as_ref()
        .is_some_and(|m| m.visible && m.reveal >= 1.);
    let palette = style.palette;
    let reading_display_map = document.display_map.clone();
    let minimap_list_state = list_state.clone();
    let minimap_entity = panel_entity.clone();
    let allow_minimap_refinement = fold_animation.is_none();
    let interaction = ReadingInteraction {
        capabilities,
        document: document.clone(),
        panel: panel_entity.clone(),
        dispatch: dispatch_action,
        action_states,
        copy_feedback,
        search_ranges,
        search_current,
        text_selection,
        row_bounds: None,
    };
    // The minimap represents the final semantic projection. The temporary flow segments belong
    // only to the main list; exposing them here causes a second tile refresh when the animation
    // completes and the segment is removed.
    let minimap_rows = visible_rows.clone();
    let clear_selection_panel = panel_entity.clone();
    let finish_selection_panel = panel_entity.clone();
    let drag_panel = panel_entity.clone();
    let drag_finish_panel = panel_entity.clone();
    let drag_dispatch = interaction.dispatch.clone();
    let outside_panel = panel_entity.clone();
    let outside_dispatch = interaction.dispatch.clone();
    let hover_panel = panel_entity.clone();
    div()
        .size_full()
        .flex()
        .relative()
        .bg(rgb(palette.background))
        .font(crate::typography::font_with_fallbacks(
            style.typography.body_family,
            style.typography.body_fallbacks,
        ))
        .id(("reading-document", panel_entity.entity_id()))
        .on_hover(move |hovered, _, cx| {
            if !hovered {
                hover_panel.update(cx, |panel, cx| panel.hover_link(None, cx));
            }
        })
        .on_mouse_down(gpui::MouseButton::Left, move |_, _, cx| {
            clear_selection_panel.update(cx, |panel, cx| {
                panel.select_plot(None, cx);
                if panel.clear_text_selection_unless_dragging() {
                    cx.notify();
                }
            });
        })
        .on_mouse_move(move |event, _, cx| {
            drag_panel.update(cx, |panel, cx| {
                // Link text handles its move event before it reaches the document.
                panel.hover_link(None, cx);
                panel.move_plot_resize(
                    (f32::from(event.position.x), f32::from(event.position.y)),
                    cx,
                )
            });
        })
        .on_mouse_up_out(gpui::MouseButton::Left, move |_, window, cx| {
            if let Some(action) = outside_panel.update(cx, |panel, cx| panel.finish_plot_resize(cx))
            {
                outside_dispatch(action, outside_panel.clone(), window, cx);
            }
        })
        .on_mouse_up(gpui::MouseButton::Left, move |_, window, cx| {
            let action = drag_finish_panel.update(cx, |panel, cx| panel.finish_plot_resize(cx));
            if let Some(action) = action {
                drag_dispatch(action, drag_finish_panel.clone(), window, cx);
            }
            finish_selection_panel.update(cx, |panel, cx| {
                if panel.text_selection_pending() {
                    panel.finish_text_selection();
                    cx.notify();
                }
            });
        })
        .child(
            div()
                .flex_none()
                .w(px((pane_width - minimap_layout_width).max(0.0)))
                .min_w_0()
                .h_full()
                .flex()
                .flex_col()
                .relative()
                .child({
                    let document = document.clone();
                    let visible_rows = visible_rows.clone();
                    let fold_markers = fold_markers.clone();
                    let fold_animation = fold_animation.clone();
                    let interaction = interaction.clone();
                    list(list_state, move |index, _window, cx| {
                        if let Some(animation) = fold_animation.as_ref()
                            && let Some(shell) = animation.segment_at(index)
                        {
                            return render_fold_shell(
                                document.clone(),
                                animation.direction,
                                animation.progress,
                                shell.clone(),
                                gutter,
                                available_width,
                                zoom,
                                style,
                                block_scroll_handles.clone(),
                            )
                            .into_any_element();
                        }
                        let row_index = fold_animation
                            .as_ref()
                            .map_or(index, |transition| transition.target_index_for_item(index));
                        let actual_index = visible_rows[row_index];
                        let row = document
                            .projection
                            .source_row(actual_index)
                            .expect("visible reading row maps to the current revision");
                        let display_map = document
                            .display_map
                            .as_ref()
                            .expect("reading display map must exist after loading");
                        let is_heading = display_map.is_heading(actual_index);
                        let is_suppressed_marker =
                            fold_animation.as_ref().is_some_and(|animation| {
                                animation.suppressed_markers.contains(&row.block_id)
                            });
                        let is_folded = is_heading
                            && fold_markers.contains(&row.block_id)
                            && !is_suppressed_marker;
                        let entity_for_click = panel_entity.clone();
                        let row_interaction =
                            interaction.scoped_to_row(super::ReadingRowBounds::default());
                        let plot = match &document
                            .projection
                            .rows
                            .get(actual_index)
                            .map(|row| &row.kind)
                        {
                            Some(VisualRowKind::Plot(plot)) => {
                                panel_entity.update(cx, |panel, cx| {
                                    panel.plot_presentation(
                                        plot,
                                        plot_visible.contains(&plot.entry.id),
                                        available_width,
                                        style,
                                        cx,
                                    )
                                })
                            }
                            _ => None,
                        };
                        let row_element = render_reading_row(
                            &document,
                            actual_index,
                            row,
                            is_folded,
                            ReadingRowHost {
                                plot,
                                available_width,
                                zoom,
                                style,
                                block_scroll_handles: &block_scroll_handles,
                                interaction: Some(&row_interaction),
                                extra_bottom_padding: row_index + 1 == visible_rows.len()
                                    && actual_index + 1 < document.projection.rows.len(),
                            },
                        )
                        .id(("reading-row", actual_index))
                        .when(is_heading, |element| {
                            element.cursor_pointer().on_click(move |_, window, cx| {
                                let viewport_height = f32::from(window.viewport_size().height);
                                entity_for_click.update(cx, |this, cx| {
                                    if this.text_selection_suppresses_click() {
                                        return;
                                    }
                                    this.toggle_fold_animated(
                                        row.block_id,
                                        viewport_height,
                                        available_width,
                                        style,
                                        Some(window),
                                        cx,
                                    );
                                    cx.notify();
                                });
                            })
                        });

                        with_gutter(row_element, &document, actual_index, gutter, zoom, style)
                    })
                    .flex_1()
                    .w_full()
                })
                .children(sticky_header),
        )
        .when_some(
            (minimap_visual_width > 0.0)
                .then_some(minimap.zip(reading_display_map))
                .flatten(),
            |layout, (settings, display_map)| {
                layout.child(
                    div()
                        .absolute()
                        .right_0()
                        .top_0()
                        .bottom_0()
                        .w(px(minimap_visual_width))
                        .overflow_hidden()
                        .child(minimap::render(
                            document.clone(),
                            display_map,
                            minimap_state.clone(),
                            minimap_rows.clone(),
                            fold_markers.clone(),
                            minimap_list_state,
                            pane_width,
                            settings.width,
                            settings.thumb_visibility,
                            settings.generation,
                            geometry_revision,
                            zoom,
                            style,
                            allow_minimap_refinement,
                            settings.opened_at,
                            move |_source_target, offset, window, cx| {
                                minimap_entity.update(cx, |this, cx| {
                                    this.seek_minimap(geometry_revision, offset, window, cx);
                                });
                            },
                            move |change, _, cx| (settings.change_minimap_width)(change, cx),
                        ))
                        .when(!minimap_interactive, |minimap| {
                            minimap.child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .right_0()
                                    .bottom_0()
                                    .left_0()
                                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .on_scroll(|_, _, cx| {
                                        cx.stop_propagation();
                                    }),
                            )
                        }),
                )
            },
        )
        .when_some(minimap_resize_preview, |layout, width| {
            layout.child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .right(px(width))
                    .w(px(1.0))
                    .bg(rgb(palette.accent)),
            )
        })
}

#[allow(clippy::too_many_arguments)]
fn render_fold_shell(
    document: Arc<PreviewSnapshot>,
    direction: FoldDirection,
    progress: f32,
    shell: FoldSegment,
    gutter: f32,
    available_width: f32,
    zoom: f32,
    style: super::PreviewStyle,
    block_scroll_handles: Arc<std::collections::HashMap<BlockId, gpui::ScrollHandle>>,
) -> gpui::Div {
    let distance = shell.distance;
    let rows = shell.rendered_rows;
    let (shell_height, body_offset) = fold_shell_geometry(direction, progress, distance);
    let rendered_rows = rows
        .iter()
        .copied()
        .map(|row| {
            let element = render_fold_shell_row(
                &document,
                row,
                available_width,
                zoom,
                style,
                &block_scroll_handles,
            );
            with_gutter(element, &document, row, gutter, zoom, style)
        })
        .collect::<Vec<_>>();
    div()
        .relative()
        .w_full()
        .h(px(shell_height))
        .overflow_hidden()
        .child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .top(px(body_offset))
                .children(rendered_rows),
        )
}

/// Keep the number out of normal flow: a compressed separator must retain its
/// own height. Continuation guides use measured row geometry after wrapping.
fn with_gutter(
    element: impl IntoElement,
    doc: &PreviewSnapshot,
    index: usize,
    width: f32,
    zoom: f32,
    style: super::PreviewStyle,
) -> gpui::AnyElement {
    if width == 0. {
        return element.into_any_element();
    }
    let map = doc.display_map.as_ref().expect("reading display map");
    let row = doc.projection.source_row(index).expect("projected row");
    let number = doc.text.line_of_byte(row.content.range.start) + 1;
    let numbers = if let Some(lines) = doc.source_code_lines(index) {
        [
            lines.open.map(|r| doc.text.line_of_byte(r.start) + 1),
            lines.body.map(|_| number),
            lines.close.map(|r| doc.text.line_of_byte(r.start) + 1),
        ]
    } else {
        [Some(number), None, None]
    };
    let layout = map.layout(index, style).scaled(zoom);
    let hidden = map
        .table_projection(index)
        .is_some_and(|r| r.is_separator())
        || layout.fixed_height == Some(0.);
    let wrapped = map.table_projection(index).is_some()
        || doc.projection.rows.get(index).is_some_and(|r| r.is_prose());
    let padding = crate::typography::DOCUMENT_GUTTER_PADDING;
    let size = style.typography.body_size * zoom;
    let theme = crate::theme::current_theme();
    let gutter = div()
        .relative()
        .w(px(width))
        .flex_none()
        .bg(rgb(theme.background_alt))
        .overflow_hidden()
        .when(!hidden, |e| {
            e.children(numbers.into_iter().flatten().enumerate().map(|(n, line)| {
                div()
                    .absolute()
                    .top(px(layout.margin_top
                        + layout.padding_top
                        + n as f32 * layout.line_height))
                    .right(px(padding))
                    .font(crate::typography::editor_font())
                    .text_size(px(size))
                    .line_height(px(layout.line_height))
                    .text_color(rgb(theme.line_number))
                    .child(line.to_string())
            }))
        })
        .when(wrapped && !hidden, |e| {
            e.child(
                gpui::canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        let top = px(layout.margin_top + layout.padding_top);
                        let line = px(layout.line_height.max(1.));
                        let usable = f32::from(bounds.size.height - top)
                            - layout.margin_bottom
                            - layout.padding_bottom;
                        let count = (usable / layout.line_height.max(1.)).round() as usize;
                        if count > 1 {
                            let stem = bounds.right()
                                - px(padding + size * 0.3 * (number.ilog10() + 1) as f32);
                            crate::components::gutter::paint_continuations(
                                window,
                                bounds.top() + top,
                                line,
                                count,
                                stem,
                                bounds.right() - px(padding / 2.),
                                false,
                            );
                        }
                    },
                )
                .absolute()
                .size_full(),
            )
        });
    div()
        .flex()
        .w_full()
        .child(gutter)
        .child(div().flex_1().min_w_0().child(element))
        .into_any_element()
}
fn fold_shell_geometry(direction: FoldDirection, delta: f32, distance: f32) -> (f32, f32) {
    let height = distance * direction.visible_fraction(delta);
    (height, height - distance)
}

fn render_fold_shell_row(
    document: &Arc<PreviewSnapshot>,
    actual_index: usize,
    available_width: f32,
    zoom: f32,
    style: super::PreviewStyle,
    block_scroll_handles: &std::collections::HashMap<BlockId, gpui::ScrollHandle>,
) -> gpui::Div {
    let row = document
        .projection
        .source_row(actual_index)
        .expect("fold shell row maps to the current revision");
    render_reading_row(
        document,
        actual_index,
        row,
        false,
        ReadingRowHost {
            plot: None,
            available_width,
            zoom,
            style,
            block_scroll_handles,
            interaction: None,
            extra_bottom_padding: false,
        },
    )
}

fn render_reading_row(
    document: &Arc<PreviewSnapshot>,
    actual_index: usize,
    row: PreviewRow,
    is_folded: bool,
    host: ReadingRowHost<'_>,
) -> gpui::Div {
    let ReadingRowHost {
        plot,
        available_width,
        zoom,
        style,
        block_scroll_handles,
        interaction,
        extra_bottom_padding,
    } = host;
    let display_map = document
        .display_map
        .as_ref()
        .expect("reading display map must exist after loading");
    let mut row_layout = display_map.layout(actual_index, style);
    if extra_bottom_padding {
        row_layout.margin_bottom += style.spacing.content_padding_bottom;
    }
    let row_layout = row_layout.scaled(zoom);
    let kind = &document
        .projection
        .rows
        .get(actual_index)
        .expect("reading row index is in bounds")
        .kind;
    let content_minimum_height = match kind {
        VisualRowKind::Table(table) if table.is_separator() => 2.0,
        VisualRowKind::Code(ReadingCodeRow::End) if !style.uses_editor_style => 0.0,
        _ => row_layout.min_height,
    };
    let minimum_height = content_minimum_height + row_layout.margin_top + row_layout.margin_bottom;
    let context = ReadingRowContext {
        available_width,
        zoom,
        style,
    };
    let row_bounds = interaction.and_then(|interaction| interaction.row_bounds.clone());
    let content = div()
        .w_full()
        .min_h(px(minimum_height))
        .flex()
        .justify_center()
        .items_start()
        .child(
            div()
                .w_full()
                .max_w(px(available_width + style.spacing.horizontal_padding))
                .min_w_0()
                .min_h(px(minimum_height))
                .flex()
                .items_center()
                .px(px(style.spacing.horizontal_padding * 0.5))
                .pt(px(row_layout.margin_top))
                .pb(px(row_layout.margin_bottom))
                .child(div().w_full().child(crate::document_preview::record_box({
                    if let Some(plot) = plot {
                        render_plot_image(
                            document,
                            actual_index,
                            &plot,
                            context.available_width,
                            interaction,
                        )
                    } else if let VisualRowKind::Table(table) = kind {
                        let layout = display_map
                            .reading_table_layout(actual_index, available_width, zoom, style)
                            .expect("table row has a resolved layout");
                        render_table_row(
                            &display_map.runs(actual_index).text,
                            table,
                            &layout,
                            zoom,
                            actual_index,
                            block_scroll_handles.get(&table.group_id()),
                            style,
                            interaction,
                        )
                    } else if style.uses_editor_style
                        && let Some(lines) = document.source_code_lines(actual_index)
                    {
                        super::code_block::editor_code_row(
                            document,
                            actual_index,
                            lines,
                            row_layout,
                            context,
                            block_scroll_handles,
                            interaction,
                        )
                    } else if document.format == DocumentFormat::Markdown {
                        render_markdown_block(
                            document,
                            actual_index,
                            &document.markdown_blocks[row.block_id as usize],
                            is_folded,
                            context,
                            interaction,
                        )
                    } else {
                        render_block(
                            document,
                            actual_index,
                            row,
                            &document.blocks.nodes()[row.block_id as usize],
                            is_folded,
                            context,
                            interaction,
                        )
                    }
                }))),
        );
    match row_bounds {
        Some(row_bounds) => div()
            .w_full()
            .child(super::ReadingRowScope::new(row_bounds, content)),
        None => content,
    }
}

fn render_block(
    document: &Arc<PreviewSnapshot>,
    display_row: usize,
    row: PreviewRow,
    block: &BlockNode,
    is_folded: bool,
    context: ReadingRowContext,
    interaction: Option<&ReadingInteraction>,
) -> gpui::Div {
    let style = context.style;
    let palette = style.palette;
    let display_map = document
        .display_map
        .as_ref()
        .expect("reading display map must exist after loading");
    let display_runs = display_map.runs(display_row);
    let row_layout = display_map.layout(display_row, style).scaled(context.zoom);
    if row.blank {
        return selectable_blank_row(
            display_row,
            row_layout.fixed_height.unwrap_or(row_layout.min_height),
            interaction,
        );
    }
    let text = display_runs.text.clone();
    let font_role = if display_map.row_kind(display_row) == PreviewLineKind::Code {
        FontRole::Code
    } else {
        FontRole::Reading
    };
    let plain = |text| selectable_plain_text(text, display_row, interaction, font_role);
    let inline = || {
        reading_inline(
            document,
            display_row,
            &display_runs,
            style,
            context.zoom,
            interaction,
        )
    };
    if matches!(display_map.row_kind(display_row), PreviewLineKind::Caption) {
        return div()
            .w_full()
            .pt(px(row_layout.padding_top))
            .pb(px(row_layout.padding_bottom))
            .text_center()
            .text_size(px(row_layout.font_size))
            .line_height(px(row_layout.line_height))
            .text_color(rgb(palette.meta))
            .child(inline());
    }

    match &block.kind {
        BlockKind::BlankLine => selectable_blank_row(
            display_row,
            row_layout.fixed_height.unwrap_or(row_layout.min_height),
            interaction,
        ),
        BlockKind::Heading { level } => {
            let heading_index = (*level as usize).saturating_sub(1);
            let source = document.text.copy_range(row.content.range);
            let parts = super::super::org_line::parse_heading_with_config(
                source.trim_end_matches(['\r', '\n']),
                document
                    .semantic
                    .as_ref()
                    .map(|semantic| semantic.config.as_ref()),
            );
            div()
                .flex()
                .items_center()
                .gap_2()
                .text_size(px(row_layout.font_size))
                .line_height(px(row_layout.line_height))
                .font_weight(style.heading_weight(document.format, *level as u8))
                .text_color(rgb(palette.heading[if style.uses_editor_style {
                    heading_index % 4
                } else {
                    heading_index.min(3)
                }]))
                .when(style.uses_editor_style, |e| {
                    e.child(crate::typography::org_heading_bullet(*level as usize))
                })
                .children(
                    parts
                        .todo
                        .map(|todo| reading_chip(todo, palette.keyword, style, context.zoom)),
                )
                .children(parts.priority.map(|priority| {
                    reading_chip(
                        format!("P{priority}"),
                        palette.attribute,
                        style,
                        context.zoom,
                    )
                }))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .child(inline())
                        .when(is_folded, |element| {
                            element.child(
                                div()
                                    .flex_none()
                                    .text_color(rgb(palette.keyword))
                                    .child("..."),
                            )
                        }),
                )
                .children(
                    parts
                        .cookie
                        .map(|cookie| reading_chip(cookie, palette.meta, style, context.zoom)),
                )
                .children(
                    parts
                        .tags
                        .into_iter()
                        .map(|tag| reading_chip(tag, palette.link, style, context.zoom)),
                )
        }
        BlockKind::Paragraph | BlockKind::LatexFragment => {
            let paragraph = div()
                .text_size(px(row_layout.font_size))
                .line_height(px(row_layout.line_height))
                .text_color(rgb(palette.foreground))
                .child(inline());
            #[allow(clippy::if_same_then_else)]
            if row.continuation {
                paragraph
            } else {
                paragraph
            }
        }
        BlockKind::Image { path } => {
            let source = resolve_image_path(&document.path, path);
            let (width, height) = document
                .display_map
                .as_ref()
                .and_then(|map| map.image_size(display_row, context.available_width))
                .unwrap_or_else(|| (context.available_width.min(640.0), 240.0));
            let action = document
                .projection
                .rows
                .get(display_row)
                .map(|visual| crate::preview::image_action(document, visual, path.clone()));
            let interaction = interaction
                .filter(|host| host.capabilities.open_image)
                .cloned();
            div().w_full().child(
                div()
                    .id(("reading-image", display_row))
                    .pt(px(row_layout.padding_top))
                    .pb(px(row_layout.padding_bottom))
                    .flex()
                    .items_start()
                    .justify_start()
                    .child(ImageFrame::new(palette.background, None).image(source, width, height))
                    .when_some(action.zip(interaction), |element, (action, interaction)| {
                        element.cursor_pointer().on_click(move |_, window, cx| {
                            (interaction.dispatch)(
                                action.clone(),
                                interaction.panel.clone(),
                                window,
                                cx,
                            );
                        })
                    }),
            )
        }
        BlockKind::Planning => div()
            .font_family(style.org_metadata_font())
            .text_size(px(row_layout.font_size))
            .line_height(px(row_layout.line_height))
            .text_color(rgb(palette.date))
            .child(plain(text)),
        BlockKind::ListItem => render_list_item(
            document,
            display_row,
            inline(),
            row_layout.font_size,
            row_layout.line_height,
            style,
            interaction,
        ),
        BlockKind::FixedWidth => div()
            .font_family(style.org_metadata_font())
            .text_size(px(row_layout.font_size))
            .line_height(px(row_layout.line_height))
            .text_color(rgb(palette.code_foreground))
            .child(plain(text)),
        BlockKind::FootnoteDefinition => div()
            .font_family(style.org_metadata_font())
            .text_size(px(row_layout.font_size))
            .line_height(px(row_layout.line_height))
            .text_color(rgb(palette.link))
            .child(plain(text)),
        BlockKind::TableRow => reading_fallback(
            role_text(text, FontRole::Reading),
            row_layout.font_size,
            row_layout.line_height,
            style,
        ),
        BlockKind::SourceBlock { language } => {
            if let Some(VisualRowKind::Diagram(diagram)) = document
                .projection
                .rows
                .get(display_row)
                .map(|row| &row.kind)
            {
                render_diagram(
                    document,
                    display_row,
                    language.as_deref(),
                    diagram,
                    context,
                    interaction,
                )
            } else {
                let last = document
                    .projection
                    .rows
                    .get(display_row + 1)
                    .is_none_or(|next| next.block_id != row.block_id);
                div()
                    .w_full()
                    .when(!row.continuation, |element| {
                        element.child(reading_code_label(
                            language.as_deref(),
                            crate::preview::code_action(document, display_row),
                            interaction,
                            display_row,
                            false,
                            style,
                        ))
                    })
                    .child(render_code_row(
                        text,
                        display_runs.code_spans,
                        row_layout,
                        CodeRowRole::Body,
                        last,
                        style,
                        interaction.map(|interaction| (display_row, interaction)),
                    ))
            }
        }
        BlockKind::ExampleBlock | BlockKind::Raw | BlockKind::ExportBlock { .. } => div()
            .min_h(px(row_layout.min_height))
            .pl(px(row_layout.padding_left))
            .pr(px(row_layout.padding_right))
            .pt(px(row_layout.padding_top))
            .pb(px(row_layout.padding_bottom))
            .bg(rgb(palette.code_background))
            .font_family(style.typography.code_family)
            .text_size(px(row_layout.font_size))
            .line_height(px(row_layout.line_height))
            .text_color(rgb(palette.code_foreground))
            .child(plain(text)),
        BlockKind::QuoteBlock => div()
            .pl(px(row_layout.padding_left))
            .pr(px(row_layout.padding_right))
            .pt(px(row_layout.padding_top))
            .pb(px(row_layout.padding_bottom))
            .when(style.spacing.quote_line_width >= 4.0, |element| {
                element.border_l_4()
            })
            .when(style.spacing.quote_line_width < 4.0, |element| {
                element.border_l_2()
            })
            .border_color(rgb(palette.quote_border))
            .text_color(rgb(palette.quote))
            .text_size(px(row_layout.font_size))
            .line_height(px(row_layout.line_height))
            .child(plain(text)),
        BlockKind::VerseBlock => div()
            .pl(px(row_layout.padding_left))
            .font_family(style.typography.code_family)
            .text_size(px(row_layout.font_size))
            .line_height(px(row_layout.line_height))
            .text_color(rgb(palette.quote))
            .child(plain(text)),
        BlockKind::CenterBlock => div()
            .w_full()
            .text_center()
            .text_size(px(row_layout.font_size))
            .line_height(px(row_layout.line_height))
            .text_color(rgb(palette.foreground))
            .child(plain(text)),
        BlockKind::SpecialBlock { name } => div()
            .min_h(px(row_layout.min_height))
            .pl(px(row_layout.padding_left))
            .pr(px(row_layout.padding_right))
            .pt(px(row_layout.padding_top))
            .pb(px(row_layout.padding_bottom))
            .bg(rgb(palette.code_background))
            .text_color(rgb(palette.attribute))
            .font_family(style.typography.code_family)
            .text_size(px(row_layout.font_size))
            .line_height(px(row_layout.line_height))
            .child(role_text(format!("{name}: {text}"), font_role)),
        BlockKind::Drawer { .. } => div()
            .pl(px(row_layout.padding_left))
            .pr(px(row_layout.padding_right))
            .pt(px(row_layout.padding_top))
            .pb(px(row_layout.padding_bottom))
            .bg(rgb(palette.surface))
            .font_family(style.typography.code_family)
            .text_size(px(row_layout.font_size))
            .line_height(px(row_layout.line_height))
            .text_color(rgb(palette.meta))
            .child(plain(text)),
        BlockKind::Keyword => div()
            .pt(px(row_layout.padding_top))
            .pb(px(row_layout.padding_bottom))
            .font_family(style.typography.code_family)
            .text_size(px(row_layout.font_size))
            .line_height(px(row_layout.line_height))
            .text_color(rgb(palette.meta))
            .child(plain(text)),
        BlockKind::Comment | BlockKind::CommentBlock => div(),
        BlockKind::HorizontalRule => div()
            .h(px(row_layout.fixed_height.unwrap_or(1.0)))
            .w_full()
            .bg(rgb(palette.border)),
    }
}

fn render_plot_image(
    document: &PreviewSnapshot,
    row: usize,
    plot: &crate::plot::PlotPresentation,
    column_width: f32,
    interaction: Option<&ReadingInteraction>,
) -> gpui::Div {
    use gpui::prelude::*;
    let Some(interaction) = interaction.filter(|host| host.capabilities.edit_document) else {
        return div().child(crate::plot::render_plot_surface(plot, false));
    };
    let panel = interaction.panel.clone();
    let grip_panel = panel.clone();
    let dispatch = interaction.dispatch.clone();
    let entry = plot.entry.clone();
    let grip_plot = plot.clone();
    let demand = plot.demand.clone();
    let target = entry
        .source
        .image_link
        .and_then(|_| document.projection.rows.get(row))
        .map(|row| crate::preview::source_action_target(document, row));
    let selected = entry.display.lock().unwrap().selected;
    static GRIP: std::sync::OnceLock<Arc<gpui::Image>> = std::sync::OnceLock::new();
    let grip = GRIP
        .get_or_init(|| {
            Arc::new(gpui::Image::from_bytes(
                gpui::ImageFormat::Svg,
                include_bytes!("../../../assets/editor/resize.svg").to_vec(),
            ))
        })
        .clone();
    div()
        .group("reading-plot-image")
        .relative()
        .w(px(plot.width))
        .h(px(plot.height))
        .child(
            crate::plot::render_plot_surface(
                plot,
                crate::i18n::Language::system() == crate::i18n::Language::Chinese,
            )
            .on_mouse_down(gpui::MouseButton::Left, move |_, _, cx| {
                panel.update(cx, |panel, cx| panel.select_plot(Some(entry.id), cx));
                if let Some(demand) = &demand {
                    demand.retry();
                }
                panel.update(cx, |_, cx| cx.notify());
                cx.stop_propagation();
            }),
        )
        .children(
            [
                crate::plot::PlotResizeAxis::Width,
                crate::plot::PlotResizeAxis::Height,
                crate::plot::PlotResizeAxis::Both,
            ]
            .into_iter()
            .map(move |axis| {
                let panel = grip_panel.clone();
                let plot = grip_plot.clone();
                let target = target.clone();
                let dispatch = dispatch.clone();
                let id = match axis {
                    crate::plot::PlotResizeAxis::Width => "reading-plot-width",
                    crate::plot::PlotResizeAxis::Height => "reading-plot-height",
                    crate::plot::PlotResizeAxis::Both => "reading-plot-grip",
                };
                let handle = div()
                    .id((id, plot.entry.id.0))
                    .absolute()
                    .cursor(axis.cursor());
                let handle = match axis {
                    crate::plot::PlotResizeAxis::Width => handle
                        .right(px(-5.0))
                        .top(px(12.0))
                        .bottom(px(24.0))
                        .w(px(10.0)),
                    crate::plot::PlotResizeAxis::Height => handle
                        .bottom(px(-5.0))
                        .left(px(12.0))
                        .right(px(24.0))
                        .h(px(10.0)),
                    crate::plot::PlotResizeAxis::Both => handle
                        .right_0()
                        .bottom_0()
                        .w(px(24.0))
                        .h(px(24.0))
                        .p(px(1.0))
                        .opacity(if selected { 1.0 } else { 0.0 })
                        .group_hover("reading-plot-image", |style| style.opacity(1.0))
                        .child(
                            img(grip.clone())
                                .size_full()
                                .rounded_br(px(crate::components::image_frame::CONTENT_RADIUS)),
                        ),
                };
                handle.on_mouse_down(gpui::MouseButton::Left, move |event, window, cx| {
                    if event.click_count >= 2 {
                        panel.update(cx, |panel, cx| panel.reset_plot_size(&plot, cx));
                        if let Some(target) = &target {
                            dispatch(
                                crate::preview::PreviewAction::ResizeImage {
                                    target: target.clone(),
                                    size: None,
                                },
                                panel.clone(),
                                window,
                                cx,
                            );
                        }
                    } else {
                        panel.update(cx, |panel, cx| {
                            panel.start_plot_resize(
                                &plot,
                                (f32::from(event.position.x), f32::from(event.position.y)),
                                column_width,
                                target.clone(),
                                axis,
                                cx,
                            )
                        });
                    }
                    cx.stop_propagation();
                })
            }),
        )
}

pub(super) fn render_diagram(
    document: &PreviewSnapshot,
    display_row: usize,
    language: Option<&str>,
    diagram: &DiagramProjection,
    context: ReadingRowContext,
    interaction: Option<&ReadingInteraction>,
) -> gpui::Div {
    let style = context.style;
    let palette = style.palette;
    let label = reading_code_label(
        language,
        crate::preview::code_action(document, display_row),
        interaction,
        display_row,
        false,
        style,
    );
    let body = match diagram {
        DiagramProjection::Ready {
            image, warnings, ..
        } => {
            let (width, height) = document
                .display_map
                .as_ref()
                .and_then(|map| map.image_size(display_row, context.available_width))
                .unwrap_or((context.available_width.min(640.0), 240.0));
            div()
                .w_full()
                .flex()
                .flex_col()
                .items_center()
                .gap_2()
                .p_3()
                .bg(rgb(palette.surface_elevated))
                .border_1()
                .border_color(rgb(palette.border))
                .rounded_b(px(style.spacing.radius))
                .child(img(image.clone()).w(px(width)).h(px(height)))
                .children(warnings.first().map(|warning| {
                    div()
                        .w_full()
                        .text_size(px(11.0))
                        .text_color(rgb(palette.meta))
                        .child_text(warning.to_string())
                }))
        }
        DiagramProjection::Error { diagnostics } => div()
            .w_full()
            .min_h(px(72.0))
            .p_3()
            .flex()
            .flex_col()
            .gap_1()
            .bg(rgb(palette.code_background))
            .border_1()
            .border_color(rgb(palette.keyword))
            .rounded_b(px(style.spacing.radius))
            .text_size(px(12.0))
            .line_height(px(18.0))
            .text_color(rgb(palette.keyword))
            .child(match DiagramLanguage::from_source_language(language) {
                Some(language) => format!("{} render failed", language.display_name()),
                None => "Diagram render failed".to_owned(),
            })
            .children(
                diagnostics
                    .iter()
                    .take(3)
                    .map(|diagnostic| div().child_text(diagnostic.to_string())),
            ),
    };
    div().w_full().child(label).child(body)
}

fn reading_chip(
    text: impl Into<gpui::SharedString>,
    color: u32,
    style: super::PreviewStyle,
    zoom: f32,
) -> gpui::Div {
    div()
        .flex_none()
        .px(px(4.0 * zoom))
        .rounded(px((style.spacing.radius * zoom).clamp(2.0, 18.0)))
        .bg(rgb(style.palette.surface))
        .font_family(style.typography.code_family)
        .text_size(px(10.0 * zoom))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(color))
        .child(role_text(text, FontRole::Reading))
}

pub(crate) fn render_list_item(
    document: &Arc<PreviewSnapshot>,
    display_row: usize,
    content: gpui::AnyElement,
    font_size: f32,
    line_height: f32,
    style: super::PreviewStyle,
    interaction: Option<&ReadingInteraction>,
) -> gpui::Div {
    let palette = style.palette;
    let marker = match &document
        .projection
        .rows
        .get(display_row)
        .expect("reading row index is in bounds")
        .kind
    {
        VisualRowKind::List(marker) => marker,
        _ => {
            return reading_fallback(content, font_size, line_height, style);
        }
    };
    let scale = font_size / style.typography.body_size.max(1.0);
    div()
        .w_full()
        .pl(px(f32::from(marker.indent).min(96.0) * scale))
        .flex()
        .items_start()
        .gap(px(8.0 * scale))
        .text_size(px(font_size))
        .line_height(px(line_height))
        .text_color(rgb(palette.foreground))
        .child(crate::document_preview::record_box(reading_list_marker(
            document,
            display_row,
            marker,
            style,
            scale,
            interaction,
        )))
        .child(div().flex_1().min_w_0().child(content))
}

fn reading_list_marker(
    document: &PreviewSnapshot,
    display_row: usize,
    marker: &ReadingListMarker,
    style: super::PreviewStyle,
    scale: f32,
    interaction: Option<&ReadingInteraction>,
) -> gpui::Stateful<gpui::Div> {
    let palette = style.palette;
    if let Some(state) = &marker.checkbox {
        let interaction = interaction.filter(|host| host.capabilities.edit_document);
        let action = document
            .projection
            .rows
            .get(display_row)
            .and_then(|row| crate::preview::checkbox_action(document, row));
        let action_state = action.as_ref().and_then(|action| {
            interaction.and_then(|interaction| {
                let identity = action.target().identity();
                interaction
                    .action_states
                    .iter()
                    .find_map(|(candidate, state)| (*candidate == identity).then_some(*state))
            })
        });
        let (label, foreground, background) = match action_state {
            Some(crate::preview::PreviewActionVisualState::Pending) => {
                ("…", palette.foreground_dim, palette.surface)
            }
            Some(crate::preview::PreviewActionVisualState::Failed) => {
                ("!", palette.accent_contrast, palette.keyword)
            }
            None => match state {
                CheckboxState::Empty => ("", palette.foreground_dim, palette.background),
                CheckboxState::Partial => ("−", palette.accent_contrast, palette.attribute),
                CheckboxState::Checked => ("✓", palette.accent_contrast, palette.accent),
            },
        };
        let interaction = interaction.cloned();
        let checkbox_size = (style.spacing.checkbox_size * scale).max(14.0);
        return div()
            .id(("reading-checkbox", display_row))
            .mt(px(3.0 * scale))
            .size(px(checkbox_size))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px((style.spacing.radius * scale).clamp(2.0, 12.0)))
            .border_1()
            .border_color(rgb(foreground))
            .bg(rgb(background))
            .font_family(style.typography.code_family)
            .text_size(px((11.0 * scale).max(5.0)))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(foreground))
            .child(crate::document_preview::RecordedText::new(label))
            .when_some(action.zip(interaction), |element, (action, interaction)| {
                element.cursor_pointer().on_click(move |_, window, cx| {
                    (interaction.dispatch)(action.clone(), interaction.panel.clone(), window, cx);
                })
            });
    }
    let ordered = marker.marker.ends_with('.') || marker.marker.ends_with(')');
    let prefix = marker
        .selection_prefix()
        .expect("non-checkbox list markers have a selectable prefix");
    let label = prefix.trim_end();
    let width = reading_marker_width(label, ordered) * scale;
    let marker_content = interaction.map_or_else(
        || role_text(prefix.clone(), FontRole::Reading).into_any_element(),
        |interaction| {
            let content_len = document
                .display_map
                .as_ref()
                .map_or(0, |display_map| display_map.runs(display_row).text.len());
            let row_text_len = prefix.len() + content_len;
            let selection = reading_segment_selection(
                reading_row_selection(interaction, display_row, row_text_len),
                0..prefix.len(),
            );
            super::SelectableReadingText::new(
                ("reading-list-prefix", display_row),
                role_text(prefix.clone(), FontRole::Reading),
                interaction.panel.clone(),
                display_row,
                selection,
            )
            .with_row_text_len(row_text_len)
            .restrict_drag_to_bounds()
            .into_any_element()
        },
    );
    div()
        .id(("reading-list-marker", display_row))
        .w(px(width))
        .flex_none()
        .whitespace_nowrap()
        .when(ordered, |element| element.pr_1().text_right())
        .when(!ordered, |element| element.text_center())
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(palette.accent_text))
        .child(marker_content)
}

fn reading_marker_width(label: &str, ordered: bool) -> f32 {
    if ordered {
        (label.chars().count() as f32 * 9.0 + 8.0).max(30.0)
    } else {
        18.0
    }
}

pub(crate) fn reading_code_label(
    language: Option<&str>,
    action: Option<crate::preview::PreviewAction>,
    interaction: Option<&ReadingInteraction>,
    display_row: usize,
    card_bottom: bool,
    style: super::PreviewStyle,
) -> gpui::Stateful<gpui::Div> {
    let palette = style.palette;
    let copy_feedback = action.as_ref().and_then(|action| {
        interaction.and_then(|interaction| {
            interaction
                .copy_feedback
                .filter(|(range, _)| *range == action.target().source_range)
                .map(|(_, state)| state)
        })
    });
    let (copy_label, copy_color) = match copy_feedback {
        Some(crate::preview::CopyFeedbackState::Succeeded) => ("Copied ✓", palette.accent),
        Some(crate::preview::CopyFeedbackState::Failed) => ("Copy failed", palette.keyword),
        None => ("Copy", palette.meta),
    };
    let interaction = interaction.cloned();
    div()
        .id(("reading-code-label", display_row))
        .w_full()
        .h(px(22.0))
        .px_3()
        .flex()
        .items_center()
        .when(
            style.variants.code_block == CodeBlockVariant::AccentBar,
            |element| {
                element
                    .border_l_2()
                    .border_color(rgb(palette.code_block_accent))
            },
        )
        .when(
            style.variants.code_block == CodeBlockVariant::Card,
            |element| {
                element
                    .border_1()
                    .border_color(rgb(palette.border))
                    .when(!card_bottom, |element| {
                        element.border_b_0().rounded_t(px(style.spacing.radius))
                    })
                    .when(card_bottom, |element| {
                        element.rounded(px(style.spacing.radius))
                    })
            },
        )
        .bg(rgb(
            if style.variants.code_block == CodeBlockVariant::Card {
                palette.surface_elevated
            } else {
                palette.code_boundary_background
            },
        ))
        .font_family(style.typography.code_family)
        .text_size(px(10.0))
        .text_color(rgb(palette.meta))
        .justify_between()
        .child(role_text(
            language.unwrap_or("code").to_owned(),
            FontRole::Code,
        ))
        .when_some(action.zip(interaction), |element, (action, interaction)| {
            element.child(
                div()
                    .id(("reading-copy-code", display_row))
                    .w(px(76.0))
                    .px_2()
                    .rounded_sm()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_color(rgb(copy_color))
                    .hover(|element| element.bg(rgb(palette.surface)))
                    .active(|element| element.bg(rgb(palette.code_block_accent)).opacity(0.62))
                    .when(copy_feedback.is_some(), |element| {
                        element.bg(rgb(palette.surface))
                    })
                    .child_text(copy_label)
                    .on_click(move |_, window, cx| {
                        (interaction.dispatch)(
                            action.clone(),
                            interaction.panel.clone(),
                            window,
                            cx,
                        );
                    }),
            )
        })
}

pub(crate) fn reading_inline(
    document: &PreviewSnapshot,
    display_row: usize,
    runs: &DisplayRuns,
    style: super::PreviewStyle,
    zoom: f32,
    interaction: Option<&ReadingInteraction>,
) -> gpui::AnyElement {
    let styled = styled_inline_runs(runs.text.clone(), runs.inline_spans.clone(), style);
    let Some(interaction) = interaction.cloned() else {
        return crate::preview::view::inline_text::ReadingText::inline(styled, runs, style, zoom)
            .into_any_element();
    };
    let text_offset = document
        .projection
        .rows
        .get(display_row)
        .and_then(|row| match &row.kind {
            VisualRowKind::List(marker) => marker.selection_prefix(),
            _ => None,
        })
        .map_or(0, |prefix| prefix.len());
    let row_text_len = text_offset + runs.text.len();
    let selection = reading_segment_selection(
        reading_row_selection(&interaction, display_row, row_text_len),
        text_offset..row_text_len,
    );
    super::SelectableReadingText::new(
        ("reading-inline", display_row),
        styled,
        interaction.panel.clone(),
        display_row,
        selection,
    )
    .with_text_offset(text_offset)
    .with_inline_fonts(runs, style, zoom, 0)
    .with_search_ranges(reading_search_ranges(
        &interaction.search_ranges,
        interaction.search_current,
        &runs.source_segments,
    ))
    .with_row_text_len(row_text_len)
    .with_row_bounds(interaction.row_bounds.clone())
    .with_links(runs.inline_spans.clone(), &interaction)
    .into_any_element()
}

pub(in crate::preview) fn reading_row_selection(
    interaction: &ReadingInteraction,
    row: usize,
    text_len: usize,
) -> Option<(std::ops::Range<usize>, bool)> {
    let (start, end) = interaction.text_selection?;
    if row < start.row || row > end.row {
        return None;
    }
    let range_start = if row == start.row { start.offset } else { 0 }.min(text_len);
    let range_end = if row == end.row { end.offset } else { text_len }.min(text_len);
    let include_newline = row < end.row;
    (range_start < range_end || include_newline)
        .then_some((range_start..range_end, include_newline))
}

pub(in crate::preview) fn reading_segment_selection(
    selection: Option<(std::ops::Range<usize>, bool)>,
    segment: std::ops::Range<usize>,
) -> Option<(std::ops::Range<usize>, bool)> {
    let (selection, include_newline) = selection?;
    let start = selection.start.max(segment.start);
    let end = selection.end.min(segment.end);
    let owns_newline = include_newline && selection.end == segment.end;
    (start < end || (owns_newline && start == end))
        .then(|| (start - segment.start..end - segment.start, owns_newline))
}

pub(super) fn selectable_blank_row(
    display_row: usize,
    height: f32,
    interaction: Option<&ReadingInteraction>,
) -> gpui::Div {
    let Some(interaction) = interaction else {
        return div().w_full().h(px(height));
    };
    let selection = reading_row_selection(interaction, display_row, 0);
    div().w_full().h(px(height)).child(
        super::SelectableReadingText::new(
            ("reading-blank", display_row),
            crate::document_preview::RecordedText::new(""),
            interaction.panel.clone(),
            display_row,
            selection,
        )
        .with_row_bounds(interaction.row_bounds.clone())
        .with_minimum_height(height),
    )
}

fn selectable_plain_text(
    text: gpui::SharedString,
    display_row: usize,
    interaction: Option<&ReadingInteraction>,
    role: FontRole,
) -> gpui::AnyElement {
    let Some(interaction) = interaction else {
        return role_text(text, role).into_any_element();
    };
    let selection = reading_row_selection(interaction, display_row, text.len());
    super::SelectableReadingText::new(
        ("reading-plain", display_row),
        role_text(text, role),
        interaction.panel.clone(),
        display_row,
        selection,
    )
    .with_row_bounds(interaction.row_bounds.clone())
    .into_any_element()
}

pub(crate) fn reading_fallback(
    content: impl IntoElement,
    font_size: f32,
    line_height: f32,
    style: super::PreviewStyle,
) -> gpui::Div {
    div()
        .text_size(px(font_size))
        .line_height(px(line_height))
        .text_color(rgb(style.palette.foreground))
        .child(content)
}

pub(in crate::preview) fn reading_search_ranges(
    matches: &[crate::document::ByteRange],
    current: Option<crate::document::ByteRange>,
    segments: &[(crate::document::ByteRange, std::ops::Range<usize>)],
) -> Vec<(std::ops::Range<usize>, bool)> {
    let mut result = Vec::new();
    for (source, display) in segments {
        let first = matches.partition_point(|r| r.end <= source.start);
        for range in matches[first..].iter().take_while(|r| r.start < source.end) {
            let start = range.start.0.max(source.start.0) - source.start.0;
            let end = range.end.0.min(source.end.0) - source.start.0;
            result.push((
                display.start + start as usize..display.start + end as usize,
                Some(*range) == current,
            ));
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::{FoldDirection, fold_shell_geometry, reading_marker_width};

    #[test]
    fn segment_selection_handles_disjoint_cells_and_trailing_newlines() {
        use super::reading_segment_selection;
        assert_eq!(reading_segment_selection(Some((1..3, false)), 5..8), None);
        assert_eq!(reading_segment_selection(Some((5..7, false)), 0..3), None);
        assert_eq!(
            reading_segment_selection(Some((1..6, false)), 5..8),
            Some((0..1, false))
        );
        assert_eq!(
            reading_segment_selection(Some((2..5, true)), 5..5),
            Some((0..0, true))
        );
    }

    #[test]
    fn shell_height_and_body_offset_share_one_eased_progress() {
        assert_eq!(
            fold_shell_geometry(FoldDirection::Collapse, 0.0, 96.0),
            (96.0, 0.0)
        );
        let halfway = crate::motion::FOLD_MOTION.ease(0.5);
        assert_eq!(
            fold_shell_geometry(FoldDirection::Collapse, 0.5, 96.0),
            (96.0 * (1.0 - halfway), -96.0 * halfway)
        );
        assert_eq!(
            fold_shell_geometry(FoldDirection::Expand, 0.0, 96.0),
            (0.0, -96.0)
        );
        assert_eq!(
            fold_shell_geometry(FoldDirection::Expand, 0.5, 96.0),
            (96.0 * halfway, -96.0 * (1.0 - halfway))
        );
        assert_eq!(
            fold_shell_geometry(FoldDirection::Expand, 1.0, 96.0),
            (96.0, 0.0)
        );
    }

    #[test]
    fn ordered_list_marker_has_room_for_punctuation_without_wrapping() {
        assert_eq!(reading_marker_width("•", false), 18.0);
        assert!(reading_marker_width("1.", true) >= 30.0);
        assert!(reading_marker_width("100.", true) > reading_marker_width("1.", true));
    }
}
