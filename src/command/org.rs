use super::{BuiltinCommand, OrgDisplayFeature};

pub(crate) struct EditorDisplayCommand {
    pub(crate) name: &'static str,
    pub(crate) aliases: &'static [&'static str],
    pub(crate) label: &'static str,
    pub(crate) command: BuiltinCommand,
}

impl EditorDisplayCommand {
    pub(crate) fn edits_source(&self) -> bool {
        self.command == BuiltinCommand::EditLinkAt
    }
}

pub(crate) const ORG_EDITOR_COMMANDS: &[EditorDisplayCommand] = &[
    EditorDisplayCommand {
        name: "org-studio.org.edit-link",
        aliases: &["org-insert-link"],
        label: "link.edit",
        command: BuiltinCommand::EditLinkAt,
    },
    EditorDisplayCommand {
        name: "org-studio.org.toggle-link-display",
        aliases: &["org-toggle-link-display"],
        label: "display.links",
        command: BuiltinCommand::ToggleOrgDisplay(OrgDisplayFeature::DescriptiveLinks),
    },
    EditorDisplayCommand {
        name: "org-studio.org.toggle-leading-stars",
        aliases: &["org-toggle-leading-stars"],
        label: "display.stars",
        command: BuiltinCommand::ToggleOrgDisplay(OrgDisplayFeature::LeadingStars),
    },
    EditorDisplayCommand {
        name: "org-studio.org.toggle-heading-bullets",
        aliases: &["org-toggle-heading-bullets"],
        label: "display.heading_bullets",
        command: BuiltinCommand::ToggleOrgDisplay(OrgDisplayFeature::HeadingBullets),
    },
    EditorDisplayCommand {
        name: "org-studio.org.toggle-emphasis-markers",
        aliases: &["org-toggle-emphasis-markers"],
        label: "display.emphasis",
        command: BuiltinCommand::ToggleOrgDisplay(OrgDisplayFeature::EmphasisMarkers),
    },
    EditorDisplayCommand {
        name: "org-studio.org.toggle-pretty-entities",
        aliases: &["org-toggle-pretty-entities"],
        label: "display.entities",
        command: BuiltinCommand::ToggleOrgDisplay(OrgDisplayFeature::Entities),
    },
];

pub(crate) const MARKDOWN_EDITOR_COMMANDS: &[EditorDisplayCommand] = &[
    EditorDisplayCommand {
        name: "org-studio.markdown.edit-link",
        aliases: &["markdown-edit-link"],
        label: "link.edit",
        command: BuiltinCommand::EditLinkAt,
    },
    EditorDisplayCommand {
        name: "org-studio.markdown.reveal-source",
        aliases: &["markdown-reveal-source"],
        label: "display.markdown_local",
        command: BuiltinCommand::MarkdownSource { whole: false },
    },
    EditorDisplayCommand {
        name: "org-studio.markdown.toggle-source",
        aliases: &["markdown-toggle-source"],
        label: "display.markdown_full",
        command: BuiltinCommand::MarkdownSource { whole: true },
    },
];
