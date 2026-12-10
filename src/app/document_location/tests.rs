use super::*;
use gpui::{EntityInputHandler, TestAppContext, VisualTestContext};

fn saved_workspace(
    cx: &mut TestAppContext,
) -> (
    tempfile::TempDir,
    Entity<WorkspaceWindow>,
    &mut VisualTestContext,
) {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("Journal.org");
    std::fs::write(&path, "* Journal").unwrap();
    std::fs::create_dir(temp.path().join("archive")).unwrap();
    std::fs::write(temp.path().join("archive/日记.md"), "# Notes").unwrap();
    std::fs::write(temp.path().join(".hidden"), "").unwrap();
    std::fs::write(temp.path().join("diagram.pdf"), "").unwrap();
    cx.update(crate::editor::init);
    let (w, cx) = cx.add_window_view(|_, _| WorkspaceWindow::with_split_layout(false));
    w.update(cx, |w, cx| w.open(path, cx));
    cx.run_until_parked();
    (temp, w, cx)
}

fn click_title(cx: &mut VisualTestContext) {
    let title = cx.debug_bounds("document-titlebar-filename").unwrap();
    cx.simulate_click(title.center(), Modifiers::default());
    cx.run_until_parked();
    assert!(cx.debug_bounds("document-location-input").is_some());
}

fn advance_frame(cx: &mut VisualTestContext, ms: u64) {
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(ms));
    cx.update(|window, app| window.simulate_next_frame(app));
    cx.run_until_parked();
}

#[gpui::test]
fn shortcut_opens_the_path_in_both_panes_and_preserves_edits(cx: &mut TestAppContext) {
    cx.update(|cx| {
        cx.bind_keys([gpui::KeyBinding::new(
            "cmd-l",
            super::ShowDocumentLocation,
            Some(crate::preview::DOCUMENT_WORKSPACE_KEY_CONTEXT),
        )])
    });
    let (_temp, w, cx) = saved_workspace(cx);
    for reading in [false, true] {
        w.update(cx, |w, cx| {
            if reading {
                w.show_reading(cx);
            } else {
                w.show_editor(cx);
            }
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("cmd-l");
        cx.run_until_parked();
        let input = w.read_with(cx, |w, cx| {
            let input = &w.document_location.as_ref().unwrap().input;
            let field = input.read(cx);
            assert_eq!(field.selection, field.text.len()..field.text.len());
            input.clone()
        });
        cx.simulate_input(".bak");
        cx.simulate_keystrokes("cmd-a cmd-l");
        w.read_with(cx, |w, cx| {
            assert_eq!(&w.document_location.as_ref().unwrap().input, &input);
            let field = input.read(cx);
            assert!(field.text.ends_with("Journal.org.bak"));
            assert_eq!(field.selection, 0..field.text.len());
        });
        cx.simulate_keystrokes("escape");
        advance_frame(cx, 180);
        assert!(!w.read_with(cx, |w, _| w.location_is_open()));
    }
}

#[gpui::test]
fn path_reveal_can_reverse_and_accept_input_before_settling(cx: &mut TestAppContext) {
    let (_temp, workspace, cx) = saved_workspace(cx);
    let title = cx.debug_bounds("document-titlebar-filename").unwrap();
    click_title(cx);
    let field = |cx: &mut VisualTestContext| cx.debug_bounds("document-location-field").unwrap();
    let list = |cx: &mut VisualTestContext| cx.debug_bounds("document-location-list").unwrap();
    let start = field(cx);
    assert_eq!(start.size.width, title.size.width);
    assert_eq!(list(cx).size.height, gpui::px(0.));
    advance_frame(cx, 60);
    let partial = list(cx);
    assert!(partial.size.height > gpui::px(0.));
    assert!(field(cx).size.width > start.size.width);
    cx.simulate_keystrokes("escape");
    assert!(!workspace.read_with(cx, |w, _| w.location_is_open()));
    assert!(cx.debug_bounds("document-location-input").is_none());
    advance_frame(cx, 12);
    assert!(list(cx).size.height < partial.size.height);
    let returning = field(cx);
    click_title(cx);
    assert!((field(cx).size.width - returning.size.width).abs() < gpui::px(2.));
    cx.simulate_input(".bak");
    cx.run_until_parked();
    workspace.read_with(cx, |w, cx| {
        let location = w.document_location.as_ref().unwrap();
        assert!(location.input.read(cx).text.ends_with("/Journal.org.bak"));
        assert!(location.transition.is_none());
    });
    cx.simulate_keystrokes("escape");
    advance_frame(cx, 125);
    assert!(cx.debug_bounds("document-location-field").is_none());
}

#[gpui::test]
fn hidden_candidates_do_not_intercept_clicks_during_reveal(cx: &mut TestAppContext) {
    let (temp, workspace, cx) = saved_workspace(cx);
    click_title(cx);
    advance_frame(cx, 35);
    let clip = cx.debug_bounds("document-location-list").unwrap();
    assert!(clip.size.height < gpui::px(28.));
    cx.simulate_click(
        gpui::point(clip.center().x, clip.top() + gpui::px(50.)),
        Modifiers::default(),
    );
    cx.run_until_parked();
    workspace.read_with(cx, |w, cx| {
        assert!(!w.location_is_open());
        assert_eq!(
            w.document_path(cx),
            Some(temp.path().join("Journal.org").as_path())
        );
    });
}

#[gpui::test]
fn composing_during_opening_anchors_input_without_committing_the_query(cx: &mut TestAppContext) {
    let (_temp, workspace, cx) = saved_workspace(cx);
    click_title(cx);
    let input = workspace.read_with(cx, |w, _| {
        w.document_location.as_ref().unwrap().input.clone()
    });
    cx.update(|window, app| {
        input.update(app, |input, cx| {
            input.replace_and_mark_text_in_range(None, "林", Some(1..1), window, cx);
        })
    });
    advance_frame(cx, 8);
    workspace.read_with(cx, |w, cx| {
        let location = w.document_location.as_ref().unwrap();
        assert!(location.transition.is_none());
        assert!(input.read(cx).is_composing());
        assert!(location.query.is_empty());
    });
}

#[gpui::test]
fn title_location_browses_completes_and_opens_real_siblings(cx: &mut TestAppContext) {
    let (temp, w, cx) = saved_workspace(cx);
    click_title(cx);
    w.read_with(cx, |w, cx| {
        let s = w.document_location.as_ref().unwrap();
        let input = s.input.read(cx);
        assert_eq!(input.text, display_path(&temp.path().join("Journal.org")));
        assert_eq!(input.selection, input.text.len()..input.text.len());
        assert_eq!(
            s.candidates[s.selected].display_name.as_ref(),
            "Journal.org"
        );
        assert_eq!(s.candidates.len(), 4);
        assert_eq!(&*s.candidates[0].display_name, "archive");
        assert!(s.candidates.iter().any(|e| e.metadata.hidden));
    });
    cx.simulate_keystrokes("ctrl-h");
    cx.simulate_input("AR");
    cx.simulate_keystrokes("tab");
    cx.run_until_parked();
    w.read_with(cx, |w, cx| {
        let s = w.document_location.as_ref().unwrap();
        assert!(s.input.read(cx).text.ends_with("/archive/"));
        assert_eq!(s.candidates.len(), 1);
        assert_eq!(&*s.candidates[0].display_name, "日记.md");
        assert_eq!(
            w.document_path(cx),
            Some(temp.path().join("Journal.org").as_path())
        );
    });
    cx.simulate_keystrokes("ctrl-h");
    cx.run_until_parked();
    w.read_with(cx, |w, _| {
        assert_eq!(w.document_location.as_ref().unwrap().directory, temp.path())
    });
    cx.simulate_input("ar");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    cx.simulate_keystrokes("tab");
    cx.run_until_parked();
    w.read_with(cx, |w, cx| {
        assert!(
            w.document_location
                .as_ref()
                .unwrap()
                .input
                .read(cx)
                .text
                .ends_with("/archive/日记.md")
        )
    });
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    w.read_with(cx, |w, cx| {
        assert!(w.document_location.is_none());
        assert_eq!(
            w.document_path(cx),
            Some(temp.path().join("archive/日记.md").as_path())
        );
    });
}

#[gpui::test]
fn title_location_keeps_document_on_empty_unsupported_and_cancel(cx: &mut TestAppContext) {
    let (temp, w, cx) = saved_workspace(cx);
    click_title(cx);
    cx.simulate_keystrokes("ctrl-h");
    cx.simulate_input("diagram");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    w.read_with(cx, |w, _| {
        assert!(w.document_location.as_ref().unwrap().unsupported)
    });
    cx.simulate_keystrokes("cmd-a");
    cx.simulate_input("missing/sub/");
    cx.run_until_parked();
    let input = w.read_with(cx, |w, _| {
        let s = w.document_location.as_ref().unwrap();
        assert!(s.candidates.is_empty());
        assert!(w.file_manager.directories().error(&s.directory).is_some());
        s.input.clone()
    });
    cx.update(|window, app| {
        input.update(app, |i, cx| {
            i.replace_and_mark_text_in_range(None, "文", Some(1..1), window, cx)
        })
    });
    cx.simulate_keystrokes("enter");
    assert!(w.read_with(cx, |w, _| w.document_location.is_some()));
    cx.update(|window, app| input.update(app, |i, cx| i.unmark_text(window, cx)));
    for _ in 0..2 {
        cx.update(|window, app| window.simulate_next_frame(app));
        cx.run_until_parked();
    }
    cx.simulate_keystrokes("escape");
    advance_frame(cx, 125);
    w.read_with(cx, |w, cx| {
        assert!(w.document_location.is_none());
        assert_eq!(
            w.document_path(cx),
            Some(temp.path().join("Journal.org").as_path())
        );
    });
}

#[gpui::test]
fn directory_refresh_drops_feedback_for_a_removed_selection(cx: &mut TestAppContext) {
    let (temp, w, cx) = saved_workspace(cx);
    click_title(cx);
    cx.simulate_keystrokes("ctrl-h");
    cx.simulate_input("diagram");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(w.read_with(cx, |w, _| w.document_location.as_ref().unwrap().unsupported));

    std::fs::remove_file(temp.path().join("diagram.pdf")).unwrap();
    std::fs::write(temp.path().join("diagrams.org"), "* Diagrams").unwrap();
    w.update(cx, |w, cx| {
        w.request_file_directory(temp.path().to_owned(), true, cx)
    });
    cx.run_until_parked();
    w.read_with(cx, |w, _| {
        let location = w.document_location.as_ref().unwrap();
        assert!(!location.unsupported);
        assert!(location.explicit_selection.is_none());
        assert_eq!(
            &*location.candidates[location.selected].display_name,
            "diagrams.org"
        );
    });
}

#[gpui::test]
fn title_location_mouse_enters_directory_and_opens_file(cx: &mut TestAppContext) {
    let (temp, w, cx) = saved_workspace(cx);
    click_title(cx);
    cx.simulate_keystrokes("ctrl-h");
    cx.run_until_parked();
    w.read_with(cx, |w, cx| {
        let s = w.document_location.as_ref().unwrap();
        assert_eq!(
            s.input.read(cx).text,
            format!("{}/", display_path(temp.path()))
        );
    });
    for _ in 0..2 {
        let bounds = cx.debug_bounds("document-location-list").unwrap();
        cx.simulate_click(
            gpui::point(bounds.right() - gpui::px(16.), bounds.top() + gpui::px(16.)),
            Modifiers::default(),
        );
        cx.run_until_parked();
    }
    w.read_with(cx, |w, cx| {
        assert!(w.document_location.is_none());
        assert_eq!(
            w.document_path(cx),
            Some(temp.path().join("archive/日记.md").as_path())
        );
    });
}

#[test]
fn segment_deletion_obeys_selection_utf8_and_root() {
    for (text, selection, expected) in [
        ("/", 1..1, "/"),
        ("/α/β/end", 6..6, "/α//end"),
        ("/α/β/end", 7..7, "/α/end"),
        ("one/two", 4..7, "one/"),
        ("prefix", 3..3, "fix"),
    ] {
        let (range, replacement) = preceding_segment(text, selection);
        let mut result = text.to_owned();
        result.replace_range(range, &replacement);
        assert_eq!(result, expected);
    }
}

#[test]
fn filename_ranking_preserves_literal_names_and_directory_order_for_ties() {
    let names = [
        "A-B-C",
        "ABC",
        "abc",
        "abc-extra",
        "xabc",
        "项目日报",
        " abc ",
    ];
    let entries = names
        .map(|name| Arc::new(FileEntry::directory(name.into())))
        .into();
    let matches = |query| {
        matching_entries(&entries, query)
            .iter()
            .map(|e| e.display_name.to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        matches("abc"),
        ["abc", "ABC", "abc-extra", "xabc", " abc ", "A-B-C"]
    );
    assert_eq!(matches("ABC")[0], "ABC");
    assert_eq!(matches(" abc "), [" abc "]);
    assert_eq!(matches("项报"), ["项目日报"]);
    assert!(matches("报项").is_empty());
}

#[gpui::test]
fn wide_path_field_grows_with_the_window_and_appends_at_the_caret(cx: &mut TestAppContext) {
    let (_temp, workspace, cx) = saved_workspace(cx);
    cx.simulate_resize(gpui::size(gpui::px(1000.), gpui::px(500.)));
    click_title(cx);
    advance_frame(cx, 175);
    let input_width = cx
        .debug_bounds("document-location-input")
        .unwrap()
        .size
        .width;
    assert!(input_width > gpui::px(410.));
    cx.simulate_resize(gpui::size(gpui::px(1300.), gpui::px(500.)));
    cx.run_until_parked();
    let input = cx.debug_bounds("document-location-input").unwrap();
    assert_eq!(input.size.width, input_width + gpui::px(300.));
    let list = cx.debug_bounds("document-location-list").unwrap();
    let leading = cx.debug_bounds("document-titlebar-agenda-toggle").unwrap();
    let trailing = cx.debug_bounds("document-titlebar-export-toggle").unwrap();
    assert!(list.left() >= leading.right() && list.right() <= trailing.left());
    cx.simulate_input(".bak");
    workspace.read_with(cx, |w, cx| {
        let location = w.document_location.as_ref().unwrap();
        let text = &location.input.read(cx).text;
        assert!(text.ends_with("/Journal.org.bak"));
    });
}

#[gpui::test]
fn narrow_title_location_completes_dotfiles_and_fuzzy_folders(cx: &mut TestAppContext) {
    let (temp, w, cx) = saved_workspace(cx);
    cx.simulate_resize(gpui::size(gpui::px(320.), gpui::px(500.)));
    cx.run_until_parked();
    click_title(cx);
    advance_frame(cx, 175);
    let panel = cx.debug_bounds("document-location-list").unwrap();
    let input = cx.debug_bounds("document-location-input").unwrap();
    assert!(input.size.width >= gpui::px(160.));
    assert!(panel.size.width >= gpui::px(300.));
    assert!(input.left() >= gpui::px(crate::app::TITLEBAR_LEADING_INSET));
    assert!(panel.left() >= gpui::px(0.) && panel.right() <= gpui::px(320.));
    cx.simulate_keystrokes("ctrl-h");
    cx.simulate_input(".");
    cx.simulate_keystrokes("tab");
    cx.run_until_parked();
    w.read_with(cx, |w, cx| {
        assert!(
            w.document_location
                .as_ref()
                .unwrap()
                .input
                .read(cx)
                .text
                .ends_with("/.hidden")
        )
    });
    cx.simulate_keystrokes("ctrl-h");
    cx.simulate_input("RCHV");
    cx.simulate_keystrokes("tab");
    cx.run_until_parked();
    w.read_with(cx, |w, _| {
        assert_eq!(
            w.document_location.as_ref().unwrap().directory,
            temp.path().join("archive")
        )
    });
}

#[cfg(unix)]
#[gpui::test]
fn pasted_symlink_parent_opens_file_from_the_resolved_directory(cx: &mut TestAppContext) {
    let (temp, w, cx) = saved_workspace(cx);
    let physical = temp.path().join("physical");
    std::fs::create_dir_all(physical.join("child")).unwrap();
    std::os::unix::fs::symlink(physical.join("child"), temp.path().join("alias")).unwrap();
    std::fs::write(physical.join("Journal.org"), "* Different document").unwrap();
    click_title(cx);
    cx.simulate_keystrokes("cmd-a");
    cx.simulate_input("alias/../Journal.org");
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    w.read_with(cx, |w, cx| {
        assert_eq!(
            w.document_path(cx).unwrap().canonicalize().unwrap(),
            physical.join("Journal.org").canonicalize().unwrap()
        )
    });
}

#[gpui::test]
fn moving_the_location_selection_keeps_the_current_and_background_files_marked(
    cx: &mut TestAppContext,
) {
    let (temp, w, cx) = saved_workspace(cx);
    let first = temp.path().join("Journal.org");
    let second = temp.path().join("Outline.md");
    std::fs::write(&second, "# Outline").unwrap();
    let repo = git2::Repository::init(temp.path()).unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new("Outline.md")).unwrap();
    index.write().unwrap();
    w.update(cx, |w, cx| w.open(second.clone(), cx));
    cx.run_until_parked();
    click_title(cx);
    cx.simulate_keystrokes("up");
    cx.run_until_parked();
    w.read_with(cx, |w, cx| {
        let location = w.document_location.as_ref().unwrap();
        assert_ne!(location.candidates[location.selected].path.as_ref(), second);
        let states = w.file_rows(cx);
        let background = states.status(&first, None);
        assert!(background.is_open() && !background.is_current());
        assert!(background.badge(None).is_none());
        assert!(
            background
                .label("Journal.org", w.language)
                .contains(w.language.text("files.git.untracked"))
        );
        let current = states.status(&second, None);
        assert!(current.is_open() && current.is_current());
        assert!(current.badge(None).is_some());
        assert_eq!(
            w.git_change(&second).unwrap().kind,
            crate::file_manager::git::Change::Added
        );
    });
}

#[cfg(unix)]
#[gpui::test]
fn directory_alias_keeps_current_dirty_and_background_file_marks(cx: &mut TestAppContext) {
    use crate::document::{
        ByteRange, DocumentCommand, EditOrigin, EditTransaction, Selection, TextEdit,
    };
    let (temp, w, cx) = saved_workspace(cx);
    let other = temp.path().join("Notes.md");
    std::fs::write(&other, "# Notes").unwrap();
    w.update(cx, |w, cx| w.open(other, cx));
    cx.run_until_parked();
    let document = w.read_with(cx, |w, _| w.document_session().unwrap().clone());
    document.update(cx, |doc, cx| {
        doc.edit(
            DocumentCommand::new(
                EditTransaction::new(
                    doc.revision(),
                    vec![TextEdit::new(ByteRange::new(0, 0), "Edit")],
                ),
                Selection::default(),
                Selection::default(),
                EditOrigin::Other,
            ),
            cx,
        )
        .unwrap();
    });
    let outside = tempfile::tempdir().unwrap();
    let alias = outside.path().join("linked");
    std::os::unix::fs::symlink(temp.path(), &alias).unwrap();
    std::os::unix::fs::symlink("Notes.md", temp.path().join("Shortcut.md")).unwrap();
    click_title(cx);
    cx.simulate_keystrokes("cmd-a");
    cx.simulate_input(&format!("{}/", alias.display()));
    cx.run_until_parked();
    w.read_with(cx, |w, cx| {
        let location = w.document_location.as_ref().unwrap();
        assert_eq!(location.directory, alias);
        let rows = w.file_rows(cx);
        let status = |name: &str| {
            let entry = location
                .candidates
                .iter()
                .find(|e| e.path.as_ref() == alias.join(name))
                .unwrap();
            rows.entry(entry)
        };
        let current = status("Notes.md");
        assert!(current.is_open() && current.is_current() && current.is_dirty());
        let link = status("Shortcut.md");
        assert!(link.is_open() && link.is_current() && link.is_dirty());
        let background = status("Journal.org");
        assert!(background.is_open() && !background.is_current() && !background.is_dirty());
        assert!(!status("diagram.pdf").is_open());
    });
}
