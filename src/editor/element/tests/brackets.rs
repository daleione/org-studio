use super::*;
use crate::document::{ByteOffset, Selection};
use crate::editor::element::{PrepaintState, prepaint::build_frame};
use crate::theme::current_theme;
use gpui::{Entity, Hsla, TestAppContext, VisualTestContext};

fn frame_at(
    editor: &Entity<SemanticEditor>,
    view: &mut VisualTestContext,
    offset: usize,
) -> PrepaintState {
    editor.update(view, |editor, cx| {
        editor.set_selection(Selection::caret(ByteOffset(offset as u64)), cx)
    });
    view.run_until_parked();
    let bounds = editor.read_with(view, |e, _| e.viewport.unwrap());
    let frame = std::rc::Rc::new(std::cell::Cell::new(None));
    let capture = frame.clone();
    let editor = editor.clone();
    view.draw(bounds.origin, bounds.size, |_, _| {
        gpui::canvas(
            move |_, window, cx| build_frame(&editor, bounds, window, cx),
            move |_, state, _, _| capture.set(Some(state)),
        )
    });
    frame.take().unwrap()
}

fn color_at(frame: &PrepaintState, byte: usize) -> Hsla {
    let byte = ByteOffset(byte as u64);
    let row = frame
        .rows
        .iter()
        .find(|row| row.hit.range.start <= byte && byte < row.hit.range.end)
        .unwrap();
    let index = row
        .hit
        .display
        .source_to_display((byte.0 - row.hit.range.start.0) as usize);
    let mut end = 0;
    row.preview_runs
        .iter()
        .find(|run| {
            end += run.len;
            index < end
        })
        .unwrap()
        .color
}

fn outlined_bytes(frame: &PrepaintState, candidates: &[usize]) -> Vec<usize> {
    let accent: Hsla = gpui::rgb(current_theme().accent).into();
    let outlines: Vec<_> = frame
        .hover_quads
        .iter()
        .filter(|q| q.border_color == accent)
        .collect();
    let bytes: Vec<_> = candidates
        .iter()
        .copied()
        .filter(|&pos| {
            let byte = ByteOffset(pos as u64);
            frame.rows.iter().any(|row| {
                let hit = &row.hit;
                if byte < hit.range.start || byte >= hit.range.end {
                    return false;
                }
                let local = (byte.0 - hit.range.start.0) as usize;
                let (start, end) = hit
                    .positions_for_display_range(hit.display.display_range(local..local + 1))
                    .unwrap();
                let center = gpui::point(
                    hit.text_origin_x + (start.x + end.x) / 2.,
                    hit.origin_y + start.y + hit.line_height / 2.,
                );
                outlines.iter().any(|q| q.bounds.contains(&center))
            })
        })
        .collect();
    assert_eq!(outlines.len(), bytes.len());
    bytes
}

#[gpui::test]
fn rainbow_brackets_and_caret_outlines_share_structural_pairs_in_each_host(
    cx: &mut TestAppContext,
) {
    cx.update(crate::editor::init);
    for (path, prefix, suffix) in [
        ("sample.json", "", ""),
        (
            "sample.org",
            "A [note]\n#+begin_src json\n",
            "\n#+end_src\n#+begin_src json\n[\n#+end_src",
        ),
        ("sample.md", "A [note]\n```json\n", "\n```\n```json\n[\n```"),
    ] {
        let body =
            "{\n\t\"name\": \"中[!]\",\n\t\"levels\": [[[[[[[[0]]]]]]]],\n\t\"items\": [{}]}";
        let source = format!("{prefix}{body}{suffix}");
        let session = cx
            .new(|_| DocumentSession::from_utf8(path.into(), source.as_bytes().to_vec()).unwrap());
        let (editor, view) = cx.add_window_view(|_, cx| SemanticEditor::new(session, cx));
        view.update(|w, cx| editor.read(cx).focus_handle.clone().focus(w, cx));
        let outer = prefix.len();
        let items = source.find("[{}]").unwrap();
        let end = items + 4;
        let candidates = [outer, items, items + 1, items + 2, items + 3, end];
        let frame = frame_at(&editor, view, items + 3);
        assert_eq!(
            outlined_bytes(&frame, &candidates),
            [items, items + 3],
            "{path}"
        );
        let palette = current_theme()
            .bracket_palette
            .map(|rgb| Hsla::from(gpui::rgb(rgb)));
        for (&byte, depth) in candidates.iter().zip([0, 1, 2, 2, 1, 0]) {
            assert_eq!(color_at(&frame, byte), palette[depth], "{path} at {byte}");
        }
        let value = source.find('0').unwrap();
        for depth in 1..=8 {
            let offset = 9 - depth;
            let expected = palette[depth % palette.len()];
            assert_eq!(color_at(&frame, value - offset), expected);
            assert_eq!(color_at(&frame, value + offset), expected);
        }
        if prefix.is_empty() {
            view.update(|_, cx| cx.set_reduce_motion(true));
            let center = frame.rows[0].hit.fold_disclosure.unwrap().center();
            view.simulate_click(center, Modifiers::default());
            let folded = frame_at(&editor, view, outer);
            assert!(folded.rows[0].folded);
            assert_eq!(outlined_bytes(&folded, &candidates), [outer, end]);
            view.simulate_click(center, Modifiers::default());
        }
        let literal = source.find("[!]").unwrap();
        assert!(outlined_bytes(&frame_at(&editor, view, literal), &candidates).is_empty());
        assert_eq!(color_at(&frame, literal), color_at(&frame, literal + 1));
        editor.update(view, |e, cx| e.set_rainbow_brackets(false, cx));
        let frame = frame_at(&editor, view, end + 1);
        assert_eq!(outlined_bytes(&frame, &candidates), [outer, end]);
        assert_ne!(color_at(&frame, items), palette[1]);
        if !prefix.is_empty() {
            for pos in [source.find("[note]").unwrap(), source.rfind('[').unwrap()] {
                assert!(outlined_bytes(&frame_at(&editor, view, pos), &candidates).is_empty());
            }
        }
    }
}

#[gpui::test]
fn matching_bracket_outline_follows_soft_wrapped_glyphs(cx: &mut TestAppContext) {
    cx.update(crate::editor::init);
    let source = format!("[{}0]", "1, ".repeat(32));
    let session = cx.new(|_| {
        DocumentSession::from_utf8("series.json".into(), source.as_bytes().to_vec()).unwrap()
    });
    let (editor, view) = cx.add_window_view(|_, cx| SemanticEditor::new(session, cx));
    view.simulate_resize(gpui::size(px(320.), px(400.)));
    editor.update(view, |e, cx| e.set_soft_wrap(true, cx));
    view.update(|w, cx| editor.read(cx).focus_handle.clone().focus(w, cx));
    let frame = frame_at(&editor, view, source.len() - 1);
    assert!(frame.rows[0].visual_rows > 1);
    let pair = [0, source.len() - 1];
    assert_eq!(outlined_bytes(&frame, &pair), pair);
}
