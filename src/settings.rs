use crate::i18n::Language;
use crate::theme::ThemeMode;
use std::{
    fs, io,
    io::Write,
    path::{Path, PathBuf},
    sync::{OnceLock, mpsc},
};

const SETTINGS_VERSION: u32 = 9;

// Keep the help shown in settings.conf beside the corresponding Rust fields.
// Doc comments are not available at runtime, so this small macro reuses them.
macro_rules! documented_settings {
    (
        $(#[$attribute:meta])*
        $visibility:vis struct $name:ident {
            $(#[doc = $help:literal] $field_visibility:vis $field:ident: $type:ty,)*
        }
    ) => {
        $(#[$attribute])*
        $visibility struct $name {
            $(#[doc = $help] $field_visibility $field: $type,)*
        }

        impl $name {
            fn description(field: &str) -> Option<&'static str> {
                $(if field == stringify!($field) { return Some($help.trim()); })*
                None
            }
        }
    };
}

documented_settings! {
    #[derive(Clone, Debug, Eq, PartialEq)]
    pub struct WorkspaceSettings {
        /// Left pane share, 1000..9000; 5000 means 50%.
        pub split_ratio: u16,
        /// en | zh-CN.
        pub language: Language,
        /// Show the minimap, true | false.
        pub minimap_enabled: bool,
        /// Minimap thumb, always | hover.
        pub minimap_thumb_visibility: MinimapThumbVisibility,
        /// auto or 48..480 logical pixels; preferred width before window clamping.
        pub minimap_width: Option<u16>,
        /// 180..420 logical pixels; preferred width before window clamping.
        pub sidebar_width: u16,
        /// Color matching code brackets by nesting depth, true | false.
        pub rainbow_brackets: bool,
        /// Editor table appearance, ruled (three horizontal rules and fine column dividers) | source.
        pub editor_table_style: EditorTableStyle,
        /// Reading style, base | warm-clay.
        pub reading_style: crate::preview::PreviewStyleId,
        /// Status-line sections configured by the status_* keys.
        pub status_line: StatusLineSettings,
        /// auto (follow system) | light | dark.
        pub theme_mode: ThemeMode,
        /// Fonts configured by the *_font_family, *_font_size and font_fallbacks keys.
        pub fonts: crate::typography::FontSettings,
    }
}

documented_settings! {
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub struct StatusLineSettings {
        /// Show the heading path, true | false.
        pub outline: bool,
        /// Show the cursor position, true | false.
        pub position: bool,
        /// Show reading progress, true | false.
        pub progress: bool,
        /// Show document statistics, true | false.
        pub statistics: bool,
        /// Show file format, true | false.
        pub format: bool,
    }
}

fn setting_description(key: &str) -> Option<&'static str> {
    if key == "version" {
        Some("Configuration format version; leave unchanged.")
    } else if let Some(field) = key.strip_prefix("status_") {
        StatusLineSettings::description(field)
    } else {
        crate::typography::FontSettings::description(key)
            .or_else(|| WorkspaceSettings::description(key))
    }
}

fn append_setting(source: &mut String, key: &str, value: impl std::fmt::Display) {
    let description = setting_description(key).expect("every setting has a field description");
    source.push_str("# ");
    source.push_str(description);
    source.push('\n');
    source.push_str(key);
    source.push('=');
    source.push_str(&value.to_string());
    source.push('\n');
}

/// A unique sibling file keeps migration and background preference saves from sharing a
/// temporary path. Persist replaces the destination atomically and cleans up on failure.
fn write_settings_file(path: &Path, source: &str) -> io::Result<()> {
    let parent = path.parent().expect("settings path has a parent");
    fs::create_dir_all(parent)?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    if let Ok(metadata) = fs::metadata(path) {
        temporary
            .as_file()
            .set_permissions(metadata.permissions())?;
    }
    temporary.write_all(source.as_bytes())?;
    temporary.persist(path).map_err(|error| error.error)?;
    Ok(())
}

impl Default for StatusLineSettings {
    fn default() -> Self {
        Self {
            outline: true,
            position: true,
            progress: true,
            statistics: true,
            format: true,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MinimapThumbVisibility {
    Always,
    Hover,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum EditorTableStyle {
    #[default]
    Ruled,
    Source,
}

impl EditorTableStyle {
    pub(crate) const ALL: [Self; 2] = [Self::Ruled, Self::Source];

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Ruled => "ruled",
            Self::Source => "source",
        }
    }

    pub(crate) fn label_key(self) -> &'static str {
        match self {
            Self::Ruled => "editor.table.ruled",
            Self::Source => "editor.table.source",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|style| style.as_str() == value)
    }
}

impl Default for WorkspaceSettings {
    fn default() -> Self {
        Self {
            split_ratio: 5_000,
            language: Language::system(),
            minimap_enabled: true,
            minimap_thumb_visibility: MinimapThumbVisibility::Always,
            minimap_width: None,
            rainbow_brackets: true,
            editor_table_style: EditorTableStyle::default(),
            sidebar_width: 260,
            reading_style: crate::preview::PreviewStyleId::Base,
            status_line: StatusLineSettings::default(),
            theme_mode: ThemeMode::default(),
            fonts: crate::typography::FontSettings::default(),
        }
    }
}

impl WorkspaceSettings {
    pub(crate) fn ensure_editable_file(&self) -> io::Result<PathBuf> {
        let path = settings_path().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "configuration directory is unavailable",
            )
        })?;
        self.ensure_editable_file_at(path)
    }

    fn ensure_editable_file_at(&self, path: PathBuf) -> io::Result<PathBuf> {
        let parent = path.parent().expect("settings path has a parent");
        fs::create_dir_all(parent)?;
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut file) => file.write_all(self.serialize().as_bytes())?,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                let source = fs::read_to_string(&path)?;
                if let Some(updated) = Self::add_missing_editor_settings(&source) {
                    write_settings_file(&path, &updated)?;
                }
            }
            Err(error) => return Err(error),
        }
        Ok(path)
    }

    fn add_missing_editor_settings(source: &str) -> Option<String> {
        let settings = Self::parse(source)?;
        let mut entries = settings.fonts.entries().to_vec();
        entries.insert(
            0,
            (
                "editor_table_style",
                settings.editor_table_style.as_str().to_owned(),
            ),
        );
        entries.push(("rainbow_brackets", settings.rainbow_brackets.to_string()));
        let missing = entries
            .iter()
            .enumerate()
            .filter(|(_, (key, _))| {
                !source.lines().any(|line| {
                    line.split_once('=')
                        .is_some_and(|(existing, _)| existing.trim() == *key)
                })
            })
            .collect::<Vec<_>>();
        if missing.is_empty() {
            return None;
        }
        let mut lines = source
            .lines()
            .map(|line| {
                if line
                    .split_once('=')
                    .is_some_and(|(key, _)| key.trim() == "version")
                {
                    format!("version={SETTINGS_VERSION}")
                } else {
                    line.to_owned()
                }
            })
            .collect::<Vec<_>>();
        if missing.len() == entries.len() {
            lines.extend([
                String::new(),
                "# Editor and font preferences. Save and restart to apply changes.".into(),
            ]);
        }
        let position = |key: &str, lines: &[String]| {
            lines.iter().rposition(|line| {
                line.split_once('=')
                    .is_some_and(|(existing, _)| existing.trim() == key)
            })
        };
        for (index, (key, value)) in missing {
            // Keep newly added preferences beside their role's existing settings.
            let preceding = entries[..index]
                .iter()
                .rev()
                .find_map(|(key, _)| position(key, &lines));
            let insertion = preceding.map_or_else(
                || {
                    let Some(mut next) = entries[index + 1..]
                        .iter()
                        .find_map(|(key, _)| position(key, &lines))
                    else {
                        return lines.len();
                    };
                    // The following setting keeps its original help comments.
                    while next > 0 && lines[next - 1].trim_start().starts_with('#') {
                        next -= 1;
                    }
                    next
                },
                |previous| previous + 1,
            );
            let mut setting = String::new();
            append_setting(&mut setting, key, value);
            lines.splice(insertion..insertion, setting.lines().map(str::to_owned));
        }
        Some(format!("{}\n", lines.join("\n")))
    }

    fn preserve_font_edits(&mut self, source: &str) {
        if let Some(existing) = Self::parse(source) {
            self.fonts = existing.fonts;
        }
    }

    pub fn load() -> Self {
        let Some(path) = settings_path() else {
            return Self::default();
        };
        let Ok(source) = fs::read_to_string(path) else {
            return Self::default();
        };
        Self::parse(&source).unwrap_or_default()
    }

    pub fn save(self) -> io::Result<()> {
        let Some(path) = settings_path() else {
            return Ok(());
        };
        write_settings_file(&path, &self.serialize())
    }

    pub fn save_async(self) {
        static SENDER: OnceLock<mpsc::Sender<WorkspaceSettings>> = OnceLock::new();
        let sender = SENDER.get_or_init(|| {
            let (sender, receiver) = mpsc::channel::<WorkspaceSettings>();
            std::thread::Builder::new()
                .name("org-studio-settings".into())
                .spawn(move || {
                    while let Ok(mut latest) = receiver.recv() {
                        while let Ok(newer) = receiver.try_recv() {
                            latest = newer;
                        }
                        // Fonts are edited in the configuration buffer and apply on restart.
                        // Toggling an unrelated preference must preserve even edits made since
                        // this window was opened, rather than restore its startup snapshot.
                        if let Some(source) =
                            settings_path().and_then(|path| fs::read_to_string(path).ok())
                        {
                            latest.preserve_font_edits(&source);
                        }
                        if let Err(error) = latest.save() {
                            eprintln!("org_studio_settings_save_failed error={error}");
                        }
                    }
                })
                .expect("settings writer thread must start");
            sender
        });
        let _ = sender.send(self);
    }

    fn parse(source: &str) -> Option<Self> {
        let mut version = None;
        let mut minimap_enabled = None;
        let mut split_ratio = None;
        let mut language = None;
        let mut minimap_thumb_visibility = None;
        let mut minimap_width = None;
        let mut sidebar_width = None;
        let mut rainbow_brackets = None;
        let mut editor_table_style = None;
        let mut reading_style = None;
        let mut status_outline = None;
        let mut status_position = None;
        let mut status_progress = None;
        let mut status_statistics = None;
        let mut status_format = None;
        let mut theme_mode = None;
        let mut fonts = crate::typography::FontSettings::default();
        for line in source.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            match key.trim() {
                "version" => version = value.trim().parse::<u32>().ok(),
                "language" => {
                    language = match value.trim() {
                        "en" => Some(Language::English),
                        "zh-CN" => Some(Language::Chinese),
                        _ => None,
                    }
                }
                "split_ratio" => {
                    split_ratio = value
                        .trim()
                        .parse::<u16>()
                        .ok()
                        .filter(|ratio| (1_000..=9_000).contains(ratio));
                }
                // Legacy field retained as an ignored input. Soft wrap is a
                // document-local transient toggle and every newly opened
                // document starts wrapped.
                "soft_wrap" => {}
                "minimap_enabled" => minimap_enabled = value.trim().parse::<bool>().ok(),
                "minimap_thumb_visibility" => {
                    minimap_thumb_visibility = match value.trim() {
                        "always" => Some(MinimapThumbVisibility::Always),
                        "hover" => Some(MinimapThumbVisibility::Hover),
                        _ => None,
                    }
                }
                "minimap_width" => {
                    minimap_width = match value.trim() {
                        "auto" => Some(None),
                        value => value
                            .parse::<u16>()
                            .ok()
                            .filter(|width| (48..=480).contains(width))
                            .map(Some),
                    }
                }
                "sidebar_width" => {
                    sidebar_width = value
                        .trim()
                        .parse::<u16>()
                        .ok()
                        .filter(|width| (180..=420).contains(width));
                }
                "rainbow_brackets" => rainbow_brackets = value.trim().parse::<bool>().ok(),
                "editor_table_style" => editor_table_style = EditorTableStyle::parse(value.trim()),
                "reading_style" => {
                    reading_style = crate::preview::PreviewStyleId::parse(value.trim());
                }
                "status_outline" => status_outline = value.trim().parse::<bool>().ok(),
                "status_position" => status_position = value.trim().parse::<bool>().ok(),
                "status_progress" => status_progress = value.trim().parse::<bool>().ok(),
                "status_statistics" => status_statistics = value.trim().parse::<bool>().ok(),
                "status_format" => status_format = value.trim().parse::<bool>().ok(),
                "theme_mode" => theme_mode = ThemeMode::parse(value.trim()),
                _ => {
                    fonts.parse_entry(key.trim(), value);
                }
            }
        }
        let version = version?;
        if !(5..=SETTINGS_VERSION).contains(&version) {
            return None;
        }
        Some(Self {
            split_ratio: split_ratio.unwrap_or(5_000),
            language: language.unwrap_or_else(Language::system),
            minimap_enabled: minimap_enabled.unwrap_or(true),
            minimap_thumb_visibility: minimap_thumb_visibility
                .unwrap_or(MinimapThumbVisibility::Always),
            minimap_width: minimap_width.unwrap_or(None),
            sidebar_width: sidebar_width.unwrap_or(260),
            rainbow_brackets: rainbow_brackets.unwrap_or(true),
            editor_table_style: editor_table_style.unwrap_or_default(),
            reading_style: reading_style.unwrap_or_default(),
            status_line: StatusLineSettings {
                outline: status_outline.unwrap_or(true),
                position: status_position.unwrap_or(true),
                progress: status_progress.unwrap_or(true),
                statistics: status_statistics.unwrap_or(true),
                format: status_format.unwrap_or(true),
            },
            theme_mode: theme_mode.unwrap_or_default(),
            fonts,
        })
    }

    fn serialize(&self) -> String {
        let mut source = String::from(
            "# Org Studio settings\n# Save and restart to apply changes. Invalid values use defaults.\n\n",
        );
        append_setting(&mut source, "version", SETTINGS_VERSION);
        append_setting(&mut source, "split_ratio", self.split_ratio);
        append_setting(
            &mut source,
            "language",
            match self.language {
                Language::English => "en",
                Language::Chinese => "zh-CN",
            },
        );
        append_setting(&mut source, "minimap_enabled", self.minimap_enabled);
        append_setting(
            &mut source,
            "minimap_thumb_visibility",
            match self.minimap_thumb_visibility {
                MinimapThumbVisibility::Always => "always",
                MinimapThumbVisibility::Hover => "hover",
            },
        );
        append_setting(
            &mut source,
            "minimap_width",
            self.minimap_width
                .map(|width| width.to_string())
                .unwrap_or_else(|| "auto".to_owned()),
        );
        append_setting(&mut source, "rainbow_brackets", self.rainbow_brackets);
        append_setting(&mut source, "sidebar_width", self.sidebar_width);
        append_setting(
            &mut source,
            "editor_table_style",
            self.editor_table_style.as_str(),
        );
        append_setting(&mut source, "reading_style", self.reading_style.as_str());
        append_setting(&mut source, "status_outline", self.status_line.outline);
        append_setting(&mut source, "status_position", self.status_line.position);
        append_setting(&mut source, "status_progress", self.status_line.progress);
        append_setting(
            &mut source,
            "status_statistics",
            self.status_line.statistics,
        );
        append_setting(&mut source, "status_format", self.status_line.format);
        append_setting(&mut source, "theme_mode", self.theme_mode.as_str());
        for (key, value) in self.fonts.entries() {
            append_setting(&mut source, key, value);
        }
        source
    }
}

pub fn initial_minimap_enabled() -> bool {
    std::env::var("ORG_STUDIO_MINIMAP")
        .ok()
        .and_then(|value| match value.as_str() {
            "1" | "true" | "on" => Some(true),
            "0" | "false" | "off" => Some(false),
            _ => None,
        })
        .unwrap_or_else(|| WorkspaceSettings::load().minimap_enabled)
}

pub fn initial_minimap_thumb_visibility(
    fallback: MinimapThumbVisibility,
) -> MinimapThumbVisibility {
    std::env::var("ORG_STUDIO_MINIMAP_THUMB")
        .ok()
        .and_then(|value| match value.as_str() {
            "always" => Some(MinimapThumbVisibility::Always),
            "hover" => Some(MinimapThumbVisibility::Hover),
            _ => None,
        })
        .unwrap_or(fallback)
}

pub fn initial_minimap_width(fallback: Option<u16>) -> Option<u16> {
    std::env::var("ORG_STUDIO_MINIMAP_WIDTH")
        .ok()
        .and_then(|value| match value.as_str() {
            "auto" => Some(None),
            value => value
                .parse::<u16>()
                .ok()
                .filter(|width| (48..=480).contains(width))
                .map(Some),
        })
        .unwrap_or(fallback)
}

pub fn initial_sidebar_width(fallback: u16) -> u16 {
    std::env::var("ORG_STUDIO_SIDEBAR_WIDTH")
        .ok()
        .and_then(|value| value.parse::<u16>().ok())
        .filter(|width| (180..=420).contains(width))
        .unwrap_or(fallback)
}

#[derive(serde::Serialize, serde::Deserialize)]
struct FileTreeUiState {
    version: u8,
    roots: Vec<crate::file_manager::TreeMemory>,
}

pub(crate) fn load_file_tree_state() -> Vec<crate::file_manager::TreeMemory> {
    settings_path()
        .and_then(|path| fs::read(path.with_file_name("workspace-state.json")).ok())
        .and_then(|bytes| serde_json::from_slice::<FileTreeUiState>(&bytes).ok())
        .filter(|state| state.version == 1)
        .map(|state| state.roots)
        .unwrap_or_default()
}

enum FileTreeWrite {
    Save(Vec<crate::file_manager::TreeMemory>),
    Flush(async_channel::Sender<()>),
}

static FILE_TREE_WRITER: OnceLock<mpsc::Sender<FileTreeWrite>> = OnceLock::new();

pub(crate) fn save_file_tree_state(roots: Vec<crate::file_manager::TreeMemory>) {
    let sender = FILE_TREE_WRITER.get_or_init(|| {
        let (sender, receiver) = mpsc::channel();
        std::thread::Builder::new()
            .name("org-studio-tree-state".into())
            .spawn(move || {
                while let Ok(first) = receiver.recv() {
                    let mut latest = None;
                    let mut barriers = Vec::new();
                    for message in std::iter::once(first)
                        .chain(std::iter::from_fn(|| receiver.try_recv().ok()))
                    {
                        match message {
                            FileTreeWrite::Save(roots) => latest = Some(roots),
                            FileTreeWrite::Flush(done) => barriers.push(done),
                        }
                    }
                    if let Some(roots) = latest
                        && let Some(path) =
                            settings_path().map(|path| path.with_file_name("workspace-state.json"))
                    {
                        let result = serde_json::to_string(&FileTreeUiState { version: 1, roots })
                            .map_err(io::Error::other)
                            .and_then(|source| write_settings_file(&path, &source));
                        if let Err(error) = result {
                            tracing::error!(%error, "could not save file tree state");
                        }
                    }
                    for done in barriers {
                        let _ = done.try_send(());
                    }
                }
            })
            .expect("file tree state writer");
        sender
    });
    let _ = sender.send(FileTreeWrite::Save(roots));
}

/// A quit barrier for the existing state writer; no filesystem IO on the UI executor.
pub async fn flush_file_tree_state() {
    if let Some(sender) = FILE_TREE_WRITER.get() {
        let (done, receiver) = async_channel::bounded(1);
        if sender.send(FileTreeWrite::Flush(done)).is_ok() {
            let _ = receiver.recv().await;
        }
    }
}

fn settings_path() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        if let Some(profile) = isolated_profile_dir() {
            return Some(profile.join("settings.conf"));
        }
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .map(|home| home.join(".config/org-studio/settings.conf"))
    }
    #[cfg(not(target_os = "macos"))]
    {
        application_support_dir().map(|path| path.join("settings.conf"))
    }
}

pub(crate) fn application_support_dir() -> Option<PathBuf> {
    if let Some(profile) = isolated_profile_dir() {
        return Some(profile.to_owned());
    }
    #[cfg(target_os = "macos")]
    {
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .map(|home| home.join("Library/Application Support/Org Studio"))
    }
    #[cfg(target_os = "windows")]
    {
        return std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .map(|root| root.join("Org Studio"));
    }
    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    {
        if let Some(root) = std::env::var_os("XDG_CONFIG_HOME") {
            return Some(PathBuf::from(root).join("org-studio"));
        }
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .map(|home| home.join(".config/org-studio"))
    }
}

#[derive(Debug)]
enum Profile {
    User,
    Directory(PathBuf),
    Temporary(tempfile::TempDir),
}

static PROFILE: OnceLock<Profile> = OnceLock::new();

impl Profile {
    fn resolve(default: fn() -> Self) -> Self {
        if !cfg!(test)
            && let Some(path) = std::env::var_os("ORG_STUDIO_PROFILE_DIR").filter(|p| !p.is_empty())
        {
            return Self::Directory(path.into());
        }
        default()
    }

    fn temporary() -> Self {
        Self::Temporary(
            tempfile::Builder::new()
                .prefix("org-studio-test-profile-")
                .tempdir()
                .expect("create isolated application profile"),
        )
    }
}

/// Only a normal interactive build defaults to the user's preferences and history.
/// Visual-check builds use a private profile unless the caller supplies one.
/// Call before creating workers or opening a workspace.
pub fn initialize_application_profile() {
    PROFILE
        .set(Profile::resolve(|| {
            if cfg!(any(test, feature = "visual-check")) {
                Profile::temporary()
            } else {
                Profile::User
            }
        }))
        .expect("application profile already initialized");
}

fn isolated_profile_dir() -> Option<&'static Path> {
    match PROFILE.get_or_init(|| Profile::resolve(Profile::temporary)) {
        Profile::User => None,
        Profile::Directory(path) => Some(path),
        Profile::Temporary(directory) => Some(directory.path()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_directory() -> PathBuf {
        std::env::temp_dir().join(format!(
            "org-studio-settings-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("current time")
                .as_nanos()
        ))
    }

    #[test]
    fn test_configuration_and_application_state_share_an_isolated_profile() {
        let profile = application_support_dir().unwrap();
        assert!(profile.starts_with(std::env::temp_dir()));
        assert!(profile.is_dir());
        assert_eq!(settings_path().unwrap(), profile.join("settings.conf"));
        assert_eq!(
            std::thread::spawn(application_support_dir).join().unwrap(),
            Some(profile),
            "background persistence must use the same isolated profile"
        );
    }

    #[test]
    fn settings_round_trip_and_reject_unknown_versions() {
        let settings = WorkspaceSettings {
            split_ratio: 5_360,
            language: Language::English,
            minimap_enabled: false,
            minimap_thumb_visibility: MinimapThumbVisibility::Hover,
            minimap_width: Some(176),
            sidebar_width: 312,
            rainbow_brackets: false,
            editor_table_style: EditorTableStyle::Source,
            reading_style: crate::preview::PreviewStyleId::WarmClay,
            status_line: StatusLineSettings {
                outline: false,
                position: true,
                progress: false,
                statistics: true,
                format: false,
            },
            theme_mode: ThemeMode::Dark,
            fonts: crate::typography::FontSettings::default(),
        };
        assert_eq!(
            WorkspaceSettings::parse(&settings.serialize()),
            Some(settings)
        );
        assert_eq!(
            WorkspaceSettings::parse("version=99\nminimap_enabled=false\n"),
            None
        );
    }

    #[test]
    fn every_setting_has_its_description_directly_above_it() {
        let source = WorkspaceSettings::default().serialize();
        let mut previous = "";
        for line in source.lines() {
            if let Some((key, _)) = line.split_once('=')
                && !key.starts_with('#')
            {
                assert_eq!(
                    previous,
                    format!(
                        "# {}",
                        setting_description(key).expect("serialized setting has a description")
                    ),
                    "description must be directly above {key}"
                );
            }
            previous = line;
        }
    }

    #[test]
    fn missing_field_uses_product_default() {
        assert_eq!(
            WorkspaceSettings::parse("version=6\n"),
            Some(WorkspaceSettings::default())
        );
        assert_eq!(
            WorkspaceSettings::parse(
                "version=6\nminimap_width=auto\nminimap_thumb_visibility=always\n"
            )
            .expect("auto width settings"),
            WorkspaceSettings::default()
        );
        assert_eq!(
            WorkspaceSettings::parse("version=6\nminimap_width=480\n")
                .expect("manual width settings")
                .minimap_width,
            Some(480)
        );
        assert_eq!(
            WorkspaceSettings::parse("version=6\nminimap_width=999\n")
                .expect("invalid width falls back")
                .minimap_width,
            None
        );
        assert_eq!(
            WorkspaceSettings::parse("version=6\nsidebar_width=320\n")
                .expect("manual sidebar width settings")
                .sidebar_width,
            320
        );
        assert_eq!(
            WorkspaceSettings::parse("version=6\nsidebar_width=999\n")
                .expect("invalid sidebar width falls back")
                .sidebar_width,
            260
        );
        assert_eq!(
            WorkspaceSettings::parse("version=6\nreading_style=warm-clay\n")
                .expect("known reading style")
                .reading_style,
            crate::preview::PreviewStyleId::WarmClay
        );
        assert_eq!(
            WorkspaceSettings::parse("version=6\nreading_style=old-preview\n")
                .expect("unknown reading style falls back")
                .reading_style,
            crate::preview::PreviewStyleId::Base
        );
    }

    #[test]
    fn legacy_soft_wrap_is_ignored_without_resetting_other_settings() {
        let settings = WorkspaceSettings::parse(
            "version=5\nsplit_ratio=6200\nsoft_wrap=false\nlanguage=en\nminimap_enabled=false\nsidebar_width=312\nreading_style=warm-clay\n",
        )
        .expect("version five settings remain readable");

        assert_eq!(settings.split_ratio, 6_200);
        assert_eq!(settings.language, Language::English);
        assert!(!settings.minimap_enabled);
        assert_eq!(settings.sidebar_width, 312);
        assert_eq!(
            settings.reading_style,
            crate::preview::PreviewStyleId::WarmClay
        );
        assert!(
            !settings.serialize().contains("soft_wrap="),
            "an unrelated settings save must remove the legacy global soft-wrap value"
        );
    }

    #[test]
    fn editable_file_is_created_once_without_replacing_user_changes() {
        let directory = test_directory();
        let path = directory.join("settings.conf");
        let settings = WorkspaceSettings::default();
        assert_eq!(
            settings.ensure_editable_file_at(path.clone()).unwrap(),
            path
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), settings.serialize());

        let edited = format!(
            "{}# my own note\n",
            WorkspaceSettings {
                theme_mode: ThemeMode::Dark,
                ..settings.clone()
            }
            .serialize()
        );
        fs::write(&path, &edited).unwrap();
        settings.ensure_editable_file_at(path.clone()).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), edited);
        fs::remove_file(path).unwrap();
        fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn font_preferences_round_trip_and_invalid_fields_are_independent() {
        let settings = WorkspaceSettings::parse(
            r#"version=8
editor_font_family=JetBrains Mono
editor_font_size=19
table_font_family=LXGW WenKai Mono
reading_font_family=PingFang SC
reading_font_size=24
code_font_family=Menlo
code_font_size=13
ui_font_family=Helvetica
ui_font_size=16
font_fallbacks=PingFang SC, Apple Color Emoji, pingfang sc
"#,
        )
        .unwrap();
        assert_eq!(settings.fonts.editor_font_size, 19);
        assert_eq!(
            settings.fonts.table_font_family.as_deref(),
            Some("LXGW WenKai Mono")
        );
        assert_eq!(settings.fonts.reading_font_size, Some(24));
        assert_eq!(settings.fonts.code_font_size, Some(13));
        assert_eq!(settings.fonts.ui_font_size, 16);
        assert_eq!(
            settings.fonts.font_fallbacks,
            ["PingFang SC", "Apple Color Emoji"]
        );
        assert_eq!(
            WorkspaceSettings::parse(&settings.serialize()),
            Some(settings)
        );

        let invalid = WorkspaceSettings::parse(
            r#"version=8
theme_mode=dark
minimap_enabled=false
editor_font_family=
editor_font_size=0
reading_font_size=97
code_font_size=-1
ui_font_size=word
font_fallbacks=auto
"#,
        )
        .unwrap();
        assert_eq!(invalid.fonts, crate::typography::FontSettings::default());
        assert_eq!(invalid.theme_mode, ThemeMode::Dark);
        assert!(!invalid.minimap_enabled);
        for version in 5..=7 {
            assert_eq!(
                WorkspaceSettings::parse(&format!("version={version}\n"))
                    .unwrap()
                    .fonts,
                crate::typography::FontSettings::default()
            );
        }
    }

    #[test]
    fn opening_legacy_configuration_adds_fonts_and_preserves_authored_text() {
        let source = "# my own note\nversion=7\nlanguage=zh-CN\neditor_font_family=My Font\neditor_font_size=21\nunknown_key=keep me\n";
        let upgraded = WorkspaceSettings::add_missing_editor_settings(source).unwrap();
        assert!(upgraded.starts_with("# my own note\nversion=9\nlanguage=zh-CN\n"));
        for line in source.lines().filter(|line| !line.starts_with("version=")) {
            assert!(upgraded.lines().any(|updated| updated == line));
        }
        let fonts = WorkspaceSettings::parse(&upgraded).unwrap().fonts;
        assert_eq!(fonts.editor_font_family.as_deref(), Some("My Font"));
        assert_eq!(fonts.editor_font_size, 21);
        assert_eq!(fonts.reading_font_size, None);
        assert!(upgraded.contains("table_font_family=auto\n"));
        assert_eq!(upgraded.matches("editor_font_family=").count(), 1);
        assert!(WorkspaceSettings::add_missing_editor_settings(&upgraded).is_none());
        assert!(
            WorkspaceSettings::add_missing_editor_settings("version=99\n# preserve\n").is_none()
        );
    }

    #[test]
    fn unrelated_preference_save_keeps_font_edits_made_after_startup() {
        let mut settings = WorkspaceSettings {
            minimap_enabled: false,
            ..WorkspaceSettings::default()
        };
        settings.preserve_font_edits("version=8\neditor_font_size=22\nreading_font_size=18\ncode_font_size=12\nui_font_size=16\neditor_font_family=My Font\ntable_font_family=My Table Font\n");
        assert!(!settings.minimap_enabled);
        assert_eq!(settings.fonts.editor_font_size, 22);
        assert_eq!(settings.fonts.reading_font_size, Some(18));
        assert_eq!(
            settings.fonts.table_font_family.as_deref(),
            Some("My Table Font")
        );
        assert_eq!(
            settings.fonts.editor_font_family.as_deref(),
            Some("My Font")
        );
        assert_eq!(
            WorkspaceSettings::parse(&settings.serialize())
                .unwrap()
                .fonts,
            settings.fonts
        );
    }

    #[test]
    fn concurrent_settings_writes_are_atomic_and_clean_up_temporary_files() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.conf");
        let barrier = std::sync::Barrier::new(2);
        let first = WorkspaceSettings::default().serialize();
        let second = WorkspaceSettings {
            fonts: crate::typography::FontSettings {
                editor_font_size: 22,
                ..Default::default()
            },
            ..Default::default()
        }
        .serialize();
        std::thread::scope(|scope| {
            for source in [&first, &second] {
                let path = &path;
                let barrier = &barrier;
                scope.spawn(move || {
                    for _ in 0..16 {
                        barrier.wait();
                        super::write_settings_file(path, source).unwrap();
                    }
                });
            }
        });
        let source = fs::read_to_string(&path).unwrap();
        assert!(source == first || source == second);
        assert!(WorkspaceSettings::parse(&source).is_some());
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
    }
}
