//! Minimal PE reading, the §8.3 section fingerprint and the read-only
//! VERSIONINFO tag reader used by the §8.5 EXE state identification.
//!
//! The toolbox may only read the PE header and the section table and only
//! write manifest-provided patches (spec §8.1), so the file is parsed by hand
//! at exactly the offsets the fingerprint and the VERSIONINFO reader need.
//! No PE library is used.

use sha2::{Digest, Sha256};

use super::manifest::Sha256Hex;

/// Domain separation prefix of the section fingerprint (spec §8.3).
pub const FINGERPRINT_DOMAIN: &[u8] = b"RWR-PATCHED-SECTIONS-v1\0";

/// Section excluded from the fingerprint so resource edits keep it stable.
pub const EXCLUDED_SECTION: &str = ".rsrc";

/// `OriginalSha256` VERSIONINFO tag (spec §8.4).
pub const TAG_ORIGINAL_SHA256: &str = "OriginalSha256";
/// `SectionFingerprint` VERSIONINFO tag (spec §8.4).
pub const TAG_SECTION_FINGERPRINT: &str = "SectionFingerprint";
/// `GameVersion` VERSIONINFO tag (spec §8.4).
pub const TAG_GAME_VERSION: &str = "GameVersion";
/// `PatchedTimestamp` VERSIONINFO tag (spec §8.4).
pub const TAG_PATCHED_TIMESTAMP: &str = "PatchedTimestamp";

/// Resource type `RT_VERSION`.
const RT_VERSION: u32 = 16;

/// Data directory index of the resource table.
const RESOURCE_DIRECTORY_INDEX: usize = 2;

/// `IMAGE_NT_OPTIONAL_HDR32_MAGIC`.
const PE32_MAGIC: u16 = 0x10b;
/// `IMAGE_NT_OPTIONAL_HDR64_MAGIC`.
const PE32_PLUS_MAGIC: u16 = 0x20b;

/// Smallest PE32 optional header that reaches `NumberOfRvaAndSizes`.
const PE32_MIN_OPTIONAL_HEADER: u16 = 96;
/// Smallest PE32+ optional header that reaches `NumberOfRvaAndSizes`.
const PE32_PLUS_MIN_OPTIONAL_HEADER: u16 = 112;

/// Structured PE / VERSIONINFO failure: reason code plus spec chapter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PeError {
    /// File does not start with the DOS `MZ` signature.
    DosMagic,
    /// A header or table extends past the end of the file.
    Truncated {
        /// Structure that ran out of bytes.
        context: &'static str,
        /// Offset where the structure starts.
        offset: usize,
        /// Bytes the structure requires from `offset`.
        needed: usize,
        /// Bytes actually available.
        len: usize,
    },
    /// `PE\0\0` signature missing at `e_lfanew`.
    Signature,
    /// COFF header declares zero sections.
    NoSections,
    /// Optional header magic is neither PE32 (`0x10b`) nor PE32+ (`0x20b`).
    UnknownMagic {
        /// Raw optional header magic.
        magic: u16,
    },
    /// `SizeOfOptionalHeader` is smaller than its magic requires.
    OptionalHeaderTooSmall {
        /// Declared `SizeOfOptionalHeader`.
        size: u16,
        /// Minimum size implied by the optional header magic.
        minimum: u16,
    },
    /// Section name is not valid UTF-8.
    SectionName {
        /// Zero based section table index.
        index: u16,
    },
    /// A section's raw data extends past the end of the file.
    SectionRawOutOfRange {
        /// Section name.
        name: String,
        /// `PointerToRawData` field.
        raw_address: u32,
        /// `SizeOfRawData` field.
        raw_size: u32,
        /// File length.
        file_len: usize,
    },
    /// Resource directory structure is out of bounds or inconsistent.
    ResourceMalformed {
        /// What failed.
        detail: &'static str,
    },
    /// `VS_VERSIONINFO` structure is malformed.
    VersionInfoMalformed {
        /// What failed.
        detail: &'static str,
    },
}

impl PeError {
    /// Machine readable reason code.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::DosMagic => "pe.dos_magic",
            Self::Truncated { .. } => "pe.truncated",
            Self::Signature => "pe.signature",
            Self::NoSections => "pe.no_sections",
            Self::UnknownMagic { .. } => "pe.unknown_magic",
            Self::OptionalHeaderTooSmall { .. } => "pe.optional_header_too_small",
            Self::SectionName { .. } => "pe.section_name",
            Self::SectionRawOutOfRange { .. } => "pe.section_raw_out_of_range",
            Self::ResourceMalformed { .. } => "pe.resource_malformed",
            Self::VersionInfoMalformed { .. } => "pe.version_info_malformed",
        }
    }

    /// Spec chapter this rule comes from.
    pub const fn spec_ref(&self) -> &'static str {
        match self {
            Self::ResourceMalformed { .. } | Self::VersionInfoMalformed { .. } => "§8.4",
            _ => "§8.1",
        }
    }
}

impl std::fmt::Display for PeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({}): {:?}", self.code(), self.spec_ref(), self)
    }
}

impl std::error::Error for PeError {}

/// Optional header flavour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeKind {
    /// `IMAGE_NT_OPTIONAL_HDR32_MAGIC`.
    Pe32,
    /// `IMAGE_NT_OPTIONAL_HDR64_MAGIC`.
    Pe32Plus,
}

/// One entry of the PE section table in original table order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    /// Section name with NUL padding removed.
    pub name: String,
    /// `VirtualAddress` field.
    pub virtual_address: u32,
    /// `VirtualSize` field.
    pub virtual_size: u32,
    /// `PointerToRawData` field.
    pub raw_address: u32,
    /// `SizeOfRawData` field.
    pub raw_size: u32,
}

/// A parsed PE image borrowing the original file bytes.
#[derive(Debug, Clone)]
pub struct PeImage<'a> {
    bytes: &'a [u8],
    kind: PeKind,
    optional_header_offset: usize,
    optional_header_size: u16,
    sections: Vec<Section>,
}

impl<'a> PeImage<'a> {
    /// Parse the DOS header, COFF header, optional header and section table.
    pub fn parse(bytes: &'a [u8]) -> Result<Self, PeError> {
        if bytes.len() < 2 || &bytes[0..2] != b"MZ" {
            return Err(PeError::DosMagic);
        }
        let e_lfanew = read_u32(bytes, 0x3c, "DOS header")? as usize;
        ensure_range(bytes.len(), e_lfanew, 24, "NT headers")?;
        if &bytes[e_lfanew..e_lfanew + 4] != b"PE\0\0" {
            return Err(PeError::Signature);
        }
        let coff = e_lfanew + 4;
        let number_of_sections = read_u16(bytes, coff + 2, "COFF header")?;
        let optional_header_size = read_u16(bytes, coff + 16, "COFF header")?;
        if number_of_sections == 0 {
            return Err(PeError::NoSections);
        }
        let optional_header_offset = coff + 20;
        ensure_range(
            bytes.len(),
            optional_header_offset,
            optional_header_size as usize,
            "optional header",
        )?;
        let magic = read_u16(bytes, optional_header_offset, "optional header")?;
        let (kind, minimum) = match magic {
            PE32_MAGIC => (PeKind::Pe32, PE32_MIN_OPTIONAL_HEADER),
            PE32_PLUS_MAGIC => (PeKind::Pe32Plus, PE32_PLUS_MIN_OPTIONAL_HEADER),
            _ => return Err(PeError::UnknownMagic { magic }),
        };
        if optional_header_size < minimum {
            return Err(PeError::OptionalHeaderTooSmall {
                size: optional_header_size,
                minimum,
            });
        }
        let section_table_offset = optional_header_offset + optional_header_size as usize;
        let section_count = number_of_sections as usize;
        ensure_range(
            bytes.len(),
            section_table_offset,
            section_count * 40,
            "section table",
        )?;
        let mut sections = Vec::with_capacity(section_count);
        for index in 0..number_of_sections {
            let offset = section_table_offset + index as usize * 40;
            let name_field = &bytes[offset..offset + 8];
            let name_len = name_field
                .iter()
                .position(|byte| *byte == 0)
                .unwrap_or(name_field.len());
            let name = std::str::from_utf8(&name_field[..name_len])
                .map_err(|_| PeError::SectionName { index })?
                .to_string();
            let virtual_size = read_u32(bytes, offset + 8, "section table")?;
            let virtual_address = read_u32(bytes, offset + 12, "section table")?;
            let raw_size = read_u32(bytes, offset + 16, "section table")?;
            let raw_address = read_u32(bytes, offset + 20, "section table")?;
            if raw_size > 0 && raw_address as u64 + raw_size as u64 > bytes.len() as u64 {
                return Err(PeError::SectionRawOutOfRange {
                    name,
                    raw_address,
                    raw_size,
                    file_len: bytes.len(),
                });
            }
            sections.push(Section {
                name,
                virtual_address,
                virtual_size,
                raw_address,
                raw_size,
            });
        }
        Ok(Self {
            bytes,
            kind,
            optional_header_offset,
            optional_header_size,
            sections,
        })
    }

    /// Optional header flavour.
    pub const fn kind(&self) -> PeKind {
        self.kind
    }

    /// Section table in original order.
    pub fn sections(&self) -> &[Section] {
        &self.sections
    }

    /// Map an RVA to a file offset through the section table.
    pub fn rva_to_offset(&self, rva: u32) -> Option<usize> {
        self.sections.iter().find_map(|section| {
            let delta = rva.checked_sub(section.virtual_address)?;
            if delta < section.raw_size {
                Some(section.raw_address as usize + delta as usize)
            } else {
                None
            }
        })
    }

    /// §8.3 section fingerprint: every section except `.rsrc`, in table order,
    /// encoded as length-prefixed name plus VA/VSZ/raw address/raw size and
    /// the raw bytes.
    pub fn section_fingerprint(&self) -> Sha256Hex {
        let mut hasher = Sha256::new();
        hasher.update(FINGERPRINT_DOMAIN);
        for section in &self.sections {
            if section.name == EXCLUDED_SECTION {
                continue;
            }
            let name = section.name.as_bytes();
            hasher.update((name.len() as u32).to_le_bytes());
            hasher.update(name);
            hasher.update(section.virtual_address.to_le_bytes());
            hasher.update(section.virtual_size.to_le_bytes());
            hasher.update(section.raw_address.to_le_bytes());
            hasher.update(section.raw_size.to_le_bytes());
            if section.raw_size > 0 {
                let start = section.raw_address as usize;
                hasher.update(&self.bytes[start..start + section.raw_size as usize]);
            }
        }
        Sha256Hex::from_bytes(hasher.finalize().into())
    }

    /// Read the four §8.4 tags from the `RT_VERSION` resource.
    ///
    /// A missing `RT_VERSION` resource yields an empty tag set; a malformed
    /// resource or `VS_VERSIONINFO` block is a structured error.
    pub fn read_version_info(&self) -> Result<VersionTags, PeError> {
        let Some((rva, size)) = self.data_directory(RESOURCE_DIRECTORY_INDEX)? else {
            return Ok(VersionTags::default());
        };
        if rva == 0 || size == 0 {
            return Ok(VersionTags::default());
        }
        let (base, section_end) =
            self.rva_to_offset_with_section_end(rva)
                .ok_or(PeError::ResourceMalformed {
                    detail: "resource directory RVA not mapped",
                })?;
        // Every resource structure is confined to the declared resource
        // directory extent, itself capped by the raw end of the section that
        // maps it; traversal never follows offsets outside that window.
        let declaration_end =
            base.checked_add(size as usize)
                .ok_or(PeError::ResourceMalformed {
                    detail: "resource directory region out of bounds",
                })?;
        let end = declaration_end.min(section_end);
        if end <= base {
            return Err(PeError::ResourceMalformed {
                detail: "resource directory region out of bounds",
            });
        }
        let region = ResourceRegion { start: base, end };
        let Some((data_offset, data_size)) = self.find_resource(&region, RT_VERSION)? else {
            return Ok(VersionTags::default());
        };
        if data_size == 0 {
            return Err(PeError::VersionInfoMalformed {
                detail: "empty RT_VERSION resource",
            });
        }
        parse_version_blob(&self.bytes[data_offset..data_offset + data_size])
    }

    /// Look up the first data entry of a resource type by walking the
    /// type → name → language directories.
    ///
    /// Below the type directory each level takes its first entry only: the
    /// toolbox writes single-name, single-language resources (CP4b) and never
    /// interprets third-party multi-language image resources.
    fn find_resource(
        &self,
        region: &ResourceRegion,
        type_id: u32,
    ) -> Result<Option<(usize, usize)>, PeError> {
        let (directory_offset, named, ids) = self.resource_directory(region, 0)?;
        let mut relative = None;
        for index in named as usize..named as usize + ids as usize {
            let entry = self.resource_entry(region, directory_offset, index)?;
            if entry.name == type_id {
                relative = Some(entry.offset);
                break;
            }
        }
        let Some(mut offset_field) = relative else {
            return Ok(None);
        };
        for _ in 0..4 {
            if offset_field & 0x8000_0000 == 0 {
                return self.resource_data(region, offset_field).map(Some);
            }
            let relative = offset_field & 0x7fff_ffff;
            let (directory_offset, named, ids) = self.resource_directory(region, relative)?;
            if named as usize + ids as usize == 0 {
                return Ok(None);
            }
            let entry = self.resource_entry(region, directory_offset, 0)?;
            offset_field = entry.offset;
        }
        Err(PeError::ResourceMalformed {
            detail: "resource directory nesting",
        })
    }

    /// Read a resource directory header; returns directory offset, number of
    /// named entries and number of ID entries.
    fn resource_directory(
        &self,
        region: &ResourceRegion,
        relative: u32,
    ) -> Result<(usize, u16, u16), PeError> {
        let offset = region.offset(relative).ok_or(PeError::ResourceMalformed {
            detail: "resource directory out of bounds",
        })?;
        resource_range_in(region, offset, 16, "resource directory out of bounds")?;
        let named = u16::from_le_bytes([self.bytes[offset + 12], self.bytes[offset + 13]]);
        let ids = u16::from_le_bytes([self.bytes[offset + 14], self.bytes[offset + 15]]);
        Ok((offset, named, ids))
    }

    /// Read one resource directory entry.
    fn resource_entry(
        &self,
        region: &ResourceRegion,
        directory_offset: usize,
        index: usize,
    ) -> Result<ResourceEntry, PeError> {
        let offset =
            directory_offset
                .checked_add(16 + index * 8)
                .ok_or(PeError::ResourceMalformed {
                    detail: "resource entry out of bounds",
                })?;
        resource_range_in(region, offset, 8, "resource entry out of bounds")?;
        let name = le_u32_at(self.bytes, offset);
        let entry_offset = le_u32_at(self.bytes, offset + 4);
        Ok(ResourceEntry {
            name,
            offset: entry_offset,
        })
    }

    /// Resolve a resource data entry into a file offset and byte length.
    fn resource_data(
        &self,
        region: &ResourceRegion,
        relative: u32,
    ) -> Result<(usize, usize), PeError> {
        let offset = region.offset(relative).ok_or(PeError::ResourceMalformed {
            detail: "resource data entry out of bounds",
        })?;
        resource_range_in(region, offset, 16, "resource data entry out of bounds")?;
        let rva = le_u32_at(self.bytes, offset);
        let size = le_u32_at(self.bytes, offset + 4);
        // Resource data blobs hold an RVA, not a directory-relative offset, so
        // they are bounded by the section that maps the RVA instead of the
        // resource directory extent.
        let (data_offset, section_end) =
            self.rva_to_offset_with_section_end(rva)
                .ok_or(PeError::ResourceMalformed {
                    detail: "resource data RVA not mapped",
                })?;
        match data_offset.checked_add(size as usize) {
            Some(end) if end <= section_end => Ok((data_offset, size as usize)),
            _ => Err(PeError::ResourceMalformed {
                detail: "resource data out of bounds",
            }),
        }
    }

    /// Map an RVA to a file offset plus the raw end of the owning section.
    fn rva_to_offset_with_section_end(&self, rva: u32) -> Option<(usize, usize)> {
        self.sections.iter().find_map(|section| {
            let delta = rva.checked_sub(section.virtual_address)?;
            if delta < section.raw_size {
                let start = section.raw_address as usize;
                Some((start + delta as usize, start + section.raw_size as usize))
            } else {
                None
            }
        })
    }

    /// Read one optional header data directory entry.
    fn data_directory(&self, index: usize) -> Result<Option<(u32, u32)>, PeError> {
        let (count_offset, entries_offset) = match self.kind {
            PeKind::Pe32 => (92usize, 96usize),
            PeKind::Pe32Plus => (108usize, 112usize),
        };
        let header_size = self.optional_header_size as usize;
        if header_size < count_offset + 4 {
            return Ok(None);
        }
        let count = read_u32(
            self.bytes,
            self.optional_header_offset + count_offset,
            "optional header",
        )?;
        if index as u32 >= count {
            return Ok(None);
        }
        let entry = entries_offset + index * 8;
        if header_size < entry + 8 {
            return Ok(None);
        }
        let rva = read_u32(
            self.bytes,
            self.optional_header_offset + entry,
            "optional header",
        )?;
        let size = read_u32(
            self.bytes,
            self.optional_header_offset + entry + 4,
            "optional header",
        )?;
        Ok(Some((rva, size)))
    }
}

/// One resource directory entry.
struct ResourceEntry {
    name: u32,
    offset: u32,
}

/// File byte range of the `IMAGE_DIRECTORY_ENTRY_RESOURCE` data directory.
///
/// Every resource directory, entry and data blob the reader follows must stay
/// inside this half-open range; a resource tree that points elsewhere is
/// malformed rather than a reason to read unrelated file bytes.
struct ResourceRegion {
    start: usize,
    end: usize,
}

impl ResourceRegion {
    /// Resolve a resource-relative offset inside the region.
    fn offset(&self, relative: u32) -> Option<usize> {
        self.start
            .checked_add(relative as usize)
            .filter(|offset| *offset < self.end)
    }
}

/// Range check confined to the resource region.
fn resource_range_in(
    region: &ResourceRegion,
    offset: usize,
    size: usize,
    detail: &'static str,
) -> Result<(), PeError> {
    match offset
        .checked_add(size)
        .filter(|end| *end <= region.end)
        .filter(|_| offset >= region.start)
    {
        Some(_) => Ok(()),
        None => Err(PeError::ResourceMalformed { detail }),
    }
}

/// Compute the §8.3 section fingerprint of a PE file.
pub fn section_fingerprint(bytes: &[u8]) -> Result<Sha256Hex, PeError> {
    Ok(PeImage::parse(bytes)?.section_fingerprint())
}

/// The four §8.4 VERSIONINFO tags; absent tags stay `None`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VersionTags {
    /// `OriginalSha256`.
    pub original_sha256: Option<String>,
    /// `SectionFingerprint`.
    pub section_fingerprint: Option<String>,
    /// `GameVersion`.
    pub game_version: Option<String>,
    /// `PatchedTimestamp`.
    pub patched_timestamp: Option<String>,
}

impl VersionTags {
    /// All four tags present and non-empty (spec §8.5).
    pub fn is_complete(&self) -> bool {
        let present =
            |value: &Option<String>| value.as_deref().is_some_and(|text| !text.is_empty());
        present(&self.original_sha256)
            && present(&self.section_fingerprint)
            && present(&self.game_version)
            && present(&self.patched_timestamp)
    }

    /// `OriginalSha256` parsed as a 64 lowercase hex digest.
    pub fn original_sha256_hash(&self) -> Option<Sha256Hex> {
        self.original_sha256.as_deref().and_then(Sha256Hex::parse)
    }

    /// `SectionFingerprint` parsed as a 64 lowercase hex digest.
    pub fn section_fingerprint_hash(&self) -> Option<Sha256Hex> {
        self.section_fingerprint
            .as_deref()
            .and_then(Sha256Hex::parse)
    }
}

/// §8.5 EXE state classification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExeIdentity {
    /// SHA-256 equals a known original EXE.
    Original,
    /// All four VERSIONINFO tags are present.
    Managed(VersionTags),
    /// Neither original nor fully tagged: block installation.
    Unknown,
}

/// Classify an EXE as original, managed modification or unknown (spec §8.5).
///
/// A malformed PE is reported as a structured error; callers treat that like
/// [`ExeIdentity::Unknown`] and block the operation.
pub fn identify_exe(
    bytes: &[u8],
    known_original_sha256: &[Sha256Hex],
) -> Result<ExeIdentity, PeError> {
    let digest: [u8; 32] = Sha256::digest(bytes).into();
    if known_original_sha256.contains(&Sha256Hex::from_bytes(digest)) {
        return Ok(ExeIdentity::Original);
    }
    let image = PeImage::parse(bytes)?;
    let tags = image.read_version_info()?;
    if tags.is_complete() {
        Ok(ExeIdentity::Managed(tags))
    } else {
        Ok(ExeIdentity::Unknown)
    }
}

fn ensure_range(
    len: usize,
    offset: usize,
    size: usize,
    context: &'static str,
) -> Result<(), PeError> {
    match offset.checked_add(size) {
        Some(end) if end <= len => Ok(()),
        _ => Err(PeError::Truncated {
            context,
            offset,
            needed: size,
            len,
        }),
    }
}

fn read_u16(bytes: &[u8], offset: usize, context: &'static str) -> Result<u16, PeError> {
    ensure_range(bytes.len(), offset, 2, context)?;
    Ok(u16::from_le_bytes([bytes[offset], bytes[offset + 1]]))
}

fn read_u32(bytes: &[u8], offset: usize, context: &'static str) -> Result<u32, PeError> {
    ensure_range(bytes.len(), offset, 4, context)?;
    Ok(le_u32_at(bytes, offset))
}

/// Read a little-endian `u32` at `offset`.
///
/// The caller must have validated `offset..offset + 4`; every call site does
/// so through `ensure_range` or `resource_range`.
fn le_u32_at(bytes: &[u8], offset: usize) -> u32 {
    let word = &bytes[offset..offset + 4];
    u32::from_le_bytes([word[0], word[1], word[2], word[3]])
}

fn align4(value: usize) -> usize {
    (value + 3) & !3
}

fn malformed(detail: &'static str) -> PeError {
    PeError::VersionInfoMalformed { detail }
}

/// One `VS_VERSIONINFO` block (root, `StringFileInfo`, `StringTable`, `String`
/// or `Var`).
struct VersionBlock<'a> {
    key: String,
    value_type: u16,
    value: &'a [u8],
    children: &'a [u8],
}

/// Parse a `VS_VERSIONINFO` resource blob into the four §8.4 tags.
fn parse_version_blob(blob: &[u8]) -> Result<VersionTags, PeError> {
    let root = read_version_block(blob, 0)?;
    if root.key != "VS_VERSION_INFO" {
        return Err(malformed("version root key"));
    }
    let mut tags = VersionTags::default();
    for child in version_children(root.children)? {
        if child.key != "StringFileInfo" {
            continue;
        }
        for table in version_children(child.children)? {
            for entry in version_children(table.children)? {
                if entry.value_type != 1 {
                    return Err(malformed("version string entry type"));
                }
                let text = decode_version_string(entry.value)?;
                let slot = match entry.key.as_str() {
                    TAG_ORIGINAL_SHA256 => &mut tags.original_sha256,
                    TAG_SECTION_FINGERPRINT => &mut tags.section_fingerprint,
                    TAG_GAME_VERSION => &mut tags.game_version,
                    TAG_PATCHED_TIMESTAMP => &mut tags.patched_timestamp,
                    _ => continue,
                };
                if slot.is_none() {
                    *slot = Some(text);
                }
            }
        }
    }
    Ok(tags)
}

/// Read one `VS_VERSIONINFO` block at `offset` inside `data`.
fn read_version_block<'a>(data: &'a [u8], offset: usize) -> Result<VersionBlock<'a>, PeError> {
    ensure_range(data.len(), offset, 6, "version block header")
        .map_err(|_| malformed("version block header"))?;
    let length = u16::from_le_bytes([data[offset], data[offset + 1]]) as usize;
    let value_length = u16::from_le_bytes([data[offset + 2], data[offset + 3]]) as usize;
    let value_type = u16::from_le_bytes([data[offset + 4], data[offset + 5]]);
    if length < 6 {
        return Err(malformed("version block length"));
    }
    let end = offset
        .checked_add(length)
        .filter(|end| *end <= data.len())
        .ok_or_else(|| malformed("version block out of bounds"))?;
    let mut cursor = offset + 6;
    let mut units = Vec::new();
    loop {
        if cursor + 2 > end {
            return Err(malformed("version block key not terminated"));
        }
        let unit = u16::from_le_bytes([data[cursor], data[cursor + 1]]);
        cursor += 2;
        if unit == 0 {
            break;
        }
        units.push(unit);
    }
    let key = String::from_utf16(&units).map_err(|_| malformed("version block key encoding"))?;
    let value_offset = align4(cursor);
    let unit_size = if value_type == 1 { 2 } else { 1 };
    let value_bytes = value_length * unit_size;
    if value_offset > end || value_bytes > end - value_offset {
        return Err(malformed("version block value out of bounds"));
    }
    let value_end = value_offset + value_bytes;
    let children_offset = align4(value_end);
    let children = if children_offset < end {
        &data[children_offset..end]
    } else {
        &[]
    };
    Ok(VersionBlock {
        key,
        value_type,
        value: &data[value_offset..value_end],
        children,
    })
}

/// Iterate the child blocks of a `VS_VERSIONINFO` block.
fn version_children(data: &[u8]) -> Result<Vec<VersionBlock<'_>>, PeError> {
    let mut children = Vec::new();
    let mut offset = 0;
    while offset + 6 <= data.len() {
        let length = u16::from_le_bytes([data[offset], data[offset + 1]]) as usize;
        if length == 0 {
            break;
        }
        let block = read_version_block(data, offset)?;
        offset = align4(offset + length);
        children.push(block);
    }
    Ok(children)
}

/// Decode a `wType == 1` UTF-16LE string value, dropping NUL padding.
fn decode_version_string(value: &[u8]) -> Result<String, PeError> {
    if !value.len().is_multiple_of(2) {
        return Err(malformed("version string value"));
    }
    let mut units: Vec<u16> = value
        .as_chunks::<2>()
        .0
        .iter()
        .map(|chunk| u16::from_le_bytes(*chunk))
        .collect();
    while units.last() == Some(&0) {
        units.pop();
    }
    String::from_utf16(&units).map_err(|_| malformed("version string encoding"))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::{Cursor, Read};

    pub(crate) const ORIGINAL_SHA: &str =
        "303fdba4cf6e61075eb8d6a7a1f835eea995d25b37a265bfb6a17465b53d8fec";
    pub(crate) const SAMPLE_FINGERPRINT: &str =
        "22743f71e8412bfca0d817234bff74abcc53398a0af8f3739280337c82934b27";

    // Reference vectors computed outside this crate from the fixture section
    // parameters below (spec §8.3 encoding, .rsrc excluded).
    const FINGERPRINT_BASE: &str =
        "c1820590ddccdbfa4325fb7a9d6864a5f7d3498dabea35e361cfbe1f09e6a3cd";
    const FINGERPRINT_TEXT_CHANGED: &str =
        "f2d972d8e3661da03a499491d21cafd695348931eefb76c3453946789b49f9fe";

    #[derive(Clone)]
    pub(crate) struct TestSection {
        pub(crate) name: &'static str,
        pub(crate) virtual_address: u32,
        pub(crate) virtual_size: u32,
        pub(crate) raw_address: u32,
        pub(crate) raw_size: u32,
        pub(crate) data: Vec<u8>,
    }

    fn put_u16(target: &mut [u8], offset: usize, value: u16) {
        target[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
    }

    fn put_u32(target: &mut [u8], offset: usize, value: u32) {
        target[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    pub(crate) fn text_section_bytes() -> Vec<u8> {
        (0..0x200usize)
            .map(|index| ((index * 7 + 11) & 0xff) as u8)
            .collect()
    }

    pub(crate) fn reloc_section_bytes() -> Vec<u8> {
        let mut bytes: Vec<u8> = (0..0x100usize)
            .map(|index| ((index * 13 + 29) & 0xff) as u8)
            .collect();
        bytes.resize(0x200, 0);
        bytes
    }

    /// Build a standard three level resource tree (type → name `1` →
    /// language `0x409`) for the given `(type, data)` pairs.
    pub(crate) fn resource_blob(rsrc_va: u32, resources: &[(u32, Vec<u8>)]) -> Vec<u8> {
        let count = resources.len();
        let mut cursor = 16 + 8 * count;
        let mut level2 = Vec::with_capacity(count);
        let mut level3 = Vec::with_capacity(count);
        let mut data_entries = Vec::with_capacity(count);
        for _ in resources {
            level2.push(cursor);
            cursor += 16 + 8;
            level3.push(cursor);
            cursor += 16 + 8;
            data_entries.push(cursor);
            cursor += 16;
        }
        let mut payloads = Vec::with_capacity(count);
        for (_, data) in resources {
            cursor = align4(cursor);
            payloads.push((cursor, data.len()));
            cursor += data.len();
        }
        let mut blob = vec![0u8; cursor];
        put_u16(&mut blob, 12, 0);
        put_u16(&mut blob, 14, count as u16);
        for (index, (type_id, _)) in resources.iter().enumerate() {
            let entry = 16 + index * 8;
            put_u32(&mut blob, entry, *type_id);
            put_u32(&mut blob, entry + 4, 0x8000_0000 | level2[index] as u32);
            let l2 = level2[index];
            put_u16(&mut blob, l2 + 14, 1);
            put_u32(&mut blob, l2 + 16, 1);
            put_u32(&mut blob, l2 + 20, 0x8000_0000 | level3[index] as u32);
            let l3 = level3[index];
            put_u16(&mut blob, l3 + 14, 1);
            put_u32(&mut blob, l3 + 16, 0x409);
            put_u32(&mut blob, l3 + 20, data_entries[index] as u32);
            let (payload, len) = payloads[index];
            put_u32(&mut blob, data_entries[index], rsrc_va + payload as u32);
            put_u32(&mut blob, data_entries[index] + 4, len as u32);
            blob[payload..payload + len].copy_from_slice(&resources[index].1);
        }
        blob
    }

    pub(crate) fn icon_resources() -> Vec<(u32, Vec<u8>)> {
        vec![(3, vec![0xAB; 16])]
    }

    /// Synthetic managed game EXE for installed-state fixtures: a valid PE
    /// whose `RT_VERSION` carries the four complete §8.4 tags, so
    /// [`identify_exe`] classifies it as a managed modification (spec §8.5).
    pub(crate) fn managed_exe_fixture() -> Vec<u8> {
        let tags = [
            (
                TAG_ORIGINAL_SHA256,
                "303fdba4cf6e61075eb8d6a7a1f835eea995d25b37a265bfb6a17465b53d8fec",
            ),
            (
                TAG_SECTION_FINGERPRINT,
                "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            ),
            (TAG_GAME_VERSION, "1.98.1"),
            (TAG_PATCHED_TIMESTAMP, "2026-01-01T00:00:00Z"),
        ];
        let mut rsrc = resource_blob(0x2000, &[(RT_VERSION, version_blob(&tags))]);
        assert!(rsrc.len() <= 0x800);
        rsrc.resize(0x800, 0);
        build_pe(
            &[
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
                    virtual_size: 0x800,
                    raw_address: 0x800,
                    raw_size: 0x800,
                    data: rsrc,
                },
                TestSection {
                    name: ".reloc",
                    virtual_address: 0x3000,
                    virtual_size: 0x100,
                    raw_address: 0x600,
                    raw_size: 0x200,
                    data: reloc_section_bytes(),
                },
            ],
            false,
        )
    }

    fn fixture_sections(resources: &[(u32, Vec<u8>)]) -> Vec<TestSection> {
        fixture_sections_with(text_section_bytes(), resources)
    }

    fn fixture_sections_with(text: Vec<u8>, resources: &[(u32, Vec<u8>)]) -> Vec<TestSection> {
        let mut rsrc = resource_blob(0x2000, resources);
        // .rsrc is excluded from the fingerprint, so its raw size does not
        // affect the hardcoded vectors; it is padded for the version blob.
        assert!(rsrc.len() <= 0x400);
        rsrc.resize(0x400, 0);
        vec![
            TestSection {
                name: ".text",
                virtual_address: 0x1000,
                virtual_size: 0x200,
                raw_address: 0x200,
                raw_size: 0x200,
                data: text,
            },
            TestSection {
                name: ".rsrc",
                virtual_address: 0x2000,
                virtual_size: 0x400,
                raw_address: 0x800,
                raw_size: 0x400,
                data: rsrc,
            },
            TestSection {
                name: ".reloc",
                virtual_address: 0x3000,
                virtual_size: 0x100,
                raw_address: 0x600,
                raw_size: 0x200,
                data: reloc_section_bytes(),
            },
        ]
    }

    pub(crate) fn build_pe(sections: &[TestSection], pe32_plus: bool) -> Vec<u8> {
        let optional_size = if pe32_plus { 240 } else { 224 };
        let header_len = 0x40 + 24 + optional_size + sections.len() * 40;
        let file_len = sections
            .iter()
            .map(|section| section.raw_address as usize + section.raw_size as usize)
            .max()
            .unwrap_or(0)
            .max(header_len);
        let mut bytes = vec![0u8; file_len];
        bytes[0] = b'M';
        bytes[1] = b'Z';
        put_u32(&mut bytes, 0x3c, 0x40);
        bytes[0x40..0x44].copy_from_slice(b"PE\0\0");
        put_u16(&mut bytes, 0x44, if pe32_plus { 0x8664 } else { 0x14c });
        put_u16(&mut bytes, 0x46, sections.len() as u16);
        put_u16(&mut bytes, 0x54, optional_size as u16);
        let optional = 0x58;
        put_u16(&mut bytes, optional, if pe32_plus { 0x20b } else { 0x10b });
        let count_offset = optional + if pe32_plus { 108 } else { 92 };
        put_u32(&mut bytes, count_offset, 16);
        let directory = optional + if pe32_plus { 112 } else { 96 };
        if let Some(rsrc) = sections.iter().find(|section| section.name == ".rsrc") {
            put_u32(&mut bytes, directory + 16, rsrc.virtual_address);
            put_u32(&mut bytes, directory + 20, rsrc.virtual_size);
        }
        let table = optional + optional_size;
        for (index, section) in sections.iter().enumerate() {
            let offset = table + index * 40;
            assert_eq!(section.data.len(), section.raw_size as usize);
            bytes[offset..offset + section.name.len()].copy_from_slice(section.name.as_bytes());
            put_u32(&mut bytes, offset + 8, section.virtual_size);
            put_u32(&mut bytes, offset + 12, section.virtual_address);
            put_u32(&mut bytes, offset + 16, section.raw_size);
            put_u32(&mut bytes, offset + 20, section.raw_address);
            let start = section.raw_address as usize;
            bytes[start..start + section.raw_size as usize].copy_from_slice(&section.data);
        }
        bytes
    }

    fn fixture(pe32_plus: bool, resources: &[(u32, Vec<u8>)]) -> Vec<u8> {
        build_pe(&fixture_sections(resources), pe32_plus)
    }

    /// Independent reference encoder for the §8.3 fingerprint: builds the
    /// hash straight from the fixture section parameters.
    fn reference_fingerprint(sections: &[TestSection]) -> String {
        let mut hasher = Sha256::new();
        hasher.update(b"RWR-PATCHED-SECTIONS-v1\0");
        for section in sections {
            if section.name == ".rsrc" {
                continue;
            }
            let name = section.name.as_bytes();
            hasher.update((name.len() as u32).to_le_bytes());
            hasher.update(name);
            hasher.update(section.virtual_address.to_le_bytes());
            hasher.update(section.virtual_size.to_le_bytes());
            hasher.update(section.raw_address.to_le_bytes());
            hasher.update(section.raw_size.to_le_bytes());
            hasher.update(&section.data);
        }
        hasher
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    fn utf16le_z(text: &str) -> Vec<u8> {
        let mut bytes: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
        bytes.extend_from_slice(&[0, 0]);
        bytes
    }

    fn pad4(bytes: &mut Vec<u8>) {
        while !bytes.len().is_multiple_of(4) {
            bytes.push(0);
        }
    }

    fn version_block(
        key: &str,
        value_type: u16,
        value: &[u8],
        value_length: u16,
        children: &[Vec<u8>],
    ) -> Vec<u8> {
        let mut block = vec![0u8; 6];
        block.extend_from_slice(&utf16le_z(key));
        pad4(&mut block);
        block.extend_from_slice(value);
        if !children.is_empty() {
            pad4(&mut block);
            for (index, child) in children.iter().enumerate() {
                block.extend_from_slice(child);
                if index + 1 < children.len() {
                    pad4(&mut block);
                }
            }
        }
        let length = block.len() as u16;
        put_u16(&mut block, 0, length);
        put_u16(&mut block, 2, value_length);
        put_u16(&mut block, 4, value_type);
        block
    }

    fn string_block(key: &str, value: &str) -> Vec<u8> {
        let units = value.encode_utf16().count() as u16 + 1;
        version_block(key, 1, &utf16le_z(value), units, &[])
    }

    /// Hand build a `VS_VERSIONINFO` blob with the given string tags plus a
    /// `VarFileInfo`/`Translation` block that the reader must skip.
    pub(crate) fn version_blob(tags: &[(&str, &str)]) -> Vec<u8> {
        let strings: Vec<Vec<u8>> = tags
            .iter()
            .map(|(key, value)| string_block(key, value))
            .collect();
        let table = version_block("040904B0", 1, &[], 0, &strings);
        let string_file_info = version_block("StringFileInfo", 1, &[], 0, &[table]);
        let mut translation = Vec::new();
        translation.extend_from_slice(&0x0409u16.to_le_bytes());
        translation.extend_from_slice(&0x04b0u16.to_le_bytes());
        let var = version_block("Translation", 0, &translation, 4, &[]);
        let var_file_info = version_block("VarFileInfo", 1, &[], 0, &[var]);
        version_block(
            "VS_VERSION_INFO",
            0,
            &[0u8; 52],
            52,
            &[string_file_info, var_file_info],
        )
    }

    fn full_tags() -> Vec<(&'static str, &'static str)> {
        vec![
            (TAG_ORIGINAL_SHA256, ORIGINAL_SHA),
            (
                TAG_SECTION_FINGERPRINT,
                "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            ),
            (TAG_GAME_VERSION, "1.98.1"),
            (TAG_PATCHED_TIMESTAMP, "2026-12-07T00:00:00Z"),
        ]
    }

    #[test]
    fn parse_reads_pe32_section_table() {
        let bytes = fixture(false, &icon_resources());
        let image = PeImage::parse(&bytes).expect("parse PE32 fixture");
        assert_eq!(image.kind(), PeKind::Pe32);
        let sections = image.sections();
        assert_eq!(sections.len(), 3);
        assert_eq!(sections[0].name, ".text");
        assert_eq!(sections[0].virtual_address, 0x1000);
        assert_eq!(sections[0].virtual_size, 0x200);
        assert_eq!(sections[0].raw_address, 0x200);
        assert_eq!(sections[0].raw_size, 0x200);
        assert_eq!(sections[1].name, ".rsrc");
        assert_eq!(sections[1].virtual_address, 0x2000);
        assert_eq!(sections[1].virtual_size, 0x400);
        assert_eq!(sections[1].raw_address, 0x800);
        assert_eq!(sections[1].raw_size, 0x400);
        assert_eq!(sections[2].name, ".reloc");
        assert_eq!(sections[2].virtual_address, 0x3000);
        assert_eq!(sections[2].virtual_size, 0x100);
        assert_eq!(sections[2].raw_address, 0x600);
        assert_eq!(image.rva_to_offset(0x1000), Some(0x200));
        assert_eq!(image.rva_to_offset(0x2000), Some(0x800));
        assert_eq!(image.rva_to_offset(0x3000), Some(0x600));
        assert_eq!(image.rva_to_offset(0x9000), None);
    }

    #[test]
    fn parse_reads_pe32_plus_section_table() {
        let bytes = fixture(true, &icon_resources());
        let image = PeImage::parse(&bytes).expect("parse PE32+ fixture");
        assert_eq!(image.kind(), PeKind::Pe32Plus);
        let sections = image.sections();
        assert_eq!(sections.len(), 3);
        assert_eq!(sections[0].name, ".text");
        assert_eq!(sections[2].name, ".reloc");
        assert_eq!(image.rva_to_offset(0x3000), Some(0x600));
    }

    #[test]
    fn fingerprint_matches_hardcoded_vector() {
        let sections = fixture_sections(&icon_resources());
        assert_eq!(reference_fingerprint(&sections), FINGERPRINT_BASE);
        for pe32_plus in [false, true] {
            let bytes = build_pe(&sections, pe32_plus);
            let image = PeImage::parse(&bytes).expect("parse fixture");
            assert_eq!(image.section_fingerprint().to_string(), FINGERPRINT_BASE);
            assert_eq!(
                section_fingerprint(&bytes)
                    .expect("free fingerprint")
                    .to_string(),
                FINGERPRINT_BASE
            );
        }
    }

    /// No `.rsrc` section present: every section enters the fingerprint, so
    /// the no-rsrc fixture hashes to the same reference vector as the fixture
    /// whose `.rsrc` is excluded.
    #[test]
    fn fingerprint_without_rsrc_hashes_every_section() {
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
                raw_address: 0x600,
                raw_size: 0x200,
                data: reloc_section_bytes(),
            },
        ];
        // FINGER-07 vector, identical to FINGERPRINT_BASE because the .rsrc
        // section contributes nothing to either fixture.
        assert_eq!(reference_fingerprint(&sections), FINGERPRINT_BASE);
        let bytes = build_pe(&sections, false);
        assert_eq!(
            section_fingerprint(&bytes).unwrap().to_string(),
            FINGERPRINT_BASE
        );
    }

    /// The section table order is part of the encoding: the same sections in
    /// a different table order hash differently.
    #[test]
    fn fingerprint_depends_on_section_table_order() {
        let text = TestSection {
            name: ".text",
            virtual_address: 0x1000,
            virtual_size: 0x200,
            raw_address: 0x200,
            raw_size: 0x200,
            data: text_section_bytes(),
        };
        let reloc = TestSection {
            name: ".reloc",
            virtual_address: 0x3000,
            virtual_size: 0x100,
            raw_address: 0x600,
            raw_size: 0x200,
            data: reloc_section_bytes(),
        };
        let forward = vec![text.clone(), reloc.clone()];
        let reverse = vec![reloc, text];
        // FINGER-05 vectors from the independent encoder.
        assert_eq!(reference_fingerprint(&forward), FINGERPRINT_BASE);
        assert_eq!(
            reference_fingerprint(&reverse),
            "9c76746e87677102d3b9f89ba3a840cc9be55d4f59939cae0808727919db7394"
        );
        let forward_fp = section_fingerprint(&build_pe(&forward, false)).unwrap();
        let reverse_fp = section_fingerprint(&build_pe(&reverse, false)).unwrap();
        assert_ne!(forward_fp, reverse_fp);
        assert_eq!(forward_fp.to_string(), FINGERPRINT_BASE);
        assert_eq!(
            reverse_fp.to_string(),
            "9c76746e87677102d3b9f89ba3a840cc9be55d4f59939cae0808727919db7394"
        );
    }

    #[test]
    fn fingerprint_ignores_rsrc_changes() {
        // FINGER-03: rebuilding the fixture with different resource bytes
        // keeps the fingerprint at its hardcoded vector.
        let mut changed_resources = icon_resources();
        changed_resources.push((5, vec![0xCD; 64]));
        let sections = fixture_sections(&changed_resources);
        assert_eq!(reference_fingerprint(&sections), FINGERPRINT_BASE);
        let bytes = build_pe(&sections, false);
        let base_bytes = build_pe(&fixture_sections(&icon_resources()), false);
        assert_ne!(
            bytes[0x800..0xc00],
            base_bytes[0x800..0xc00],
            "resource payload must actually differ"
        );
        assert_eq!(
            section_fingerprint(&bytes)
                .expect("fingerprint")
                .to_string(),
            FINGERPRINT_BASE
        );

        // In-place .rsrc byte edits must not move the fingerprint either.
        let mut bytes = build_pe(&fixture_sections(&icon_resources()), false);
        bytes[0x800 + 0x100] ^= 0xff;
        assert_eq!(
            section_fingerprint(&bytes)
                .expect("fingerprint")
                .to_string(),
            FINGERPRINT_BASE
        );
    }

    #[test]
    fn fingerprint_covers_text_changes() {
        // FINGER-04: rebuilding with one changed .text byte produces the
        // other hardcoded vector.
        let mut text = text_section_bytes();
        text[0] ^= 0xff;
        let sections = fixture_sections_with(text.clone(), &icon_resources());
        assert_eq!(reference_fingerprint(&sections), FINGERPRINT_TEXT_CHANGED);
        let bytes = build_pe(&sections, false);
        assert_eq!(
            section_fingerprint(&bytes)
                .expect("fingerprint")
                .to_string(),
            FINGERPRINT_TEXT_CHANGED
        );

        let mut bytes = build_pe(&fixture_sections(&icon_resources()), false);
        bytes[0x200] ^= 0xff;
        assert_eq!(
            section_fingerprint(&bytes)
                .expect("fingerprint")
                .to_string(),
            FINGERPRINT_TEXT_CHANGED
        );
    }

    #[test]
    fn version_tags_round_trip() {
        let tags = full_tags();
        let resources = vec![(3, vec![0xAB; 16]), (RT_VERSION, version_blob(&tags))];
        let bytes = fixture(false, &resources);
        let image = PeImage::parse(&bytes).expect("parse fixture");
        let parsed = image.read_version_info().expect("read tags");
        assert_eq!(
            parsed,
            VersionTags {
                original_sha256: Some(ORIGINAL_SHA.to_string()),
                section_fingerprint: Some(
                    "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".to_string()
                ),
                game_version: Some("1.98.1".to_string()),
                patched_timestamp: Some("2026-12-07T00:00:00Z".to_string()),
            }
        );
        assert!(parsed.is_complete());
        assert_eq!(
            parsed.original_sha256_hash(),
            Sha256Hex::parse(ORIGINAL_SHA)
        );
        assert!(parsed.section_fingerprint_hash().is_some());
    }

    #[test]
    fn version_tags_parse_hand_written_blob() {
        // Literal `VS_VERSIONINFO` bytes produced by an independent encoder
        // outside this crate: root, StringFileInfo / 040904B0 / four String
        // blocks and a VarFileInfo/Translation block the reader must skip.
        const BLOB: &[u8] = &[
            0xb8, 0x02, 0x34, 0x00, 0x00, 0x00, 0x56, 0x00, 0x53, 0x00, 0x5f, 0x00, 0x56, 0x00,
            0x45, 0x00, 0x52, 0x00, 0x53, 0x00, 0x49, 0x00, 0x4f, 0x00, 0x4e, 0x00, 0x5f, 0x00,
            0x49, 0x00, 0x4e, 0x00, 0x46, 0x00, 0x4f, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x16, 0x02, 0x00, 0x00, 0x01, 0x00,
            0x53, 0x00, 0x74, 0x00, 0x72, 0x00, 0x69, 0x00, 0x6e, 0x00, 0x67, 0x00, 0x46, 0x00,
            0x69, 0x00, 0x6c, 0x00, 0x65, 0x00, 0x49, 0x00, 0x6e, 0x00, 0x66, 0x00, 0x6f, 0x00,
            0x00, 0x00, 0xf2, 0x01, 0x00, 0x00, 0x01, 0x00, 0x30, 0x00, 0x34, 0x00, 0x30, 0x00,
            0x39, 0x00, 0x30, 0x00, 0x34, 0x00, 0x42, 0x00, 0x30, 0x00, 0x00, 0x00, 0xa6, 0x00,
            0x41, 0x00, 0x01, 0x00, 0x4f, 0x00, 0x72, 0x00, 0x69, 0x00, 0x67, 0x00, 0x69, 0x00,
            0x6e, 0x00, 0x61, 0x00, 0x6c, 0x00, 0x53, 0x00, 0x68, 0x00, 0x61, 0x00, 0x32, 0x00,
            0x35, 0x00, 0x36, 0x00, 0x00, 0x00, 0x33, 0x00, 0x30, 0x00, 0x33, 0x00, 0x66, 0x00,
            0x64, 0x00, 0x62, 0x00, 0x61, 0x00, 0x34, 0x00, 0x63, 0x00, 0x66, 0x00, 0x36, 0x00,
            0x65, 0x00, 0x36, 0x00, 0x31, 0x00, 0x30, 0x00, 0x37, 0x00, 0x35, 0x00, 0x65, 0x00,
            0x62, 0x00, 0x38, 0x00, 0x64, 0x00, 0x36, 0x00, 0x61, 0x00, 0x37, 0x00, 0x61, 0x00,
            0x31, 0x00, 0x66, 0x00, 0x38, 0x00, 0x33, 0x00, 0x35, 0x00, 0x65, 0x00, 0x65, 0x00,
            0x61, 0x00, 0x39, 0x00, 0x39, 0x00, 0x35, 0x00, 0x64, 0x00, 0x32, 0x00, 0x35, 0x00,
            0x62, 0x00, 0x33, 0x00, 0x37, 0x00, 0x61, 0x00, 0x32, 0x00, 0x36, 0x00, 0x35, 0x00,
            0x62, 0x00, 0x66, 0x00, 0x62, 0x00, 0x36, 0x00, 0x61, 0x00, 0x31, 0x00, 0x37, 0x00,
            0x34, 0x00, 0x36, 0x00, 0x35, 0x00, 0x62, 0x00, 0x35, 0x00, 0x33, 0x00, 0x64, 0x00,
            0x38, 0x00, 0x66, 0x00, 0x65, 0x00, 0x63, 0x00, 0x00, 0x00, 0x00, 0x00, 0xae, 0x00,
            0x41, 0x00, 0x01, 0x00, 0x53, 0x00, 0x65, 0x00, 0x63, 0x00, 0x74, 0x00, 0x69, 0x00,
            0x6f, 0x00, 0x6e, 0x00, 0x46, 0x00, 0x69, 0x00, 0x6e, 0x00, 0x67, 0x00, 0x65, 0x00,
            0x72, 0x00, 0x70, 0x00, 0x72, 0x00, 0x69, 0x00, 0x6e, 0x00, 0x74, 0x00, 0x00, 0x00,
            0x30, 0x00, 0x31, 0x00, 0x32, 0x00, 0x33, 0x00, 0x34, 0x00, 0x35, 0x00, 0x36, 0x00,
            0x37, 0x00, 0x38, 0x00, 0x39, 0x00, 0x61, 0x00, 0x62, 0x00, 0x63, 0x00, 0x64, 0x00,
            0x65, 0x00, 0x66, 0x00, 0x30, 0x00, 0x31, 0x00, 0x32, 0x00, 0x33, 0x00, 0x34, 0x00,
            0x35, 0x00, 0x36, 0x00, 0x37, 0x00, 0x38, 0x00, 0x39, 0x00, 0x61, 0x00, 0x62, 0x00,
            0x63, 0x00, 0x64, 0x00, 0x65, 0x00, 0x66, 0x00, 0x30, 0x00, 0x31, 0x00, 0x32, 0x00,
            0x33, 0x00, 0x34, 0x00, 0x35, 0x00, 0x36, 0x00, 0x37, 0x00, 0x38, 0x00, 0x39, 0x00,
            0x61, 0x00, 0x62, 0x00, 0x63, 0x00, 0x64, 0x00, 0x65, 0x00, 0x66, 0x00, 0x30, 0x00,
            0x31, 0x00, 0x32, 0x00, 0x33, 0x00, 0x34, 0x00, 0x35, 0x00, 0x36, 0x00, 0x37, 0x00,
            0x38, 0x00, 0x39, 0x00, 0x61, 0x00, 0x62, 0x00, 0x63, 0x00, 0x64, 0x00, 0x65, 0x00,
            0x66, 0x00, 0x00, 0x00, 0x00, 0x00, 0x2e, 0x00, 0x07, 0x00, 0x01, 0x00, 0x47, 0x00,
            0x61, 0x00, 0x6d, 0x00, 0x65, 0x00, 0x56, 0x00, 0x65, 0x00, 0x72, 0x00, 0x73, 0x00,
            0x69, 0x00, 0x6f, 0x00, 0x6e, 0x00, 0x00, 0x00, 0x00, 0x00, 0x31, 0x00, 0x2e, 0x00,
            0x39, 0x00, 0x38, 0x00, 0x2e, 0x00, 0x31, 0x00, 0x00, 0x00, 0x00, 0x00, 0x52, 0x00,
            0x15, 0x00, 0x01, 0x00, 0x50, 0x00, 0x61, 0x00, 0x74, 0x00, 0x63, 0x00, 0x68, 0x00,
            0x65, 0x00, 0x64, 0x00, 0x54, 0x00, 0x69, 0x00, 0x6d, 0x00, 0x65, 0x00, 0x73, 0x00,
            0x74, 0x00, 0x61, 0x00, 0x6d, 0x00, 0x70, 0x00, 0x00, 0x00, 0x32, 0x00, 0x30, 0x00,
            0x32, 0x00, 0x36, 0x00, 0x2d, 0x00, 0x31, 0x00, 0x32, 0x00, 0x2d, 0x00, 0x30, 0x00,
            0x37, 0x00, 0x54, 0x00, 0x30, 0x00, 0x30, 0x00, 0x3a, 0x00, 0x30, 0x00, 0x30, 0x00,
            0x3a, 0x00, 0x30, 0x00, 0x30, 0x00, 0x5a, 0x00, 0x00, 0x00, 0x00, 0x00, 0x44, 0x00,
            0x00, 0x00, 0x01, 0x00, 0x56, 0x00, 0x61, 0x00, 0x72, 0x00, 0x46, 0x00, 0x69, 0x00,
            0x6c, 0x00, 0x65, 0x00, 0x49, 0x00, 0x6e, 0x00, 0x66, 0x00, 0x6f, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x24, 0x00, 0x04, 0x00, 0x00, 0x00, 0x54, 0x00, 0x72, 0x00, 0x61, 0x00,
            0x6e, 0x00, 0x73, 0x00, 0x6c, 0x00, 0x61, 0x00, 0x74, 0x00, 0x69, 0x00, 0x6f, 0x00,
            0x6e, 0x00, 0x00, 0x00, 0x00, 0x00, 0x09, 0x04, 0xb0, 0x04,
        ];

        let resources = vec![(3, vec![0xAB; 16]), (RT_VERSION, BLOB.to_vec())];
        let bytes = fixture(false, &resources);
        let parsed = PeImage::parse(&bytes)
            .expect("parse fixture")
            .read_version_info()
            .expect("parse literal version blob");
        assert_eq!(
            parsed,
            VersionTags {
                original_sha256: Some(ORIGINAL_SHA.to_string()),
                section_fingerprint: Some(
                    "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".to_string()
                ),
                game_version: Some("1.98.1".to_string()),
                patched_timestamp: Some("2026-12-07T00:00:00Z".to_string()),
            }
        );
        assert!(parsed.is_complete());
        assert_eq!(
            parsed.original_sha256_hash(),
            Sha256Hex::parse(ORIGINAL_SHA)
        );
        assert_eq!(
            identify_exe(&bytes, &[]).expect("identify"),
            ExeIdentity::Managed(parsed)
        );
    }

    #[test]
    fn version_tags_partial_returns_present_tags() {
        let tags = vec![
            (TAG_ORIGINAL_SHA256, ORIGINAL_SHA),
            (TAG_GAME_VERSION, "1.98.1"),
        ];
        let resources = vec![(RT_VERSION, version_blob(&tags))];
        let bytes = fixture(false, &resources);
        let parsed = PeImage::parse(&bytes)
            .expect("parse fixture")
            .read_version_info()
            .expect("read tags");
        assert_eq!(
            parsed,
            VersionTags {
                original_sha256: Some(ORIGINAL_SHA.to_string()),
                section_fingerprint: None,
                game_version: Some("1.98.1".to_string()),
                patched_timestamp: None,
            }
        );
        assert!(!parsed.is_complete());
        let identity = identify_exe(&bytes, &[]).expect("identify");
        assert_eq!(identity, ExeIdentity::Unknown);
    }

    #[test]
    fn version_tags_missing_rt_version_is_empty() {
        let bytes = fixture(false, &icon_resources());
        let image = PeImage::parse(&bytes).expect("parse fixture");
        assert_eq!(
            image.read_version_info().expect("no RT_VERSION"),
            VersionTags::default()
        );
        assert_eq!(
            identify_exe(&bytes, &[]).expect("identify"),
            ExeIdentity::Unknown
        );
    }

    #[test]
    fn version_tags_malformed_block_is_rejected() {
        let valid = version_blob(&full_tags());

        let mut oversized = valid.clone();
        put_u16(&mut oversized, 0, 0xffff);
        assert_eq!(
            parse_version_blob(&oversized)
                .expect_err("oversized")
                .code(),
            "pe.version_info_malformed"
        );

        let truncated = &valid[..20];
        assert_eq!(
            parse_version_blob(truncated).expect_err("truncated").code(),
            "pe.version_info_malformed"
        );

        let mut bad_key = valid.clone();
        bad_key[6] = b'X';
        assert_eq!(
            parse_version_blob(&bad_key).expect_err("root key").code(),
            "pe.version_info_malformed"
        );

        let mut bad_value = valid.clone();
        // Root value length (52 bytes) now points past its own block.
        put_u16(&mut bad_value, 2, 0xffff);
        assert_eq!(
            parse_version_blob(&bad_value).expect_err("value").code(),
            "pe.version_info_malformed"
        );

        let resources = vec![(RT_VERSION, oversized)];
        let bytes = fixture(false, &resources);
        let error = PeImage::parse(&bytes)
            .expect("parse fixture")
            .read_version_info()
            .expect_err("malformed RT_VERSION");
        assert_eq!(error.code(), "pe.version_info_malformed");
        assert_eq!(error.spec_ref(), "§8.4");
    }

    #[test]
    fn identify_original_by_sha256() {
        let bytes = fixture(false, &icon_resources());
        let digest: [u8; 32] = Sha256::digest(&bytes).into();
        let known = [Sha256Hex::from_bytes(digest)];
        assert_eq!(
            identify_exe(&bytes, &known).expect("identify"),
            ExeIdentity::Original
        );
        let other = [Sha256Hex::from_bytes([0x11; 32])];
        assert_eq!(
            identify_exe(&bytes, &other).expect("identify"),
            ExeIdentity::Unknown
        );
    }

    #[test]
    fn identify_managed_with_complete_tags() {
        let resources = vec![(RT_VERSION, version_blob(&full_tags()))];
        let bytes = fixture(false, &resources);
        let identity = identify_exe(&bytes, &[]).expect("identify");
        match identity {
            ExeIdentity::Managed(tags) => {
                assert_eq!(tags.original_sha256.as_deref(), Some(ORIGINAL_SHA));
                assert_eq!(tags.game_version.as_deref(), Some("1.98.1"));
                assert!(tags.is_complete());
            }
            other => panic!("expected managed, got {other:?}"),
        }
    }

    #[test]
    fn invalid_section_name_is_reported_with_index() {
        let mut bytes = fixture(false, &icon_resources());
        let table = 0x58 + 224;
        // Third section (.reloc) name field gets an invalid UTF-8 byte.
        bytes[table + 80] = 0xff;
        let error = PeImage::parse(&bytes).expect_err("invalid section name");
        assert_eq!(error.code(), "pe.section_name");
        assert_eq!(error.spec_ref(), "§8.1");
        assert_eq!(error, PeError::SectionName { index: 2 });
    }

    #[test]
    fn pe32_plus_optional_header_below_minimum_is_rejected() {
        let mut bytes = fixture(true, &icon_resources());
        // PE32+ needs 112 bytes to reach NumberOfRvaAndSizes.
        put_u16(&mut bytes, 0x54, 100);
        let error = PeImage::parse(&bytes).expect_err("short PE32+ optional header");
        assert_eq!(error.code(), "pe.optional_header_too_small");
        assert_eq!(
            error,
            PeError::OptionalHeaderTooSmall {
                size: 100,
                minimum: 112
            }
        );
    }

    /// A resource directory that declares a smaller extent than its entries
    /// need is rejected instead of following offsets into unrelated bytes.
    #[test]
    fn resource_region_confines_traversal() {
        let mut bytes = fixture(false, &[(3, vec![0xAB; 16])]);
        // Declared resource directory size: large enough for the header, too
        // small for the entry array that follows it.
        // Data directory entry 2 (resource): RVA at +112, size at +116.
        put_u32(&mut bytes, 0x58 + 96 + 16 + 4, 20);
        let error = PeImage::parse(&bytes)
            .expect("parse fixture")
            .read_version_info()
            .expect_err("entry array escapes the declared region");
        assert_eq!(error.code(), "pe.resource_malformed");
        assert_eq!(error.spec_ref(), "§8.4");
    }

    #[test]
    fn invalid_inputs_return_structured_errors() {
        let fixture_bytes = fixture(false, &icon_resources());
        let table = 0x58 + 224;
        let rsrc_entry = table + 40;

        let mut e_lfanew = fixture_bytes.clone();
        put_u32(&mut e_lfanew, 0x3c, 0xffff_ff00);

        let mut signature = fixture_bytes.clone();
        signature[0x40..0x44].copy_from_slice(b"PX\0\0");

        let mut no_sections = fixture_bytes.clone();
        put_u16(&mut no_sections, 0x46, 0);

        let mut section_table = fixture_bytes.clone();
        put_u16(&mut section_table, 0x46, 200);

        let mut raw_out_of_range = fixture_bytes.clone();
        put_u32(&mut raw_out_of_range, rsrc_entry + 20, 0xffff_f000);

        let mut unknown_magic = fixture_bytes.clone();
        put_u16(&mut unknown_magic, 0x58, 0x0107);

        let mut short_optional = fixture_bytes.clone();
        put_u16(&mut short_optional, 0x54, 2);

        let mut long_optional = fixture_bytes.clone();
        put_u16(&mut long_optional, 0x54, 0xfff0);

        let mut truncated_table = fixture_bytes.clone();
        truncated_table.truncate(0x150);

        let mut resource_rva = fixture_bytes.clone();
        put_u32(&mut resource_rva, 0x58 + 112, 0x0090_0000);

        // Resource directory claims far more entries than the file holds.
        let mut resource_count = fixture_bytes.clone();
        put_u16(&mut resource_count, 0x800 + 12, 0);
        put_u16(&mut resource_count, 0x800 + 14, 0xffff);

        // RT_VERSION data entry resolves to an RVA outside every section.
        let mut version_data_rva = fixture(false, &[(RT_VERSION, version_blob(&full_tags()))]);
        put_u32(&mut version_data_rva, 0x800 + 72, 0x0090_0000);

        let mut mz_only = vec![0u8; 32];
        mz_only[0] = b'M';
        mz_only[1] = b'Z';

        let cases: Vec<(Vec<u8>, &str)> = vec![
            (b"not a portable executable".to_vec(), "pe.dos_magic"),
            (Vec::new(), "pe.dos_magic"),
            (mz_only, "pe.truncated"),
            (e_lfanew, "pe.truncated"),
            (signature, "pe.signature"),
            (vec![0u8; 100], "pe.dos_magic"),
            (truncated_table, "pe.truncated"),
            (no_sections, "pe.no_sections"),
            (section_table, "pe.truncated"),
            (raw_out_of_range, "pe.section_raw_out_of_range"),
            (unknown_magic, "pe.unknown_magic"),
            (short_optional, "pe.optional_header_too_small"),
            (long_optional, "pe.truncated"),
        ];

        for (bytes, expected) in cases {
            let error = PeImage::parse(&bytes).expect_err(expected);
            assert_eq!(error.code(), expected);
            assert!(!error.spec_ref().is_empty());
            assert!(section_fingerprint(&bytes).is_err());
            let identify = identify_exe(&bytes, &[]);
            assert_eq!(
                identify.expect_err("identify must fail").code(),
                error.code()
            );
        }

        for (bytes, expected) in [
            (resource_rva, "pe.resource_malformed"),
            (resource_count, "pe.resource_malformed"),
            (version_data_rva, "pe.resource_malformed"),
        ] {
            let error = PeImage::parse(&bytes)
                .expect("fixture parses")
                .read_version_info()
                .expect_err(expected);
            assert_eq!(error.code(), expected);
            assert_eq!(error.spec_ref(), "§8.4");
            // A broken resource tree must not hide the PE identity: identify
            // still surfaces the structured error instead of guessing.
            assert_eq!(
                identify_exe(&bytes, &[]).expect_err("identify").code(),
                expected
            );
        }
    }

    #[test]
    fn truncated_prefixes_are_rejected_without_panic() {
        for pe32_plus in [false, true] {
            let bytes = fixture(pe32_plus, &icon_resources());
            for len in 0..bytes.len() {
                assert!(
                    PeImage::parse(&bytes[..len]).is_err(),
                    "prefix {len} unexpectedly parsed"
                );
            }
        }
    }

    /// Every prefix of a valid `VS_VERSIONINFO` blob must yield a structured
    /// error instead of panicking.
    #[test]
    fn version_blob_prefixes_are_rejected_without_panic() {
        let blob = version_blob(&full_tags());
        assert!(parse_version_blob(&blob).is_ok());
        for len in 0..blob.len() {
            let error = parse_version_blob(&blob[..len]).expect_err("prefix must not parse");
            assert_eq!(error.code(), "pe.version_info_malformed", "prefix {len}");
        }
    }

    /// Golden check of the §8.3 fingerprint against the real sample EXE.
    #[test]
    #[ignore = "requires REXT_SAMPLE_ZIP pointing at the sample container zip"]
    fn rext_sample_exe_section_fingerprint_matches_golden() {
        let Some(raw) = std::env::var_os("REXT_SAMPLE_ZIP") else {
            eprintln!("REXT_SAMPLE_ZIP not set; sample exe fingerprint check skipped");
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

        let image = PeImage::parse(&exe).expect("parse sample exe");
        assert_eq!(image.sections().len(), 5);
        assert_eq!(image.section_fingerprint().to_string(), SAMPLE_FINGERPRINT);
        assert_eq!(
            image.read_version_info().expect("sample version info"),
            VersionTags::default()
        );
        let original = Sha256Hex::parse(ORIGINAL_SHA).expect("known original hash");
        assert_eq!(
            identify_exe(&exe, &[original]).expect("identify sample"),
            ExeIdentity::Unknown
        );
        assert_eq!(
            identify_exe(&exe, &[]).expect("identify sample without known hash"),
            ExeIdentity::Unknown
        );

        // Real-data anchor for the known-original branch: the sample's own
        // digest must classify it as Original.
        let own_digest: [u8; 32] = Sha256::digest(&exe).into();
        assert_eq!(
            identify_exe(&exe, &[Sha256Hex::from_bytes(own_digest)]).expect("identify own hash"),
            ExeIdentity::Original
        );
    }
}
