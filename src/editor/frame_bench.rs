//! Headless rendering of the production editor, including the native text system.
use super::*;
use gpui::BenchAppContext;
use std::sync::atomic::{AtomicBool, Ordering};

pub fn measure(cx: &mut BenchAppContext, fold: bool) {
    cx.update(init);
    let mut view = cx.add_empty_window();
    view.simulate_resize(gpui::size(px(640.), px(480.)));
    let editor = view.update(|window, cx| {
        let source = format!("* Samples\n| Item | Notes |\n|------+-------|\n{}\n* Next section\n",
            "| Sample | A repeated table cell with enough text to wrap across several visual rows in the editor. |\n".repeat(16));
        let session = cx.new(|_| DocumentSession::from_utf8("samples.org".into(), source.into_bytes()).unwrap());
        window.replace_root(cx, |_, cx| {
            let mut editor = SemanticEditor::new(session, cx);
            editor.set_soft_wrap(true, cx);
            editor
        })
    });
    cx.run_until_idle();
    view.update(|_, cx| {
        assert!(
            editor
                .read(cx)
                .hit_rows
                .iter()
                .any(|r| r.table_layout.is_some()
                    && r.visible_bottom - r.visible_top > r.line_height)
        )
    });
    if !fold {
        cx.bench_renderer(editor, |_, window, _| window.refresh());
        return;
    }

    let handle = view.window_handle();
    cx.bench_renderer_session(
        Duration::from_secs(5),
        |cx| {
            let stop = Arc::new(AtomicBool::new(false));
            let was_folded = cx.update(|cx| editor.read(cx).has_fold_marker(0));
            ((was_folded, stop.clone()), handle, stop)
        },
        |(was_folded, stop), frame, window, cx| {
            if frame == 0 {
                window.dispatch_action(Box::new(InsertTab), cx);
            } else {
                let editor = editor.read(cx);
                if editor.fold_animation.is_none() && editor.has_fold_marker(0) != *was_folded {
                    stop.store(true, Ordering::Release);
                }
            }
        },
    );
}
