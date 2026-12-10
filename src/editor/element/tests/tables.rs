use super::*;
use crate::editor::org_commands::TableRowKind;

#[gpui::test]
fn ruled_tables_share_column_rules_and_preserve_source_on_style_switch(
    cx: &mut gpui::TestAppContext,
) {
    use crate::document::{ByteOffset, Selection};
    use crate::settings::EditorTableStyle;

    cx.update(crate::editor::init);
    for (path, separator) in [("trees.org", "|-+-+-|"), ("trees.md", "|---|---|---|")] {
        let source = format!(
            "Notes\n| Tree | Family | Habitat |\n{separator}\n| Oak | Beech | Forest and open woodland {} |\n| Fir | Pine | Upland |\n\n| Single |",
            "meadow ".repeat(24)
        );
        let session = cx
            .new(|_| DocumentSession::from_utf8(path.into(), source.as_bytes().to_vec()).unwrap());
        let (editor, view) = cx.add_window_view(|_, cx| SemanticEditor::new(session.clone(), cx));
        let selection = Selection::caret(ByteOffset(source.find("Beech").unwrap() as u64));
        editor.update(view, |e, cx| e.set_selection(selection, cx));
        view.simulate_resize(gpui::size(px(540.), px(1000.)));
        view.run_until_parked();
        view.read(|cx| {
            let e = editor.read(cx);
            let mut previous = None;
            let mut top_rule_bottom = px(0.);
            let mut header_top = px(0.);
            let mut header_bottom = px(0.);
            let mut separator_bottom = px(0.);
            for i in 1..=4 {
                let hit = e.hit_rows.iter().find(|r| r.line.0 == i).unwrap();
                let table = hit.table_layout.as_ref().unwrap();
                let row = table.ruled.unwrap();
                assert_eq!(
                    (
                        row.first,
                        row.kind == TableRowKind::Header,
                        row.kind == TableRowKind::Separator,
                        row.last
                    ),
                    (i == 1, i == 1, i == 2, i == 4)
                );
                let origin = gpui::point(hit.text_origin_x, hit.origin_y);
                let mut rules = Vec::new();
                row.rules(
                    table,
                    origin,
                    hit.visible_top..hit.visible_bottom,
                    hit.line_height,
                    |bounds, _| rules.push(bounds),
                );
                let dividers = &rules[..2];
                let mut pipes = table.fragments.iter().filter(|f| f.delimiter).skip(1);
                for divider in dividers {
                    let pipe = pipes.next().unwrap();
                    assert_eq!(divider.size.width, px(1.));
                    assert_eq!(divider.center().x, origin.x + pipe.x + pipe.width / 2.);
                    assert_eq!(divider.size.height, hit.visible_bottom - hit.visible_top);
                }
                if let Some((x, y)) = previous {
                    assert_eq!((dividers[0].left(), dividers[0].top()), (x, y));
                }
                previous = Some((dividers[0].left(), dividers[0].bottom()));
                assert_eq!(
                    rules.len(),
                    match i {
                        3 => 2,
                        4 => 4,
                        _ => 3,
                    }
                );
                assert!(
                    (e.display_map.line_height_px(i)
                        - f32::from(hit.visible_bottom - hit.visible_top))
                    .abs()
                        < 0.1
                );
                match i {
                    1 => {
                        top_rule_bottom = rules[2].bottom();
                        header_top = hit.origin_y;
                        header_bottom = hit.origin_y + hit.line_height * table.visual_rows;
                    }
                    2 => {
                        assert!(hit.line_height < px(e.base_line_height()));
                        assert_eq!(header_top - top_rule_bottom, rules[2].top() - header_bottom);
                        separator_bottom = rules[2].bottom();
                    }
                    3 => assert_eq!(
                        hit.origin_y - separator_bottom,
                        header_top - top_rule_bottom
                    ),
                    _ => {}
                }
                if i == 3 {
                    assert!(table.visual_rows > 1);
                    assert!(table.hides_glyph_at(0));
                    assert!(!table.hides_glyph_at(hit.display.text.find("Beech").unwrap()));
                    let cell = table
                        .fragments
                        .iter()
                        .find(|f| f.layout.text.contains("Beech"))
                        .unwrap();
                    let index = cell.layout.text.find("Beech").unwrap();
                    let mut offset = 0;
                    let run = cell
                        .preview_runs
                        .iter()
                        .find(|r| {
                            offset += r.len;
                            offset > index
                        })
                        .unwrap();
                    assert_eq!(
                        run.color,
                        gpui::rgb(crate::theme::current_theme().foreground).into()
                    );
                }
                if i == 2 {
                    assert!(table.hides_glyph_at(2));
                }
            }
            let row = e
                .hit_rows
                .iter()
                .find(|r| r.line.0 == 6)
                .unwrap()
                .table_layout
                .as_ref()
                .unwrap()
                .ruled
                .unwrap();
            assert!(row.first && row.last && matches!(row.kind, TableRowKind::Body { .. }));
        });
        for style in [EditorTableStyle::Source, EditorTableStyle::Ruled] {
            editor.update(view, |e, cx| e.set_table_style(style, cx));
            view.run_until_parked();
            view.read(|cx| {
                let e = editor.read(cx);
                let row = e.hit_rows.iter().find(|r| r.line.0 == 3).unwrap();
                assert_eq!(
                    row.table_layout.as_ref().unwrap().hides_glyph_at(0),
                    style == EditorTableStyle::Ruled
                );
                assert_eq!(e.selection(), selection);
                let snapshot = e.snapshot(cx);
                assert_eq!(
                    snapshot.copy_range(crate::document::ByteRange::new(0, snapshot.len_bytes())),
                    source
                );
                assert!(!session.read(cx).is_dirty());
            });
        }
    }
}

#[gpui::test]
fn unformatted_tables_keep_source_spacing_without_wrapping(cx: &mut gpui::TestAppContext) {
    use crate::document::ByteRange;

    cx.update(crate::editor::init);
    for path in ["catalog.org", "catalog.md"] {
        let rule = if path.ends_with("org") {
            "|-----+-----+-----|"
        } else {
            "|-----|-----|-----|"
        };
        let source = format!(
            "| Key | Name | Link |\n{rule}\n| one | 星际观测记录 | [[https://example.net/guide][Help]] |\n| two | 草木调查手册 | Index |\n"
        );
        let session = cx
            .new(|_| DocumentSession::from_utf8(path.into(), source.as_bytes().to_vec()).unwrap());
        let (editor, view) = cx.add_window_view(|_, cx| SemanticEditor::new(session.clone(), cx));
        editor.update(view, |editor, cx| {
            editor.set_table_style(crate::settings::EditorTableStyle::Source, cx)
        });
        for width in [1200., 470.] {
            view.simulate_resize(gpui::size(px(width), px(600.)));
            view.run_until_parked();
            view.read(|cx| {
                let editor = editor.read(cx);
                let mut boundaries = Vec::new();
                for row in editor.hit_rows.iter().filter(|row| row.line.0 < 4) {
                    let table = row.table_layout.as_ref().unwrap();
                    assert_eq!(table.visual_rows, 1);
                    let mut x = px(0.);
                    for fragment in &table.fragments {
                        assert_eq!(fragment.x, x, "native spacing on row {}", row.line.0);
                        x += fragment.layout.width();
                    }
                    boundaries.push(table.column_widths.clone());
                }
                assert_eq!(boundaries.len(), 4);
                assert_ne!(boundaries[0], boundaries[2]);
                let document = session.read(cx);
                assert!(!document.is_dirty());
                assert_eq!(
                    document
                        .snapshot()
                        .copy_range(ByteRange::new(0, source.len() as u64)),
                    source
                );
            });
        }
    }
}

#[gpui::test]
fn table_metrics_cache_tracks_display_options_before_the_next_frame(cx: &mut gpui::TestAppContext) {
    cx.update(crate::editor::init);
    let session = cx.new(|_| {
        DocumentSession::from_utf8("metrics.org".into(), b"| *Label* | Value |\n".to_vec()).unwrap()
    });
    let (editor, view) = cx.add_window_view(|_, cx| SemanticEditor::new(session, cx));
    view.run_until_parked();
    view.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            let snapshot = editor.snapshot(cx);
            let options = editor.display_options(editor.session.read(cx).syntax_path(), &snapshot);
            let columns = editor
                .table_columns(
                    &snapshot,
                    crate::document::LineIndex(0),
                    crate::document::DocumentFormat::Org,
                )
                .unwrap();
            let measure = |options| {
                editor.table_column_metrics(
                    &snapshot,
                    &columns,
                    crate::typography::table_font(),
                    px(editor.font_size_px()),
                    window.text_system(),
                    options,
                )
            };
            let hidden = measure(options);
            let mut shown_options = options;
            shown_options.hide_emphasis_markers = false;
            let shown = measure(shown_options);
            assert!(shown.natural_widths[0] > hidden.natural_widths[0]);
        });
    });
}

#[gpui::test]
fn editor_table_entities_display_data_and_preserve_columns_caret_and_undo(
    cx: &mut gpui::TestAppContext,
) {
    use crate::document::{ByteOffset, ByteRange, Selection};
    cx.update(crate::editor::init);
    let cases = [
        (r"a\vert{}b", "a|b"),
        (r"\nbsp{}padded\nbsp{}", " padded "),
        (r"《示例：A12》\nbsp{}", "《示例：A12》 "),
        (
            "用于测试列宽的较长中文示例文本",
            "用于测试列宽的较长中文示例文本",
        ),
        (r"=\nbsp{}= \unknown{}", r"\nbsp{} \unknown{}"),
        (
            r"\ast{}粗体\ast{} \under{}下划线\under{} \equal{}原样\equal{} \tilde{}代码\tilde{}",
            "*粗体* _下划线_ =原样= ~代码~",
        ),
        (
            r"[\zwnj{}[\zwnj{}file:demo]\zwnj{}[\zwnj{}链接形态]\zwnj{}]\zwnj{}",
            "[[file:demo][链接形态]]",
        ),
    ];
    let mut source = "| value | next |\n|-+-|\n".to_owned();
    for (encoded, _) in cases {
        source.push_str(&format!("| {encoded} | tail |\n"));
    }
    let session = cx.new(|_| {
        DocumentSession::from_utf8("results.org".into(), source.as_bytes().to_vec()).unwrap()
    });
    let (editor, view) = cx.add_window_view(|_, cx| SemanticEditor::new(session, cx));
    view.simulate_resize(gpui::size(px(1500.), px(1000.)));
    view.run_until_parked();
    view.read(|cx| {
        let editor = editor.read(cx);
        for (index, (_, expected)) in cases.iter().enumerate() {
            let row = editor
                .hit_rows
                .iter()
                .find(|row| row.line.0 == index as u64 + 2)
                .unwrap();
            let table = row
                .table_layout
                .as_ref()
                .expect("entities must use source-aware table shaping");
            let cells = table
                .fragments
                .iter()
                .filter(|fragment| !fragment.delimiter)
                .collect::<Vec<_>>();
            assert_eq!(cells.len(), 2);
            assert_eq!(
                cells[0]
                    .layout
                    .text
                    .replace('\u{200c}', "")
                    .replace('\u{a0}', " "),
                format!(" {expected} ")
            );
            assert_eq!(cells[1].layout.text.as_ref(), " tail ");
        }
        assert!(
            editor.link_hits.is_empty(),
            "entity display must not activate data-shaped links"
        );
        let row = editor.hit_rows.iter().find(|row| row.line.0 == 2).unwrap();
        let local = row.display.text.find(r"\vert{}").unwrap() + r"\vert{}".len();
        let table = row.table_layout.as_ref().unwrap();
        let position = table.position_for_index(local, row.line_height);
        assert_eq!(
            table.closest_index_for_position(position, row.line_height),
            local
        );
        let snapshot = editor.snapshot(cx);
        assert_eq!(
            snapshot.copy_range(ByteRange::new(0, snapshot.len_bytes())),
            source
        );
    });
    let offset = source.find(r"\vert{}").unwrap() + r"\vert{}".len();
    editor.update(view, |editor, cx| {
        editor.set_selection(Selection::caret(ByteOffset(offset as u64)), cx)
    });
    view.simulate_keystrokes("x");
    view.run_until_parked();
    view.read(|cx| {
        let snapshot = editor.read(cx).snapshot(cx);
        assert_eq!(
            snapshot.copy_range(ByteRange::new(0, snapshot.len_bytes())),
            source.replacen(r"a\vert{}b", r"a\vert{}xb", 1)
        );
    });
    view.simulate_keystrokes("cmd-z");
    view.run_until_parked();
    view.read(|cx| {
        let snapshot = editor.read(cx).snapshot(cx);
        assert_eq!(
            snapshot.copy_range(ByteRange::new(0, snapshot.len_bytes())),
            source
        );
    });
    editor.update(view, |editor, cx| {
        assert!(editor.align_table_at_selection(cx));
    });
    view.run_until_parked();
    let aligned = view.read(|cx| {
        let editor = editor.read(cx);
        let snapshot = editor.snapshot(cx);
        let source = snapshot.copy_range(ByteRange::new(0, snapshot.len_bytes()));
        for (line, (encoded, _)) in source.lines().skip(2).zip(cases) {
            let parsed =
                crate::document::table::parse_line(line, crate::document::DocumentFormat::Org);
            assert_eq!(&line[parsed.cells[0].text_range.clone()], encoded);
        }
        let mut expected = None;
        for row in editor.hit_rows.iter() {
            let Some(table) = &row.table_layout else {
                continue;
            };
            let widths = table
                .fragments
                .iter()
                .filter(|fragment| fragment.delimiter)
                .map(|fragment| fragment.x)
                .collect::<Vec<_>>();
            if let Some(expected) = &expected {
                assert_eq!(
                    &widths, expected,
                    "displayed columns must align: {:?}",
                    row.display.text
                );
            } else {
                expected = Some(widths);
            }
        }
        source
    });
    view.simulate_keystrokes("tab");
    view.run_until_parked();
    view.read(|cx| {
        let snapshot = editor.read(cx).snapshot(cx);
        assert_eq!(
            snapshot.copy_range(ByteRange::new(0, snapshot.len_bytes())),
            aligned
        );
    });
}

#[gpui::test]
fn projected_table_cells_share_column_boundaries_across_rows(cx: &mut gpui::TestAppContext) {
    use crate::command::OrgDisplayFeature;
    use crate::document::ByteRange;

    cx.update(crate::editor::init);
    for (original, expected_cells) in [
        (
            "| Kind | Notation | End |\n|------+----------+-----|\n| Orbit | \\beta{} | stop |\n| Ratio | m\\vert{}n | tail |\n| Plain | =\\beta{}= | text |\n",
            ["Ratio", "m|n", "tail"],
        ),
        (
            "| Reference | Count | Comment |\n|-----------+-------+---------|\n| [[https://example.net/catalog/handbook][目录😀]] | 9 | One |\n| [[https://example.net/catalog/appendix][Appendix]] | \\alpha{} | Another |\n",
            ["Appendix", "α", "Another"],
        ),
    ] {
        let session = cx.new(|_| {
            DocumentSession::from_utf8("columns.org".into(), original.as_bytes().to_vec()).unwrap()
        });
        let (editor, view) = cx.add_window_view(|_, cx| SemanticEditor::new(session.clone(), cx));
        view.simulate_resize(gpui::size(px(1800.), px(900.)));
        view.run_until_parked();
        view.read(|cx| {
            let row = editor
                .read(cx)
                .hit_rows
                .iter()
                .find(|row| row.line.0 == 3)
                .unwrap();
            let table = row.table_layout.as_ref().unwrap();
            let cells = table
                .fragments
                .iter()
                .filter(|fragment| !fragment.delimiter)
                .map(|fragment| fragment.layout.text.trim())
                .collect::<Vec<_>>();
            assert_eq!(cells, expected_cells);
        });

        let assert_columns = |view: &gpui::VisualTestContext| {
            view.read(|cx| {
                let editor = editor.read(cx);
                let mut expected = None;
                for row in editor
                    .hit_rows
                    .iter()
                    .filter(|row| row.table_layout.is_some())
                {
                    let table = row.table_layout.as_ref().unwrap();
                    let delimiters = table
                        .fragments
                        .iter()
                        .filter(|fragment| fragment.delimiter)
                        .map(|fragment| fragment.x)
                        .collect::<Vec<_>>();
                    assert_eq!(delimiters.len(), 4);
                    if let Some((positions, widths)) = &expected {
                        assert_eq!(
                            &delimiters, positions,
                            "table borders must align on source row {}",
                            row.line.0
                        );
                        assert_eq!(&table.column_widths, widths);
                    } else {
                        expected = Some((delimiters, table.column_widths.clone()));
                    }
                }
                assert!(expected.is_some());
            });
        };
        editor.update(view, |editor, cx| {
            assert!(editor.align_table_at_selection(cx))
        });
        view.run_until_parked();
        assert_columns(view);
        let aligned = view.read(|cx| {
            let snapshot = session.read(cx).snapshot();
            snapshot.copy_range(ByteRange::new(0, snapshot.len_bytes()))
        });
        for feature in [
            OrgDisplayFeature::Entities,
            OrgDisplayFeature::Entities,
            OrgDisplayFeature::DescriptiveLinks,
            OrgDisplayFeature::DescriptiveLinks,
            OrgDisplayFeature::EmphasisMarkers,
            OrgDisplayFeature::EmphasisMarkers,
        ] {
            editor.update(view, |editor, cx| editor.toggle_org_display(feature, cx));
            view.run_until_parked();
            assert_columns(view);
        }
        let entity = aligned
            .find("\\beta{}")
            .or_else(|| aligned.find("\\alpha{}"))
            .unwrap();
        editor.update(view, |editor, cx| {
            editor.set_selection(
                crate::document::Selection::caret(crate::document::ByteOffset(entity as u64 + 2)),
                cx,
            )
        });
        view.run_until_parked();
        assert_columns(view);
        if let Some(target) = aligned.find("catalog/handbook") {
            let range = ByteRange::new(
                target as u64,
                target as u64 + "catalog/handbook".len() as u64,
            );
            editor.update(view, |editor, cx| {
                editor.search_preview(std::sync::Arc::from([range]), Some(range), cx)
            });
            view.run_until_parked();
            assert_columns(view);
            editor.update(view, |editor, cx| editor.search_finish(true, cx));
            view.run_until_parked();
            assert_columns(view);
        }
        view.simulate_resize(gpui::size(px(470.), px(900.)));
        view.run_until_parked();
        assert_columns(view);
        view.read(|cx| {
            let snapshot = session.read(cx).snapshot();
            assert_eq!(
                snapshot.copy_range(ByteRange::new(0, snapshot.len_bytes())),
                aligned
            );
        });
    }
}

#[gpui::test]
fn ruled_column_widths_match_the_displayed_tab_stops(cx: &mut gpui::TestAppContext) {
    cx.update(crate::editor::init);
    let source = "| A | B |\n|---+---|\n|树\tmarker|x|\n\n| A | B |\n|---+---|\n|树 marker|x|";
    let session = cx.new(|_| {
        DocumentSession::from_utf8("tabs.org".into(), source.as_bytes().to_vec()).unwrap()
    });
    let (editor, view) = cx.add_window_view(|_, cx| SemanticEditor::new(session, cx));
    view.run_until_parked();
    editor.read_with(view, |editor, _| {
        let body = |line| {
            editor
                .hit_rows
                .iter()
                .find(|row| row.line.0 == line)
                .unwrap()
        };
        assert_eq!(body(2).display.text, body(6).display.text);
        assert_eq!(
            body(2).table_layout.as_ref().unwrap().column_widths,
            body(6).table_layout.as_ref().unwrap().column_widths
        );
    });
}

#[gpui::test]
fn faint_dividers_separate_adjacent_body_rows_once_across_all_columns(
    cx: &mut gpui::TestAppContext,
) {
    use crate::editor::table_layout::TableRuleInk;

    cx.update(crate::editor::init);
    for (path, rule) in [("catalog.org", "|---+---|"), ("catalog.md", "|---|---|")] {
        let text = format!(
            "Notes\n| Kind | Description |\n{rule}\n| One | Short |\n| Two | {} |\n| Three | End |\n\n| Group | Value |\n{rule}\n| Four | New table |\n| Five | End |",
            "wrapped text ".repeat(12)
        );
        let session =
            cx.new(|_| DocumentSession::from_utf8(path.into(), text.into_bytes()).unwrap());
        let (editor, view) = cx.add_window_view(|_, cx| SemanticEditor::new(session, cx));
        view.simulate_resize(gpui::size(px(460.), px(950.)));
        view.run_until_parked();
        editor.read_with(view, |editor, _| {
            let mut divided = Vec::new();
            for hit in editor.hit_rows.iter() {
                let Some(table) = &hit.table_layout else {
                    continue;
                };
                let origin = gpui::point(hit.text_origin_x, hit.origin_y);
                table.ruled.unwrap().rules(
                    table,
                    origin,
                    hit.visible_top..hit.visible_bottom,
                    hit.line_height,
                    |bounds, ink| {
                        if ink != TableRuleInk::BodyDivider {
                            return;
                        }
                        divided.push(hit.line.0);
                        let mut edges = table.rule_centers(hit.text_origin_x);
                        assert_eq!(
                            (bounds.left(), bounds.right()),
                            (edges.next().unwrap(), edges.next_back().unwrap())
                        );
                        assert_eq!(bounds.top(), hit.origin_y);
                        assert_eq!(bounds.size.height, px(1.));
                        if hit.line.0 == 4 {
                            assert!(table.visual_rows > 1);
                        }
                    },
                );
            }
            assert_eq!(divided, [4, 5, 10], "{path}");
        });
    }
}

#[test]
fn org_explicit_rules_replace_body_dividers_and_headerless_tables_start_cleanly() {
    use crate::document::{DocumentFormat, LineIndex};
    use crate::editor::org_commands::table_columns;
    let snapshot =
        DocumentSnapshot::from_utf8(b"| Label |\n|---|\n| A |\n|---|\n| B |\n| C |".to_vec())
            .unwrap();
    let table = table_columns(&snapshot, 4, DocumentFormat::Org).unwrap();
    assert_eq!(
        table.row_kind(LineIndex(4)),
        TableRowKind::Body {
            follows_body: false
        }
    );
    assert_eq!(
        table.row_kind(LineIndex(5)),
        TableRowKind::Body { follows_body: true }
    );
    let snapshot = DocumentSnapshot::from_utf8(b"| A |\n| B |".to_vec()).unwrap();
    let table = table_columns(&snapshot, 1, DocumentFormat::Org).unwrap();
    assert!(table.header_lines().is_empty());
    assert_eq!(
        table.row_kind(LineIndex(0)),
        TableRowKind::Body {
            follows_body: false
        }
    );
    assert_eq!(
        table.row_kind(LineIndex(1)),
        TableRowKind::Body { follows_body: true }
    );
}

#[gpui::test]
fn sticky_table_header_tracks_viewport_and_leaves_with_last_row(cx: &mut gpui::TestAppContext) {
    cx.update(crate::editor::init);
    for (path, rule) in [("plants.org", "|---+---|"), ("plants.md", "|---|---|")] {
        let source = format!(
            "Notes\n| Tree | Habitat |\n{rule}\n{}\n{}\n{}",
            "| Oak | Forest |\n".repeat(30),
            "| Elm | Park |\n".repeat(20),
            "Paragraph\n".repeat(50)
        );
        let session =
            cx.new(|_| DocumentSession::from_utf8(path.into(), source.into_bytes()).unwrap());
        let (editor, view) = cx.add_window_view(|_, cx| SemanticEditor::new(session, cx));
        view.simulate_resize(gpui::size(px(620.), px(400.)));
        view.run_until_parked();
        assert!(view.debug_bounds("sticky-table-header").is_none());
        let header_height = editor.read_with(view, |e, _| {
            let header = e.hit_rows.iter().find(|r| r.line.0 == 1).unwrap();
            let separator = e.hit_rows.iter().find(|r| r.line.0 == 2).unwrap();
            let layout = separator.table_layout.as_ref().unwrap();
            let mut line_bottom = None;
            layout.ruled.unwrap().rules(
                layout,
                gpui::point(separator.text_origin_x, separator.origin_y),
                separator.visible_top..separator.visible_bottom,
                separator.line_height,
                |bounds, _| {
                    if bounds.size.width > bounds.size.height {
                        line_bottom = Some(bounds.bottom());
                    }
                },
            );
            line_bottom.unwrap() - header.visible_top
        });
        let scroll_to = |view: &mut gpui::VisualTestContext, line, offset| {
            editor.update(view, |e, cx| {
                e.scroll_y = e.display_map.line_start_y(line) + offset;
                cx.notify();
            });
            view.run_until_parked();
            view.debug_bounds("sticky-table-header")
        };
        let pinned = scroll_to(view, 10, 0.).unwrap();
        assert_eq!(pinned.size.height, header_height, "{path}");
        let below = gpui::point(
            pinned.left() + pinned.size.width * 0.25,
            pinned.bottom() + px(1.),
        );
        let expected_line = editor.read_with(view, |e, _| {
            e.hit_rows
                .iter()
                .find(|r| r.visible_top <= below.y && below.y < r.visible_bottom)
                .unwrap()
                .line
        });
        view.simulate_click(below, Modifiers::default());
        editor.read_with(view, |e, cx| {
            assert_eq!(
                e.snapshot(cx).line_index_at(e.selection.head()).unwrap(),
                expected_line
            );
        });
        let leaving = scroll_to(view, 32, 6.).unwrap();
        assert!(leaving.top() < pinned.top());
        assert!(scroll_to(view, 33, 0.).is_none());
        assert!(scroll_to(view, 40, 0.).is_none());

        // Keyboard editing near the top must keep the active cell visible.
        view.update(|window, cx| {
            editor.update(cx, |e, cx| {
                e.focus_handle.focus(window, cx);
                let start = e
                    .snapshot(cx)
                    .line_content_range(crate::document::LineIndex(10))
                    .unwrap()
                    .start;
                e.set_selection(crate::document::Selection::caret(start), cx);
                e.scroll_y = e.display_map.line_start_y(10);
                cx.notify();
            });
        });
        view.run_until_parked();
        assert!(view.debug_bounds("sticky-table-header").is_none());
    }
}
