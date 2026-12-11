use super::library::Reference;
use crate::{document::ByteOffset, org_syntax::BlockId, theme::ThemeMode};

pub(super) enum ReaderCommand {
    Open { file: Reference, relink: bool },
    OpenRecent(usize),
    RemoveRecent(usize),
    Home,
    Retry,
    CancelLoad,
    SelectDocument(u64),
    CloseDocument(u64),
    ToggleHeading(BlockId),
    AccessibilityChanged,
    Jump(ByteOffset),
    BeginFind,
    Search(String),
    NextMatch,
    PreviousMatch,
    EndFind { cancel: bool },
    SetSize(usize),
    SetLineNumbers(bool),
    SetTheme(ThemeMode),
    Resize { top: f32, sidebar: f32, scale: f32 },
    Checkpoint,
}

impl ReaderCommand {
    pub(super) fn decode(command: &str, value: &str) -> Option<Self> {
        Some(match command {
            "pick" | "relink" => Self::Open {
                file: serde_json::from_str(value).ok()?,
                relink: command == "relink",
            },
            "recent" => Self::OpenRecent(value.parse().ok()?),
            "remove" => Self::RemoveRecent(value.parse().ok()?),
            "home" => Self::Home,
            "retry" => Self::Retry,
            "cancelLoad" => Self::CancelLoad,
            "select" => Self::SelectDocument(value.parse().ok()?),
            "close" => Self::CloseDocument(value.parse().ok()?),
            "toggleHeading" => Self::ToggleHeading(value.parse().ok()?),
            "accessibilityChanged" => Self::AccessibilityChanged,
            "jump" => Self::Jump(ByteOffset(value.parse().ok()?)),
            "find" => Self::BeginFind,
            "query" => Self::Search(value.into()),
            "next" => Self::NextMatch,
            "previous" => Self::PreviousMatch,
            "cancelFind" | "finishFind" => Self::EndFind {
                cancel: command == "cancelFind",
            },
            "size" => Self::SetSize(value.parse().ok()?),
            "lines" => Self::SetLineNumbers(match value {
                "0" => false,
                "1" => true,
                _ => return None,
            }),
            "theme" => Self::SetTheme(match value {
                "system" => ThemeMode::Auto,
                "light" => ThemeMode::Light,
                "dark" => ThemeMode::Dark,
                _ => return None,
            }),
            "metrics" => {
                let [top, sidebar, scale] = serde_json::from_str::<[f32; 3]>(value).ok()?;
                Self::Resize {
                    top,
                    sidebar,
                    scale,
                }
            }
            "checkpoint" => Self::Checkpoint,
            _ => return None,
        })
    }
}
