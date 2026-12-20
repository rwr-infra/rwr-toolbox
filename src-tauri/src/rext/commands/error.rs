use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::rext::compat::CoreCompatError;
use crate::rext::installer::{ConflictSource, InstallerError};
use crate::rext::manifest::ManifestError;
use crate::rext::pack::PackError;
use crate::rext::package::PackageError;
use crate::rext::scanner::ScanError;
use crate::rext::state::{PluginsConfigError, StateError};

use super::error_map::{installer_error, package_error, scan_error, state_error};

/// Canonical serializable shape for every RExt error crossing the Tauri
/// boundary.
///
/// `code` is the machine readable reason code (`rext.game_running`,
/// `installer.*`, `state.*`, `package.*`, ...), `spec_ref` the spec chapter the
/// rule comes from and `message` a human readable diagnostic. No command turns
/// a structured backend error into a plain string. `details` only carries
/// structured payloads the UI renders (dependents, dependency names, required
/// versions, ...); internal error types and source chains never leak.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SerializedError {
    /// Machine readable reason code.
    pub code: String,
    /// Spec chapter this rule comes from.
    pub spec_ref: String,
    /// Human readable diagnostic.
    pub message: String,
    /// Structured payload for UI display.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<Map<String, Value>>,
}

impl SerializedError {
    /// Build one structured error.
    pub fn new(
        code: impl Into<String>,
        spec_ref: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            code: code.into(),
            spec_ref: spec_ref.into(),
            message: message.into(),
            details: None,
        }
    }

    /// Attach the structured payload rendered by the UI.
    pub(super) fn with_details(mut self, details: Option<Value>) -> Self {
        self.details = details.and_then(|value| value.as_object().cloned());
        self
    }

    /// The game is running; every mutating command is blocked (spec §9.2
    /// step 7).
    pub fn game_running() -> Self {
        Self::new(
            "rext.game_running",
            "§9.2",
            "Running With Rifles (rwr_game.exe) is running; close the game before changing RExt plugins",
        )
    }
}

impl From<InstallerError> for SerializedError {
    fn from(error: InstallerError) -> Self {
        installer_error(&error)
    }
}

impl From<ScanError> for SerializedError {
    fn from(error: ScanError) -> Self {
        scan_error(&error)
    }
}

impl From<StateError> for SerializedError {
    fn from(error: StateError) -> Self {
        state_error(&error)
    }
}

impl From<PluginsConfigError> for SerializedError {
    fn from(error: PluginsConfigError) -> Self {
        plugins_config_error(&error)
    }
}

impl From<PackageError> for SerializedError {
    fn from(error: PackageError) -> Self {
        package_error(&error)
    }
}

impl From<ManifestError> for SerializedError {
    fn from(error: ManifestError) -> Self {
        manifest_error(&error)
    }
}

impl From<CoreCompatError> for SerializedError {
    fn from(error: CoreCompatError) -> Self {
        core_compat_error(&error)
    }
}

impl From<PackError> for SerializedError {
    fn from(error: PackError) -> Self {
        SerializedError::new(error.code(), error.spec_ref(), error.to_string())
    }
}

pub(super) fn conflict_source_label(source: ConflictSource) -> &'static str {
    match source {
        ConflictSource::PackageDeclares => "package",
        ConflictSource::InstalledDeclares => "installed",
    }
}

pub(super) fn core_compat_error(error: &CoreCompatError) -> SerializedError {
    SerializedError::new(
        error.code(),
        error.spec_ref(),
        format!(
            "Plugin `{}` requires RExtCore {} but the installed core is {}",
            error.name, error.required, error.current
        ),
    )
    .with_details(Some(json!({
        "name": error.name,
        "required": error.required.to_string(),
        "current": error.current.to_string(),
    })))
}

pub(super) fn manifest_error(error: &ManifestError) -> SerializedError {
    SerializedError::new(
        error.code(),
        error.spec_ref(),
        format!("RExt manifest is invalid ({})", error.code()),
    )
    .with_details(Some(json!({ "reason": error.code() })))
}

pub(super) fn plugins_config_error(error: &PluginsConfigError) -> SerializedError {
    let (message, details) = match error {
        PluginsConfigError::Io { context, message } => (
            format!("plugins.yaml could not be accessed while {context}: {message}"),
            Some(json!({ "context": context })),
        ),
        PluginsConfigError::Bom => ("plugins.yaml starts with a UTF-8 BOM".to_string(), None),
        PluginsConfigError::SymlinkedConfig { path } => (
            format!("plugins.yaml is a symbolic link: {path}"),
            Some(json!({ "path": path })),
        ),
        PluginsConfigError::InvalidUtf8 => ("plugins.yaml is not valid UTF-8".to_string(), None),
        PluginsConfigError::YamlSyntax { message } => (
            format!("plugins.yaml has a YAML syntax error: {message}"),
            None,
        ),
        PluginsConfigError::AliasNotAllowed => {
            ("plugins.yaml must not use YAML aliases".to_string(), None)
        }
        PluginsConfigError::AnchorNotAllowed => {
            ("plugins.yaml must not use YAML anchors".to_string(), None)
        }
        PluginsConfigError::MultipleDocuments { count } => (
            format!("plugins.yaml has {count} YAML documents, expected one"),
            Some(json!({ "count": count })),
        ),
        PluginsConfigError::RootNotMapping => {
            ("plugins.yaml root must be a mapping".to_string(), None)
        }
        PluginsConfigError::MissingEnabled => {
            ("plugins.yaml has no `enabled` key".to_string(), None)
        }
        PluginsConfigError::UnknownKey { key } => (
            format!("plugins.yaml has an unknown key: {key}"),
            Some(json!({ "key": key })),
        ),
        PluginsConfigError::InvalidType { index } => match index {
            Some(index) => (
                format!("plugins.yaml enabled[{index}] is not a string"),
                Some(json!({ "index": index })),
            ),
            None => (
                "plugins.yaml `enabled` is not a list of strings".to_string(),
                None,
            ),
        },
        PluginsConfigError::InvalidName { name, reason } => (
            format!(
                "plugins.yaml entry `{name}` is not a valid plugin name ({})",
                reason.code()
            ),
            Some(json!({ "name": name, "reason": reason.code() })),
        ),
        PluginsConfigError::DuplicateEntry { name } => (
            format!("plugins.yaml lists `{name}` more than once"),
            Some(json!({ "name": name })),
        ),
        PluginsConfigError::VerificationMismatch { expected, actual } => (
            "plugins.yaml did not match after the atomic replace".to_string(),
            Some(json!({ "expected": expected, "actual": actual })),
        ),
    };
    SerializedError::new(error.code(), error.spec_ref(), message).with_details(details)
}
