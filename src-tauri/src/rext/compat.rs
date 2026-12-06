//! Strict `X.Y.Z` versions, RExtCore compatibility checks and dependency ranges.
//!
//! Spec: §7 (versioning and compatibility).

use std::fmt;
use std::str::FromStr;

/// Reason codes for strict `X.Y.Z` parsing failures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VersionErrorReason {
    /// Empty version string.
    Empty,
    /// Not exactly three dot separated components (`1.0`, `1.0.0.0`).
    ComponentCount,
    /// A component was empty (`1..0`).
    EmptyComponent,
    /// `v` / `V` prefix present.
    VPrefix,
    /// Pre-release (`-`) or build metadata (`+`) segment present.
    PreReleaseOrBuild,
    /// Component has a leading zero (`01.0.0`).
    LeadingZero,
    /// Component is not plain decimal.
    NonNumeric,
    /// Component does not fit into `u32`.
    OutOfU32,
}

impl VersionErrorReason {
    /// Machine readable reason code.
    pub const fn code(self) -> &'static str {
        match self {
            Self::Empty => "version.empty",
            Self::ComponentCount => "version.component_count",
            Self::EmptyComponent => "version.empty_component",
            Self::VPrefix => "version.v_prefix",
            Self::PreReleaseOrBuild => "version.prerelease_or_build",
            Self::LeadingZero => "version.leading_zero",
            Self::NonNumeric => "version.non_numeric",
            Self::OutOfU32 => "version.out_of_u32",
        }
    }

    /// Spec chapter this rule comes from.
    pub const fn spec_ref(self) -> &'static str {
        "§7.2"
    }
}

/// Strict `X.Y.Z` parse failure (spec §7.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionParseError {
    /// The rejected input.
    pub input: String,
    /// Why it was rejected.
    pub reason: VersionErrorReason,
}

impl VersionParseError {
    /// Machine readable reason code.
    pub const fn code(&self) -> &'static str {
        self.reason.code()
    }

    /// Spec chapter this rule comes from.
    pub const fn spec_ref(&self) -> &'static str {
        self.reason.spec_ref()
    }
}

impl fmt::Display for VersionParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({}): {:?}", self.code(), self.spec_ref(), self.input)
    }
}

impl std::error::Error for VersionParseError {}

/// A product or RExtCore compatibility version, strictly `X.Y.Z`.
///
/// Spec §7.2: three components, each a `u32` decimal without leading zeros,
/// no `v` prefix, no pre-release, no build metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct StrictVersion {
    /// Major component.
    pub major: u32,
    /// Minor component.
    pub minor: u32,
    /// Patch component.
    pub patch: u32,
}

impl StrictVersion {
    /// Build a version from components.
    pub const fn new(major: u32, minor: u32, patch: u32) -> Self {
        Self {
            major,
            minor,
            patch,
        }
    }

    /// Parse a strict `X.Y.Z` version.
    pub fn parse(text: &str) -> Result<Self, VersionParseError> {
        let err = |reason: VersionErrorReason| VersionParseError {
            input: text.to_string(),
            reason,
        };

        if text.is_empty() {
            return Err(err(VersionErrorReason::Empty));
        }
        if text.starts_with('v') || text.starts_with('V') {
            return Err(err(VersionErrorReason::VPrefix));
        }
        if text.contains('-') || text.contains('+') {
            return Err(err(VersionErrorReason::PreReleaseOrBuild));
        }

        let parts: Vec<&str> = text.split('.').collect();
        if parts.len() != 3 {
            return Err(err(VersionErrorReason::ComponentCount));
        }

        let mut components = [0u32; 3];
        for (index, part) in parts.iter().enumerate() {
            if part.is_empty() {
                return Err(err(VersionErrorReason::EmptyComponent));
            }
            if part.len() > 1 && part.starts_with('0') {
                return Err(err(VersionErrorReason::LeadingZero));
            }
            if !part.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(err(VersionErrorReason::NonNumeric));
            }
            match part.parse::<u64>() {
                Ok(value) if value <= u64::from(u32::MAX) => {
                    components[index] = value as u32;
                }
                _ => return Err(err(VersionErrorReason::OutOfU32)),
            }
        }

        Ok(Self::new(components[0], components[1], components[2]))
    }
}

impl fmt::Display for StrictVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

impl FromStr for StrictVersion {
    type Err = VersionParseError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::parse(text)
    }
}

/// Reason codes for dependency range parsing failures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VersionRangeErrorReason {
    /// Empty requirement string.
    Empty,
    /// Pre-release / build metadata present in the requirement.
    PreReleaseOrBuild,
    /// Unsupported comparator (`^`, `~`, `=`, `*`, bare version, ...).
    InvalidComparator,
    /// A comparator operand is not a strict `X.Y.Z` version.
    InvalidVersion,
    /// The requirement could not be handed to `semver::VersionReq`.
    Invalid,
}

impl VersionRangeErrorReason {
    /// Machine readable reason code.
    pub const fn code(self) -> &'static str {
        match self {
            Self::Empty => "version_req.empty",
            Self::PreReleaseOrBuild => "version_req.prerelease_or_build",
            Self::InvalidComparator => "version_req.invalid_comparator",
            Self::InvalidVersion => "version_req.invalid_version",
            Self::Invalid => "version_req.invalid",
        }
    }

    /// Spec chapter this rule comes from.
    pub const fn spec_ref(self) -> &'static str {
        "§7.4"
    }
}

/// Dependency / conflict range parse failure (spec §7.4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionRangeError {
    /// The rejected input.
    pub input: String,
    /// Why it was rejected.
    pub reason: VersionRangeErrorReason,
    /// The offending token, when the failure is token specific.
    pub token: Option<String>,
}

impl VersionRangeError {
    /// Machine readable reason code.
    pub const fn code(&self) -> &'static str {
        self.reason.code()
    }

    /// Spec chapter this rule comes from.
    pub const fn spec_ref(&self) -> &'static str {
        self.reason.spec_ref()
    }
}

impl fmt::Display for VersionRangeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({}): {:?}", self.code(), self.spec_ref(), self.input)
    }
}

impl std::error::Error for VersionRangeError {}

/// A dependency / conflict version range built from comparison comparators.
///
/// Only `>=X.Y.Z`, `>X.Y.Z`, `<=X.Y.Z`, `<X.Y.Z` comparators separated by
/// spaces are accepted (`'>=1.2.2'`, `'>=1.2.0 <2.0.0'`), and every operand
/// must be a strict `X.Y.Z` version (spec §7.4). Matching is delegated to
/// `semver::VersionReq`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionRange {
    normalized: String,
    requirement: semver::VersionReq,
}

impl VersionRange {
    /// Parse a dependency range such as `'>=1.2.2'` or `'>=1.2.0 <2.0.0'`.
    pub fn parse(text: &str) -> Result<Self, VersionRangeError> {
        let err = |reason: VersionRangeErrorReason, token: Option<&str>| VersionRangeError {
            input: text.to_string(),
            reason,
            token: token.map(str::to_string),
        };

        if text.is_empty() {
            return Err(err(VersionRangeErrorReason::Empty, None));
        }
        // Explicitly reject pre-release / build metadata before semver parsing.
        if text.contains('-') || text.contains('+') {
            return Err(err(VersionRangeErrorReason::PreReleaseOrBuild, None));
        }

        let mut tokens = 0usize;
        let mut normalized = String::new();
        let mut requirement_text = String::new();
        for token in text.split_whitespace() {
            let (op, operand) = if let Some(rest) = token.strip_prefix(">=") {
                (">=", rest)
            } else if let Some(rest) = token.strip_prefix("<=") {
                ("<=", rest)
            } else if let Some(rest) = token.strip_prefix('>') {
                (">", rest)
            } else if let Some(rest) = token.strip_prefix('<') {
                ("<", rest)
            } else {
                return Err(err(VersionRangeErrorReason::InvalidComparator, Some(token)));
            };

            let version = StrictVersion::parse(operand)
                .map_err(|_| err(VersionRangeErrorReason::InvalidVersion, Some(token)))?;

            if !normalized.is_empty() {
                normalized.push(' ');
                // `semver::VersionReq` separates comparators with commas.
                requirement_text.push_str(", ");
            }
            let operand = version.to_string();
            normalized.push_str(op);
            normalized.push_str(&operand);
            requirement_text.push_str(op);
            requirement_text.push_str(&operand);
            tokens += 1;
        }

        if tokens == 0 {
            return Err(err(VersionRangeErrorReason::Empty, None));
        }

        let requirement = semver::VersionReq::parse(&requirement_text)
            .map_err(|_| err(VersionRangeErrorReason::Invalid, None))?;
        Ok(Self {
            normalized,
            requirement,
        })
    }

    /// Whether `version` satisfies this range.
    pub fn matches(&self, version: StrictVersion) -> bool {
        let candidate = semver::Version::new(
            u64::from(version.major),
            u64::from(version.minor),
            u64::from(version.patch),
        );
        self.requirement.matches(&candidate)
    }
}

impl fmt::Display for VersionRange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.normalized)
    }
}

/// RExtCore compatibility check (spec §7.3).
///
/// `core` is the current RExtCore `rextcoreCompatVersion`, `plugin_required` is
/// the plugin's `rextcoreCompatVersion`. Compatible when the majors are equal
/// and `core >= plugin_required` (Minor compared before Patch).
pub fn is_core_compatible(core: StrictVersion, plugin_required: StrictVersion) -> bool {
    core.major == plugin_required.major && core >= plugin_required
}

/// RExtCore compatibility failure carrying both versions (spec §7.3).
///
/// Spec §7.3 requires failure logs to print the plugin requirement and the
/// current RExtCore value, so both are kept structured instead of formatting a
/// message in the checker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoreCompatError {
    /// Plugin `name` the check was performed for.
    pub name: String,
    /// Plugin `rextcoreCompatVersion` (the required baseline).
    pub required: StrictVersion,
    /// Current RExtCore `rextcoreCompatVersion`.
    pub current: StrictVersion,
}

impl CoreCompatError {
    /// Machine readable reason code.
    pub const fn code(&self) -> &'static str {
        "compat.core_mismatch"
    }

    /// Spec chapter this rule comes from.
    pub const fn spec_ref(&self) -> &'static str {
        "§7.3"
    }
}

impl fmt::Display for CoreCompatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // exact log shape required by spec §7.3.
        write!(
            f,
            "RExtCore compatibility mismatch: {}, required={}, current={}",
            self.name, self.required, self.current
        )
    }
}

impl std::error::Error for CoreCompatError {}

/// [`is_core_compatible`] that returns the structured mismatch instead of a
/// bare `false` (spec §7.3).
///
/// `core` and `plugin_required` keep the order of [`is_core_compatible`];
/// `plugin_name` is only used for the error payload.
pub fn ensure_core_compatible(
    core: StrictVersion,
    plugin_required: StrictVersion,
    plugin_name: &str,
) -> Result<(), CoreCompatError> {
    if is_core_compatible(core, plugin_required) {
        return Ok(());
    }
    Err(CoreCompatError {
        name: plugin_name.to_string(),
        required: plugin_required,
        current: core,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_error(text: &str) -> VersionParseError {
        StrictVersion::parse(text).expect_err("expected parse failure")
    }

    #[test]
    fn rext_compat_strict_version_parses_valid() {
        let version = StrictVersion::parse("1.2.2").expect("valid");
        assert_eq!(version, StrictVersion::new(1, 2, 2));
        assert_eq!(version.to_string(), "1.2.2");
        assert_eq!(
            StrictVersion::parse("0.0.0").expect("valid"),
            StrictVersion::new(0, 0, 0)
        );
        assert_eq!(
            StrictVersion::parse("4294967295.4294967295.4294967295").expect("valid"),
            StrictVersion::new(u32::MAX, u32::MAX, u32::MAX)
        );
    }

    #[test]
    fn rext_compat_strict_version_rejects_leading_zero() {
        let error = parse_error("01.0.0");
        assert_eq!(error.reason, VersionErrorReason::LeadingZero);
        assert_eq!(error.code(), "version.leading_zero");
        assert_eq!(error.spec_ref(), "§7.2");
    }

    #[test]
    fn rext_compat_strict_version_rejects_missing_and_extra_components() {
        assert_eq!(
            parse_error("1.0").reason,
            VersionErrorReason::ComponentCount
        );
        assert_eq!(
            parse_error("1.0.0.0").reason,
            VersionErrorReason::ComponentCount
        );
        assert_eq!(
            parse_error("1..0").reason,
            VersionErrorReason::EmptyComponent
        );
        assert_eq!(parse_error("").reason, VersionErrorReason::Empty);
    }

    #[test]
    fn rext_compat_strict_version_rejects_v_prefix() {
        assert_eq!(parse_error("v1.0.0").reason, VersionErrorReason::VPrefix);
        assert_eq!(parse_error("V1.0.0").reason, VersionErrorReason::VPrefix);
    }

    #[test]
    fn rext_compat_strict_version_rejects_prerelease_and_build() {
        assert_eq!(
            parse_error("1.0.0-beta").reason,
            VersionErrorReason::PreReleaseOrBuild
        );
        assert_eq!(
            parse_error("1.0.0-beta.1").reason,
            VersionErrorReason::PreReleaseOrBuild
        );
        assert_eq!(
            parse_error("1.0.0+build.1").reason,
            VersionErrorReason::PreReleaseOrBuild
        );
    }

    #[test]
    fn rext_compat_strict_version_rejects_out_of_u32() {
        let error = parse_error("4294967296.0.0");
        assert_eq!(error.reason, VersionErrorReason::OutOfU32);
        assert_eq!(
            parse_error("1.0.4294967296").reason,
            VersionErrorReason::OutOfU32
        );
    }

    #[test]
    fn rext_compat_strict_version_rejects_non_numeric() {
        assert_eq!(parse_error("1.x.0").reason, VersionErrorReason::NonNumeric);
        assert_eq!(parse_error(" 1.0.0").reason, VersionErrorReason::NonNumeric);
    }

    #[test]
    fn rext_compat_strict_version_orders_by_components() {
        assert!(StrictVersion::new(2, 5, 1) > StrictVersion::new(2, 5, 0));
        assert!(StrictVersion::new(1, 1, 0) > StrictVersion::new(1, 0, 9));
    }

    #[test]
    fn rext_compat_core_formula_matches_spec_table() {
        let case = |core: &str, plugin: &str| {
            is_core_compatible(
                StrictVersion::parse(core).expect("core"),
                StrictVersion::parse(plugin).expect("plugin"),
            )
        };
        assert!(case("2.5.1", "2.5.0"));
        assert!(!case("2.4.9", "2.5.0"));
        assert!(!case("2.5.1", "2.5.3"));
        assert!(!case("2.0.0", "1.4.0"));
        assert!(case("1.1.0", "1.0.0"));
        assert!(case("2.5.0", "2.5.0"));
    }

    #[test]
    fn rext_compat_range_parses_single_comparator() {
        let range = VersionRange::parse(">=1.2.2").expect("valid");
        assert_eq!(range.to_string(), ">=1.2.2");
        assert!(range.matches(StrictVersion::new(1, 2, 2)));
        assert!(range.matches(StrictVersion::new(1, 3, 0)));
        assert!(!range.matches(StrictVersion::new(1, 2, 1)));
    }

    #[test]
    fn rext_compat_range_parses_comparator_set() {
        let range = VersionRange::parse(">=1.2.0 <2.0.0").expect("valid");
        assert!(range.matches(StrictVersion::new(1, 2, 0)));
        assert!(range.matches(StrictVersion::new(1, 9, 9)));
        assert!(!range.matches(StrictVersion::new(2, 0, 0)));
        assert!(!range.matches(StrictVersion::new(1, 1, 9)));
    }

    #[test]
    fn rext_compat_range_rejects_prerelease_and_build() {
        let error = VersionRange::parse(">=1.2.0-beta").expect_err("rejected");
        assert_eq!(error.reason, VersionRangeErrorReason::PreReleaseOrBuild);
        assert_eq!(error.code(), "version_req.prerelease_or_build");
        assert_eq!(error.spec_ref(), "§7.4");

        let error = VersionRange::parse(">=1.2.0+build").expect_err("rejected");
        assert_eq!(error.reason, VersionRangeErrorReason::PreReleaseOrBuild);
    }

    #[test]
    fn rext_compat_range_parses_operator_boundaries() {
        let greater = VersionRange::parse(">1.2.2").expect("valid");
        assert!(!greater.matches(StrictVersion::new(1, 2, 2)));
        assert!(greater.matches(StrictVersion::new(1, 2, 3)));

        let less_equal = VersionRange::parse("<=1.2.2").expect("valid");
        assert!(less_equal.matches(StrictVersion::new(1, 2, 2)));
        assert!(!less_equal.matches(StrictVersion::new(1, 2, 3)));

        let triple = VersionRange::parse(">=1.2.0 <1.3.0 >=1.2.2").expect("valid");
        assert_eq!(triple.to_string(), ">=1.2.0 <1.3.0 >=1.2.2");
        assert!(!triple.matches(StrictVersion::new(1, 2, 1)));
        assert!(triple.matches(StrictVersion::new(1, 2, 2)));
        assert!(triple.matches(StrictVersion::new(1, 2, 9)));
        assert!(!triple.matches(StrictVersion::new(1, 3, 0)));
    }

    #[test]
    fn rext_compat_range_rejects_empty_and_bad_comparators() {
        let error = VersionRange::parse("").expect_err("rejected");
        assert_eq!(error.reason, VersionRangeErrorReason::Empty);
        assert_eq!(error.code(), "version_req.empty");

        for bad in ["^1.2.3", "~1.2.3", "=1.2.3", "*", "1.2.3"] {
            let error = VersionRange::parse(bad).expect_err("rejected");
            assert_eq!(
                error.reason,
                VersionRangeErrorReason::InvalidComparator,
                "unexpected reason for {bad:?}"
            );
            assert_eq!(
                error.code(),
                "version_req.invalid_comparator",
                "for {bad:?}"
            );
        }

        let error = VersionRange::parse(">=*").expect_err("rejected");
        assert_eq!(error.reason, VersionRangeErrorReason::InvalidVersion);
        assert_eq!(error.code(), "version_req.invalid_version");
    }

    #[test]
    fn rext_compat_range_rejects_non_strict_operands() {
        let error = VersionRange::parse(">=1.2").expect_err("rejected");
        assert_eq!(error.reason, VersionRangeErrorReason::InvalidVersion);
        assert_eq!(error.code(), "version_req.invalid_version");

        let error = VersionRange::parse(">=01.2.0").expect_err("rejected");
        assert_eq!(error.reason, VersionRangeErrorReason::InvalidVersion);
    }

    #[test]
    fn rext_compat_error_carries_required_and_current() {
        let error = ensure_core_compatible(
            StrictVersion::new(2, 4, 9),
            StrictVersion::new(2, 5, 0),
            "EnhancedUX",
        )
        .expect_err("incompatible");
        assert_eq!(error.name, "EnhancedUX");
        assert_eq!(error.required, StrictVersion::new(2, 5, 0));
        assert_eq!(error.current, StrictVersion::new(2, 4, 9));
        assert_eq!(error.code(), "compat.core_mismatch");
        assert_eq!(error.spec_ref(), "§7.3");
        // Spec §7.3 fixes this exact log shape.
        assert_eq!(
            error.to_string(),
            "RExtCore compatibility mismatch: EnhancedUX, required=2.5.0, current=2.4.9"
        );
    }

    #[test]
    fn rext_compat_ensure_accepts_compatible_matrix() {
        let case = |core: &str, plugin: &str| {
            ensure_core_compatible(
                StrictVersion::parse(core).expect("core"),
                StrictVersion::parse(plugin).expect("plugin"),
                "Plugin",
            )
            .is_ok()
        };
        assert!(case("2.5.1", "2.5.0"));
        assert!(case("1.1.0", "1.0.0"));
        assert!(case("2.5.0", "2.5.0"));
        assert!(!case("2.4.9", "2.5.0"));
        assert!(!case("2.5.1", "2.5.3"));
        assert!(!case("1.4.0", "2.0.0"));
    }
}
