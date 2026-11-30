use super::*;
use crate::document::{LineIndex, Selection};
use crate::motion::FOLD_MOTION;

#[gpui::test]
fn markdown_tab_keeps_the_heading_in_place_at_the_document_end(cx: &mut gpui::TestAppContext) {
    check_fold_at_end(cx, "outline.md", "#");
}

#[gpui::test]
fn org_tab_keeps_the_heading_in_place_at_the_document_end(cx: &mut gpui::TestAppContext) {
    check_fold_at_end(cx, "outline.org", "*");
}

fn check_fold_at_end(cx: &mut gpui::TestAppContext, filename: &str, marker: &str) {
    cx.update(crate::editor::init);
    let source = format!(
        "{}{marker} Notes\nOverview\n{marker}{marker} Details\n{}",
        "Introduction\n".repeat(30),
        "Detail\n".repeat(24),
    );
    let session =
        cx.new(|_| DocumentSession::from_utf8(filename.into(), source.into_bytes()).unwrap());
    let (editor, view) = cx.add_window_view(|_, cx| SemanticEditor::new(session, cx));
    view.simulate_resize(gpui::size(px(640.), px(400.)));
    view.run_until_parked();
    let heading = LineIndex(30);
    editor.update(view, |editor, cx| {
        let snapshot = editor.snapshot(cx);
        editor.set_selection(
            Selection::caret(snapshot.line_content_range(heading).unwrap().start),
            cx,
        );
        editor.scroll_to_source_offset(
            snapshot.line_content_range(LineIndex(25)).unwrap().start,
            cx,
        );
    });
    view.run_until_parked();
    let heading_y = |editor: &SemanticEditor| {
        editor
            .hit_rows
            .iter()
            .find(|row| row.line == heading)
            .expect("heading is on screen")
            .origin_y
    };
    let before = editor.read_with(view, |editor, _| heading_y(editor));
    assert!(before > px(0.) && before < px(300.));
    let check_frame = |view: &mut gpui::VisualTestContext| {
        view.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
            let actual = heading_y(editor.read(cx));
            assert!(
                (actual - before).abs() <= px(1.),
                "{filename}: heading moved from {before:?} to {actual:?}"
            );
        });
    };

    // Three quick Tabs interrupt two transitions and return to the expanded subtree.
    for (keys, overview_hidden, details_hidden) in [
        ("tab", true, true),
        ("tab", false, true),
        ("tab", false, false),
        ("tab tab tab", false, false),
    ] {
        view.simulate_keystrokes(keys);
        check_frame(view);
        view.update(|window, cx| window.simulate_next_frame(cx));
        for frame in 1..=2 {
            view.executor().advance_clock(FOLD_MOTION.duration() / 2);
            view.update(|window, cx| window.simulate_next_frame(cx));
            check_frame(view);
            if frame == 1 {
                editor.read_with(view, |editor, _| {
                    let progress = editor.fold_animation.as_ref().unwrap().progress;
                    assert!(progress > 0.0 && progress < 1.0);
                });
            }
        }
        view.update(|window, cx| window.simulate_next_frame(cx));
        view.run_until_parked();
        check_frame(view);
        editor.read_with(view, |editor, cx| {
            assert!(editor.fold_animation.is_none());
            assert_eq!(
                editor
                    .snapshot(cx)
                    .line_index_at(editor.selection.head())
                    .unwrap(),
                heading
            );
            assert_eq!(editor.display_map.is_hidden(31), overview_hidden);
            assert_eq!(editor.display_map.is_hidden(33), details_hidden);
            if !details_hidden {
                let layout = &editor.display_map;
                assert_eq!(
                    layout.total_height(),
                    layout.line_start_y(layout.line_count()) + layout.bottom_overlay_clearance,
                    "expanding the subtree releases the space reserved below the folded text"
                );
            }
        });
    }
}
