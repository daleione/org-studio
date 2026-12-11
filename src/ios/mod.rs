//! UIKit owns document navigation and file access. GPUI draws the shared reading surface.
use std::{rc::Rc, sync::Arc};

use gpui::{App, Context, Entity, Render, Window, div, prelude::*, px, rgb};
mod command;
mod frame_clock;
mod host;
mod library;
mod links;
mod session;
use crate::preview::{
    PreviewAction, ReadingCapabilities, ReadingPreviewPanel, ReadingRenderOptions,
    render_reading_document,
};
use session::Reader;

pub fn run() {
    let app = frame_clock::application();
    let (sender, paths) = async_channel::unbounded();
    app.on_open_urls(move |urls| {
        for url in urls {
            if let Some(path) = url::Url::parse(&url)
                .ok()
                .and_then(|url| url.to_file_path().ok())
            {
                let _ = sender.try_send(path);
            }
        }
    });
    app.run(move |cx| {
        // The desktop code font is optional on iOS. Use the monospace faces
        // already bundled for typesetting, including bold and italic variants.
        cx.text_system()
            .add_fonts(
                typst_assets::fonts()
                    .map(std::borrow::Cow::Borrowed)
                    .collect(),
            )
            .expect("register bundled document fonts");
        let monospace = Some(String::from("DejaVu Sans Mono"));
        let fonts = crate::typography::FontSettings {
            editor_font_family: monospace.clone(),
            reading_font_family: Some("system-ui".into()),
            code_font_family: monospace,
            ..Default::default()
        };
        crate::typography::init(fonts, cx.text_system());
        cx.open_window(Default::default(), |_, cx| {
            cx.new(|cx: &mut Context<Reader>| {
                cx.spawn(async move |reader, cx| {
                    while let Ok(path) = paths.recv().await {
                        if reader
                            .update(cx, |reader, cx| reader.open_url(path, cx))
                            .is_err()
                        {
                            break;
                        }
                    }
                })
                .detach();
                Reader::default()
            })
        })
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}

fn reading_action(action: PreviewAction, panel: &Entity<ReadingPreviewPanel>, cx: &mut App) {
    if let PreviewAction::CopyCode(target) = action {
        let content = panel
            .read(cx)
            .document()
            .text
            .copy_range(target.source_range);
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(content));
        panel.update(cx, |panel, cx| {
            panel.show_copy_feedback(
                target.source_range,
                crate::preview::CopyFeedbackState::Succeeded,
                cx,
            )
        });
    }
}

impl Render for Reader {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::theme::note_system_appearance(matches!(
            window.appearance(),
            gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
        ));
        let insets = window.insets();
        let safe = insets.safe_area;
        if self.host.is_none() {
            self.apply_preferences(cx);
            self.host = host::attach(window, cx)
        }
        if self.dirty
            && let Some(host) = self.host
        {
            self.dirty = false;
            self.reading_links = self.build_link_access(cx).map(Rc::new);
            host::update(host, self.presentation(cx));
        }
        let status_bar = if crate::theme::effective_theme_is_dark() {
            gpui_platform_ios::StatusBarContentStyle::Light
        } else {
            gpui_platform_ios::StatusBarContentStyle::Dark
        };
        if self.status_bar != Some(status_bar) {
            gpui_platform_ios::ios::set_status_bar_style(status_bar);
            self.status_bar = Some(status_bar);
        }
        let width =
            (window.viewport_size().width - safe.left - safe.right - px(self.sidebar)).max(px(1.));
        let style = crate::preview::editor_reading_style();
        let panel = self.active_panel();
        if host::needs_accessibility()
            && let (Some(host), Some(panel)) = (self.host, panel.clone())
        {
            window.on_next_frame(move |window, cx| {
                host::rows(host, panel.read(cx), window.viewport_size().height.into())
            });
        }
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(style.palette.background))
            .text_color(rgb(style.palette.foreground))
            .pt(safe.top)
            // The document scrolls under the home indicator. Its final row already
            // has reading space below it, so only the keyboard reduces the viewport.
            .pb(insets.ime.bottom)
            .pl(safe.left + px(self.sidebar))
            .pr(safe.right)
            .child(div().h(px(self.top)).flex_none())
            .when_some(panel.as_ref(), |view, panel| {
                view.child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .child(render_reading_document(
                            panel.read(cx).render_state(),
                            panel.clone(),
                            ReadingRenderOptions {
                                pane_width: width.into(),
                                style,
                                gutter_width: if self.library.lines {
                                    crate::typography::document_gutter_width(
                                        panel.read(cx).document().text.len_lines(),
                                        style.typography.body_size * panel.read(cx).zoom(),
                                        cx,
                                    )
                                } else {
                                    0.
                                },
                                capabilities: ReadingCapabilities {
                                    edit_document: false,
                                    open_image: false,
                                    follow_link: {
                                        let links = self.reading_links.clone();
                                        Some(Rc::new(move |destination| {
                                            links.as_ref().is_some_and(|links| {
                                                links.resolve(destination).is_some()
                                            })
                                        }))
                                    },
                                },
                                minimap: None,
                                dispatch_action: {
                                    let reader = cx.weak_entity();
                                    Arc::new(move |action, panel, _, cx| {
                                        if let PreviewAction::OpenLink {
                                            target,
                                            destination,
                                        } = &action
                                        {
                                            let _ = reader.update(cx, |reader, cx| {
                                                reader.open_link(
                                                    target.document_id,
                                                    destination,
                                                    cx,
                                                );
                                            });
                                        } else {
                                            reading_action(action, &panel, cx);
                                        }
                                    })
                                },
                            },
                        )),
                )
            })
    }
}
