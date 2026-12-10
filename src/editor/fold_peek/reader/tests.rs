use super::*;

#[gpui::test]
fn folded_tables_wrap_cells_and_render_rules_in_both_formats(cx: &mut gpui::TestAppContext) {
    cx.update(crate::editor::init);
    for (name, header, rule, record, code) in [
        (
            "a.org",
            "| Site | Sample path |",
            "|------+-------------|",
            "| 海岸 | =/archive/north/station/measurements/temperature.csv= |",
            "#+begin_src text\n| literal | pipes |\n#+end_src",
        ),
        (
            "a.md",
            "Site | Sample path",
            ":--- | ---:",
            "[海岸][site] | `/archive/north/station/measurements/temperature.csv`",
            "```text\n| literal | pipes |\n```",
        ),
    ] {
        let source = format!("{header}\n{rule}\n{record}\n\nNotes\n\n{code}\n\n[site]: coast.md");
        let snapshot = DocumentSnapshot::from_utf8(source.into_bytes()).unwrap();
        let range = ByteRange::new(0, snapshot.len_bytes());
        let reader = Rc::new(
            FoldReader::new(
                snapshot,
                range,
                name.into(),
                Default::default(),
                Default::default(),
            )
            .unwrap(),
        );
        let view = cx.add_empty_window();
        let space = size(AvailableSpace::MaxContent, AvailableSpace::MaxContent);
        view.draw(gpui::Point::default(), space, |window, cx| {
            let measure = |width, window: &mut Window, cx: &mut App| {
                (0..reader.count)
                    .map(|i| {
                        let (row, _) = reader.row(i, px(14.), px(width), window);
                        row.into_any_element().layout_as_root(space, window, cx)
                    })
                    .collect::<Vec<_>>()
            };
            let line_style = |n| {
                syntax::SparseEditorStyleSnapshot::query_lines(
                    &reader.path,
                    &reader.snapshot,
                    &[n],
                    &reader.syntax,
                )
                .snapshot
                .line(n)
                .unwrap()
                .clone()
            };
            let (header, _) = reader
                .shape_table_row(0, &line_style(0), px(14.), px(800.), window)
                .unwrap();
            let header_run = &header.painted_fragments().next().unwrap().0.preview_runs[0];
            assert_eq!(
                header_run.color,
                gpui::Hsla::from(rgb(current_theme().link))
            );
            assert_eq!(
                header_run.font.weight,
                crate::typography::table_font().weight
            );
            let (body, _) = reader
                .shape_table_row(2, &line_style(2), px(14.), px(800.), window)
                .unwrap();
            assert_eq!(
                body.painted_fragments()
                    .next()
                    .unwrap()
                    .0
                    .layout
                    .text
                    .trim(),
                "海岸"
            );
            let wide = measure(800., window, cx);
            let narrow = measure(220., window, cx);
            assert_eq!(wide[0].width, wide[2].width);
            assert_eq!(narrow[0].width, narrow[2].width);
            assert!(narrow[0].width <= px(220.));
            let fitted = measure(f32::from(narrow[0].width.ceil()), window, cx);
            assert_eq!(fitted[2], narrow[2], "measuring and painting should agree");
            assert!(narrow[1].height < narrow[0].height);
            assert!(
                narrow[2].height > wide[2].height,
                "{name} {narrow:?} {wide:?}"
            );
            assert_eq!(wide[7], narrow[7], "literal pipes in code remain verbatim");
            div()
        });
    }
}

#[gpui::test]
fn markdown_preview_honors_source_reveals_and_column_alignment(cx: &mut gpui::TestAppContext) {
    cx.update(crate::editor::init);
    let raw = "**Example**\n\n| A | B |\n| --- | --- |\n| p | q |\n\n";
    let source = format!("{raw}Heading | Heading | Heading\n---: | :---: | :---\nx | x | x");
    let snapshot = DocumentSnapshot::from_utf8(source.into_bytes()).unwrap();
    let range = ByteRange::new(0, snapshot.len_bytes());
    let reader = FoldReader::new(
        snapshot,
        range,
        "sample.md".into(),
        Default::default(),
        PeekTableSettings {
            reveals: vec![ByteRange::new(0, raw.len() as u64)],
            ..Default::default()
        },
    )
    .unwrap();
    let (start, line) = reader.row_projection(0);
    assert_eq!(
        reader
            .snapshot
            .markdown_index()
            .inline_for_row(start, &line, &reader.table_settings.reveals)
            .text,
        "**Example**"
    );
    let view = cx.add_empty_window();
    view.draw(
        gpui::Point::default(),
        size(AvailableSpace::MaxContent, AvailableSpace::MaxContent),
        |window, _| {
            let styles = syntax::SparseEditorStyleSnapshot::query_lines(
                &reader.path,
                &reader.snapshot,
                &[2, 8],
                &reader.syntax,
            );
            let table = |line| {
                reader.shape_table_row(
                    line as usize,
                    styles.snapshot.line(line).unwrap(),
                    px(14.),
                    px(600.),
                    window,
                )
            };
            assert!(table(2).is_none());
            let (visible, _) = table(8).unwrap();
            let offsets: Vec<_> = visible
                .painted_fragments()
                .zip(visible.delimiters())
                .map(|((cell, _), delimiter)| cell.x - delimiter.x)
                .collect();
            assert_eq!(offsets.len(), 3);
            assert!(
                offsets[0] > offsets[1] && offsets[1] > offsets[2],
                "{offsets:?}"
            );
            div()
        },
    );
}
