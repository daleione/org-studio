use std::{ops::Range, sync::Arc};

use crate::document_preview::RecordedText as StyledText;
use gpui::{FontWeight, HighlightStyle, SharedString, div, prelude::*, px, rgb};

use crate::preview::{
    CodeHighlightSpan, CodeRowRole, PreviewStyle,
    display_map::RowLayout,
    style::CodeBlockVariant,
    view::{
        ReadingInteraction, SelectableReadingText, document::reading_row_selection,
        styled_text::styled_code_runs,
    },
};

pub(super) fn render_code_row(
    text: SharedString,
    code_spans: Arc<[CodeHighlightSpan]>,
    layout: RowLayout,
    role: CodeRowRole,
    card_bottom: bool,
    style: PreviewStyle,
    selection_host: Option<(usize, &ReadingInteraction)>,
) -> gpui::Div {
    let palette = style.palette;
    let content = if role.is_boundary() {
        styled_code_boundary(text.clone(), role, style)
    } else {
        styled_code_runs(text.clone(), code_spans, style)
    };
    let content = code_text(text, content, role, selection_host);
    let background = if role.is_boundary() {
        rgb(palette.code_background).blend(rgb(palette.code_boundary_background).alpha(0.62))
    } else {
        rgb(palette.code_background)
    };

    div()
        .min_h(px(layout.min_height))
        .pl(px(layout.padding_left))
        .pr(px(layout.padding_right))
        .pt(px(layout.padding_top))
        .pb(px(layout.padding_bottom))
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
                    .border_l_1()
                    .border_r_1()
                    .border_color(rgb(palette.border))
            },
        )
        .when(
            style.variants.code_block == CodeBlockVariant::Card && card_bottom,
            |element| element.border_b_1().rounded_b(px(style.spacing.radius)),
        )
        .bg(background)
        .text_color(rgb(if role.is_boundary() {
            palette.code_boundary
        } else {
            palette.code_foreground
        }))
        .font_family(style.typography.code_family)
        .text_size(px(layout.font_size))
        .line_height(px(layout.line_height))
        .child(content)
}

fn styled_code_boundary(text: SharedString, role: CodeRowRole, style: PreviewStyle) -> StyledText {
    let palette = style.palette;
    let mut highlights = Vec::new();
    if role == CodeRowRole::Open
        && let Some((language, arguments)) = fence_metadata_ranges(&text)
    {
        highlights.push((
            language,
            HighlightStyle {
                color: Some(rgb(palette.date).into()),
                font_weight: Some(FontWeight::SEMIBOLD),
                ..Default::default()
            },
        ));
        if let Some(arguments) = arguments {
            highlights.push((
                arguments,
                HighlightStyle {
                    color: Some(rgb(palette.meta).into()),
                    ..Default::default()
                },
            ));
        }
    }
    crate::typography::styled_text(text, crate::typography::FontRole::Code, highlights)
}

fn fence_metadata_ranges(source: &str) -> Option<(Range<usize>, Option<Range<usize>>)> {
    let trimmed = source.trim_start();
    let leading = source.len() - trimmed.len();
    let marker_end = if let Some(marker @ (b'`' | b'~')) = trimmed.as_bytes().first().copied() {
        trimmed.bytes().take_while(|byte| *byte == marker).count()
    } else if trimmed
        .get(.."#+begin_src".len())
        .is_some_and(|marker| marker.eq_ignore_ascii_case("#+begin_src"))
    {
        "#+begin_src".len()
    } else {
        return None;
    };
    let metadata = &trimmed[marker_end..];
    let language_offset = metadata.len() - metadata.trim_start().len();
    let language_start = marker_end + language_offset;
    let language_len = metadata[language_offset..]
        .find(char::is_whitespace)
        .unwrap_or(metadata.len() - language_offset);
    if language_len == 0 {
        return None;
    }
    let language = leading + language_start..leading + language_start + language_len;
    let after_language = language_start + language_len;
    let arguments_start = after_language + trimmed[after_language..].len()
        - trimmed[after_language..].trim_start().len();
    let arguments = (arguments_start < trimmed.len())
        .then_some(leading + arguments_start..leading + trimmed.len());
    Some((language, arguments))
}

fn code_text(
    text: SharedString,
    content: StyledText,
    role: CodeRowRole,
    selection_host: Option<(usize, &ReadingInteraction)>,
) -> gpui::AnyElement {
    if let Some((display_row, interaction)) = selection_host {
        let selection = reading_row_selection(interaction, display_row, text.len());
        SelectableReadingText::new(
            ("reading-code", display_row),
            content,
            interaction.panel.clone(),
            display_row,
            selection,
        )
        .with_search_ranges(if role.is_boundary() {
            Vec::new()
        } else {
            interaction
                .document
                .display_map
                .as_ref()
                .map(|map| {
                    let runs = map.runs(display_row);
                    if runs.text == text {
                        super::document::reading_search_ranges(
                            &interaction.search_ranges,
                            interaction.search_current,
                            &runs.source_segments,
                        )
                    } else {
                        Vec::new()
                    }
                })
                .unwrap_or_default()
        })
        .with_row_bounds(interaction.row_bounds.clone())
        .into_any_element()
    } else {
        content.into_any_element()
    }
}

pub(super) fn editor_code_row(
    doc: &super::PreviewSnapshot,
    index: usize,
    lines: crate::preview::document::SourceCodeLines,
    layout: RowLayout,
    context: super::ReadingRowContext,
    scroll_handles: &std::collections::HashMap<crate::preview::BlockId, gpui::ScrollHandle>,
    interaction: Option<&ReadingInteraction>,
) -> gpui::Div {
    use crate::components::source_block as chrome;
    use crate::typography::{FontRole, role_text};
    let style = context.style;
    let visual = doc.projection.rows.get(index).expect("projected code row");
    let block = visual.code_block.as_ref().expect("projected code block");
    let source = doc
        .projection
        .source_row(index)
        .expect("code source")
        .content
        .range;
    let accent = style.palette.meta;
    let boundary = |range| {
        let source = doc.text.copy_range(range);
        div()
            .w_full()
            .min_h(px(layout.line_height))
            .text_color(rgb(accent))
            .child(role_text(
                source.trim_end_matches(['\n', '\r']).to_owned(),
                FontRole::Code,
            ))
    };
    let copy = || {
        let action_index = if doc.format == super::DocumentFormat::Markdown && lines.open.is_none()
        {
            index.saturating_sub(1)
        } else {
            index
        };
        let action = crate::preview::code_action(doc, action_index)?;
        let host = interaction?.clone();
        let feedback = host
            .copy_feedback
            .filter(|(r, _)| *r == action.target().source_range);
        let button = div()
            .id(("reading-copy-code", index))
            .w(px(32.))
            .h_full()
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .when_some(feedback, |e, (_, state)| {
                e.child(match state {
                    crate::preview::CopyFeedbackState::Succeeded => "✓",
                    crate::preview::CopyFeedbackState::Failed => "!",
                })
            })
            .when(feedback.is_none(), |e| {
                e.child(
                    gpui::canvas(
                        |_, _, _| (),
                        move |bounds, _, window, _| {
                            chrome::paint_copy_symbol(
                                window,
                                bounds.center(),
                                style.palette.foreground_dim,
                            )
                        },
                    )
                    .size_full(),
                )
            })
            .on_click(move |_, window, cx| {
                (host.dispatch)(action.clone(), host.panel.clone(), window, cx)
            });
        Some(button)
    };
    div()
        .w_full()
        .font_family(style.typography.code_family)
        .text_size(px(layout.font_size))
        .line_height(px(layout.line_height))
        .when_some(lines.open, |e, range| {
            let empty = visual
                .code_body_at(source.start)
                .is_some_and(|r| r.is_empty());
            e.child(div().relative().child(boundary(range)).when(empty, |e| {
                e.when_some(copy(), |e, b| {
                    e.child(div().absolute().right_0().top_0().h_full().child(b))
                })
            }))
        })
        .when_some(lines.body, |e, body_line| {
            let first = body_line.number == 1;
            let last = body_line.is_last;
            let runs = doc
                .display_map
                .as_ref()
                .expect("code display map")
                .runs(index);
            let mut highlights: Vec<_> = runs
                .code_spans
                .iter()
                .map(|span| {
                    (
                        span.start..span.end,
                        super::styled_text::code_highlight_style(span.kind, style),
                    )
                })
                .collect();
            let colors = &crate::theme::current_theme().bracket_palette;
            let mut brackets = visual.bracket_colors(doc.text.as_ref(), source).peekable();
            if brackets.peek().is_some() {
                highlights.extend(brackets.map(|(range, depth)| {
                    (
                        range,
                        HighlightStyle {
                            color: Some(rgb(colors[depth % colors.len()]).into()),
                            ..Default::default()
                        },
                    )
                }));
                highlights.sort_unstable_by_key(|(span, _)| span.start);
            }
            let content =
                crate::typography::styled_text(runs.text.clone(), FontRole::Code, highlights);
            let text = code_text(
                runs.text.clone(),
                content,
                CodeRowRole::Body,
                interaction.map(|h| (index, h)),
            );
            let inset = chrome::SOURCE_GUTTER_INSET + chrome::SOURCE_GUTTER_WIDTH;
            let button_width = if first { 32. } else { 0. };
            let columns = visual
                .code_width_columns(doc.text.as_ref(), source.start)
                .unwrap_or_default();
            let width = columns as f32 * layout.font_size * 0.61 + chrome::SOURCE_TEXT_PADDING;
            let overflow = width > context.available_width - inset - 32.;
            let text = div()
                .flex_none()
                .pl(px(chrome::SOURCE_TEXT_PADDING))
                .child(text)
                .when(overflow, |e| e.w(px(width + 32. - button_width)));
            e.child(
                div()
                    .relative()
                    .h(px(layout.line_height))
                    .w_full()
                    .flex()
                    .items_center()
                    .child(
                        gpui::canvas(
                            |_, _, _| (),
                            move |bounds, _, window, _| {
                                window.paint_quad(chrome::block_frame(
                                    bounds, accent, first, last, false,
                                ));
                                if let Some(gutter) =
                                    chrome::gutter_frame(bounds, accent, first, last)
                                {
                                    window.paint_quad(gutter);
                                }
                            },
                        )
                        .absolute()
                        .size_full(),
                    )
                    .child(
                        div()
                            .flex_none()
                            .w(px(inset))
                            .text_center()
                            .text_color(chrome::number_ink(accent))
                            .text_size(px(layout.font_size * chrome::SOURCE_LINE_NUMBER_FONT_SCALE))
                            .child(body_line.number.to_string()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_color(rgb(style.palette.code_foreground))
                            .child(super::scroll_block_row(
                                text,
                                index,
                                overflow,
                                scroll_handles.get(&block.owner),
                            )),
                    )
                    .when(first, |e| e.when_some(copy(), |e, b| e.child(b))),
            )
        })
        .when_some(lines.close, |e, range| e.child(boundary(range)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locates_markdown_and_org_language_metadata() {
        assert_eq!(fence_metadata_ranges("```rust"), Some((3..7, None)));
        assert_eq!(
            fence_metadata_ranges("#+begin_src rust :results silent"),
            Some((12..16, Some(17..32)))
        );
        assert_eq!(fence_metadata_ranges("```"), None);
    }
}
