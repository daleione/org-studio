//! Run with cargo bench --features gpu-bench --bench editor_frames.
use gpui::BenchAppContext;
use org_studio::{app, editor};

#[gpui::bench]
fn fold_wrapped_table(cx: &mut BenchAppContext) {
    editor::frame_bench::measure(cx, true);
}

#[gpui::bench]
fn wrapped_table(cx: &mut BenchAppContext) {
    editor::frame_bench::measure(cx, false);
}

#[gpui::bench]
fn overview_grid(cx: &mut BenchAppContext) {
    app::bench_overview_grid(cx);
}

gpui::bench_group!(benches, fold_wrapped_table, wrapped_table, overview_grid);
gpui::bench_main!(benches);
