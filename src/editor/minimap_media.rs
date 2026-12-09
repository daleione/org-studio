use std::path::{Path, PathBuf};

pub(super) struct MinimapImagePaint {
    pub(super) path: PathBuf,
    pub(super) row_y: f32,
    pub(super) row_height: f32,
}

pub(super) fn image_path(
    document_path: &Path,
    snapshot: &crate::document::DocumentSnapshot,
    range: crate::document::ByteRange,
    text: &str,
    reveals: impl IntoIterator<Item = crate::document::ByteRange>,
) -> Option<PathBuf> {
    use crate::document::DocumentFormat;
    if crate::syntax_highlighting::language_for_path(document_path).is_some() {
        return None;
    }
    let target = match DocumentFormat::from_path(document_path) {
        DocumentFormat::Org => crate::org_syntax::standalone_image_path(text)?,
        DocumentFormat::Markdown => {
            if reveals
                .into_iter()
                .any(|r| r.start < range.end && range.start < r.end)
            {
                return None;
            }
            snapshot.markdown_index().standalone_image(range, text)?
        }
    };
    Some(crate::preview::resolve_image_path(document_path, target))
}

pub(super) fn geometry(
    natural_width: f32,
    natural_height: f32,
    minimap_width: f32,
    row_y: f32,
    row_height: f32,
) -> Option<(f32, f32, f32, f32)> {
    if natural_width <= 0.0 || natural_height <= 0.0 || minimap_width <= 0.0 || row_height <= 0.0 {
        return None;
    }
    const INSET: f32 = 5.0;
    let available_width = (minimap_width - INSET * 2.0).max(1.0);
    // The row is already expressed in Editor visual units. Fit uniformly into that row so
    // loading media cannot change the minimap's vertical geometry.
    let scale = (available_width / natural_width)
        .min(row_height / natural_height)
        .min(1.0);
    let width = natural_width * scale;
    let height = natural_height * scale;
    Some((INSET, row_y + (row_height - height) * 0.5, width, height))
}

#[cfg(test)]
mod tests {
    use super::geometry;
    fn image_path(path: &Path, text: &str) -> Option<std::path::PathBuf> {
        let snapshot =
            crate::document::DocumentSnapshot::from_utf8(text.as_bytes().to_vec()).unwrap();
        super::image_path(
            path,
            &snapshot,
            crate::document::ByteRange::new(0, text.len() as u64),
            text,
            [],
        )
    }
    use std::path::Path;

    #[test]
    fn resolves_image_rows_in_their_own_dialect() {
        assert_eq!(
            image_path(
                Path::new("/tmp/project/note.org"),
                "[[file:images/diagram.png]]"
            ),
            Some(std::path::PathBuf::from("/tmp/project/images/diagram.png"))
        );
        assert_eq!(
            image_path(
                Path::new("/tmp/project/note.md"),
                "[[file:images/diagram.png]]"
            ),
            None
        );
        assert_eq!(
            image_path(
                Path::new("/tmp/project/note.md"),
                "![Diagram](images/diagram.png)"
            ),
            Some(std::path::PathBuf::from("/tmp/project/images/diagram.png"))
        );
        assert_eq!(
            image_path(Path::new("/tmp/project/note.org"), "ordinary text"),
            None
        );
    }

    #[test]
    fn thumbnail_is_bounded_and_preserves_aspect_ratio() {
        assert_eq!(
            geometry(400.0, 200.0, 96.0, 12.0, 60.0),
            Some((5.0, 20.5, 86.0, 43.0))
        );
        assert_eq!(
            geometry(20.0, 10.0, 96.0, 12.0, 60.0),
            Some((5.0, 37.0, 20.0, 10.0))
        );
        assert_eq!(
            geometry(100.0, 400.0, 96.0, 0.0, 100.0),
            Some((5.0, 0.0, 25.0, 100.0))
        );
        assert_eq!(geometry(0.0, 10.0, 96.0, 0.0, 60.0), None);
    }
}
