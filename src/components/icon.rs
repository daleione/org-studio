//! System controls and file artwork, cached by their actual raster size and style.
//! Callers select a semantic icon, never a glyph, font, or asset path.

#[cfg(not(target_os = "ios"))]
mod file;
#[cfg(not(target_os = "ios"))]
pub(crate) use file::file_icon;

use std::{cell::RefCell, collections::HashMap, sync::Arc};

use gpui::{AnyElement, ObjectFit, Pixels, RenderImage, Window, img, prelude::*};
#[cfg(target_os = "macos")]
use objc2_app_kit::{NSImage, NSImageSymbolConfiguration};
use objc2_foundation::NSString;

#[cfg(not(target_os = "ios"))]
use crate::file_manager::EntryKind;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum Icon {
    Folder,
    Document,
    Text,
    PlainText,
    RichText,
    Code,
    Configuration,
    Table,
    Image,
    Audio,
    Video,
    Archive,
    Link,
    ChevronRight,
    ChevronDown,
    Plus,
    More,
    Warning,
    ArrowUp,
    ArrowDown,
    Check,
    Run,
}

impl Icon {
    fn symbol(self) -> &'static str {
        match self {
            Self::Folder => "folder",
            Self::Document => "doc",
            Self::Text => "doc.text",
            Self::PlainText => "doc.plaintext",
            Self::RichText => "doc.richtext",
            Self::Code => "curlybraces",
            Self::Configuration => "slider.horizontal.3",
            Self::Table => "tablecells",
            Self::Image => "photo",
            Self::Audio => "waveform",
            Self::Video => "film",
            Self::Archive => "archivebox",
            Self::Link => "link",
            Self::ChevronRight => "chevron.right",
            Self::ChevronDown => "chevron.down",
            Self::Plus => "plus",
            Self::More => "ellipsis",
            Self::Warning => "exclamationmark.triangle",
            Self::ArrowUp => "arrow.up",
            Self::ArrowDown => "arrow.down",
            Self::Check => "checkmark",
            Self::Run => "play.circle",
        }
    }

    #[cfg(not(target_os = "ios"))]
    fn for_file(kind: EntryKind) -> Self {
        match kind {
            EntryKind::Parent => Self::ArrowUp,
            EntryKind::Directory => Self::Folder,
            EntryKind::OrgFile | EntryKind::Markdown => Self::Text,
            EntryKind::Text => Self::PlainText,
            EntryKind::Pdf => Self::RichText,
            EntryKind::CodeFile => Self::Code,
            EntryKind::Configuration => Self::Configuration,
            EntryKind::Data => Self::Table,
            EntryKind::Image => Self::Image,
            EntryKind::Audio => Self::Audio,
            EntryKind::Video => Self::Video,
            EntryKind::Archive => Self::Archive,
            EntryKind::Symlink => Self::Document,
            EntryKind::RegularFile => Self::Document,
        }
    }
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
enum ImageKey {
    System(Icon, u16, u32),
    #[cfg(not(target_os = "ios"))]
    File(file::Artwork, u16, bool),
}

type IconCache = HashMap<ImageKey, Arc<RenderImage>>;
thread_local! { static ICONS: RefCell<IconCache> = RefCell::default(); }

fn raster_size(size: Pixels, window: &Window) -> u16 {
    (f32::from(size) * window.scale_factor()).ceil().max(1.) as u16
}

fn cached_image(key: ImageKey, render: impl FnOnce() -> Arc<RenderImage>) -> Arc<RenderImage> {
    ICONS.with(|cache| {
        let mut cache = cache.borrow_mut();
        if let Some(image) = cache.get(&key) {
            return image.clone();
        }
        if cache.len() >= 256 {
            cache.clear();
        }
        let image = render();
        cache.insert(key, image.clone());
        image
    })
}

pub(crate) fn icon_image(
    symbol: Icon,
    size: Pixels,
    color: u32,
    window: &Window,
) -> Arc<RenderImage> {
    let raster_size = raster_size(size, window);
    cached_image(ImageKey::System(symbol, raster_size, color), || {
        render_symbol(symbol, raster_size, color)
    })
}

pub(crate) fn icon(symbol: Icon, size: Pixels, color: u32, window: &Window) -> AnyElement {
    img(icon_image(symbol, size, color, window))
        .size(size)
        .object_fit(ObjectFit::Contain)
        .into_any_element()
}

fn render_symbol(symbol: Icon, size: u16, color: u32) -> Arc<RenderImage> {
    let bytes = symbol_bytes(symbol, size);
    let mut pixels = image::load_from_memory(&bytes)
        .expect("system symbol rasterization")
        .into_rgba8();
    for pixel in pixels.pixels_mut() {
        // RenderImage uploads BGRA pixels. AppKit/image decode yields RGBA;
        // tint in upload order so the system blue accent stays blue.
        pixel.0[0] = color as u8;
        pixel.0[1] = (color >> 8) as u8;
        pixel.0[2] = (color >> 16) as u8;
    }
    Arc::new(RenderImage::new(smallvec::smallvec![image::Frame::new(
        pixels
    )]))
}

#[cfg(target_os = "macos")]
fn symbol_bytes(symbol: Icon, size: u16) -> Vec<u8> {
    let name = NSString::from_str(symbol.symbol());
    let original = NSImage::imageWithSystemSymbolName_accessibilityDescription(&name, None)
        .or_else(|| {
            NSImage::imageWithSystemSymbolName_accessibilityDescription(
                &NSString::from_str(if symbol == Icon::Folder {
                    "folder"
                } else {
                    "doc"
                }),
                None,
            )
        })
        .expect("macOS 13 provides the standard document and folder symbols");
    let configuration =
        NSImageSymbolConfiguration::configurationWithPointSize_weight(f64::from(size), 0.);
    let image = original
        .imageWithSymbolConfiguration(&configuration)
        .unwrap_or(original);
    let data = image
        .TIFFRepresentation()
        .expect("system symbol rasterization");
    data.to_vec()
}

#[cfg(target_os = "ios")]
fn symbol_bytes(symbol: Icon, size: u16) -> Vec<u8> {
    use objc2::rc::Retained;
    use objc2_foundation::NSData;

    unsafe extern "C" {
        fn OrgSymbolPNG(name: &NSString, size: u16) -> *mut NSData;
    }

    let name = NSString::from_str(symbol.symbol());
    // UIKit returns a retained NSData.
    let data =
        unsafe { Retained::from_raw(OrgSymbolPNG(&name, size)) }.expect("UIKit rendered symbol");
    data.to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn system_symbols_upload_the_requested_color_in_bgra_order() {
        let image = render_symbol(Icon::Folder, 32, 0x1256ab);
        let pixels = image.as_bytes(0).unwrap();
        assert!(pixels.as_chunks::<4>().0.iter().any(|pixel| pixel[3] > 0));
        for pixel in pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|pixel| pixel[3] > 0)
        {
            assert_eq!(&pixel[..3], &[0xab, 0x56, 0x12]);
        }
    }
}
