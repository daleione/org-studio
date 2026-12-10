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
    capture_frame(editor, view)
}

fn capture_frame(editor: &Entity<SemanticEditor>, view: &mut VisualTestContext) -> PrepaintState {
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

fn marked_bytes(frame: &PrepaintState, candidates: &[usize]) -> Vec<usize> {
    let marks: Vec<_> = frame
        .bracket_quads
        .iter()
        .filter(|q| q.bounds.size.height == px(1.5))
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
                    hit.origin_y + start.y + hit.line_height * 0.87 + px(0.75),
                );
                marks.iter().any(|q| q.bounds.contains(&center))
            })
        })
        .collect();
    assert_eq!(marks.len(), bytes.len());
    bytes
}

#[gpui::test]
fn rainbow_brackets_and_caret_marks_share_structural_pairs_in_each_host(cx: &mut TestAppContext) {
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
            marked_bytes(&frame, &candidates),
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
            assert_eq!(marked_bytes(&folded, &candidates), [outer, end]);
            view.simulate_click(center, Modifiers::default());
        }
        let literal = source.find("[!]").unwrap();
        assert!(marked_bytes(&frame_at(&editor, view, literal), &candidates).is_empty());
        assert_eq!(color_at(&frame, literal), color_at(&frame, literal + 1));
        editor.update(view, |e, cx| e.set_rainbow_brackets(false, cx));
        let frame = frame_at(&editor, view, end + 1);
        assert_eq!(marked_bytes(&frame, &candidates), [outer, end]);
        assert_ne!(color_at(&frame, items), palette[1]);
        if !prefix.is_empty() {
            for pos in [source.find("[note]").unwrap(), source.rfind('[').unwrap()] {
                assert!(marked_bytes(&frame_at(&editor, view, pos), &candidates).is_empty());
            }
        }
    }
}

#[gpui::test]
fn matching_bracket_mark_follows_soft_wrapped_glyphs(cx: &mut TestAppContext) {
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
    assert_eq!(marked_bytes(&frame, &pair), pair);
}

#[gpui::test]
fn bracket_guide_uses_opening_indent_and_skips_ink(cx: &mut TestAppContext) {
    cx.update(crate::editor::init);
    let source = "{\n  \"samples\": [\n    1,\n2,\n    3\n      ]\n}";
    let session =
        cx.new(|_| DocumentSession::from_utf8("sample.json".into(), source.into()).unwrap());
    let (editor, view) = cx.add_window_view(|_, cx| SemanticEditor::new(session, cx));
    view.update(|w, cx| {
        cx.set_reduce_motion(true);
        editor.read(cx).focus_handle.clone().focus(w, cx)
    });
    let pair = [source.find('[').unwrap(), source.find(']').unwrap()];
    for caret in pair {
        let frame = frame_at(&editor, view, caret);
        let guides: Vec<_> = frame
            .bracket_quads
            .iter()
            .filter(|q| q.bounds.size.width == px(1.))
            .collect();
        assert_eq!(guides.len(), 2);
        let open = &frame.rows[1].hit;
        let (start, end) = open.positions_for_display_range(2..3).unwrap();
        let x = open.text_origin_x + (start.x + end.x) / 2.;
        for (guide, row) in guides.iter().zip([2, 4]) {
            assert_eq!(guide.bounds.center().x, x);
            assert_eq!(guide.bounds.top(), frame.rows[row].hit.origin_y);
        }
        assert_eq!(marked_bytes(&frame, &pair), pair);
    }
}

#[gpui::test]
fn matching_brackets_use_the_embedded_tree_prepared_in_the_same_frame(cx: &mut TestAppContext) {
    cx.update(crate::editor::init);
    for (path, source) in [
        ("data.md", "```json\n[0]\n```"),
        ("data.org", "#+begin_src json\n[0]\n#+end_src"),
    ] {
        let session = cx.new(|_| DocumentSession::from_utf8(path.into(), source.into()).unwrap());
        let (editor, view) = cx.add_window_view(|_, cx| SemanticEditor::new(session, cx));
        view.update(|window, cx| editor.read(cx).focus_handle.clone().focus(window, cx));
        let open = source.find('[').unwrap();
        frame_at(&editor, view, open);
        // Recreate the cold embedded-tree state without queuing an intervening draw.
        editor.update(view, |e, _| e.folds = Default::default());
        let pair = [open, open + 2];
        assert_eq!(
            marked_bytes(&capture_frame(&editor, view), &pair),
            pair,
            "{path}"
        );
    }
}

#[gpui::test]
fn scrolling_between_matched_brackets_preserves_the_guide(cx: &mut TestAppContext) {
    cx.update(crate::editor::init);
    let source = format!(
        "{{\n  \"values\": [\n{}    1\n  ]\n}}",
        "    0,\n".repeat(120)
    );
    let open = source.find('[').unwrap();
    let session =
        cx.new(|_| DocumentSession::from_utf8("values.json".into(), source.into()).unwrap());
    let (editor, view) = cx.add_window_view(|_, cx| SemanticEditor::new(session, cx));
    view.simulate_resize(gpui::size(px(400.), px(240.)));
    view.update(|window, cx| {
        cx.set_reduce_motion(true);
        editor.read(cx).focus_handle.clone().focus(window, cx)
    });
    let first = frame_at(&editor, view, open);
    let guide = first
        .bracket_quads
        .iter()
        .find(|q| q.bounds.size.width == px(1.))
        .unwrap();
    editor.update(view, |e, _| e.scroll_y = e.display_map.line_start_y(50));
    let middle = capture_frame(&editor, view);
    assert!(middle.rows.iter().all(|r| (2..122).contains(&r.hit.line.0)));
    assert!(!middle.bracket_quads.is_empty());
    for segment in middle.bracket_quads {
        assert_eq!(segment.bounds.left(), guide.bounds.left());
        assert_eq!(segment.background, guide.background);
    }
}

#[gpui::test]
fn a_fold_clip_hides_the_underline_below_the_visible_glyph(cx: &mut TestAppContext) {
    cx.update(crate::editor::init);
    let session =
        cx.new(|_| DocumentSession::from_utf8("sample.json".into(), b"[1]".to_vec()).unwrap());
    let (editor, view) = cx.add_window_view(|_, cx| SemanticEditor::new(session, cx));
    let frame = frame_at(&editor, view, 0);
    let mut hit = frame.rows[0].hit.clone();
    let token = crate::document::ByteRange::new(0, 1);
    let glyph = |hit: &crate::editor::HitRow| {
        crate::editor::element::brackets::glyph_cell(hit, token).unwrap()
    };
    let color = color_at(&frame, 0);
    let full = glyph(&hit).marks(color, 0.).next().unwrap().bounds;
    hit.visible_bottom = hit.origin_y + hit.line_height / 2.;
    assert_eq!(glyph(&hit).marks(color, 0.).count(), 0);
    hit.visible_bottom = full.center().y;
    let partial = glyph(&hit).marks(color, 0.).next().unwrap().bounds;
    assert_eq!(partial.top(), full.top());
    assert_eq!(partial.bottom(), hit.visible_bottom);
}

#[gpui::test]
fn bracket_guide_advances_with_the_window_clock(cx: &mut TestAppContext) {
    cx.update(crate::editor::init);
    let session = cx
        .new(|_| DocumentSession::from_utf8("sample.json".into(), b"[\n  1\n]".to_vec()).unwrap());
    let (editor, view) = cx.add_window_view(|_, cx| SemanticEditor::new(session, cx));
    view.update(|w, cx| editor.read(cx).focus_handle.clone().focus(w, cx));
    let paints = |frame: PrepaintState| frame.bracket_quads;
    let start = paints(frame_at(&editor, view, 0));
    let signature = |quads: &[gpui::PaintQuad]| {
        quads
            .iter()
            .map(|q| (q.bounds, q.background))
            .collect::<Vec<_>>()
    };
    view.executor()
        .advance_clock(std::time::Duration::from_millis(230));
    let middle = paints(capture_frame(&editor, view));
    assert_ne!(signature(&start), signature(&middle));
    view.executor()
        .advance_clock(std::time::Duration::from_millis(300));
    let end = paints(capture_frame(&editor, view));
    assert_ne!(signature(&middle), signature(&end));
    view.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    assert_eq!(
        signature(&end),
        signature(&paints(capture_frame(&editor, view)))
    );
}
