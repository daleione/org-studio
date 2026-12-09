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

#[gpui::test]
fn json_gutter_and_tab_share_nested_folds_and_search_reveal(cx: &mut gpui::TestAppContext) {
    cx.update(crate::editor::init);
    let text = "[\n  {\n    \"enabled\": true\n  }, {\n    \"enabled\": false\n  }\n]";
    let session =
        cx.new(|_| DocumentSession::from_utf8("entries.json".into(), text.into()).unwrap());
    let (editor, view) = cx.add_window_view(|_, cx| SemanticEditor::new(session, cx));
    view.run_until_parked();
    let click = |line: u64, view: &mut gpui::VisualTestContext| {
        let center = editor.read_with(view, |e, _| {
            e.hit_rows
                .iter()
                .find(|r| r.line.0 == line)
                .and_then(|r| r.fold_disclosure)
                .expect("visible toggle")
                .center()
        });
        view.simulate_mouse_down(center, gpui::MouseButton::Left, Modifiers::default());
        view.simulate_mouse_up(center, gpui::MouseButton::Left, Modifiers::default());
    };
    let settle = |view: &mut gpui::VisualTestContext| {
        editor.update(view, |e, cx| {
            e.finish_fold_animation();
            cx.notify()
        });
        view.run_until_parked();
    };
    click(1, view);
    settle(view);
    editor.read_with(view, |e, _| {
        assert!(e.display_map.is_hidden(2));
        assert!(
            e.hit_rows
                .iter()
                .any(|r| r.line.0 == 3 && r.fold_disclosure.is_some())
        );
    });
    // The caret is still on the root line, so Tab folds the parent.
    view.simulate_keystrokes("tab");
    settle(view);
    editor.update(view, |e, cx| {
        assert!(e.has_fold_marker(0));
        assert!(e.display_map.is_hidden(6));
        let hit = e.snapshot(cx).line_content_range(LineIndex(2)).unwrap();
        e.search_preview(Arc::from([hit]), Some(hit), cx);
        assert!(!e.display_map.is_hidden(2));
        e.search_finish(true, cx);
        assert!(e.has_fold_marker(0));
    });
    view.run_until_parked();
    click(0, view);
    settle(view);
    editor.update(view, |e, cx| {
        assert!(e.has_fold_marker(1));
        assert!(!e.display_map.is_hidden(3));
        assert_eq!(
            e.snapshot(cx)
                .copy_range(crate::document::ByteRange::new(0, text.len() as u64)),
            text
        );
        let scalar = e.snapshot(cx).line_content_range(LineIndex(4)).unwrap();
        e.set_selection(Selection::caret(scalar.start), cx);
    });
    view.simulate_keystrokes("tab");
    editor.read_with(view, |e, cx| {
        let snapshot = e.snapshot(cx);
        assert!(
            snapshot
                .copy_range(snapshot.line_content_range(LineIndex(4)).unwrap())
                .starts_with('\t')
        );
        assert!(e.has_fold_marker(1));
    });
}

#[gpui::test]
fn json_summary_entry_opens_its_item_and_preserves_other_local_folds(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(crate::editor::init);
    let source = "[\n  {\n    \"id\": 1\n  },\n  {\n    \"id\": 2\n  }\n]";
    let session =
        cx.new(|_| DocumentSession::from_utf8("trees.json".into(), source.into()).unwrap());
    let (editor, view) = cx.add_window_view(|_, cx| SemanticEditor::new(session, cx));
    view.run_until_parked();
    for line in [1, 4, 0] {
        editor.update(view, |e, cx| {
            let offset = e
                .snapshot(cx)
                .line_content_range(LineIndex(line))
                .unwrap()
                .start;
            e.set_selection(Selection::caret(offset), cx);
        });
        view.simulate_keystrokes("tab");
        assert_eq!(view.debug_bounds("json-fold-item-0-1").is_some(), line == 0);
        editor.update(view, |e, cx| {
            e.finish_fold_animation();
            cx.notify()
        });
        view.run_until_parked();
    }
    let entry = view
        .debug_bounds("json-fold-item-0-1")
        .expect("second array item");
    view.simulate_mouse_move(entry.center(), None, Modifiers::default());
    view.executor()
        .advance_clock(std::time::Duration::from_millis(550));
    view.run_until_parked();
    assert!(view.debug_bounds("editor-fold-peek").is_some());
    view.simulate_mouse_down(
        entry.center(),
        gpui::MouseButton::Left,
        Modifiers::default(),
    );
    view.simulate_mouse_up(
        entry.center(),
        gpui::MouseButton::Left,
        Modifiers::default(),
    );
    // The expanding row has neither the collapsed summary nor a temporary ellipsis.
    editor.update(view, |e, cx| {
        e.fold_animation.as_mut().unwrap().progress = 0.5;
        cx.notify();
    });
    view.run_until_parked();
    assert!(view.debug_bounds("json-fold-item-0-1").is_none());
    editor.read_with(view, |e, _| {
        assert_eq!(e.hit_rows[0].fold_summary_width, px(0.));
    });
    editor.update(view, |e, cx| {
        e.finish_fold_animation();
        let snapshot = e.snapshot(cx);
        assert_eq!(e.selection.head().0, source.rfind('{').unwrap() as u64);
        assert!(e.has_fold_marker(1));
        assert!(!e.has_fold_marker(4));
        assert!(e.display_map.is_hidden(2));
        assert!(!e.display_map.is_hidden(5));
        assert_eq!(
            snapshot.copy_range(crate::document::ByteRange::new(0, snapshot.len_bytes())),
            source
        );
        cx.notify();
    });
    view.run_until_parked();
    assert!(view.debug_bounds("json-fold-item-0-1").is_none());
}

#[gpui::test]
fn json_folds_animate_dots_only_when_no_summary_is_available(cx: &mut gpui::TestAppContext) {
    cx.update(crate::editor::init);
    for (path, source, line, width, has_summary) in [
        (
            "fields.json",
            "{\n  \"seeds\": 1, \"leaves\": 2\n}",
            0,
            500.,
            true,
        ),
        (
            "values.org",
            "#+begin_src json\n[\n  true, false, null\n]\n#+end_src",
            1,
            500.,
            true,
        ),
        (
            "counts.md",
            "```json\n[\n  {}, {}, {}, {}, {}, {}, {}\n]\n```",
            1,
            200.,
            true,
        ),
        ("unfinished.json", "[\n  1, , 2\n]", 0, 500., false),
    ] {
        let session =
            cx.new(|_| DocumentSession::from_utf8(path.into(), source.as_bytes().into()).unwrap());
        let (editor, view) = cx.add_window_view(|_, cx| SemanticEditor::new(session, cx));
        editor.update(view, |e, cx| {
            e.set_minimap(false, None, cx);
            let start = e
                .snapshot(cx)
                .line_content_range(LineIndex(line))
                .unwrap()
                .start;
            e.set_selection(Selection::caret(start), cx);
        });
        view.simulate_resize(gpui::size(px(width), px(400.)));
        view.run_until_parked();
        for collapse in [true, false] {
            view.simulate_keystrokes("tab");
            let mut widths = Vec::new();
            for progress in [0., 0.33, 0.67, 1.] {
                editor.update(view, |e, _| {
                    e.fold_animation.as_mut().unwrap().progress = progress
                });
                view.update(|window, cx| {
                    window.refresh();
                    window.draw(cx).clear(cx);
                    let row = editor
                        .read(cx)
                        .hit_rows
                        .iter()
                        .find(|row| row.line.0 == line)
                        .unwrap();
                    assert_eq!(row.layout.text.as_ref(), row.display.text);
                    widths.push(row.fold_summary_width);
                });
            }
            editor.update(view, |e, cx| {
                e.finish_fold_animation();
                cx.notify();
            });
            view.run_until_parked();
            editor.read_with(view, |e, _| {
                let row = e.hit_rows.iter().find(|row| row.line.0 == line).unwrap();
                assert_eq!(row.fold_summary_width > px(0.), collapse, "{path}");
                if has_summary {
                    assert_eq!(widths, [row.fold_summary_width; 4], "{path}");
                } else {
                    if !collapse {
                        widths.reverse();
                    }
                    assert_eq!(widths[0], px(0.));
                    assert!(widths.windows(2).all(|step| step[0] < step[1]), "{path}");
                }
            });
        }
    }
}

#[gpui::test]
fn minimap_wraps_json_fold_headers_like_the_editor(cx: &mut gpui::TestAppContext) {
    cx.update(crate::editor::init);
    for (path, header, footer) in [
        ("index.json", "", ""),
        ("index.org", "#+begin_src json\n", "\n#+end_src"),
        ("index.md", "```json\n", "\n```"),
    ] {
        let source =
            format!("{header}{{\n  \"archived_collections\": [\n    1, 2\n  ]\n}}{footer}");
        let line = LineIndex(if header.is_empty() { 1 } else { 2 });
        let session =
            cx.new(|_| DocumentSession::from_utf8(path.into(), source.into_bytes()).unwrap());
        let (editor, view) = cx.add_window_view(|_, cx| SemanticEditor::new(session, cx));
        view.simulate_resize(gpui::size(px(800.), px(400.)));
        view.run_until_parked();
        let width = editor.update(view, |e, cx| {
            let row = e.hit_rows.iter().find(|row| row.line == line).unwrap();
            // Enough room for the source, but not for one additional dot.
            let width = px(800.) - row.layout.wrap_width.unwrap()
                + row.layout.unwrapped_layout.width
                + px(1.);
            e.set_selection(Selection::caret(row.range.end), cx);
            width
        });
        view.simulate_keystrokes("tab");
        editor.update(view, |e, cx| {
            e.finish_fold_animation();
            cx.notify();
        });
        view.simulate_resize(gpui::size(width, px(400.)));
        view.run_until_parked();
        editor.read_with(view, |e, _| {
            let row = e.hit_rows.iter().find(|row| row.line == line).unwrap();
            assert!(e.has_fold_marker(line.0));
            assert!(row.layout.wrap_boundaries().is_empty(), "{path}");
            assert!(e.minimap.active_frame_has_complete_layout());
            let frame = e.minimap.active_frame().unwrap();
            assert!(frame.layout.is_hidden(line.0 + 1));
            assert!(frame.layout.is_hidden(line.0 + 2));
            assert!(!frame.layout.is_hidden(line.0 + 3));
            assert!(frame.layout.line_wrap_starts(line.0).is_empty(), "{path}");
        });
    }
}

#[gpui::test]
fn folded_array_summary_fits_one_line_when_the_window_narrows(cx: &mut gpui::TestAppContext) {
    cx.update(crate::editor::init);
    let source = format!("[\n{}\n]\n", ["{}"; 6].join(",\n"));
    let session =
        cx.new(|_| DocumentSession::from_utf8("groups.json".into(), source.into_bytes()).unwrap());
    let (editor, view) = cx.add_window_view(|_, cx| SemanticEditor::new(session, cx));
    let after_bracket = crate::document::ByteOffset(1);
    editor.update(view, |e, cx| {
        e.set_minimap(false, None, cx);
        e.set_selection(Selection::caret(after_bracket), cx);
    });
    view.simulate_resize(gpui::size(px(550.), px(300.)));
    view.run_until_parked();
    view.simulate_keystrokes("tab");
    editor.update(view, |e, cx| {
        e.finish_fold_animation();
        cx.notify()
    });
    view.run_until_parked();
    let first = view.debug_bounds("json-fold-item-0-0").unwrap();
    let last = view.debug_bounds("json-fold-item-0-5").unwrap();
    let close = view.debug_bounds("json-fold-close-0").unwrap();
    assert!(last.right() <= close.left());
    view.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
        let badge_center = first.center().scale(window.scale_factor());
        let fill = gpui::rgb(crate::theme::current_theme().fold_accent).into();
        assert!(
            window
                .painted_quads()
                .iter()
                .any(|q| q.bounds.contains(&badge_center)
                    && q.bounds.size.width == q.bounds.size.height
                    && q.corner_radii.top_left >= q.bounds.size.width * 0.5
                    && q.background.as_solid() == Some(fill))
        );
        let center = gpui::point(
            close.center().x,
            close.bottom() - close.size.height * 0.13 + px(0.75),
        )
        .scale(window.scale_factor());
        assert!(window.painted_quads().iter().any(|q| q.bounds.size.height
            == px(1.5).scale(window.scale_factor())
            && q.bounds.contains(&center)));
    });
    editor.read_with(view, |e, _| {
        let row = &e.hit_rows[0];
        let caret = e.painted_caret_bounds().unwrap();
        assert!(caret.left() >= close.right());
        assert_eq!(e.hit_test(caret.center()), after_bracket);
        assert_eq!(e.selection.head(), after_bracket);
        let (start, end) = row.positions_for_display_range(0..1).unwrap();
        assert!(row.text_origin_x + start.x < first.left());
        assert!(row.text_origin_x + end.x <= first.left());
        let (insertion, _) = row.positions_for_display_range(1..1).unwrap();
        assert!((row.text_origin_x + insertion.x - caret.left()).abs() < px(0.01));
    });
    view.simulate_keystrokes("left");
    editor.read_with(view, |e, _| {
        assert!(e.painted_caret_bounds().unwrap().right() <= first.left());
    });
    view.simulate_keystrokes("right");
    let next_line_y = |view: &gpui::VisualTestContext| {
        editor.read_with(view, |e, _| {
            assert!(e.display_map.is_hidden(7));
            e.hit_rows.iter().find(|r| r.line.0 == 8).unwrap().origin_y
        })
    };
    let bottom = next_line_y(view);
    let width = last.right() - px(12.);
    view.simulate_resize(gpui::size(width, px(300.)));
    view.run_until_parked();
    assert_eq!(first, view.debug_bounds("json-fold-item-0-0").unwrap());
    assert!(view.debug_bounds("json-fold-item-0-5").is_none());
    assert!(view.debug_bounds("json-fold-close-0").is_some());
    assert_eq!(bottom, next_line_y(view));
    editor.read_with(view, |e, _| {
        assert!(e.painted_caret_bounds().unwrap().right() <= width);
    });
}

#[gpui::test]
fn folded_closer_is_painted_when_its_source_glyph_is_in_overscan(cx: &mut gpui::TestAppContext) {
    cx.update(crate::editor::init);
    let source = "[\n  {},\n  {},\n  {}\n]\n";
    let session =
        cx.new(|_| DocumentSession::from_utf8("sequence.json".into(), source.into()).unwrap());
    let (editor, view) = cx.add_window_view(|_, cx| SemanticEditor::new(session, cx));
    view.run_until_parked();
    let close_y = editor.read_with(view, |e, _| {
        e.hit_rows.iter().find(|r| r.line.0 == 4).unwrap().origin_y
    });
    view.simulate_resize(gpui::size(px(800.), close_y - px(2.)));
    view.simulate_keystrokes("tab");
    editor.update(view, |e, _| {
        e.fold_animation.as_mut().unwrap().progress = 0.
    });
    view.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
        let editor = editor.read(cx);
        let closer = editor.hit_rows.iter().find(|r| r.line.0 == 4).unwrap();
        assert!(closer.origin_y >= editor.viewport.unwrap().bottom());
        // The opener has the block caret; its partner must also carry the matching underline on the header.
        let row = &editor.hit_rows[0];
        let x = row.text_origin_x + row.layout.width();
        assert!(window.painted_quads().iter().any(|q| q.bounds.size.height
            == px(1.5).scale(window.scale_factor())
            && q.bounds.left() > x.scale(window.scale_factor())
            && q.bounds.center().y
                < (row.origin_y + row.line_height).scale(window.scale_factor())));
    });
}

#[gpui::test]
fn adjacent_array_and_object_summaries_each_own_their_closing_line(cx: &mut gpui::TestAppContext) {
    cx.update(crate::editor::init);
    for (path, prefix, suffix) in [
        ("example.json", "", ""),
        ("example.org", "#+begin_src json\n", "\n#+end_src"),
        ("example.md", "```json\n", "\n```"),
    ] {
        let source = format!(
            "{prefix}{{\n  \"a\": [\n    {{}}, {{}}\n  ],\n  \"b\": {{\n    \"c\": true\n  }}\n}}{suffix}"
        );
        let session =
            cx.new(|_| DocumentSession::from_utf8(path.into(), source.as_bytes().into()).unwrap());
        let (editor, view) = cx.add_window_view(|_, cx| SemanticEditor::new(session, cx));
        view.update(|_, cx| cx.set_reduce_motion(true));
        view.run_until_parked();
        let first = prefix.lines().count() as u64 + 1;
        for line in [first, first + 3] {
            let center = editor.read_with(view, |e, _| {
                e.hit_rows
                    .iter()
                    .find(|r| r.line.0 == line)
                    .unwrap()
                    .fold_disclosure
                    .unwrap()
                    .center()
            });
            view.simulate_click(center, Modifiers::default());
        }
        view.run_until_parked();
        editor.read_with(view, |e, cx| {
            assert!(e.display_map.is_hidden(first + 2));
            assert!(e.display_map.is_hidden(first + 5));
            assert!(!e.display_map.is_hidden(first + 6));
            for (line, delimiter, comma) in [(first, "]", true), (first + 3, "}", false)] {
                let close = e.folds.json_summary(line).unwrap().inline_close.unwrap();
                assert_eq!((close.delimiter, close.trailing_comma), (delimiter, comma));
            }
            let snapshot = e.snapshot(cx);
            assert_eq!(
                snapshot.copy_range(crate::document::ByteRange::new(0, snapshot.len_bytes())),
                source
            );
        });
        let selectors = if prefix.is_empty() {
            ["json-fold-close-1", "json-fold-close-4"]
        } else {
            ["json-fold-close-2", "json-fold-close-5"]
        };
        for selector in selectors {
            assert!(view.debug_bounds(selector).is_some(), "{path}: {selector}");
        }
    }
}

#[gpui::test]
fn embedded_json_items_use_host_offsets_and_keep_both_fold_levels_independent(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(crate::editor::init);
    for (filename, opener, closer) in [
        (
            "collections.org",
            "#+begin_src JSON :results silent",
            "#+end_src",
        ),
        ("collections.md", "~~~~json", "~~~~"),
    ] {
        let source = format!(
            "目录\r\n{opener}\r\n[\r\n  {{\r\n    \"name\": \"Oak\"\r\n  }}, {{\r\n    \"name\": \"Ash\"\r\n  }}\r\n]\r\n{closer}\r\nTail"
        );
        let session = cx.new(|_| {
            DocumentSession::from_utf8(filename.into(), source.as_bytes().into()).unwrap()
        });
        let (editor, view) = cx.add_window_view(|_, cx| SemanticEditor::new(session, cx));
        view.simulate_resize(gpui::size(px(650.), px(520.)));
        view.run_until_parked();
        let settle = |view: &mut gpui::VisualTestContext| {
            editor.update(view, |e, cx| {
                e.finish_fold_animation();
                cx.notify()
            });
            view.run_until_parked();
        };
        let fold = |line, view: &mut gpui::VisualTestContext| {
            editor.update(view, |e, cx| {
                let start = e
                    .snapshot(cx)
                    .line_content_range(LineIndex(line))
                    .unwrap()
                    .start;
                e.set_selection(Selection::caret(start), cx);
            });
            view.simulate_keystrokes("tab");
            settle(view);
        };
        editor.read_with(view, |e, _| {
            let arrows: Vec<_> = e
                .hit_rows
                .iter()
                .filter(|r| r.fold_disclosure.is_some())
                .map(|r| r.line.0)
                .collect();
            assert_eq!(arrows, [2, 3, 5], "{filename}");
        });
        fold(3, view);
        fold(2, view);
        assert!(view.debug_bounds("json-fold-item-2-1").is_some());
        fold(1, view);
        assert!(view.debug_bounds("json-fold-item-2-1").is_none());
        fold(1, view);
        let entry = view.debug_bounds("json-fold-item-2-1").unwrap();
        editor.read_with(view, |e, cx| {
            assert_eq!(
                e.snapshot(cx)
                    .copy_range(e.folds.json_summary(2).unwrap().entries[1].value),
                "{\r\n    \"name\": \"Ash\"\r\n  }"
            )
        });
        view.simulate_click(entry.center(), Modifiers::default());
        settle(view);
        editor.update(view, |e, cx| {
            assert_eq!(
                e.selection.head().0,
                source.rfind('{').unwrap() as u64,
                "{filename}"
            );
            assert!(e.has_fold_marker(3));
            assert!(!e.has_fold_marker(2));
            e.set_selection(Selection::caret(crate::document::ByteOffset(0)), cx);
        });
        view.simulate_keystrokes("enter");
        settle(view);
        editor.read_with(view, |e, _| {
            assert!(
                e.has_fold_marker(4),
                "{filename}: inner fold followed an edit above the block"
            );
            assert!(e.display_map.is_hidden(5));
        });
    }
}

#[gpui::test]
fn embedded_json_never_pairs_delimiters_across_code_blocks(cx: &mut gpui::TestAppContext) {
    cx.update(crate::editor::init);
    for (filename, json, other, end) in [
        (
            "ranges.org",
            "#+begin_src json",
            "#+begin_src rust",
            "#+end_src",
        ),
        ("ranges.md", "```json", "```rust", "```"),
    ] {
        let text = format!(
            "{json}\n[\n0\n{end}\n{json}\n]\n{end}\n{other}\n[\n0\n]\n{end}\n[\n0\n]\n{json}\n[\n1\n]"
        );
        let session = cx.new(|_| DocumentSession::from_utf8(filename.into(), text.into()).unwrap());
        let (editor, view) = cx.add_window_view(|_, cx| SemanticEditor::new(session, cx));
        view.simulate_resize(gpui::size(px(600.), px(1000.)));
        view.run_until_parked();
        editor.read_with(view, |e, _| {
            let arrows: Vec<_> = e
                .hit_rows
                .iter()
                .filter(|r| r.fold_disclosure.is_some())
                .map(|r| r.line.0)
                .collect();
            assert_eq!(arrows, [16], "{filename}");
        });
    }
}

#[gpui::test]
fn gutter_disclosure_reverses_in_place_with_its_folded_body(cx: &mut gpui::TestAppContext) {
    cx.update(crate::editor::init);
    let session = cx.new(|_| {
        DocumentSession::from_utf8("nested.json".into(), b"[\n  [\n    1\n  ]\n]".to_vec()).unwrap()
    });
    let (editor, view) = cx.add_window_view(|_, cx| SemanticEditor::new(session, cx));
    view.run_until_parked();
    let center = editor.read_with(view, |e, _| e.hit_rows[1].fold_disclosure.unwrap().center());
    view.simulate_click(center, Modifiers::default());
    for (progress, opening) in [(0.3, false), (0.5, true)] {
        let (openness, y) = editor.update(view, |e, cx| {
            e.fold_animation.as_mut().unwrap().progress = progress;
            cx.notify();
            (e.disclosure_openness(1), e.fold_frame().line_start_y(3))
        });
        assert!(openness > 0. && openness < 1.);
        view.simulate_click(center, Modifiers::default());
        editor.read_with(view, |e, _| {
            let a = e.fold_animation.as_ref().unwrap();
            assert_eq!(e.has_fold_marker(1), opening);
            assert!((openness - a.visible_fraction()).abs() < 1e-6);
            assert!((openness - e.disclosure_openness(1)).abs() < 1e-6);
            assert!((y - e.fold_frame().line_start_y(3)).abs() < 1e-4);
            assert_eq!(e.hit_rows[1].fold_disclosure.unwrap().center(), center);
            assert_eq!(e.disclosure_openness(0), 1.);
        });
    }
    editor.update(view, |e, _| {
        e.finish_fold_animation();
        assert_eq!(e.disclosure_openness(1), 0.);
    });
    view.update(|_, cx| cx.set_reduce_motion(true));
    view.simulate_click(center, Modifiers::default());
    editor.read_with(view, |e, _| {
        assert!(e.fold_animation.is_none());
        assert_eq!(e.disclosure_openness(1), 1.);
        assert!(!e.display_map.is_hidden(2));
    });
}

#[gpui::test]
fn folded_child_keeps_its_disclosure_and_summary_during_parent_motion(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(crate::editor::init);
    let source = "[\n  [\n    {}, {}\n  ]\n]";
    let session =
        cx.new(|_| DocumentSession::from_utf8("groups.json".into(), source.into()).unwrap());
    let (editor, view) = cx.add_window_view(|_, cx| SemanticEditor::new(session, cx));
    view.run_until_parked();
    let center = |line: usize, view: &mut gpui::VisualTestContext| {
        editor.read_with(view, |e, _| {
            e.hit_rows[line].fold_disclosure.unwrap().center()
        })
    };
    let parent = center(0, view);
    let child = center(1, view);
    view.simulate_click(child, Modifiers::default());
    editor.update(view, |e, cx| {
        e.finish_fold_animation();
        cx.notify();
    });
    view.run_until_parked();
    for _ in 0..2 {
        view.simulate_click(parent, Modifiers::default());
        editor.update(view, |e, _| {
            let a = e.fold_animation.as_mut().unwrap();
            a.progress = 0.3;
            assert_eq!(a.transitioning_marker_dots(1), None);
            assert_eq!(e.disclosure_openness(1), 0.);
            assert!(e.has_fold_marker(1));
            assert!(e.disclosure_openness(0) > 0. && e.disclosure_openness(0) < 1.);
        });
        editor.update(view, |e, cx| {
            e.finish_fold_animation();
            cx.notify();
        });
        view.run_until_parked();
    }
    assert!(view.debug_bounds("json-fold-item-1-0").is_some());
}

#[gpui::test]
fn selecting_a_json_item_during_collapse_reverses_from_its_current_height(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(crate::editor::init);
    let source = "[\n  {},\n  {\n    \"size\": 2\n  }\n]";
    let session =
        cx.new(|_| DocumentSession::from_utf8("items.json".into(), source.into()).unwrap());
    let (editor, view) = cx.add_window_view(|_, cx| SemanticEditor::new(session, cx));
    view.run_until_parked();
    let child = editor.read_with(view, |e, _| e.hit_rows[2].fold_disclosure.unwrap().center());
    view.simulate_click(child, Modifiers::default());
    editor.update(view, |e, cx| {
        e.finish_fold_animation();
        cx.notify();
    });
    view.run_until_parked();
    view.simulate_keystrokes("tab");
    let before = editor.update(view, |e, _| {
        e.fold_animation.as_mut().unwrap().progress = 0.25;
        e.disclosure_openness(0)
    });
    let entry = view.debug_bounds("json-fold-item-0-1").unwrap();
    view.simulate_click(entry.center(), Modifiers::default());
    editor.read_with(view, |e, _| {
        assert!((e.disclosure_openness(0) - before).abs() < 1e-6);
        assert!(!e.has_fold_marker(0));
        assert_eq!(e.selection.head().0, source.rfind('{').unwrap() as u64);
    });
    // Finish the reversal, then let the selected object's own expansion run.
    for _ in 0..2 {
        view.update(|window, cx| window.simulate_next_frame(cx));
        view.executor().advance_clock(FOLD_MOTION.duration());
        view.update(|window, cx| window.simulate_next_frame(cx));
        view.update(|window, cx| window.simulate_next_frame(cx));
    }
    editor.read_with(view, |e, _| {
        assert!(e.fold_animation.is_none());
        assert!(!e.display_map.is_hidden(3));
        assert_eq!(e.disclosure_openness(2), 1.);
    });
}
