use super::*;

#[gpui::test]
fn dired_can_jump_to_the_last_row_and_restore_a_partial_row(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().canonicalize().unwrap();
    let child = root.join("child");
    std::fs::create_dir(&child).unwrap();
    for index in 0..96 {
        std::fs::write(root.join(format!("item-{index:02}.txt")), "").unwrap();
    }
    let (workspace, view) =
        cx.add_window_view(|_, _| WorkspaceWindow::with_settings(Default::default()));
    view.simulate_resize(gpui::size(px(900.), px(500.)));
    workspace.update(view, |workspace, cx| {
        workspace.open_file_manager(root.clone(), cx)
    });
    view.run_until_parked();
    let scroll = workspace.read_with(view, |workspace, _| {
        workspace.file_manager.dired_scroll.clone()
    });
    for width in [900., 720.] {
        view.simulate_resize(gpui::size(px(width), px(500.)));
        view.run_until_parked();
        let size = scroll.0.borrow().last_item_size.unwrap();
        // Parent entry, child directory, and the files, including off-screen rows.
        assert_eq!(size.contents.height, dired_row_height() * 98_usize);
        assert!(size.item.height < size.contents.height);
    }
    workspace.update(view, |workspace, cx| workspace.dired_move(i64::MAX, cx));
    view.run_until_parked();
    assert_eq!(scroll.is_scrolled_to_end(), Some(true));

    let offset = -(dired_row_height() * 25_usize + px(7.5));
    scroll
        .0
        .borrow()
        .base_handle
        .set_offset(point(px(0.), offset));
    workspace.update(view, |workspace, cx| {
        workspace.open_file_manager(child.clone(), cx)
    });
    view.run_until_parked();
    workspace.read_with(view, |workspace, _| {
        assert_eq!(workspace.file_manager.session().unwrap().directory(), child);
    });
    workspace.update(view, |workspace, cx| workspace.dired_history(false, cx));
    view.run_until_parked();
    workspace.read_with(view, |workspace, _| {
        assert_eq!(workspace.file_manager.session().unwrap().directory(), root);
        assert_eq!(
            workspace
                .file_manager
                .dired_scroll
                .0
                .borrow()
                .base_handle
                .offset()
                .y,
            offset
        );
    });
}
