//! §8.4 VERSIONINFO tag write path: build a complete `RT_VERSION` resource
//! blob from scratch and insert or replace it inside the `.rsrc` section of
//! an EXE.
//!
//! Like [`super::pe`], this module works on byte buffers only; file IO stays
//! with the installer (CP4c). The writer parses the existing resource
//! directory into a neutral tree, injects the version resource and serializes
//! the whole tree again, so every unrelated resource (icons, manifests, ...)
//! keeps its payload bytes.
//!
//! Layout rule: when the rebuilt `.rsrc` content fits the section's current
//! raw size it is written in place (trailing slack zeroed). Otherwise the
//! section's raw data is relocated to the end of the file. Sections after
//! `.rsrc` are deliberately *not* shifted: the §8.3 fingerprint hashes the raw
//! address of every non-`.rsrc` section, so moving one would change the
//! identity of the patched EXE — the exact property the tag design depends
//! on. `.rsrc` is excluded from that hash, so only its `VirtualSize`,
//! `SizeOfRawData` and `PointerToRawData` change; `VirtualAddress` and every
//! other section stay untouched.
//!
//! EXEs without a `.rsrc` section are rejected here; presenting that case to
//! the user is the installer's job (CP4c).

use super::manifest::Sha256Hex;
use super::pe::{
    PeError, PeImage, PeKind, Section, VersionTags, EXCLUDED_SECTION, TAG_GAME_VERSION,
    TAG_ORIGINAL_SHA256, TAG_PATCHED_TIMESTAMP, TAG_SECTION_FINGERPRINT,
};

/// Resource type of the VERSIONINFO resource (`RT_VERSION`).
const RT_VERSION: u32 = 16;
/// Name id used for a freshly written `RT_VERSION` resource.
const VERSION_NAME_ID: u32 = 1;
/// Language id used for a freshly written `RT_VERSION` resource (`0409`).
const VERSION_LANGUAGE_ID: u32 = 0x0409;
/// Code page of the written version payload (`0x04B0`, UTF-16).
const VERSION_CODE_PAGE: u32 = 0x04b0;
/// High bit marking a named (string) directory entry name.
const NAME_IS_STRING: u32 = 0x8000_0000;
/// High bit marking a directory child offset.
const CHILD_IS_DIRECTORY: u32 = 0x8000_0000;
/// `VS_FIXEDFILEINFO` size in bytes.
const FIXED_FILE_INFO_BYTES: usize = 52;
/// Data directory index of the resource table.
const RESOURCE_DIRECTORY_INDEX: usize = 2;
/// Header of a resource directory (characteristics through entry counts).
const RESOURCE_DIR_HEADER: usize = 16;
/// One resource directory entry.
const RESOURCE_DIR_ENTRY: usize = 8;
/// One resource data entry.
const RESOURCE_DATA_ENTRY: usize = 16;
/// Longest tag value accepted; keeps every `VS_VERSIONINFO` length inside the
/// 16-bit fields while allowing arbitrary human labels (spec §8.4).
const MAX_TAG_VALUE_CHARS: usize = 4096;

/// Structured §8.4 VERSIONINFO write failure: reason code plus spec chapter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VersionInfoError {
    /// The PE itself could not be parsed or read.
    Pe(PeError),
    /// The EXE has no `.rsrc` section to host the version resource.
    NoResourceSection,
    /// The existing resource tree is malformed or beyond the writer's scope.
    ResourceLayout {
        /// What failed.
        detail: &'static str,
    },
    /// A tag is missing, empty or not in the §8.4 shape.
    TagValue {
        /// Tag name that failed validation.
        field: &'static str,
    },
    /// The built version resource exceeds the 16-bit `VS_VERSIONINFO` limits.
    BlobTooLarge {
        /// Blob length in bytes.
        len: usize,
    },
    /// `.rsrc` cannot grow into the virtual space before the next section.
    Space {
        /// What failed.
        detail: &'static str,
    },
    /// The post-write invariant self-check failed (structured guard).
    SelfCheck {
        /// Which invariant failed.
        detail: &'static str,
    },
}

impl VersionInfoError {
    /// Machine readable reason code.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Pe(_) => "versioninfo.pe",
            Self::NoResourceSection => "versioninfo.no_rsrc",
            Self::ResourceLayout { .. } => "versioninfo.resource_layout",
            Self::TagValue { .. } => "versioninfo.tag_value",
            Self::BlobTooLarge { .. } => "versioninfo.blob_too_large",
            Self::Space { .. } => "versioninfo.space",
            Self::SelfCheck { .. } => "versioninfo.self_check",
        }
    }

    /// Spec chapter this rule comes from.
    pub const fn spec_ref(&self) -> &'static str {
        "§8.4"
    }
}

impl std::fmt::Display for VersionInfoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({}): {:?}", self.code(), self.spec_ref(), self)
    }
}

impl std::error::Error for VersionInfoError {}

/// Build a complete `RT_VERSION` resource blob from scratch (spec §8.4).
///
/// The blob is a `VS_VERSIONINFO` root carrying a 52 byte all-zero
/// `VS_FIXEDFILEINFO` (file/product versions stay 0 — legal, and the four
/// tags are the identity), a `StringFileInfo` block with one `040904B0`
/// string table holding the present tags in §8.4 order, and a
/// `VarFileInfo`/`Translation` entry for language `0409`, code page `1200`.
/// Everything is UTF-16LE; `wLength`, `wValueLength` and `wType` are exact and
/// each block is padded to a 32-bit boundary. Container blocks
/// (`StringFileInfo`, the string table, `VarFileInfo`) carry `wType == 0`;
/// only the `String` leaves are text (`wType == 1`). Tags left `None` are
/// omitted. Values are bounded by [`add_version_resource`]'s validation; a
/// caller building a blob directly with a value longer than the 16-bit length
/// fields would produce a malformed blob.
pub fn build_version_tags(tags: &VersionTags) -> Vec<u8> {
    let mut strings = Vec::with_capacity(4);
    for (field, value) in [
        (TAG_ORIGINAL_SHA256, tags.original_sha256.as_deref()),
        (TAG_SECTION_FINGERPRINT, tags.section_fingerprint.as_deref()),
        (TAG_GAME_VERSION, tags.game_version.as_deref()),
        (TAG_PATCHED_TIMESTAMP, tags.patched_timestamp.as_deref()),
    ] {
        if let Some(value) = value {
            strings.push(string_block(field, value));
        }
    }
    let table = version_block("040904B0", 0, &[], 0, &strings);
    let string_file_info = version_block("StringFileInfo", 0, &[], 0, std::slice::from_ref(&table));
    let mut translation = Vec::with_capacity(4);
    translation.extend_from_slice(&VERSION_LANGUAGE_ID.to_le_bytes()[..2]);
    translation.extend_from_slice(&VERSION_CODE_PAGE.to_le_bytes()[..2]);
    let var = version_block("Translation", 0, &translation, 4, &[]);
    let var_file_info = version_block("VarFileInfo", 0, &[], 0, std::slice::from_ref(&var));
    version_block(
        "VS_VERSION_INFO",
        0,
        &fixed_file_info(),
        FIXED_FILE_INFO_BYTES as u16,
        &[string_file_info, var_file_info],
    )
}

/// Insert or replace the `RT_VERSION` resource of `exe_bytes` (spec §8.4).
///
/// Requires all four §8.4 tags to be present and well-formed: a partially
/// tagged EXE would classify as unknown under §8.5, so the writer refuses to
/// produce one. Returns the patched EXE bytes, a copy of the input.
///
/// The `.rsrc` section keeps its virtual address. If the rebuilt resource
/// tree does not fit the current raw size the section's raw data moves to the
/// end of the file (see the module docs for why no other section moves).
/// Before returning, the output is re-parsed and the §8.3 fingerprint is
/// asserted unchanged while the tags are read back and compared to `tags`.
///
/// EXEs without a `.rsrc` section are a [`VersionInfoError::NoResourceSection`];
/// the caller (CP4c) reports that case instead of writing anything.
pub fn add_version_resource(
    exe_bytes: &[u8],
    tags: &VersionTags,
) -> Result<Vec<u8>, VersionInfoError> {
    validate_tags(tags)?;
    let blob = build_version_tags(tags);
    // Guards the 16-bit `wLength`/`wValueLength` fields: a tag longer than the
    // 16-bit lengths would make `build_version_tags` truncate them, but the
    // resulting blob is then necessarily larger than `u16::MAX`. Values are
    // also capped by `validate_tags` before the build.
    if blob.len() > u16::MAX as usize {
        return Err(VersionInfoError::BlobTooLarge { len: blob.len() });
    }
    let image = PeImage::parse(exe_bytes).map_err(VersionInfoError::Pe)?;
    let fingerprint_before = image.section_fingerprint();
    let rsrc_index = image
        .sections()
        .iter()
        .position(|section| section.name == EXCLUDED_SECTION)
        .ok_or(VersionInfoError::NoResourceSection)?;
    let rsrc = image.sections()[rsrc_index].clone();
    let header = pe_header_fields(exe_bytes, image.kind())?;
    let dir_rva = le_u32(exe_bytes, header.resource_directory_offset)
        .ok_or_else(|| resource_layout("missing resource data directory"))?;
    let dir_size = le_u32(exe_bytes, header.resource_directory_offset + 4)
        .ok_or_else(|| resource_layout("missing resource data directory size"))?;
    if dir_rva == 0 || dir_size == 0 {
        return Err(resource_layout("resource data directory is empty"));
    }
    let rsrc_va = rsrc.virtual_address;
    let rsrc_relative = dir_rva
        .checked_sub(rsrc_va)
        .ok_or_else(|| resource_layout("resource directory RVA outside .rsrc"))?;
    if rsrc_relative as u64 >= rsrc.raw_size as u64 {
        return Err(resource_layout("resource directory RVA outside .rsrc"));
    }
    let dir_offset = rsrc.raw_address as usize + rsrc_relative as usize;
    let mut tree = parse_resource_tree(exe_bytes, &image, &rsrc, dir_offset, dir_size)?;
    insert_version_resource(&mut tree, blob);
    let content = layout_resource_tree(&tree, rsrc_va)?;
    let new_len = content.len();
    if new_len > u32::MAX as usize {
        return Err(VersionInfoError::Space {
            detail: "resource tree exceeds the 32-bit PE limits",
        });
    }
    let new_virtual_size = rsrc.virtual_size.max(new_len as u32);
    let next_virtual = image
        .sections()
        .iter()
        .map(|section| section.virtual_address)
        .filter(|va| *va > rsrc_va)
        .min();
    let section_entry = header.section_table_offset + rsrc_index * 40;
    let mut out = exe_bytes.to_vec();
    if new_len <= rsrc.raw_size as usize {
        // In place: overwrite the section payload and zero the slack so no
        // stale resource bytes survive the rebuild.
        let start = rsrc.raw_address as usize;
        let raw_end = start + rsrc.raw_size as usize;
        out[start..start + new_len].copy_from_slice(&content);
        out[start + new_len..raw_end].fill(0);
        if new_virtual_size != rsrc.virtual_size {
            put_u32(&mut out, section_entry + 8, new_virtual_size);
        }
        write_data_directory(&mut out, &header, rsrc_va, new_len as u32);
    } else {
        // Relocation: append the rebuilt section payload at the end of the
        // file, leaving every other section's raw address alone (§8.3).
        let alignment = header.file_alignment;
        if alignment == 0 || !alignment.is_power_of_two() {
            return Err(resource_layout("invalid file alignment"));
        }
        let alignment = alignment as usize;
        let new_raw_address = align_up(out.len(), alignment).ok_or(VersionInfoError::Space {
            detail: "resource section raw alignment overflow",
        })?;
        let new_raw_size = align_up(new_len, alignment).ok_or(VersionInfoError::Space {
            detail: "resource section raw alignment overflow",
        })?;
        if new_raw_address
            .checked_add(new_raw_size)
            .is_none_or(|end| end > u32::MAX as usize)
        {
            return Err(VersionInfoError::Space {
                detail: "relocated resource section exceeds the 32-bit file limits",
            });
        }
        out.resize(new_raw_address, 0);
        out.extend_from_slice(&content);
        out.resize(new_raw_address + new_raw_size, 0);
        put_u32(&mut out, section_entry + 8, new_virtual_size);
        put_u32(&mut out, section_entry + 16, new_raw_size as u32);
        put_u32(&mut out, section_entry + 20, new_raw_address as u32);
        write_data_directory(&mut out, &header, rsrc_va, new_len as u32);
    }
    // Section virtual occupancy is `VirtualSize`; raw padding from the file
    // alignment is not part of the virtual extent.
    match next_virtual {
        Some(next_va) if new_virtual_size > next_va - rsrc_va => {
            return Err(VersionInfoError::Space {
                detail: "resource section out of virtual space",
            });
        }
        Some(_) => {}
        None => {
            // `.rsrc` is the highest-VA section: growing it may enlarge the
            // image, so `SizeOfImage` follows when needed.
            if header.section_alignment == 0 || !header.section_alignment.is_power_of_two() {
                return Err(resource_layout("invalid section alignment"));
            }
            let image_end =
                rsrc_va
                    .checked_add(new_virtual_size)
                    .ok_or(VersionInfoError::Space {
                        detail: "image end exceeds the 32-bit address space",
                    })?;
            let required = align_up(image_end as usize, header.section_alignment as usize)
                .filter(|end| *end <= u32::MAX as usize)
                .ok_or(VersionInfoError::Space {
                    detail: "image end exceeds the 32-bit address space",
                })?;
            let current = le_u32(&out, header.size_of_image_offset)
                .ok_or_else(|| resource_layout("missing SizeOfImage"))?;
            if required > current as usize {
                put_u32(&mut out, header.size_of_image_offset, required as u32);
            }
        }
    }
    // Self-check (part of the public contract): the written EXE must parse,
    // read back exactly the requested tags and keep the §8.3 fingerprint.
    let written = PeImage::parse(&out).map_err(|_| VersionInfoError::SelfCheck {
        detail: "written EXE does not parse",
    })?;
    if written.section_fingerprint() != fingerprint_before {
        return Err(VersionInfoError::SelfCheck {
            detail: "section fingerprint changed",
        });
    }
    let read_back = written
        .read_version_info()
        .map_err(|_| VersionInfoError::SelfCheck {
            detail: "written version resource does not read back",
        })?;
    if read_back != *tags {
        return Err(VersionInfoError::SelfCheck {
            detail: "version tags read back differ",
        });
    }
    Ok(out)
}

/// Validate the four §8.4 tags before anything is written.
fn validate_tags(tags: &VersionTags) -> Result<(), VersionInfoError> {
    for (field, value, is_hash) in [
        (TAG_ORIGINAL_SHA256, tags.original_sha256.as_deref(), true),
        (
            TAG_SECTION_FINGERPRINT,
            tags.section_fingerprint.as_deref(),
            true,
        ),
        (TAG_GAME_VERSION, tags.game_version.as_deref(), false),
        (
            TAG_PATCHED_TIMESTAMP,
            tags.patched_timestamp.as_deref(),
            false,
        ),
    ] {
        let Some(value) = value else {
            return Err(VersionInfoError::TagValue { field });
        };
        if value.is_empty() || value.contains('\0') || value.chars().count() > MAX_TAG_VALUE_CHARS {
            return Err(VersionInfoError::TagValue { field });
        }
        if is_hash && Sha256Hex::parse(value).is_none() {
            return Err(VersionInfoError::TagValue { field });
        }
    }
    Ok(())
}

/// Append a `VS_VERSIONINFO` block with the given key, value and children.
fn version_block(
    key: &str,
    value_type: u16,
    value: &[u8],
    value_length: u16,
    children: &[Vec<u8>],
) -> Vec<u8> {
    let mut block = vec![0u8; 6];
    block.extend_from_slice(&utf16z(key));
    pad4(&mut block);
    block.extend_from_slice(value);
    if !children.is_empty() {
        pad4(&mut block);
        for (index, child) in children.iter().enumerate() {
            if index > 0 {
                pad4(&mut block);
            }
            block.extend_from_slice(child);
        }
    }
    let length = block.len() as u16;
    debug_assert!(
        block.len() <= u16::MAX as usize,
        "VS_VERSIONINFO block exceeds the 16-bit wLength field"
    );
    put_u16(&mut block, 0, length);
    put_u16(&mut block, 2, value_length);
    put_u16(&mut block, 4, value_type);
    block
}

/// One `String` block of the version string table.
fn string_block(key: &str, value: &str) -> Vec<u8> {
    let units = value.encode_utf16().count() + 1;
    debug_assert!(
        units <= u16::MAX as usize,
        "version tag value exceeds the 16-bit wValueLength field"
    );
    version_block(key, 1, &utf16z(value), units as u16, &[])
}

/// `VS_FIXEDFILEINFO` with the file/product versions left at zero (§8.4).
fn fixed_file_info() -> [u8; FIXED_FILE_INFO_BYTES] {
    let mut info = [0u8; FIXED_FILE_INFO_BYTES];
    info[0..4].copy_from_slice(&0xFEEF_04BDu32.to_le_bytes()); // dwSignature
    info[4..8].copy_from_slice(&0x0001_0000u32.to_le_bytes()); // dwStrucVersion 1.0
    info[24..28].copy_from_slice(&0x0000_003Fu32.to_le_bytes()); // dwFileFlagsMask
    info[32..36].copy_from_slice(&0x0004_0004u32.to_le_bytes()); // dwFileOS VOS_NT_WINDOWS32
    info[36..40].copy_from_slice(&1u32.to_le_bytes()); // dwFileType VFT_APP
    info
}

/// UTF-16LE encoded string with a trailing NUL.
fn utf16z(text: &str) -> Vec<u8> {
    let mut bytes: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
    bytes.extend_from_slice(&[0, 0]);
    bytes
}

fn pad4(bytes: &mut Vec<u8>) {
    while !bytes.len().is_multiple_of(4) {
        bytes.push(0);
    }
}

/// Optional header fields the writer needs from the raw PE header.
struct PeHeaderFields {
    section_table_offset: usize,
    file_alignment: u32,
    section_alignment: u32,
    size_of_image_offset: usize,
    /// File offset of the resource data directory RVA field.
    resource_directory_offset: usize,
}

fn pe_header_fields(bytes: &[u8], kind: PeKind) -> Result<PeHeaderFields, VersionInfoError> {
    let e_lfanew =
        le_u32(bytes, 0x3c).ok_or_else(|| resource_layout("missing DOS header"))? as usize;
    let optional_header_offset = e_lfanew
        .checked_add(24)
        .ok_or_else(|| resource_layout("optional header out of bounds"))?;
    let optional_header_size = le_u16(bytes, e_lfanew + 20)
        .ok_or_else(|| resource_layout("missing optional header size"))?
        as usize;
    let (count_offset, entries_offset) = match kind {
        PeKind::Pe32 => (92usize, 96usize),
        PeKind::Pe32Plus => (108usize, 112usize),
    };
    let directory_count = le_u32(bytes, optional_header_offset + count_offset)
        .ok_or_else(|| resource_layout("missing data directory count"))?;
    if directory_count as usize <= RESOURCE_DIRECTORY_INDEX {
        return Err(resource_layout("resource data directory not declared"));
    }
    let resource_directory_offset =
        optional_header_offset + entries_offset + RESOURCE_DIRECTORY_INDEX * 8;
    if optional_header_offset + optional_header_size < resource_directory_offset + 8 {
        return Err(resource_layout(
            "optional header too small for the resource data directory",
        ));
    }
    Ok(PeHeaderFields {
        section_table_offset: optional_header_offset + optional_header_size,
        file_alignment: le_u32(bytes, optional_header_offset + 36)
            .ok_or_else(|| resource_layout("missing file alignment"))?,
        section_alignment: le_u32(bytes, optional_header_offset + 32)
            .ok_or_else(|| resource_layout("missing section alignment"))?,
        size_of_image_offset: optional_header_offset + 56,
        resource_directory_offset,
    })
}

fn write_data_directory(out: &mut [u8], header: &PeHeaderFields, rva: u32, size: u32) {
    put_u32(out, header.resource_directory_offset, rva);
    put_u32(out, header.resource_directory_offset + 4, size);
}

fn resource_layout(detail: &'static str) -> VersionInfoError {
    VersionInfoError::ResourceLayout { detail }
}

fn le_u16(bytes: &[u8], offset: usize) -> Option<u16> {
    bytes
        .get(offset..offset + 2)
        .map(|word| u16::from_le_bytes([word[0], word[1]]))
}

fn le_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    bytes
        .get(offset..offset + 4)
        .map(|word| u32::from_le_bytes([word[0], word[1], word[2], word[3]]))
}

fn put_u16(target: &mut [u8], offset: usize, value: u16) {
    target[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
}

fn put_u32(target: &mut [u8], offset: usize, value: u32) {
    target[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn align4(value: usize) -> usize {
    (value + 3) & !3
}

fn align_up(value: usize, alignment: usize) -> Option<usize> {
    value.div_ceil(alignment).checked_mul(alignment)
}

/// Header fields shared by resource directories.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct ResourceDirHeader {
    characteristics: u32,
    time_date_stamp: u32,
    major_version: u16,
    minor_version: u16,
}

/// One resource directory entry name: numeric id or named string.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ResourceName {
    Id(u32),
    Named(String),
}

/// One resource data entry plus its payload.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ResourcePayload {
    code_page: u32,
    reserved: u32,
    bytes: Vec<u8>,
}

/// Language level of the resource tree.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ResourceLeaf {
    name: ResourceName,
    payload: ResourcePayload,
}

/// Name level of the resource tree (`type → name → language`).
#[derive(Debug, Clone, PartialEq, Eq)]
struct ResourceNameLevel {
    header: ResourceDirHeader,
    name: ResourceName,
    leaves: Vec<ResourceLeaf>,
}

/// Type level of the resource tree.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ResourceType {
    header: ResourceDirHeader,
    name: ResourceName,
    names: Vec<ResourceNameLevel>,
}

/// Neutral model of the whole resource tree.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ResourceTree {
    header: ResourceDirHeader,
    types: Vec<ResourceType>,
}

/// Parsed resource directory used to rebuild the tree model.
struct ParsedDir {
    header: ResourceDirHeader,
    entries: Vec<(ResourceName, ResourceChild)>,
}

/// Child of a directory entry.
enum ResourceChild {
    Directory(ParsedDir),
    Data(ResourcePayload),
}

/// Parser walking the existing resource directory inside `.rsrc`.
struct ResourceParser<'a> {
    bytes: &'a [u8],
    image: &'a PeImage<'a>,
    /// File offset of the resource directory root.
    root: usize,
    /// End of the directory structures (declared extent, capped by `.rsrc`).
    region_end: usize,
    /// Directory offsets on the current path, to reject cycles.
    path: Vec<usize>,
}

impl ResourceParser<'_> {
    fn parse(&mut self) -> Result<ParsedDir, VersionInfoError> {
        self.parse_dir(0, 0)
    }

    fn parse_dir(&mut self, relative: u32, depth: usize) -> Result<ParsedDir, VersionInfoError> {
        if depth > 2 {
            return Err(resource_layout(
                "resource directories nested below the language level",
            ));
        }
        let offset = self
            .root
            .checked_add(relative as usize)
            .ok_or_else(|| resource_layout("resource directory offset overflow"))?;
        let header_end = offset
            .checked_add(RESOURCE_DIR_HEADER)
            .filter(|end| *end <= self.region_end)
            .ok_or_else(|| resource_layout("resource directory out of bounds"))?;
        if self.path.contains(&offset) {
            return Err(resource_layout("resource directory cycle"));
        }
        let directory = &self.bytes[offset..header_end];
        let named = u16::from_le_bytes([directory[12], directory[13]]) as usize;
        let ids = u16::from_le_bytes([directory[14], directory[15]]) as usize;
        header_end
            .checked_add((named + ids) * RESOURCE_DIR_ENTRY)
            .filter(|end| *end <= self.region_end)
            .ok_or_else(|| resource_layout("resource entry array out of bounds"))?;
        let header = ResourceDirHeader {
            characteristics: le_u32(directory, 0)
                .ok_or_else(|| resource_layout("missing resource characteristics"))?,
            time_date_stamp: le_u32(directory, 4)
                .ok_or_else(|| resource_layout("missing resource timestamp"))?,
            major_version: le_u16(directory, 8)
                .ok_or_else(|| resource_layout("missing resource major version"))?,
            minor_version: le_u16(directory, 10)
                .ok_or_else(|| resource_layout("missing resource minor version"))?,
        };
        self.path.push(offset);
        let mut entries = Vec::with_capacity(named + ids);
        for index in 0..named + ids {
            // Header and entry array were range checked above.
            let entry_offset = header_end + index * RESOURCE_DIR_ENTRY;
            let name_field = le_u32(self.bytes, entry_offset)
                .ok_or_else(|| resource_layout("missing resource entry name"))?;
            let child_field = le_u32(self.bytes, entry_offset + 4)
                .ok_or_else(|| resource_layout("missing resource entry child"))?;
            let name = if name_field & NAME_IS_STRING != 0 {
                ResourceName::Named(self.parse_name_string(name_field & !NAME_IS_STRING)?)
            } else {
                ResourceName::Id(name_field)
            };
            let child = if child_field & CHILD_IS_DIRECTORY != 0 {
                ResourceChild::Directory(
                    self.parse_dir(child_field & !CHILD_IS_DIRECTORY, depth + 1)?,
                )
            } else {
                ResourceChild::Data(self.parse_data(child_field)?)
            };
            entries.push((name, child));
        }
        self.path.pop();
        Ok(ParsedDir { header, entries })
    }

    fn parse_name_string(&self, relative: u32) -> Result<String, VersionInfoError> {
        let offset = self
            .root
            .checked_add(relative as usize)
            .ok_or_else(|| resource_layout("resource name offset overflow"))?;
        let length = le_u16(self.bytes, offset)
            .filter(|_| offset + 2 <= self.region_end)
            .ok_or_else(|| resource_layout("resource name out of bounds"))?
            as usize;
        offset
            .checked_add(2 + length * 2)
            .filter(|end| *end <= self.region_end)
            .ok_or_else(|| resource_layout("resource name out of bounds"))?;
        let units: Vec<u16> = self.bytes[offset + 2..offset + 2 + length * 2]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|chunk| u16::from_le_bytes(*chunk))
            .collect();
        String::from_utf16(&units).map_err(|_| resource_layout("resource name is not UTF-16"))
    }

    fn parse_data(&self, relative: u32) -> Result<ResourcePayload, VersionInfoError> {
        let offset = self
            .root
            .checked_add(relative as usize)
            .ok_or_else(|| resource_layout("resource data entry offset overflow"))?;
        offset
            .checked_add(RESOURCE_DATA_ENTRY)
            .filter(|end| *end <= self.region_end)
            .ok_or_else(|| resource_layout("resource data entry out of bounds"))?;
        let entry = &self.bytes[offset..offset + RESOURCE_DATA_ENTRY];
        let rva = le_u32(entry, 0).ok_or_else(|| resource_layout("missing resource data RVA"))?;
        let size = le_u32(entry, 4).ok_or_else(|| resource_layout("missing resource data size"))?;
        let code_page =
            le_u32(entry, 8).ok_or_else(|| resource_layout("missing resource code page"))?;
        let reserved =
            le_u32(entry, 12).ok_or_else(|| resource_layout("missing resource reserved field"))?;
        let (start, section_end) = self
            .image
            .sections()
            .iter()
            .find_map(|section| {
                let delta = rva.checked_sub(section.virtual_address)?;
                if delta < section.raw_size {
                    let start = section.raw_address as usize + delta as usize;
                    Some((
                        start,
                        section.raw_address as usize + section.raw_size as usize,
                    ))
                } else {
                    None
                }
            })
            .ok_or_else(|| resource_layout("resource payload RVA is not mapped"))?;
        let payload_end = start
            .checked_add(size as usize)
            .filter(|end| *end <= section_end && *end <= self.bytes.len())
            .ok_or_else(|| resource_layout("resource payload out of bounds"))?;
        Ok(ResourcePayload {
            code_page,
            reserved,
            bytes: self.bytes[start..payload_end].to_vec(),
        })
    }
}

/// Parse the `.rsrc` resource tree into the neutral model.
fn parse_resource_tree(
    bytes: &[u8],
    image: &PeImage<'_>,
    rsrc: &Section,
    root: usize,
    dir_size: u32,
) -> Result<ResourceTree, VersionInfoError> {
    let rsrc_end = rsrc.raw_address as usize + rsrc.raw_size as usize;
    let region_end = root
        .checked_add(dir_size as usize)
        .map(|end| end.min(rsrc_end))
        .ok_or_else(|| resource_layout("resource directory size overflow"))?;
    let mut parser = ResourceParser {
        bytes,
        image,
        root,
        region_end,
        path: Vec::new(),
    };
    let parsed = parser.parse()?;
    let mut types = Vec::with_capacity(parsed.entries.len());
    for (name, child) in parsed.entries {
        let ResourceChild::Directory(type_dir) = child else {
            return Err(resource_layout(
                "resource type entry does not point to a directory",
            ));
        };
        let mut names = Vec::with_capacity(type_dir.entries.len());
        for (name_name, name_child) in type_dir.entries {
            let ResourceChild::Directory(name_dir) = name_child else {
                return Err(resource_layout(
                    "resource name entry does not point to a directory",
                ));
            };
            let mut leaves = Vec::with_capacity(name_dir.entries.len());
            for (leaf_name, leaf_child) in name_dir.entries {
                let ResourceChild::Data(payload) = leaf_child else {
                    return Err(resource_layout(
                        "resource language entry does not point to data",
                    ));
                };
                leaves.push(ResourceLeaf {
                    name: leaf_name,
                    payload,
                });
            }
            names.push(ResourceNameLevel {
                header: name_dir.header,
                name: name_name,
                leaves,
            });
        }
        types.push(ResourceType {
            header: type_dir.header,
            name,
            names,
        });
    }
    Ok(ResourceTree {
        header: parsed.header,
        types,
    })
}

/// Insert (or replace) the `RT_VERSION` payload in the tree.
///
/// A new type subtree follows the CP4a reader's entry-0 assumption: exactly
/// one name entry and one language entry. Existing type/name/language entries
/// are preserved; every language leaf of an existing `RT_VERSION` gets the
/// new payload so whichever entry the reader picks is consistent.
fn insert_version_resource(tree: &mut ResourceTree, blob: Vec<u8>) {
    let existing = tree
        .types
        .iter()
        .position(|ty| ty.name == ResourceName::Id(RT_VERSION));
    let Some(index) = existing else {
        let name_level = ResourceNameLevel {
            header: ResourceDirHeader::default(),
            name: ResourceName::Id(VERSION_NAME_ID),
            leaves: vec![version_leaf(blob)],
        };
        let new_type = ResourceType {
            header: ResourceDirHeader::default(),
            name: ResourceName::Id(RT_VERSION),
            names: vec![name_level],
        };
        let insert_at = tree
            .types
            .iter()
            .position(|ty| matches!(&ty.name, ResourceName::Id(id) if *id > RT_VERSION))
            .unwrap_or(tree.types.len());
        tree.types.insert(insert_at, new_type);
        return;
    };
    let type_entry = &mut tree.types[index];
    if type_entry.names.is_empty() {
        type_entry.names.push(ResourceNameLevel {
            header: ResourceDirHeader::default(),
            name: ResourceName::Id(VERSION_NAME_ID),
            leaves: vec![version_leaf(blob)],
        });
        return;
    }
    for name_level in &mut type_entry.names {
        if name_level.leaves.is_empty() {
            name_level.leaves.push(version_leaf(blob.clone()));
        } else {
            for leaf in &mut name_level.leaves {
                leaf.payload.bytes = blob.clone();
            }
        }
    }
}

fn version_leaf(blob: Vec<u8>) -> ResourceLeaf {
    ResourceLeaf {
        name: ResourceName::Id(VERSION_LANGUAGE_ID),
        payload: ResourcePayload {
            code_page: VERSION_CODE_PAGE,
            reserved: 0,
            bytes: blob,
        },
    }
}

type TypeOffsets = Vec<usize>;
type NameOffsets = Vec<Vec<usize>>;
type LeafOffsets = Vec<Vec<Vec<usize>>>;
type StringOffsets = Vec<Vec<Vec<Option<usize>>>>;

/// Serialize the model into a fresh `.rsrc` content blob.
///
/// Layout: root directory, type directories, name directories, data entries,
/// name strings, payloads. Directory entry order is preserved (named entries
/// stay first) and the `RT_VERSION` type is inserted in ascending id order.
fn layout_resource_tree(tree: &ResourceTree, rsrc_va: u32) -> Result<Vec<u8>, VersionInfoError> {
    check_entry_count(tree.types.len())?;
    for ty in &tree.types {
        check_entry_count(ty.names.len())?;
        for name in &ty.names {
            check_entry_count(name.leaves.len())?;
        }
    }

    let mut cursor = RESOURCE_DIR_HEADER + tree.types.len() * RESOURCE_DIR_ENTRY;
    let mut type_dir_offsets: TypeOffsets = Vec::with_capacity(tree.types.len());
    for ty in &tree.types {
        type_dir_offsets.push(cursor);
        advance(
            &mut cursor,
            RESOURCE_DIR_HEADER + ty.names.len() * RESOURCE_DIR_ENTRY,
        )?;
    }
    let mut name_dir_offsets: NameOffsets = Vec::with_capacity(tree.types.len());
    for ty in &tree.types {
        let mut per_type = Vec::with_capacity(ty.names.len());
        for name in &ty.names {
            per_type.push(cursor);
            advance(
                &mut cursor,
                RESOURCE_DIR_HEADER + name.leaves.len() * RESOURCE_DIR_ENTRY,
            )?;
        }
        name_dir_offsets.push(per_type);
    }
    let mut data_entry_offsets: LeafOffsets = Vec::with_capacity(tree.types.len());
    for ty in &tree.types {
        let mut per_type = Vec::with_capacity(ty.names.len());
        for name in &ty.names {
            let mut per_name = Vec::with_capacity(name.leaves.len());
            for _ in &name.leaves {
                per_name.push(cursor);
                advance(&mut cursor, RESOURCE_DATA_ENTRY)?;
            }
            per_type.push(per_name);
        }
        data_entry_offsets.push(per_type);
    }
    let mut type_string_offsets: Vec<Option<usize>> = Vec::with_capacity(tree.types.len());
    let mut name_string_offsets: Vec<Vec<Option<usize>>> = Vec::with_capacity(tree.types.len());
    let mut lang_string_offsets: StringOffsets = Vec::with_capacity(tree.types.len());
    for ty in &tree.types {
        type_string_offsets.push(match &ty.name {
            ResourceName::Named(text) => Some(reserve_string(&mut cursor, text)?),
            ResourceName::Id(_) => None,
        });
        let mut per_type_name = Vec::with_capacity(ty.names.len());
        let mut per_type_lang = Vec::with_capacity(ty.names.len());
        for name in &ty.names {
            per_type_name.push(match &name.name {
                ResourceName::Named(text) => Some(reserve_string(&mut cursor, text)?),
                ResourceName::Id(_) => None,
            });
            let mut per_name_lang = Vec::with_capacity(name.leaves.len());
            for leaf in &name.leaves {
                per_name_lang.push(match &leaf.name {
                    ResourceName::Named(text) => Some(reserve_string(&mut cursor, text)?),
                    ResourceName::Id(_) => None,
                });
            }
            per_type_lang.push(per_name_lang);
        }
        name_string_offsets.push(per_type_name);
        lang_string_offsets.push(per_type_lang);
    }
    let mut payload_offsets: LeafOffsets = Vec::with_capacity(tree.types.len());
    for ty in &tree.types {
        let mut per_type = Vec::with_capacity(ty.names.len());
        for name in &ty.names {
            let mut per_name = Vec::with_capacity(name.leaves.len());
            for leaf in &name.leaves {
                let offset = align4(cursor);
                if offset >= NAME_IS_STRING as usize {
                    return Err(resource_layout(
                        "resource tree too large for 32-bit offsets",
                    ));
                }
                cursor = offset;
                per_name.push(offset);
                advance(&mut cursor, leaf.payload.bytes.len())?;
            }
            per_type.push(per_name);
        }
        payload_offsets.push(per_type);
    }
    let total = cursor;
    let mut writer = TreeWriter {
        out: vec![0u8; total],
        rsrc_va,
    };
    let named_types = tree
        .types
        .iter()
        .filter(|ty| matches!(ty.name, ResourceName::Named(_)))
        .count();
    writer.write_dir_header(0, &tree.header, named_types, tree.types.len() - named_types);
    let mut entry = RESOURCE_DIR_HEADER;
    for (index, ty) in tree.types.iter().enumerate() {
        let name_field = entry_name_field(&ty.name, type_string_offsets[index])?;
        writer.write_name_string(&ty.name, type_string_offsets[index]);
        writer.write_entry(
            entry,
            name_field,
            CHILD_IS_DIRECTORY | type_dir_offsets[index] as u32,
        );
        entry += RESOURCE_DIR_ENTRY;
        write_type_dir(
            &mut writer,
            type_dir_offsets[index],
            ty,
            &TypeLayout {
                name_dirs: &name_dir_offsets[index],
                name_strings: &name_string_offsets[index],
                data_entries: &data_entry_offsets[index],
                lang_strings: &lang_string_offsets[index],
                payloads: &payload_offsets[index],
            },
        )?;
    }
    Ok(writer.out)
}

/// Per-type offsets resolved by the layout pass.
struct TypeLayout<'a> {
    name_dirs: &'a [usize],
    name_strings: &'a [Option<usize>],
    data_entries: &'a [Vec<usize>],
    lang_strings: &'a [Vec<Option<usize>>],
    payloads: &'a [Vec<usize>],
}

/// Names of child directories relative to the root.
fn write_type_dir(
    writer: &mut TreeWriter,
    dir_offset: usize,
    ty: &ResourceType,
    layout: &TypeLayout<'_>,
) -> Result<(), VersionInfoError> {
    let named = ty
        .names
        .iter()
        .filter(|name| matches!(name.name, ResourceName::Named(_)))
        .count();
    writer.write_dir_header(dir_offset, &ty.header, named, ty.names.len() - named);
    let mut entry = dir_offset + RESOURCE_DIR_HEADER;
    for (index, name_level) in ty.names.iter().enumerate() {
        let name_field = entry_name_field(&name_level.name, layout.name_strings[index])?;
        writer.write_name_string(&name_level.name, layout.name_strings[index]);
        writer.write_entry(
            entry,
            name_field,
            CHILD_IS_DIRECTORY | layout.name_dirs[index] as u32,
        );
        entry += RESOURCE_DIR_ENTRY;
        write_name_dir(
            writer,
            layout.name_dirs[index],
            name_level,
            &layout.data_entries[index],
            &layout.lang_strings[index],
            &layout.payloads[index],
        )?;
    }
    Ok(())
}

/// One name level: language entries pointing at data entries.
fn write_name_dir(
    writer: &mut TreeWriter,
    dir_offset: usize,
    name_level: &ResourceNameLevel,
    data_entry_offsets: &[usize],
    lang_string_offsets: &[Option<usize>],
    payload_offsets: &[usize],
) -> Result<(), VersionInfoError> {
    let named = name_level
        .leaves
        .iter()
        .filter(|leaf| matches!(leaf.name, ResourceName::Named(_)))
        .count();
    writer.write_dir_header(
        dir_offset,
        &name_level.header,
        named,
        name_level.leaves.len() - named,
    );
    let mut entry = dir_offset + RESOURCE_DIR_HEADER;
    for (index, leaf) in name_level.leaves.iter().enumerate() {
        let name_field = entry_name_field(&leaf.name, lang_string_offsets[index])?;
        writer.write_name_string(&leaf.name, lang_string_offsets[index]);
        let data_entry = data_entry_offsets[index];
        writer.write_entry(entry, name_field, data_entry as u32);
        entry += RESOURCE_DIR_ENTRY;
        let payload_offset = payload_offsets[index];
        let rva = u32::try_from(writer.rsrc_va as u64 + payload_offset as u64)
            .map_err(|_| resource_layout("resource payload RVA overflow"))?;
        let payload = &leaf.payload;
        put_u32(&mut writer.out, data_entry, rva);
        put_u32(&mut writer.out, data_entry + 4, payload.bytes.len() as u32);
        put_u32(&mut writer.out, data_entry + 8, payload.code_page);
        put_u32(&mut writer.out, data_entry + 12, payload.reserved);
        writer.out[payload_offset..payload_offset + payload.bytes.len()]
            .copy_from_slice(&payload.bytes);
    }
    Ok(())
}

fn entry_name_field(
    name: &ResourceName,
    string_offset: Option<usize>,
) -> Result<u32, VersionInfoError> {
    match name {
        ResourceName::Id(id) => Ok(*id),
        ResourceName::Named(_) => {
            let Some(offset) = string_offset else {
                return Err(resource_layout("missing resource name string offset"));
            };
            Ok(NAME_IS_STRING | offset as u32)
        }
    }
}

fn check_entry_count(count: usize) -> Result<(), VersionInfoError> {
    if count > u16::MAX as usize {
        Err(resource_layout(
            "too many entries in one resource directory",
        ))
    } else {
        Ok(())
    }
}

fn advance(cursor: &mut usize, amount: usize) -> Result<(), VersionInfoError> {
    let next = cursor
        .checked_add(amount)
        .filter(|value| *value < NAME_IS_STRING as usize)
        .ok_or_else(|| resource_layout("resource tree too large for 32-bit offsets"))?;
    *cursor = next;
    Ok(())
}

fn reserve_string(cursor: &mut usize, text: &str) -> Result<usize, VersionInfoError> {
    let offset = align4(*cursor);
    if offset >= NAME_IS_STRING as usize {
        return Err(resource_layout(
            "resource tree too large for 32-bit offsets",
        ));
    }
    *cursor = offset;
    advance(cursor, 2 + text.encode_utf16().count() * 2)?;
    Ok(offset)
}

/// Byte writer for the rebuilt resource tree.
struct TreeWriter {
    out: Vec<u8>,
    rsrc_va: u32,
}

impl TreeWriter {
    fn write_dir_header(
        &mut self,
        offset: usize,
        header: &ResourceDirHeader,
        named: usize,
        ids: usize,
    ) {
        put_u32(&mut self.out, offset, header.characteristics);
        put_u32(&mut self.out, offset + 4, header.time_date_stamp);
        put_u16(&mut self.out, offset + 8, header.major_version);
        put_u16(&mut self.out, offset + 10, header.minor_version);
        put_u16(&mut self.out, offset + 12, named as u16);
        put_u16(&mut self.out, offset + 14, ids as u16);
    }

    fn write_entry(&mut self, offset: usize, name_field: u32, child_field: u32) {
        put_u32(&mut self.out, offset, name_field);
        put_u32(&mut self.out, offset + 4, child_field);
    }

    fn write_name_string(&mut self, name: &ResourceName, offset: Option<usize>) {
        let (ResourceName::Named(text), Some(offset)) = (name, offset) else {
            return;
        };
        let units: Vec<u16> = text.encode_utf16().collect();
        put_u16(&mut self.out, offset, units.len() as u16);
        for (index, unit) in units.iter().enumerate() {
            put_u16(&mut self.out, offset + 2 + index * 2, *unit);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rext::patch::apply_patch;
    use crate::rext::pe::tests::{
        build_pe, icon_resources, reloc_section_bytes, resource_blob, text_section_bytes,
        version_blob, TestSection, ORIGINAL_SHA, SAMPLE_FINGERPRINT,
    };
    use crate::rext::pe::{identify_exe, section_fingerprint, ExeIdentity};
    use std::io::{Cursor, Read};

    fn patch_u32(target: &mut [u8], offset: usize, value: u32) {
        target[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    const GAME_VERSION: &str = "1.98.1";
    const PATCHED_TIMESTAMP: &str = "2026-12-08T00:00:00Z";
    const SYNTHETIC_FINGERPRINT: &str =
        "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const OLD_TIMESTAMP: &str = "2025-01-01T00:00:00Z";

    fn real_tags() -> VersionTags {
        VersionTags {
            original_sha256: Some(ORIGINAL_SHA.to_string()),
            section_fingerprint: Some(SYNTHETIC_FINGERPRINT.to_string()),
            game_version: Some(GAME_VERSION.to_string()),
            patched_timestamp: Some(PATCHED_TIMESTAMP.to_string()),
        }
    }

    /// Build a three section EXE (`.text`, `.rsrc`, `.reloc`) whose `.rsrc`
    /// hosts the given resources at `rsrc_va` with a fixed raw size.
    fn build_exe(
        resources: &[(u32, Vec<u8>)],
        rsrc_va: u32,
        rsrc_bytes: usize,
        reloc_va: u32,
        size_of_image: u32,
        pe32_plus: bool,
    ) -> Vec<u8> {
        let mut rsrc = resource_blob(rsrc_va, resources);
        assert!(rsrc.len() <= rsrc_bytes);
        rsrc.resize(rsrc_bytes, 0);
        let sections = vec![
            TestSection {
                name: ".text",
                virtual_address: 0x1000,
                virtual_size: 0x200,
                raw_address: 0x200,
                raw_size: 0x200,
                data: text_section_bytes(),
            },
            TestSection {
                name: ".rsrc",
                virtual_address: rsrc_va,
                virtual_size: rsrc_bytes as u32,
                raw_address: 0x800,
                raw_size: rsrc_bytes as u32,
                data: rsrc,
            },
            TestSection {
                name: ".reloc",
                virtual_address: reloc_va,
                virtual_size: 0x100,
                raw_address: 0x600,
                raw_size: 0x200,
                data: reloc_section_bytes(),
            },
        ];
        let mut bytes = build_pe(&sections, pe32_plus);
        // `build_pe` leaves the alignment fields zero; a real PE always has
        // them and the writer needs them on the relocation path.
        patch_u32(&mut bytes, 0x58 + 32, 0x1000); // SectionAlignment
        patch_u32(&mut bytes, 0x58 + 36, 0x200); // FileAlignment
        patch_u32(&mut bytes, 0x58 + 56, size_of_image); // SizeOfImage
        bytes
    }

    /// Resource blob with one named name entry (`RT_ICON` type, name
    /// `CUSTOM`, language `0409`), exercising the writer's string handling.
    fn named_resource_blob(rsrc_va: u32) -> Vec<u8> {
        const NAME: &str = "CUSTOM";
        fn put(blob: &mut [u8], offset: usize, value: u32) {
            blob[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        }
        let mut blob = vec![0u8; 120];
        // root: one id entry (type 3) at 0x18
        blob[12..14].copy_from_slice(&0u16.to_le_bytes());
        blob[14..16].copy_from_slice(&1u16.to_le_bytes());
        put(&mut blob, 16, 3);
        put(&mut blob, 20, 0x8000_0000 | 24);
        // type dir @24: one named entry pointing at name dir @48
        blob[24 + 12..24 + 14].copy_from_slice(&1u16.to_le_bytes());
        blob[24 + 14..24 + 16].copy_from_slice(&0u16.to_le_bytes());
        put(&mut blob, 24 + 16, 0x8000_0000 | 88);
        put(&mut blob, 24 + 20, 0x8000_0000 | 48);
        // name dir @48: one language entry pointing at data entry @72
        blob[48 + 14..48 + 16].copy_from_slice(&1u16.to_le_bytes());
        put(&mut blob, 48 + 16, 0x409);
        put(&mut blob, 48 + 20, 72);
        // data entry @72
        put(&mut blob, 72, rsrc_va + 104);
        put(&mut blob, 76, 16);
        // name string @88
        let units: Vec<u16> = NAME.encode_utf16().collect();
        blob[88..90].copy_from_slice(&(units.len() as u16).to_le_bytes());
        for (index, unit) in units.iter().enumerate() {
            blob[90 + index * 2..92 + index * 2].copy_from_slice(&unit.to_le_bytes());
        }
        // payload @104
        blob[104..120].fill(0x5A);
        blob
    }

    fn contains(haystack: &[u8], needle: &[u8]) -> bool {
        haystack
            .windows(needle.len())
            .any(|window| window == needle)
    }

    fn utf16z(text: &str) -> Vec<u8> {
        let mut bytes: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
        bytes.extend_from_slice(&[0, 0]);
        bytes
    }

    fn resource_dir_size(bytes: &[u8], pe32_plus: bool) -> u32 {
        let entries = if pe32_plus { 112 } else { 96 };
        let offset = 0x58 + entries + RESOURCE_DIRECTORY_INDEX * 8 + 4;
        u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
    }

    /// Recursively flatten a `VS_VERSIONINFO` blob into
    /// `(key, wType, wValueLength, value)` entries.
    fn collect_version_blocks(
        data: &[u8],
        offset: usize,
        out: &mut Vec<(String, u16, u16, Vec<u8>)>,
    ) {
        let length = u16::from_le_bytes([data[offset], data[offset + 1]]) as usize;
        let value_length = u16::from_le_bytes([data[offset + 2], data[offset + 3]]) as usize;
        let value_type = u16::from_le_bytes([data[offset + 4], data[offset + 5]]);
        let mut cursor = offset + 6;
        let mut units = Vec::new();
        while cursor + 2 <= offset + length {
            let unit = u16::from_le_bytes([data[cursor], data[cursor + 1]]);
            cursor += 2;
            if unit == 0 {
                break;
            }
            units.push(unit);
        }
        let key = String::from_utf16(&units).expect("version block key");
        let value_offset = (cursor + 3) & !3;
        let unit_size = if value_type == 1 { 2 } else { 1 };
        let value_end = value_offset + value_length * unit_size;
        let children_offset = (value_end + 3) & !3;
        out.push((
            key,
            value_type,
            value_length as u16,
            data[value_offset..value_end].to_vec(),
        ));
        let mut child = children_offset;
        while child + 6 <= offset + length {
            let child_len = u16::from_le_bytes([data[child], data[child + 1]]) as usize;
            if child_len == 0 {
                break;
            }
            collect_version_blocks(data, child, out);
            child = (child + child_len + 3) & !3;
        }
    }

    #[test]
    fn build_version_tags_produces_an_aligned_complete_blob() {
        let tags = real_tags();
        let blob = build_version_tags(&tags);
        assert_eq!(blob.len() % 4, 0);
        assert_eq!(u16::from_le_bytes([blob[0], blob[1]]), blob.len() as u16);
        assert_eq!(u16::from_le_bytes([blob[2], blob[3]]), 52); // wValueLength
        assert_eq!(u16::from_le_bytes([blob[4], blob[5]]), 0); // wType
        assert_eq!(&blob[6..38], utf16z("VS_VERSION_INFO").as_slice());
        let fixed = &blob[40..92];
        assert_eq!(
            u32::from_le_bytes(fixed[0..4].try_into().unwrap()),
            0xFEEF_04BD
        );
        assert_eq!(
            u32::from_le_bytes(fixed[4..8].try_into().unwrap()),
            0x0001_0000
        );
        // FileVersion (MS/LS) and ProductVersion (MS/LS) stay zero.
        assert!(fixed[8..24].iter().all(|byte| *byte == 0));
        assert_eq!(u32::from_le_bytes(fixed[24..28].try_into().unwrap()), 0x3F);
        assert_eq!(
            u32::from_le_bytes(fixed[32..36].try_into().unwrap()),
            0x0004_0004
        );
        assert_eq!(u32::from_le_bytes(fixed[36..40].try_into().unwrap()), 1);
        for key in [
            TAG_ORIGINAL_SHA256,
            TAG_SECTION_FINGERPRINT,
            TAG_GAME_VERSION,
            TAG_PATCHED_TIMESTAMP,
            "040904B0",
            "StringFileInfo",
            "VarFileInfo",
            "Translation",
        ] {
            assert!(
                contains(&blob, &utf16z(key)),
                "version blob is missing key {key}"
            );
        }
        assert!(
            blob.windows(4)
                .any(|window| window == [0x09, 0x04, 0xB0, 0x04]),
            "missing 0409/1200 translation"
        );

        // Walk every block: containers carry wType 0, only String leaves 1.
        let mut blocks = Vec::new();
        collect_version_blocks(&blob, 0, &mut blocks);
        let mut strings_seen = 0;
        for (key, value_type, _, value) in &blocks {
            match key.as_str() {
                "VS_VERSION_INFO" | "StringFileInfo" | "VarFileInfo" | "040904B0" => {
                    assert_eq!(*value_type, 0, "container {key} must have wType 0");
                }
                "Translation" => {
                    assert_eq!(*value_type, 0, "Translation must have wType 0");
                    assert_eq!(value.as_slice(), &[0x09, 0x04, 0xB0, 0x04]);
                }
                _ => {
                    assert_eq!(*value_type, 1, "string {key} must have wType 1");
                    strings_seen += 1;
                }
            }
        }
        assert_eq!(strings_seen, 4);

        // Round-trip through a fixture: read_version_info parses our blob.
        let resources = vec![(3, vec![0xAB; 16]), (RT_VERSION, blob.clone())];
        let fixture = build_exe(&resources, 0x2000, 0x800, 0x3000, 0x3fff, false);
        let parsed = PeImage::parse(&fixture)
            .expect("parse fixture")
            .read_version_info()
            .expect("parse built blob");
        assert_eq!(parsed, tags);
        // Each tag value occurs exactly once in the blob.
        for value in [
            tags.original_sha256.as_deref().unwrap(),
            tags.section_fingerprint.as_deref().unwrap(),
            tags.game_version.as_deref().unwrap(),
            tags.patched_timestamp.as_deref().unwrap(),
        ] {
            let encoded = utf16z(value);
            let occurrences = blob
                .windows(encoded.len())
                .filter(|window| *window == encoded.as_slice())
                .count();
            assert_eq!(occurrences, 1, "tag value {value} must be unique");
        }

        // Absent tags are omitted, still producing a parseable blob.
        let partial = build_version_tags(&VersionTags {
            game_version: Some("1.0".to_string()),
            ..Default::default()
        });
        assert!(!contains(&partial, &utf16z(TAG_ORIGINAL_SHA256)));
        assert!(contains(&partial, &utf16z(TAG_GAME_VERSION)));
    }

    #[test]
    fn add_version_resource_writes_tags_in_place() {
        let tags = real_tags();
        for pe32_plus in [false, true] {
            let exe = build_exe(&icon_resources(), 0x2000, 0x400, 0x3000, 0x3fff, pe32_plus);
            let before = PeImage::parse(&exe).expect("parse fixture");
            let fingerprint_before = before.section_fingerprint();
            let out = add_version_resource(&exe, &tags).expect("write tags in place");
            let image = PeImage::parse(&out).expect("written EXE parses");
            assert_eq!(image.sections(), before.sections());
            assert_eq!(out.len(), exe.len());
            assert_eq!(image.section_fingerprint(), fingerprint_before);
            assert_eq!(image.read_version_info().expect("read back"), tags);
            assert_eq!(
                identify_exe(&out, &[]).expect("identify"),
                ExeIdentity::Managed(tags.clone())
            );
            assert_eq!(image.sections()[1].raw_address, 0x800);
            assert!(resource_dir_size(&out, pe32_plus) <= 0x400);
            assert_eq!(out[0x600..0x800], exe[0x600..0x800]);
        }
    }

    #[test]
    fn add_version_resource_replaces_existing_tags() {
        let old_blob = version_blob(&[
            (TAG_ORIGINAL_SHA256, ORIGINAL_SHA),
            (
                TAG_SECTION_FINGERPRINT,
                "1111111111111111111111111111111111111111111111111111111111111111",
            ),
            (TAG_GAME_VERSION, "1.0.0"),
            (TAG_PATCHED_TIMESTAMP, OLD_TIMESTAMP),
        ]);
        let resources = vec![(3, vec![0xAB; 16]), (RT_VERSION, old_blob)];
        let exe = build_exe(&resources, 0x2000, 0x600, 0x3000, 0x3fff, false);
        let before = PeImage::parse(&exe).expect("parse fixture");
        assert_eq!(
            before.read_version_info().expect("old tags"),
            VersionTags {
                original_sha256: Some(ORIGINAL_SHA.to_string()),
                section_fingerprint: Some(
                    "1111111111111111111111111111111111111111111111111111111111111111".to_string()
                ),
                game_version: Some("1.0.0".to_string()),
                patched_timestamp: Some(OLD_TIMESTAMP.to_string()),
            }
        );
        let tags = VersionTags {
            original_sha256: Some(ORIGINAL_SHA.to_string()),
            section_fingerprint: Some(SYNTHETIC_FINGERPRINT.to_string()),
            game_version: Some("9.9.9".to_string()),
            patched_timestamp: Some(PATCHED_TIMESTAMP.to_string()),
        };
        let out = add_version_resource(&exe, &tags).expect("replace tags");
        let image = PeImage::parse(&out).expect("written EXE parses");
        assert_eq!(image.sections(), before.sections());
        assert_eq!(out.len(), exe.len(), "replacement stays in place");
        assert_eq!(image.section_fingerprint(), before.section_fingerprint());
        assert_eq!(image.read_version_info().expect("new tags"), tags);
        assert!(
            !contains(&out, &utf16z("1.0.0")),
            "the old tag value must disappear"
        );
        assert!(!contains(&out, &utf16z(OLD_TIMESTAMP)));
        assert!(contains(&out, &utf16z("9.9.9")));
        assert_eq!(
            identify_exe(&out, &[]).expect("identify"),
            ExeIdentity::Managed(tags.clone())
        );
    }

    #[test]
    fn add_version_resource_reapplies_tags_in_place() {
        let exe = build_exe(&icon_resources(), 0x2000, 0x400, 0x3000, 0x3fff, false);
        let fingerprint = section_fingerprint(&exe).expect("fingerprint");
        let first = real_tags();
        let second = VersionTags {
            section_fingerprint: Some("ab".repeat(32)),
            game_version: Some("2.0.0".to_string()),
            patched_timestamp: Some("2027-01-01T00:00:00Z".to_string()),
            ..real_tags()
        };
        let out1 = add_version_resource(&exe, &first).expect("first update");
        assert_eq!(
            PeImage::parse(&out1)
                .expect("parse")
                .read_version_info()
                .expect("first tags"),
            first
        );
        let out2 = add_version_resource(&out1, &second).expect("second update");
        let image = PeImage::parse(&out2).expect("parse");
        assert_eq!(image.read_version_info().expect("second tags"), second);
        assert_eq!(image.section_fingerprint(), fingerprint);
        assert_eq!(out2.len(), exe.len());
        assert_eq!(image.sections()[1].raw_address, 0x800);
        assert_eq!(
            identify_exe(&out2, &[]).expect("identify"),
            ExeIdentity::Managed(second.clone())
        );
    }

    #[test]
    fn add_version_resource_reapplies_tags_after_relocation() {
        let resources = icon_resources();
        let exact_len = resource_blob(0x2000, &resources).len();
        let exe = build_exe(&resources, 0x2000, exact_len, 0x3000, 0x3fff, false);
        let fingerprint = section_fingerprint(&exe).expect("fingerprint");
        let first = real_tags();
        let second = VersionTags {
            section_fingerprint: Some("cd".repeat(32)),
            game_version: Some("2.0.0".to_string()),
            patched_timestamp: Some("2027-01-01T00:00:00Z".to_string()),
            ..real_tags()
        };
        let out1 = add_version_resource(&exe, &first).expect("first update relocates");
        assert_ne!(
            PeImage::parse(&out1).expect("parse").sections()[1].raw_address,
            PeImage::parse(&exe).expect("parse").sections()[1].raw_address
        );
        let out2 = add_version_resource(&out1, &second).expect("second update");
        let image = PeImage::parse(&out2).expect("parse");
        assert_eq!(image.read_version_info().expect("second tags"), second);
        assert_eq!(image.section_fingerprint(), fingerprint);
        assert_eq!(out2.len(), out1.len(), "second write stays in place");
        assert_eq!(image.sections()[1].raw_address, {
            PeImage::parse(&out1).expect("parse").sections()[1].raw_address
        });
        assert_eq!(
            identify_exe(&out2, &[]).expect("identify"),
            ExeIdentity::Managed(second.clone())
        );
    }

    #[test]
    fn add_version_resource_preserves_named_resource_entries() {
        let mut rsrc = named_resource_blob(0x2000);
        rsrc.resize(0x400, 0);
        let sections = vec![
            TestSection {
                name: ".text",
                virtual_address: 0x1000,
                virtual_size: 0x200,
                raw_address: 0x200,
                raw_size: 0x200,
                data: text_section_bytes(),
            },
            TestSection {
                name: ".rsrc",
                virtual_address: 0x2000,
                virtual_size: 0x400,
                raw_address: 0x600,
                raw_size: 0x400,
                data: rsrc,
            },
        ];
        let mut exe = build_pe(&sections, false);
        patch_u32(&mut exe, 0x58 + 32, 0x1000);
        patch_u32(&mut exe, 0x58 + 36, 0x200);
        patch_u32(&mut exe, 0x58 + 56, 0x4000);
        let before = PeImage::parse(&exe).expect("parse fixture");
        let tags = real_tags();
        let out = add_version_resource(&exe, &tags).expect("named resources survive");
        let image = PeImage::parse(&out).expect("written EXE parses");
        assert_eq!(image.section_fingerprint(), before.section_fingerprint());
        assert_eq!(image.read_version_info().expect("read back"), tags);
        // The named entry is preserved (string plus its 0x5A payload).
        assert!(contains(&out, &utf16z("CUSTOM")));
        assert!(contains(&out, &[0x5A; 16]));
    }

    #[test]
    fn add_version_resource_relocates_rsrc_when_slack_is_insufficient() {
        let resources = icon_resources();
        // Exactly the used resource bytes: any version resource forces the
        // relocation path.
        let exact_len = resource_blob(0x2000, &resources).len();
        for pe32_plus in [false, true] {
            let exe = build_exe(&resources, 0x2000, exact_len, 0x3000, 0x3fff, pe32_plus);
            let before = PeImage::parse(&exe).expect("parse fixture");
            let rsrc_before = before.sections()[1].clone();
            let reloc_before = before.sections()[2].clone();
            let size_of_image_before =
                u32::from_le_bytes(exe[0x58 + 56..0x58 + 60].try_into().unwrap());
            let fingerprint_before = before.section_fingerprint();
            let tags = real_tags();
            let out = add_version_resource(&exe, &tags).expect("relocate section");
            let image = PeImage::parse(&out).expect("written EXE parses");
            let rsrc_after = &image.sections()[1];
            // The fixture file is 0x868 bytes long; the next 0x200 multiple
            // expected by hand (not recomputed with the implementation).
            assert_eq!(rsrc_after.raw_address, 0xa00);
            assert_eq!(
                rsrc_after.raw_address as usize + rsrc_after.raw_size as usize,
                out.len()
            );
            assert_eq!(rsrc_after.virtual_address, rsrc_before.virtual_address);
            assert_eq!(rsrc_after.virtual_size, resource_dir_size(&out, pe32_plus));
            assert!(rsrc_after.virtual_size > rsrc_before.virtual_size);
            // Every other section keeps its table row and bytes.
            assert_eq!(image.sections()[0], before.sections()[0]);
            assert_eq!(image.sections()[2], reloc_before);
            assert_eq!(out[0x600..0x800], exe[0x600..0x800]);
            // `.rsrc` is not the highest-VA section, so SizeOfImage stays.
            let size_of_image = u32::from_le_bytes(out[0x58 + 56..0x58 + 60].try_into().unwrap());
            assert_eq!(size_of_image, size_of_image_before);
            // The old section payload is left untouched as dead data.
            assert_eq!(
                out[rsrc_before.raw_address as usize
                    ..rsrc_before.raw_address as usize + rsrc_before.raw_size as usize],
                exe[rsrc_before.raw_address as usize
                    ..rsrc_before.raw_address as usize + rsrc_before.raw_size as usize]
            );
            assert_eq!(image.section_fingerprint(), fingerprint_before);
            assert_eq!(image.read_version_info().expect("read back"), tags);
            assert_eq!(
                identify_exe(&out, &[]).expect("identify"),
                ExeIdentity::Managed(tags.clone())
            );
            assert!(out.len() > exe.len());
        }
    }

    /// Virtual space is `VirtualSize` only: the aligned raw size may exceed the
    /// gap to the next section as long as the virtual extent fits.
    #[test]
    fn add_version_resource_allows_raw_padding_past_the_virtual_gap() {
        let resources = icon_resources();
        let exact_len = resource_blob(0x2000, &resources).len();
        // Gap of 0x380 before `.reloc`; raw padding rounds up to 0x400.
        let exe = build_exe(&resources, 0x2000, exact_len, 0x2380, 0x3fff, false);
        let before = PeImage::parse(&exe).expect("parse fixture");
        let fingerprint_before = before.section_fingerprint();
        let tags = real_tags();
        let out = add_version_resource(&exe, &tags).expect("virtual gap is the limit");
        let image = PeImage::parse(&out).expect("written EXE parses");
        let rsrc_after = &image.sections()[1];
        assert_eq!(rsrc_after.virtual_address, 0x2000);
        assert!(rsrc_after.virtual_address + rsrc_after.virtual_size < 0x2380);
        assert!(rsrc_after.raw_size > 0x380, "raw padding exceeds the gap");
        assert_eq!(image.section_fingerprint(), fingerprint_before);
        assert_eq!(image.read_version_info().expect("read back"), tags);
        assert_eq!(
            identify_exe(&out, &[]).expect("identify"),
            ExeIdentity::Managed(tags.clone())
        );
    }

    /// A `.rsrc` that would overlap the next section in VA space is rejected.
    #[test]
    fn add_version_resource_rejects_virtual_gap_overflow() {
        let resources = icon_resources();
        let exact_len = resource_blob(0x2000, &resources).len();
        let exe = build_exe(&resources, 0x2000, exact_len, 0x2100, 0x3fff, false);
        let error = add_version_resource(&exe, &real_tags()).expect_err("no virtual room");
        assert_eq!(error.code(), "versioninfo.space");
        assert_eq!(error.spec_ref(), "§8.4");
        assert!(matches!(error, VersionInfoError::Space { .. }));
    }

    /// The `SizeOfImage` computation must not wrap on 32-bit address limits.
    #[test]
    fn add_version_resource_rejects_image_end_overflow() {
        let resources = icon_resources();
        let exact_len = resource_blob(0xffff_f000, &resources).len();
        // `.rsrc` sits at the very top of the address space and is the only
        // section; aligning its new end pushes past u32::MAX.
        let exe = build_exe(&resources, 0xffff_f000, exact_len, 0x2000, 0x3000, false);
        let error = add_version_resource(&exe, &real_tags()).expect_err("image end overflow");
        assert_eq!(error.code(), "versioninfo.space");
        assert_eq!(error.spec_ref(), "§8.4");
    }

    #[test]
    fn align_up_reports_overflow_instead_of_wrapping() {
        assert_eq!(align_up(0x100, 0x200), Some(0x200));
        assert_eq!(align_up(0x200, 0x200), Some(0x200));
        assert_eq!(align_up(usize::MAX, 0x200), None);
        assert_eq!(align_up(usize::MAX - 0x1ff, 0x1000), None);
    }

    #[test]
    fn add_version_resource_updates_size_of_image_for_last_virtual_section() {
        let resources = icon_resources();
        let exact_len = resource_blob(0x3000, &resources).len();
        // `.rsrc` is the highest-VA section here; `.reloc` sits below it.
        let exe = build_exe(&resources, 0x3000, exact_len, 0x2000, 0x3000, false);
        let before = PeImage::parse(&exe).expect("parse fixture");
        let fingerprint_before = before.section_fingerprint();
        let tags = real_tags();
        let out = add_version_resource(&exe, &tags).expect("grow last section");
        let image = PeImage::parse(&out).expect("written EXE parses");
        // Expected by hand: the new virtual extent is 0x368 bytes, so the
        // image end 0x3368 rounds up to 0x4000. Raw padding must not enter.
        assert_eq!(image.sections()[1].virtual_size, 0x368);
        let size_of_image = u32::from_le_bytes(out[0x58 + 56..0x58 + 60].try_into().unwrap());
        assert_eq!(size_of_image, 0x4000);
        assert_eq!(image.section_fingerprint(), fingerprint_before);
        assert_eq!(image.read_version_info().expect("read back"), tags);
        assert_eq!(
            identify_exe(&out, &[]).expect("identify"),
            ExeIdentity::Managed(tags.clone())
        );
    }

    /// The CP4c flow in miniature: §8.2 patch first, then §8.4 tags. The
    /// fingerprint must equal the patched-section fingerprint (not the
    /// original one), and both writes must be readable afterwards.
    #[test]
    fn patch_then_tags_keeps_patched_fingerprint_and_tags() {
        let resources = icon_resources();
        let exe = build_exe(&resources, 0x2000, 0x400, 0x3000, 0x3fff, false);
        let original_fingerprint = section_fingerprint(&exe).expect("original fingerprint");
        let patch = vec![(0x210u64, vec![0xDE, 0xAD, 0xBE, 0xEF])];
        let patched = apply_patch(&exe, &patch).expect("patch");
        let patched_fingerprint = section_fingerprint(&patched).expect("patched fingerprint");
        assert_ne!(
            patched_fingerprint, original_fingerprint,
            "patch changes .text"
        );
        let tags = real_tags();
        let out = add_version_resource(&patched, &tags).expect("tags after patch");
        let image = PeImage::parse(&out).expect("written EXE parses");
        assert_eq!(&out[0x210..0x214], &[0xDE, 0xAD, 0xBE, 0xEF]);
        assert_eq!(image.read_version_info().expect("read back"), tags);
        assert_eq!(image.section_fingerprint(), patched_fingerprint);
        assert_eq!(
            identify_exe(&out, &[]).expect("identify"),
            ExeIdentity::Managed(tags.clone())
        );
        assert_eq!(out.len(), exe.len());
    }

    #[test]
    fn add_version_resource_requires_a_resource_section() {
        let sections = vec![
            TestSection {
                name: ".text",
                virtual_address: 0x1000,
                virtual_size: 0x200,
                raw_address: 0x200,
                raw_size: 0x200,
                data: text_section_bytes(),
            },
            TestSection {
                name: ".reloc",
                virtual_address: 0x3000,
                virtual_size: 0x100,
                raw_address: 0x400,
                raw_size: 0x200,
                data: reloc_section_bytes(),
            },
        ];
        let exe = build_pe(&sections, false);
        let error = add_version_resource(&exe, &real_tags()).expect_err("no .rsrc");
        assert_eq!(error.code(), "versioninfo.no_rsrc");
        assert_eq!(error.spec_ref(), "§8.4");
        assert_eq!(error, VersionInfoError::NoResourceSection);
        let mut broken = exe.clone();
        broken.truncate(0x10);
        assert_eq!(
            add_version_resource(&broken, &real_tags())
                .expect_err("not a PE")
                .code(),
            "versioninfo.pe"
        );
    }

    #[test]
    fn add_version_resource_rejects_invalid_tags() {
        let exe = build_exe(&icon_resources(), 0x2000, 0x400, 0x3000, 0x3fff, false);
        let hex_64 = SYNTHETIC_FINGERPRINT.to_string();
        let cases = [
            VersionTags {
                section_fingerprint: Some(SYNTHETIC_FINGERPRINT.to_string()),
                game_version: Some(GAME_VERSION.to_string()),
                patched_timestamp: Some(PATCHED_TIMESTAMP.to_string()),
                ..Default::default()
            },
            VersionTags {
                original_sha256: Some(ORIGINAL_SHA.to_uppercase()),
                ..real_tags()
            },
            VersionTags {
                // 63 characters.
                original_sha256: Some(hex_64[..63].to_string()),
                ..real_tags()
            },
            VersionTags {
                // 65 characters.
                original_sha256: Some(format!("{hex_64}0")),
                ..real_tags()
            },
            VersionTags {
                // 64 characters, not hexadecimal.
                original_sha256: Some("z".repeat(64)),
                ..real_tags()
            },
            VersionTags {
                game_version: Some(String::new()),
                ..real_tags()
            },
            VersionTags {
                patched_timestamp: Some("2026\0-12-08".to_string()),
                ..real_tags()
            },
            VersionTags {
                game_version: Some("x".repeat(MAX_TAG_VALUE_CHARS + 1)),
                ..real_tags()
            },
        ];
        for tags in cases {
            let error = add_version_resource(&exe, &tags).expect_err("invalid tags");
            assert_eq!(error.code(), "versioninfo.tag_value");
            assert_eq!(error.spec_ref(), "§8.4");
        }
        // The same fixture accepts a well formed tag set.
        let out = add_version_resource(&exe, &real_tags()).expect("valid tags");
        assert_eq!(
            PeImage::parse(&out)
                .expect("written EXE")
                .read_version_info()
                .expect("read back"),
            real_tags()
        );
    }

    #[test]
    #[ignore = "requires REXT_SAMPLE_ZIP pointing at the sample container zip"]
    fn rext_sample_exe_version_tags_round_trip() {
        let Some(raw) = std::env::var_os("REXT_SAMPLE_ZIP") else {
            eprintln!("REXT_SAMPLE_ZIP not set; sample version write check skipped");
            return;
        };
        let source = std::path::PathBuf::from(raw);
        let exe = if source.is_dir() {
            std::fs::read(source.join("installed").join("rwr_game.exe")).expect("read sample exe")
        } else {
            let file = std::fs::read(&source).expect("read sample zip");
            let mut archive = zip::ZipArchive::new(Cursor::new(file)).expect("open sample zip");
            let mut exe = Vec::new();
            match archive.by_name("installed/rwr_game.exe") {
                Ok(mut entry) => {
                    entry.read_to_end(&mut exe).expect("read sample exe");
                }
                Err(_) => {
                    eprintln!("{}: no installed/rwr_game.exe; skipped", source.display());
                    return;
                }
            }
            exe
        };

        let tags = VersionTags {
            original_sha256: Some(ORIGINAL_SHA.to_string()),
            section_fingerprint: Some(SAMPLE_FINGERPRINT.to_string()),
            game_version: Some(GAME_VERSION.to_string()),
            patched_timestamp: Some(PATCHED_TIMESTAMP.to_string()),
        };
        let before = PeImage::parse(&exe).expect("parse sample exe");
        assert_eq!(before.sections().len(), 5);
        assert_eq!(before.section_fingerprint().to_string(), SAMPLE_FINGERPRINT);
        assert_eq!(
            before.read_version_info().expect("sample version info"),
            VersionTags::default()
        );
        let out = add_version_resource(&exe, &tags).expect("write tags into the sample");
        let image = PeImage::parse(&out).expect("written sample parses");
        assert_eq!(image.sections().len(), 5);
        assert_eq!(image.section_fingerprint().to_string(), SAMPLE_FINGERPRINT);
        assert_eq!(image.read_version_info().expect("read back"), tags);
        let rsrc_before = &before.sections()[3];
        let rsrc_after = &image.sections()[3];
        assert_eq!(rsrc_after.virtual_address, rsrc_before.virtual_address);
        assert_ne!(
            rsrc_after.raw_address, rsrc_before.raw_address,
            "the sample's .rsrc lacks slack; raw data must relocate"
        );
        assert!(image.sections()[2].virtual_address < rsrc_after.virtual_address);
        for (index, section) in before.sections().iter().enumerate() {
            if section.name == EXCLUDED_SECTION {
                continue;
            }
            assert_eq!(&image.sections()[index], section);
            let start = section.raw_address as usize;
            let end = start + section.raw_size as usize;
            assert_eq!(
                out[start..end],
                exe[start..end],
                "section {} moved",
                section.name
            );
        }
        assert!(
            image.sections()[4].virtual_address > rsrc_after.virtual_address,
            "the sample keeps .reloc after .rsrc in VA space"
        );
        assert_eq!(
            identify_exe(&out, &[]).expect("identify"),
            ExeIdentity::Managed(tags.clone())
        );
        // `.rsrc` keeps its VA, `.reloc` keeps its table row, and the image
        // size does not shrink.
        let size_of_image_before =
            u32::from_le_bytes(exe[0x140 + 24 + 56..0x140 + 24 + 60].try_into().unwrap());
        let size_of_image_after =
            u32::from_le_bytes(out[0x140 + 24 + 56..0x140 + 24 + 60].try_into().unwrap());
        assert_eq!(size_of_image_after, size_of_image_before);
        assert!(out.len() > exe.len());
    }
}
