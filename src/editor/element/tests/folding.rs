use super::*;
use crate::document::{LineIndex, Selection};
use crate::motion::FOLD_MOTION;
use std::sync::Arc;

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

#[gpui::test]
fn folded_org_and_markdown_headings_are_adjacent_at_their_normal_line_height(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(crate::editor::init);
    for (filename, mark) in [("outline.md", "#"), ("outline.org", "*")] {
        let source = format!(
            "{mark} First\nNotes\n\n{mark} Second\n{mark}{mark} Details\nMore\n\n{mark} Last\nEnd"
        );
        let session =
            cx.new(|_| DocumentSession::from_utf8(filename.into(), source.into_bytes()).unwrap());
        let (editor, view) = cx.add_window_view(|_, cx| SemanticEditor::new(session, cx));
        view.simulate_resize(gpui::size(px(640.), px(600.)));
        view.run_until_parked();
        let geometry = |view: &gpui::VisualTestContext| {
            editor.read_with(view, |e, _| {
                e.hit_rows
                    .iter()
                    .map(|r| (r.line.0, r.origin_y, r.line_height))
                    .collect::<Vec<_>>()
            })
        };
        let expanded = geometry(view);
        for (key, expected) in [
            ("tab", vec![0, 3, 4, 5, 6, 7, 8]),
            ("tab", (0..9).collect()),
            ("shift-tab", vec![0, 3, 7]),
            ("shift-tab", vec![0, 3, 4, 7]),
            ("shift-tab", (0..9).collect()),
        ] {
            view.simulate_keystrokes(key);
            editor.update(view, |e, cx| {
                e.finish_fold_animation();
                cx.notify();
            });
            view.run_until_parked();
            let rows = geometry(view);
            assert_eq!(rows.iter().map(|r| r.0).collect::<Vec<_>>(), expected);
            if rows.len() == expanded.len() {
                assert_eq!(rows, expanded);
            } else {
                for row in &rows {
                    assert_eq!(row.2, expanded[row.0 as usize].2);
                }
                for pair in rows.windows(2) {
                    if pair[0].0 + 1 < pair[1].0 || key == "shift-tab" {
                        assert_eq!(pair[1].1, pair[0].1 + pair[0].2, "{filename}: {pair:?}");
                    }
                }
            }
        }
    }
}

#[gpui::test]
fn search_reveal_rejects_pending_folded_layout_and_cancel_restores_outline(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(crate::editor::init);
    for (name, mark) in [("notes.org", "*"), ("notes.md", "#")] {
        let path = std::path::PathBuf::from(name);
        let source = format!("Introduction\n{mark} First\nBody\n{mark} Second\nDetails");
        let session =
            cx.new(|_| DocumentSession::from_utf8(path.clone(), source.into_bytes()).unwrap());
        let (editor, view) = cx.add_window_view(|_, cx| SemanticEditor::new(session, cx));
        view.run_until_parked();
        view.simulate_keystrokes("shift-tab");
        editor.update(view, |editor, cx| {
            editor.finish_fold_animation();
            let snapshot = editor.snapshot(cx);
            assert_eq!(snapshot.line_of_byte(editor.selection.head()), 1);
            assert!(editor.has_fold_marker(1));
            assert!(editor.display_map.is_hidden(2));
            editor.minimap.cancel_layout_preparation();
            let request = prepare_minimap_layout_request(
                editor,
                &path,
                &snapshot,
                editor.display_map.wrap_width(),
                gpui::font(".SystemUIFont"),
                px(15.),
                cx.text_system().clone(),
            )
            .unwrap();
            let hit = snapshot.line_content_range(LineIndex(2)).unwrap();
            editor.search_preview(Arc::from([hit]), Some(hit), cx);
            assert!(!editor.display_map.is_hidden(2));
            assert!(!editor.has_fold_marker(1));
            assert!(editor.has_fold_marker(3));
            assert!(!editor.minimap.publish_prepared_layout(
                &request.key,
                request.epoch,
                Arc::new(request.layout)
            ));
            editor.search_finish(true, cx);
            assert!(editor.display_map.is_hidden(2));
            assert!(editor.has_fold_marker(1));
        });
    }
}

#[gpui::test]
fn folding_slides_wrapped_rows_and_gutter_as_one_block(cx: &mut gpui::TestAppContext) {
    cx.update(crate::editor::init);
    for (name, mark) in [("sections.org", "*"), ("sections.md", "#")] {
        let paragraph = "A paragraph with enough words to wrap. ".repeat(4);
        let source =
            format!("{mark} First\n{paragraph}\nSecond line\nThird line\n{mark} Next\nTail");
        let session =
            cx.new(|_| DocumentSession::from_utf8(name.into(), source.into_bytes()).unwrap());
        let (editor, view) = cx.add_window_view(|_, cx| SemanticEditor::new(session, cx));
        view.simulate_resize(gpui::size(px(460.), px(600.)));
        view.run_until_parked();
        for _ in 0..2 {
            view.simulate_keystrokes("tab");
            // Sample a partially exposed wrapped paragraph in both directions.
            view.update(|window, cx| {
                editor.update(cx, |editor, _| {
                    let animation = editor.fold_animation.as_mut().unwrap();
                    animation.progress = match animation.direction {
                        crate::motion::FoldDirection::Collapse => 0.1,
                        crate::motion::FoldDirection::Expand => 0.4,
                    };
                });
                window.refresh();
                window.draw(cx).clear(cx);
                let editor = editor.read(cx);
                let row = |n| {
                    editor
                        .hit_rows
                        .iter()
                        .find(|row| row.line == LineIndex(n))
                        .unwrap()
                };
                let shell_top = row(0).visible_bottom;
                let shell_bottom = row(4).visible_top;
                // Source row heights are stored to 1/64 px in the layout map.
                let aligned = |a: gpui::Pixels, b: gpui::Pixels| {
                    assert!((f32::from(a - b)).abs() < 0.02, "{name}: {a:?} vs {b:?}");
                };
                assert!(row(1).origin_y < shell_top);
                aligned(row(1).visible_top, shell_top);
                assert!(row(1).layout.wrap_boundaries().len() >= 2);
                aligned(row(1).visible_bottom, row(2).visible_top);
                aligned(row(2).visible_bottom, row(3).visible_top);
                aligned(row(3).visible_bottom, shell_bottom);
                let natural_distance =
                    editor.display_map.line_start_y(3) - editor.display_map.line_start_y(1);
                assert!(
                    (f32::from(row(3).origin_y - row(1).origin_y) - natural_distance).abs() < 0.01
                );
                aligned(
                    row(2).visible_bottom - row(2).visible_top,
                    row(2).line_height,
                );
                assert_eq!(
                    editor.animated_line_at_y(
                        f32::from(shell_top - editor.viewport.unwrap().top())
                            + editor.scroll_y
                            + 0.5
                    ),
                    1
                );
            });
            editor.update(view, |editor, cx| {
                editor.finish_fold_animation();
                cx.notify();
            });
            view.run_until_parked();
        }
    }
}
