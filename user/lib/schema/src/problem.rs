//! What the checks of a schema file report (MIKSPEC-0107.R17).

use alloc::string::String;

/// The code of a problem, which is the same in the log and in tools.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Code {
    YamlParseError,
    YamlNotAllowed,
    InvalidType,
    MissingField,
    InvalidKey,
    OwnerMismatch,
    KeyOutsideOwnerNamespace,
    DuplicateKey,
    DefaultOutOfRange,
    DefaultStepMismatch,
    DefaultNotInOptions,
    ViewNotAllowed,
    ThirdPartyScopeNotAllowed,

    ThirdPartyRootPage,
    UnknownPageOrSection,
    EnabledWhenUnknownKey,
    UnknownKeyInLayout,
    UnknownOptionSet,
    LayoutTooManyRows,
    InvalidBounds,
    InvalidOptions,
    ProtectionConflict,
    LimitExceeded,
    SchemaVersionDecreased,
    InvalidL10n,
    RenamedFromCollision,
    SinceExceedsSchemaVersion,
    KeyNotInLayout,
    HiddenKeyInLayout,
    L10nUnknownId,
    PageEntryInFirstParty,
    UnknownMember,
    InvalidPageId,
    InvalidSectionId,
    SeveralAppsPages,
    FileMissing,
}

impl Code {
    /// The name that the checks give the code.
    pub fn name(self) -> &'static str {
        match self {
            Code::YamlParseError => "yaml_parse_error",
            Code::YamlNotAllowed => "yaml_not_allowed",
            Code::InvalidType => "invalid_type",
            Code::MissingField => "missing_field",
            Code::InvalidKey => "invalid_key",
            Code::OwnerMismatch => "owner_mismatch",
            Code::KeyOutsideOwnerNamespace => "key_outside_owner_namespace",
            Code::DuplicateKey => "duplicate_key",
            Code::DefaultOutOfRange => "default_out_of_range",
            Code::DefaultStepMismatch => "default_step_mismatch",
            Code::DefaultNotInOptions => "default_not_in_options",
            Code::ViewNotAllowed => "view_not_allowed",
            Code::ThirdPartyScopeNotAllowed => "third_party_scope_not_allowed",

            Code::ThirdPartyRootPage => "third_party_root_page",
            Code::UnknownPageOrSection => "unknown_page_or_section",
            Code::EnabledWhenUnknownKey => "enabled_when_unknown_key",
            Code::UnknownKeyInLayout => "unknown_key_in_layout",
            Code::UnknownOptionSet => "unknown_option_set",
            Code::LayoutTooManyRows => "layout_too_many_rows",
            Code::InvalidBounds => "invalid_bounds",
            Code::InvalidOptions => "invalid_options",
            Code::ProtectionConflict => "protection_conflict",
            Code::LimitExceeded => "limit_exceeded",
            Code::SchemaVersionDecreased => "schema_version_decreased",
            Code::InvalidL10n => "invalid_l10n",
            Code::RenamedFromCollision => "renamed_from_collision",
            Code::SinceExceedsSchemaVersion => "since_exceeds_schema_version",
            Code::KeyNotInLayout => "key_not_in_layout",
            Code::HiddenKeyInLayout => "hidden_key_in_layout",
            Code::L10nUnknownId => "l10n_unknown_id",
            Code::PageEntryInFirstParty => "page_entry_in_first_party",
            Code::UnknownMember => "unknown_member",

            Code::InvalidPageId => "invalid_page_id",
            Code::InvalidSectionId => "invalid_section_id",
            Code::SeveralAppsPages => "several_apps_pages",
            Code::FileMissing => "file_missing",
        }
    }
}

/// One result of the checks, with the line of the file and the key that it
/// concerns, when there is one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub code: Code,
    pub line: usize,
    pub key: Option<String>,
    /// A warning does not make the file invalid.
    pub warning: bool,
}
