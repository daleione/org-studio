//! Scroll the real overview grid with a repeatable set of open documents.
use super::*;
use gpui::BenchAppContext;

pub fn bench_overview_grid(cx: &mut BenchAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut view = cx.add_empty_window();
    view.simulate_resize(size(px(900.), px(560.)));
    let workspace = view.update(|window, cx| {
        window.replace_root(cx, |_, cx| {
            let mut workspace = WorkspaceWindow::with_settings(Default::default());
            for index in 0..24 {
                let path = dir.path().join(format!("sample-{index}.org"));
                std::fs::write(
                    &path,
                    format!("* Section {index}\nA paragraph for the overview.\n"),
                )
                .unwrap();
                let loaded = crate::preview::load_workspace_document(path, false).unwrap();
                assert!(workspace.apply_load_result(0, Ok(loaded), cx));
            }
            workspace
        })
    });
    cx.run_until_idle();
    view.update(|window, cx| {
        workspace.update(cx, |w, cx| {
            w.open_file_overview(window, cx);
            // The grid benchmark starts after the entry transition.
            w.file_overview_tick_at(
                cx.background_executor().now() + Duration::from_secs(2),
                window,
                cx,
            );
        });
    });
    cx.run_until_idle();
    let mut scroll_down = false;
    cx.bench_renderer(workspace, |workspace, _, cx| {
        let grid = workspace
            .file_overview
            .session
            .as_ref()
            .expect("overview grid");
        assert!(grid.phase == Phase::Visible);
        scroll_down = !scroll_down;
        grid.scroll
            .set_offset(point(px(0.), px(if scroll_down { -120. } else { 0. })));
        cx.notify();
    });
}
