use super::*;

fn text(reader: &FoldReader) -> String {
    (0..reader.count)
        .map(|i| reader.row_projection(i).1.text)
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn full_reader_preserves_long_unicode_lines_and_relative_json_indentation() {
    let label = "界".repeat(250);
    let source = format!("  \"k\": {{\r\n    \"label\": \"{label}\"\r\n  }},");
    let snapshot = DocumentSnapshot::from_utf8(source.as_bytes().to_vec()).unwrap();
    let range = ByteRange::new(
        source.find('{').unwrap() as u64,
        source.rfind('}').unwrap() as u64 + 1,
    );
    let reader = FoldReader::new(
        snapshot,
        range,
        "example.json".into(),
        Default::default(),
        Default::default(),
    )
    .unwrap();
    assert_eq!(text(&reader), format!("{{\n  \"label\": \"{label}\"\n}}"));
}

#[test]
fn json_value_dedents_in_display_columns_and_keeps_source_offsets() {
    let source = "  \"key\": {\n\t  \"name\": 1\n  }";
    let snapshot = DocumentSnapshot::from_utf8(source.as_bytes().to_vec()).unwrap();
    let range = ByteRange::new(source.find('{').unwrap() as u64, snapshot.len_bytes());
    let reader = FoldReader::new(
        snapshot,
        range,
        "sample.json".into(),
        Default::default(),
        Default::default(),
    )
    .unwrap();
    assert_eq!(text(&reader), "{\n    \"name\": 1\n}");
    let (start, projection) = reader.row_projection(1);
    let quote = source.find("\"name\"").unwrap() - start.0 as usize;
    assert_eq!(
        &projection.text[projection.display_range(quote..quote + 6)],
        "\"name\""
    );
}

#[gpui::test]
fn folded_markup_peeks_only_at_the_hidden_body(cx: &mut gpui::TestAppContext) {
    cx.update(crate::editor::init);
    for (name, source, expected) in [
        (
            "a.org",
            "* Section\n\n** Child\nText\n* Next",
            "** Child\nText",
        ),
        (
            "a.md",
            "# Section\n\n## Child\nText\n# Next",
            "## Child\nText",
        ),
        (
            "a.org",
            "#+begin_src rust\nfn f() {}\n#+end_src\nafter",
            "fn f() {}",
        ),
        ("a.md", "```rust\nfn f() {}\n```\nafter", "fn f() {}"),
        ("a.md", "~~~rust\nfn f() {}", "fn f() {}"),
        (
            "a.org",
            "#+begin_quote\n  Quoted text\n#+end_quote",
            "  Quoted text",
        ),
    ] {
        let session =
            cx.new(|_| DocumentSession::from_utf8(name.into(), source.as_bytes().into()).unwrap());
        let (editor, view) = cx.add_window_view(|_, cx| SemanticEditor::new(session, cx));
        view.run_until_parked();
        view.simulate_keystrokes("tab");
        editor.update(view, |e, cx| {
            e.finish_fold_animation();
            cx.notify();
        });
        view.run_until_parked();
        let point = editor.read_with(view, |e, _| {
            e.fold_peek
                .hits
                .first()
                .expect("folded ellipsis")
                .bounds
                .center()
        });
        view.simulate_mouse_move(point, None, Default::default());
        view.executor().advance_clock(Duration::from_millis(300));
        view.run_until_parked();
        assert!(
            view.debug_bounds("editor-fold-peek").is_some(),
            "{name} {source}"
        );
        editor.read_with(view, |e, _| {
            assert_eq!(text(e.fold_peek.reader.as_ref().unwrap()), expected);
            assert!(e.has_fold_marker(0));
            assert_eq!(e.selection.head(), ByteOffset(0));
        });
        let center = view.debug_bounds("editor-fold-peek").unwrap().center();
        view.simulate_mouse_move(center, None, Default::default());
        view.simulate_mouse_down(center, MouseButton::Right, Default::default());
        view.simulate_mouse_up(center, MouseButton::Right, Default::default());
        view.run_until_parked();
        editor.read_with(view, |e, _| {
            assert!(
                e.markdown.menu.is_none(),
                "right-click reached the editor behind the reader"
            );
            assert_eq!(e.selection.head(), ByteOffset(0));
        });
        view.simulate_keystrokes("escape");
        assert!(view.debug_bounds("editor-fold-peek").is_none());
        view.simulate_click(point, Default::default());
        editor.read_with(view, |e, _| assert!(!e.has_fold_marker(0)));
    }
}

#[gpui::test]
fn object_keys_switch_peeks_in_place_and_click_navigates_to_value(cx: &mut gpui::TestAppContext) {
    cx.update(crate::editor::init);
    let source = "{\n  \"count\": 42,\n  \"text\": \"abc\"\n}";
    let session = cx.new(|_| {
        DocumentSession::from_utf8("sample.json".into(), source.as_bytes().into()).unwrap()
    });
    let (editor, view) = cx.add_window_view(|_, cx| SemanticEditor::new(session, cx));
    view.run_until_parked();
    view.simulate_keystrokes("tab");
    editor.update(view, |e, cx| {
        e.finish_fold_animation();
        cx.notify();
    });
    view.run_until_parked();
    let first = view.debug_bounds("json-fold-item-0-0").unwrap().center();
    let second = view.debug_bounds("json-fold-item-0-1").unwrap().center();
    view.simulate_mouse_move(first, None, Default::default());
    view.executor().advance_clock(Duration::from_millis(300));
    view.run_until_parked();
    let panel = view.debug_bounds("editor-fold-peek").unwrap();
    editor.read_with(view, |e, _| {
        assert_eq!(text(e.fold_peek.reader.as_ref().unwrap()), "42")
    });
    view.simulate_mouse_move(second, None, Default::default());
    view.run_until_parked();
    assert_eq!(
        view.debug_bounds("editor-fold-peek").unwrap().origin,
        panel.origin
    );
    editor.read_with(view, |e, _| {
        assert_eq!(text(e.fold_peek.reader.as_ref().unwrap()), "\"abc\"")
    });
    view.simulate_mouse_move(panel.center(), None, Default::default());
    view.run_until_parked();
    assert!(view.debug_bounds("editor-fold-peek").is_some());
    view.simulate_click(second, Default::default());
    editor.read_with(view, |e, _| {
        assert_eq!(e.selection.head().0, source.find("\"abc\"").unwrap() as u64)
    });
    assert!(view.debug_bounds("editor-fold-peek").is_none());
}

#[gpui::test]
fn fully_visible_short_values_need_no_peek(cx: &mut gpui::TestAppContext) {
    cx.update(crate::editor::init);
    let session = cx.new(|_| {
        DocumentSession::from_utf8("sample.json".into(), b"[\n  2, 3\n]".to_vec()).unwrap()
    });
    let (editor, view) = cx.add_window_view(|_, cx| SemanticEditor::new(session, cx));
    view.run_until_parked();
    view.simulate_keystrokes("tab");
    editor.update(view, |e, cx| {
        e.finish_fold_animation();
        cx.notify();
    });
    view.run_until_parked();
    editor.read_with(view, |e, _| {
        assert!(e.has_fold_marker(0));
        assert!(e.fold_peek.hits.is_empty());
        assert!(e.hit_rows[0].fold_disclosure.is_some());
    });
}

#[gpui::test]
fn scroll_stays_in_reader_and_switching_items_starts_at_top(cx: &mut gpui::TestAppContext) {
    cx.update(crate::editor::init);
    let entries = (0..80)
        .map(|n| format!("    {n}"))
        .collect::<Vec<_>>()
        .join(",\n");
    let source =
        format!("[\n  [\n{entries}\n  ],\n  [8,9],\n  [],\n  [4],\n  [5],\n  [6],\n  [7]\n]");
    let session =
        cx.new(|_| DocumentSession::from_utf8("samples.json".into(), source.into_bytes()).unwrap());
    let (editor, view) = cx.add_window_view(|_, cx| SemanticEditor::new(session, cx));
    view.run_until_parked();
    view.simulate_keystrokes("tab");
    editor.update(view, |e, cx| {
        e.finish_fold_animation();
        cx.notify();
    });
    view.run_until_parked();
    let first = view.debug_bounds("json-fold-item-0-0").unwrap().center();
    view.simulate_mouse_move(first, None, Default::default());
    view.executor().advance_clock(Duration::from_millis(300));
    view.run_until_parked();
    let panel = view.debug_bounds("editor-fold-peek").unwrap();
    view.simulate_mouse_move(panel.center(), None, Default::default());
    let before = editor.read_with(view, |e, _| e.scroll_y);
    for _ in 0..4 {
        view.simulate_event(gpui::ScrollEvent {
            position: panel.center(),
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-3000.))),
            modifiers: Default::default(),
            touch_phase: gpui::TouchPhase::Moved,
            source: gpui::ScrollSource::Pointer,
        });
        view.run_until_parked();
    }
    let remainder = editor.read_with(view, |e, _| {
        let reader = e.fold_peek.reader.as_ref().unwrap();
        assert!(reader.vertical.logical_scroll_top().item_ix > 0);
        assert!(
            reader
                .vertical
                .bounds_for_item(reader.count - 1)
                .unwrap()
                .bottom()
                <= reader.vertical.viewport_bounds().bottom() + px(1.)
        );
        assert_eq!(e.scroll_y, before);
        e.fold_peek
            .hits
            .iter()
            .find(|h| h.content == Content::JsonRemainder(3))
            .unwrap()
            .bounds
            .center()
    });
    view.simulate_mouse_move(remainder, None, Default::default());
    view.run_until_parked();
    editor.read_with(view, |e, _| {
        let reader = e.fold_peek.reader.as_ref().unwrap();
        assert_eq!(reader.vertical.logical_scroll_top().item_ix, 0);
        assert_eq!(text(reader), "[4],\n[5],\n[6],\n[7]");
    });
}

#[test]
fn embedded_json_peeks_use_the_same_container_and_remainder_ranges() {
    let object = "{\r\n  \"a\": 1,\r\n  \"b\": 2,\r\n  \"c\": 3,\r\n  \"d\": 4\r\n}";
    for (name, opening, closing) in [
        ("samples.org", "#+begin_src json", "#+end_src"),
        ("samples.md", "```json", "```"),
    ] {
        let source = format!("Notes\r\n{opening}\r\n{object}\r\n{closing}\r\nNext");
        let snapshot = DocumentSnapshot::from_utf8(source.into_bytes()).unwrap();
        let folds = folding::EditorFoldState::default();
        folds.prepare_json_lines(Path::new(name), &snapshot, &[2], &Default::default());
        assert_eq!(
            snapshot.copy_range(folds.json_peek_range(2, None).unwrap()),
            object
        );
        assert_eq!(
            snapshot
                .copy_range(folds.json_peek_range(2, Some(3)).unwrap())
                .trim_end(),
            "\"d\": 4"
        );
    }
}

#[gpui::test]
fn wide_literal_lines_scroll_horizontally_while_prose_wraps(cx: &mut gpui::TestAppContext) {
    cx.update(crate::editor::init);
    let wide = "sample_value ".repeat(70);
    for (file, source, literal) in [
        (
            "sample.org",
            format!("#+begin_example\n{wide}\n#+end_example"),
            true,
        ),
        ("sample.md", format!("# Notes\n{wide}"), false),
    ] {
        let session =
            cx.new(|_| DocumentSession::from_utf8(file.into(), source.into_bytes()).unwrap());
        let (editor, view) = cx.add_window_view(|_, cx| SemanticEditor::new(session, cx));
        view.simulate_resize(gpui::size(px(450.), px(380.)));
        view.run_until_parked();
        view.simulate_keystrokes("tab");
        editor.update(view, |e, cx| {
            e.finish_fold_animation();
            cx.notify();
        });
        view.run_until_parked();
        let point = editor.read_with(view, |e, _| e.fold_peek.hits[0].bounds.center());
        view.simulate_mouse_move(point, None, Default::default());
        view.executor().advance_clock(Duration::from_millis(300));
        view.run_until_parked();
        let panel = view.debug_bounds("editor-fold-peek").unwrap();
        view.simulate_mouse_move(panel.center(), None, Default::default());
        view.simulate_event(gpui::ScrollEvent {
            position: panel.center(),
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(-300.), px(0.))),
            modifiers: Default::default(),
            touch_phase: gpui::TouchPhase::Moved,
            source: gpui::ScrollSource::Pointer,
        });
        view.run_until_parked();
        editor.read_with(view, |e, _| {
            let reader = e.fold_peek.reader.as_ref().unwrap();
            assert_eq!(
                reader.horizontal.offset().x < px(0.),
                literal,
                "{file} {panel:?} {:?} {:?}",
                reader.horizontal.max_offset(),
                reader.horizontal.offset()
            );
            if !literal {
                assert!(
                    panel.size.height > px(90.),
                    "one long paragraph needs several visual lines: {panel:?}"
                );
                assert!(reader.vertical.max_offset_for_scrollbar().y > px(0.));
            }
            assert_eq!(text(reader), wide);
        });
    }
}

#[gpui::test]
fn moving_across_an_ellipsis_keeps_the_hover_delay_and_reader(cx: &mut gpui::TestAppContext) {
    cx.update(crate::editor::init);
    let session = cx.new(|_| {
        DocumentSession::from_utf8("notes.org".into(), b"* Notes\nBody".to_vec()).unwrap()
    });
    let (editor, view) = cx.add_window_view(|_, cx| SemanticEditor::new(session, cx));
    view.run_until_parked();
    view.simulate_keystrokes("tab");
    editor.update(view, |e, cx| {
        e.finish_fold_animation();
        cx.notify();
    });
    view.run_until_parked();
    let (first, last) = editor.read_with(view, |e, _| {
        let hits = &e.fold_peek.hits;
        (
            hits.first().unwrap().bounds.center(),
            hits.last().unwrap().bounds.center(),
        )
    });
    view.simulate_mouse_move(first, None, Default::default());
    view.executor().advance_clock(Duration::from_millis(150));
    view.simulate_mouse_move(last, None, Default::default());
    view.executor().advance_clock(Duration::from_millis(100));
    view.run_until_parked();
    assert!(
        view.debug_bounds("editor-fold-peek").is_some(),
        "moving within one marker restarted the delay"
    );
    let reader = editor.read_with(view, |e, _| e.fold_peek.reader.clone().unwrap());
    view.simulate_mouse_move(first, None, Default::default());
    view.run_until_parked();
    editor.read_with(view, |e, _| {
        assert!(Rc::ptr_eq(&reader, e.fold_peek.reader.as_ref().unwrap()))
    });
}

#[test]
fn markdown_reader_resolves_external_definitions_and_multiline_emphasis() {
    use crate::org_syntax::inline::InlineKind;
    let source = "# Notes\nRead [guide][doc] and **first\nsecond**.\n# Links\n[doc]: ./guide.md";
    let snapshot = DocumentSnapshot::from_utf8(source.as_bytes().to_vec()).unwrap();
    let range = ByteRange::new(
        source.find("Read").unwrap() as u64,
        source.find("\n# Links").unwrap() as u64,
    );
    let reader = FoldReader::new(
        snapshot.clone(),
        range,
        "notes.md".into(),
        Default::default(),
        Default::default(),
    )
    .unwrap();
    let parsed = |index| {
        let (start, display) = reader.row_projection(index);
        snapshot
            .markdown_index()
            .inline_for_row(start, &display, &[])
    };
    let first = parsed(0);
    assert_eq!(first.text, "Read guide and first");
    assert!(first.spans.iter().any(|s| s.kind == InlineKind::Link
        && s.target.as_deref() == Some("./guide.md")
        && &first.text[s.range.clone()] == "guide"));
    let second = parsed(1);
    assert_eq!(second.text, "second.");
    assert!(
        second
            .spans
            .iter()
            .any(|s| s.kind == InlineKind::Bold && &second.text[s.range.clone()] == "second")
    );
}
