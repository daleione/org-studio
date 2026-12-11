//! The platform view owns the native controls. Commands cross the bridge on the UI queue.
use super::{Reader, command::ReaderCommand};
use block2::{DynBlock, RcBlock};
use gpui::{Bounds, Context, Pixels, Window, point, px};
use objc2::runtime::Bool;
use objc2_foundation::NSString;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::ffi::c_void;

unsafe extern "C" {
    fn OrgAttachReader(
        view: *mut c_void,
        labels: &NSString,
        pan_threshold: f64,
        command: &DynBlock<dyn Fn(*const NSString, *const NSString)>,
        prose_at: &DynBlock<dyn Fn(f64, f64) -> Bool>,
    );
    fn OrgReaderNeedsAccessibility() -> bool;
    fn OrgReaderRows(view: *mut c_void, rows: &NSString);
    fn OrgReaderScrollBegan(view: *mut c_void);
    fn OrgReaderScrollEnded(view: *mut c_void, offset: u64);
    fn OrgUpdateReader(view: *mut c_void, state: &NSString);
}
const LABELS: &[&str] = &[
    "reader.library",
    "reader.recent",
    "reader.continue",
    "reader.resume",
    "reader.body",
    "reader.browse",
    "reader.empty",
    "reader.empty_hint",
    "reader.outline",
    "reader.documents",
    "reader.find",
    "reader.appearance",
    "reader.focus",
    "reader.unfocus",
    "reader.overview",
    "reader.current",
    "reader.close",
    "reader.size",
    "reader.smaller",
    "reader.larger",
    "reader.reset_size",
    "reader.theme",
    "reader.system",
    "reader.light",
    "reader.dark",
    "reader.lines",
    "reader.done",
    "reader.cancel",
    "reader.previous",
    "reader.next",
    "reader.no_match",
    "reader.remove",
    "reader.relocate",
    "reader.retry",
    "reader.search",
    "reader.more",
    "reader.share",
    "reader.unavailable",
    "reader.copy",
    "reader.close_file",
    "reader.loading",
    "reader.no_open",
];
pub(super) fn attach(window: &Window, cx: &mut Context<Reader>) -> Option<*mut c_void> {
    let RawWindowHandle::UiKit(handle) = HasWindowHandle::window_handle(window).ok()?.as_raw()
    else {
        return None;
    };
    let view = handle.ui_view.as_ptr();
    let (sender, receiver) = async_channel::unbounded();
    let handler = RcBlock::new(move |cmd: *const NSString, val: *const NSString| {
        let cmd = unsafe { &*cmd }.to_string();
        let val = unsafe { val.as_ref() }
            .map(|s| s.to_string())
            .unwrap_or_default();
        if let Some(command) = ReaderCommand::decode(&cmd, &val) {
            let _ = sender.try_send(command);
        }
    });
    cx.spawn(async move |reader, cx| {
        while let Ok(command) = receiver.recv().await {
            if reader
                .update(cx, |this, cx| this.command(command, cx))
                .is_err()
            {
                break;
            }
        }
    })
    .detach();
    let reader = cx.weak_entity();
    let app = cx.to_async();
    // UIKit asks on the main thread when deciding whether a navigation gesture may begin.
    let prose_at = RcBlock::new(move |x: f64, y: f64| {
        Bool::new(
            reader
                .read_with(&app, |reader, cx| {
                    reader.active_panel().is_some_and(|entity| {
                        let panel = entity.read(cx);
                        let point = point(px(x as f32), px(y as f32));
                        let Some((index, _)) = measured_rows(panel)
                            .take_while(|(_, bounds)| bounds.top() <= point.y)
                            .find(|(_, bounds)| bounds.contains(&point))
                        else {
                            return true;
                        };
                        let doc = panel.document();
                        !panel.text_selection_suppresses_click()
                            && doc
                                .projection
                                .rows
                                .get(index)
                                .is_some_and(|row| row.is_prose())
                            && doc.display_map.as_ref().is_some_and(|map| {
                                !map.runs(index).inline_spans.iter().any(|span| {
                                    span.target.as_deref().is_some_and(|destination| {
                                        reader.reading_links.as_ref().is_some_and(|links| {
                                            links.resolve(destination).is_some()
                                        })
                                    })
                                })
                            })
                    })
                })
                .unwrap_or(false),
        )
    });
    let lang = crate::i18n::Language::system();
    let labels: std::collections::BTreeMap<_, _> =
        LABELS.iter().map(|&k| (&k[7..], lang.text(k))).collect();
    unsafe {
        OrgAttachReader(
            view,
            &NSString::from_str(&serde_json::to_string(&labels).ok()?),
            f64::from(f32::from(gpui::GestureTuning::default().touch_slop)),
            &handler,
            &prose_at,
        )
    };
    Some(view)
}
pub(super) fn update(view: *mut c_void, presentation: impl serde::Serialize) {
    let json = serde_json::to_string(&presentation).expect("serialize reader presentation");
    unsafe { OrgUpdateReader(view, &NSString::from_str(&json)) }
}

pub(super) fn scroll_began(view: *mut c_void) {
    unsafe { OrgReaderScrollBegan(view) }
}

pub(super) fn scroll_ended(view: *mut c_void, offset: u64) {
    unsafe { OrgReaderScrollEnded(view, offset) }
}

fn measured_rows(
    panel: &crate::preview::ReadingPreviewPanel,
) -> impl Iterator<Item = (usize, Bounds<Pixels>)> + '_ {
    let list = panel.list_state();
    panel
        .visible_rows()
        .iter()
        .enumerate()
        .skip(list.logical_scroll_top().item_ix)
        .map_while(|(item, &index)| Some((index, list.bounds_for_item(item)?)))
}

pub(super) fn needs_accessibility() -> bool {
    unsafe { OrgReaderNeedsAccessibility() }
}

pub(super) fn rows(view: *mut c_void, panel: &crate::preview::ReadingPreviewPanel, height: f32) {
    let doc = panel.document();
    let Some(map) = doc.display_map.as_ref() else {
        return;
    };
    let mut rows = Vec::new();
    for (index, bounds) in measured_rows(panel) {
        let y = f32::from(bounds.top());
        if y >= height {
            break;
        }
        let Some(row) = doc.projection.rows.get(index) else {
            continue;
        };
        let runs = map.runs(index);
        rows.push(serde_json::json!({"x":f32::from(bounds.left()),"y":y,"w":f32::from(bounds.size.width),"h":f32::from(bounds.size.height),"heading":map.is_heading(index),"block":row.block_id,"label":runs.text.as_str()}));
    }
    unsafe {
        OrgReaderRows(
            view,
            &NSString::from_str(&serde_json::Value::Array(rows).to_string()),
        )
    }
}
