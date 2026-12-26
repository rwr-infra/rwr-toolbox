use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use zip::ZipArchive;

use crate::rext::manifest::{parse_manifest_bytes, FileSection, Manifest, Sha256Hex};
use crate::rext::package::PackageError;
use crate::rext::state::{read_installed_view, PluginStatus};

use super::constants::SUBPLUGINS_REL;
use super::error::InstallerError;
use super::fs_util::{io_error, sha256_bytes};
use super::preconditions::broken_detail;
use super::transaction::Transaction;

// ---------------------------------------------------------------------------
// Staging
// ---------------------------------------------------------------------------

pub(super) struct StagedFile {
    pub(super) section: FileSection,
    pub(super) target: String,
    pub(super) staged: PathBuf,
    pub(super) sha256: Sha256Hex,
}

pub(super) struct StagedPackage {
    pub(super) manifest_staged: PathBuf,
    pub(super) manifest_sha256: Sha256Hex,
    /// Raw `manifest.yaml` bytes as validated (spec §8.2 rule 6 backfill).
    pub(super) manifest_bytes: Vec<u8>,
    pub(super) files: Vec<StagedFile>,
}

pub(super) fn stage_package(
    transaction: &Transaction,
    package_path: &Path,
    manifest: &Manifest,
) -> Result<StagedPackage, InstallerError> {
    let file = fs::File::open(package_path)
        .map_err(|error| io_error(format!("open {}", package_path.display()), error))?;
    let mut archive = ZipArchive::new(file).map_err(|error| {
        InstallerError::Package(PackageError::Zip {
            message: error.to_string(),
        })
    })?;

    let manifest_bytes = {
        let mut entry = archive
            .by_name("manifest.yaml")
            .map_err(|error| InstallerError::Io {
                context: format!("read manifest.yaml from {}", package_path.display()),
                message: error.to_string(),
            })?;
        let mut bytes = Vec::new();
        entry
            .read_to_end(&mut bytes)
            .map_err(|error| io_error("read manifest.yaml", error))?;
        bytes
    };
    let reparsed = parse_manifest_bytes(&manifest_bytes)
        .map_err(|error| InstallerError::Package(PackageError::Manifest { source: error }))?;
    if &reparsed != manifest {
        return Err(InstallerError::PackageChanged);
    }
    let manifest_sha256 = Sha256Hex::from_bytes(sha256_bytes(&manifest_bytes));
    let manifest_staged = transaction.stage_bytes("manifest.yaml", &manifest_bytes)?;

    let mut files = Vec::new();
    for (section, entry) in manifest.files.all() {
        let mut zip_entry = archive
            .by_name(&entry.path)
            .map_err(|error| InstallerError::Io {
                context: format!("read {} from {}", entry.path, package_path.display()),
                message: error.to_string(),
            })?;
        let mut bytes = Vec::new();
        zip_entry
            .read_to_end(&mut bytes)
            .map_err(|error| io_error(format!("read {}", entry.path), error))?;
        let actual = Sha256Hex::from_bytes(sha256_bytes(&bytes));
        if actual != entry.sha256 {
            return Err(InstallerError::Package(PackageError::HashMismatch {
                path: entry.path.clone(),
                expected: entry.sha256.to_string(),
                actual: actual.to_string(),
            }));
        }
        let staged = transaction.stage_bytes(&entry.path, &bytes)?;
        files.push(StagedFile {
            section,
            target: entry.target.clone(),
            staged,
            sha256: actual,
        });
    }
    Ok(StagedPackage {
        manifest_staged,
        manifest_sha256,
        manifest_bytes,
        files,
    })
}

pub(super) fn installed_status(
    game_dir: &Path,
    name: &str,
) -> Result<PluginStatus, InstallerError> {
    let view = read_installed_view(game_dir)?;
    let Some(plugin) = view.plugin(name) else {
        return Err(InstallerError::VerificationFailed {
            path: format!("{SUBPLUGINS_REL}/{name}"),
            expected: "installed plugin".to_string(),
            actual: "missing".to_string(),
        });
    };
    if plugin.status == PluginStatus::Broken {
        return Err(InstallerError::VerificationFailed {
            path: format!("{SUBPLUGINS_REL}/{name}"),
            expected: "installed".to_string(),
            actual: broken_detail(plugin),
        });
    }
    Ok(plugin.status)
}
