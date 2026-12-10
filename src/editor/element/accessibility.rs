//! Accessible counterparts of controls painted into editor rows.
//! Geometry and actions come from the same frame as pointer hit testing.
use super::*;
use crate::document::{DocumentFormat, DocumentSnapshot};
use crate::org_syntax::list::CheckboxState;
use accesskit::{Action, Node, NodeId, Rect, Role, Toggled};
use gpui::{A11ySubtreeBuilder, Entity};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy)]
enum Target {
    Fold(u64),
    Checkbox(ByteRange),
}

pub(super) struct AccessibleFrame {
    snapshot: DocumentSnapshot,
    format: Option<DocumentFormat>,
    viewport: Bounds<Pixels>,
    text_bounds: Bounds<Pixels>,
    scale: f32,
    read_only: bool,
    actions: Vec<(NodeId, Target)>,
}

impl AccessibleFrame {
    pub(super) fn new(
        snapshot: DocumentSnapshot,
        format: Option<DocumentFormat>,
        viewport: Bounds<Pixels>,
        text_bounds: Bounds<Pixels>,
        scale: f32,
        read_only: bool,
    ) -> Self {
        Self {
            snapshot,
            format,
            viewport,
            text_bounds,
            scale,
            read_only,
            actions: Vec::new(),
        }
    }

    pub(super) fn build(&mut self, rows: &[PaintRow], builder: &mut A11ySubtreeBuilder) {
        for row in rows {
            let hit = &row.hit;
            if let Some(bounds) = hit.fold_disclosure {
                let mut node = Node::new(Role::DisclosureTriangle);
                node.set_expanded(!row.folded);
                self.push(
                    builder,
                    Target::Fold(hit.line.0),
                    bounds.intersect(&self.viewport),
                    &hit.display.text,
                    node,
                );
            }
            let Some(format) = self.format else { continue };
            if format == DocumentFormat::Org && row.style_id != syntax::EditorStyleId::List {
                continue;
            }
            let Ok(line) = self.snapshot.line_content_range(hit.line) else {
                continue;
            };
            let Some((range, state)) = self.snapshot.checkbox_marker(format, line) else {
                continue;
            };
            let Some(cell) = brackets::glyph_cell(hit, range) else {
                continue;
            };
            let mut node = Node::new(Role::CheckBox);
            node.set_toggled(match state {
                CheckboxState::Checked => Toggled::True,
                CheckboxState::Partial => Toggled::Mixed,
                CheckboxState::Empty => Toggled::False,
            });
            let start = hit
                .display
                .source_to_display((range.end.0 - hit.range.start.0) as usize);
            if self.read_only {
                node.set_disabled();
            }
            self.push(
                builder,
                Target::Checkbox(range),
                cell.visible.intersect(&self.text_bounds),
                &hit.display.text[start..],
                node,
            );
        }
    }

    fn push(
        &mut self,
        builder: &mut A11ySubtreeBuilder,
        target: Target,
        bounds: Bounds<Pixels>,
        label: &str,
        mut node: Node,
    ) {
        if bounds.is_empty() {
            return;
        }
        node.set_label(label.trim().graphemes(true).take(160).collect::<String>());
        let coordinate = |px: Pixels| f64::from(f32::from(px) * self.scale);
        node.set_bounds(Rect {
            x0: coordinate(bounds.left()),
            y0: coordinate(bounds.top()),
            x1: coordinate(bounds.right()),
            y1: coordinate(bounds.bottom()),
        });
        let key = match target {
            Target::Fold(line) => ("fold", line),
            Target::Checkbox(range) => ("checkbox", range.start.0),
        };
        let id = builder.synthetic_node_id((self.snapshot.document_id(), key));
        let enabled = !node.is_disabled();
        if enabled {
            node.add_action(Action::Click);
        }
        if builder.push_child(id, node) && enabled {
            self.actions.push((id, target));
        }
    }

    pub(super) fn listen(&mut self, editor: &Entity<SemanticEditor>, window: &mut Window) {
        let document = self.snapshot.document_id();
        let revision = self.snapshot.revision();
        for (id, target) in self.actions.drain(..) {
            let editor = editor.downgrade();
            window.on_a11y_action(id, Action::Click, move |_, window, cx| {
                let _ = editor.update(cx, |editor, cx| {
                    let snapshot = editor.snapshot(cx);
                    if snapshot.document_id() != document || snapshot.revision() != revision {
                        return;
                    }
                    match target {
                        Target::Checkbox(range) => {
                            editor.toggle_inline_checkbox(range, revision, false, cx)
                        }
                        Target::Fold(line) => {
                            let path = editor.session.read(cx).syntax_path().to_owned();
                            editor.toggle_block_at(&path, &snapshot, line, window, cx);
                        }
                    }
                });
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::DocumentSession;
    use gpui::AppContext;

    #[gpui::test]
    fn visible_controls_publish_actions_states_and_task_names(cx: &mut gpui::TestAppContext) {
        cx.update(crate::editor::init);
        for (file, text, role, label, state, value) in [
            (
                "tasks.org",
                "- [-] Draft\n",
                "CheckBox",
                "Draft",
                "toggled",
                serde_json::json!("Mixed"),
            ),
            (
                "tasks.md",
                "- [x] Reviewed\n",
                "CheckBox",
                "Reviewed",
                "toggled",
                serde_json::json!("True"),
            ),
            (
                "tree.json",
                "[\n  1\n]",
                "DisclosureTriangle",
                "[",
                "expanded",
                serde_json::json!(true),
            ),
        ] {
            let session = cx.new(|_| DocumentSession::from_utf8(file.into(), text.into()).unwrap());
            let (_editor, view) = cx.add_window_view(|_, cx| SemanticEditor::new(session, cx));
            view.simulate_accessibility_activation();
            let tree = view.update(|window, cx| {
                window.refresh();
                window.draw(cx).clear(cx);
                window.debug_a11y_tree_json().unwrap()
            });
            let tree: serde_json::Value = serde_json::from_str(&tree).unwrap();
            let control = tree["nodes"]
                .as_object()
                .unwrap()
                .values()
                .map(|node| &node["aria"])
                .find(|aria| aria["role"] == role && aria["label"] == label)
                .expect(file);
            assert_eq!(control[state], value);
            assert!(
                control["on_action"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|action| action == "Click")
            );
        }
    }
}
