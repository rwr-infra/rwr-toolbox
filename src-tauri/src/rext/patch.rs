//! §8.2 EXE patch application: fixed-length replacement writes at the FOA
//! offsets provided by the manifest, applied to an in-memory EXE image.
//!
//! The writer performs no PE interpretation (spec §8.1): writes may hit any
//! byte of the file including the header region, so validation is limited to
//! what §8.2 demands — every write inside the original file range, pairwise
//! non-overlapping, and the input in strictly ascending FOA order. Unordered
//! input is rejected instead of silently sorted; sorting would hide a broken
//! manifest rather than surface it.
//!
//! Pure byte layer: no file IO, no fingerprint recomputation — the expected
//! fingerprint change *is* the patch itself and is recorded by the caller.

/// Structured §8.2 patch failure: reason code plus spec chapter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PatchError {
    /// A write carries no replacement bytes (spec §8.2 rule 2).
    EmptyBytes {
        /// Zero based index of the offending write.
        index: usize,
    },
    /// `foa + len` runs past the end of the original file (spec §8.2 rule 4).
    OutOfRange {
        /// Zero based index of the offending write.
        index: usize,
        /// File offset of the write.
        foa: u64,
        /// Replacement length in bytes.
        len: usize,
        /// Length of the original file.
        file_len: u64,
    },
    /// Writes are not in strictly ascending FOA order (spec §8.2 rule 5).
    NotAscending {
        /// Zero based index of the offending write.
        index: usize,
        /// FOA of the preceding write.
        previous_foa: u64,
        /// FOA of the offending write.
        foa: u64,
    },
    /// Two writes cover overlapping file ranges (spec §8.2 rule 4).
    Overlap {
        /// Zero based index of the offending write.
        index: usize,
        /// End offset (exclusive) of the preceding write.
        previous_end: u64,
        /// FOA of the offending write.
        foa: u64,
    },
}

impl PatchError {
    /// Machine readable reason code.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::EmptyBytes { .. } => "patch.empty_bytes",
            Self::OutOfRange { .. } => "patch.out_of_range",
            Self::NotAscending { .. } => "patch.not_ascending",
            Self::Overlap { .. } => "patch.overlap",
        }
    }

    /// Spec chapter this rule comes from.
    pub const fn spec_ref(&self) -> &'static str {
        "§8.2"
    }
}

impl std::fmt::Display for PatchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({}): {:?}", self.code(), self.spec_ref(), self)
    }
}

impl std::error::Error for PatchError {}

/// Apply manifest replacement writes to an in-memory EXE image (spec §8.2).
///
/// `writes` are `(foa, bytes)` pairs with the base64 already decoded by the
/// manifest layer; [`super::manifest::PatchWrite`] maps directly via
/// `(write.foa, write.bytes)`. The input must be strictly ascending by `foa`;
/// equal or descending offsets are rejected as [`PatchError::NotAscending`]
/// instead of being sorted. Every write is a fixed-length overwrite, so the
/// result always keeps the original file length. Zero writes return an
/// unchanged copy of the input.
pub fn apply_patch(exe_bytes: &[u8], writes: &[(u64, Vec<u8>)]) -> Result<Vec<u8>, PatchError> {
    let file_len = exe_bytes.len() as u64;
    for (index, (foa, bytes)) in writes.iter().enumerate() {
        if bytes.is_empty() {
            return Err(PatchError::EmptyBytes { index });
        }
        if foa
            .checked_add(bytes.len() as u64)
            .is_none_or(|end| end > file_len)
        {
            return Err(PatchError::OutOfRange {
                index,
                foa: *foa,
                len: bytes.len(),
                file_len,
            });
        }
    }
    for index in 1..writes.len() {
        let (previous_foa, _) = &writes[index - 1];
        let (foa, _) = &writes[index];
        if *foa <= *previous_foa {
            return Err(PatchError::NotAscending {
                index,
                previous_foa: *previous_foa,
                foa: *foa,
            });
        }
    }
    for index in 1..writes.len() {
        let (previous_foa, previous_bytes) = &writes[index - 1];
        let (foa, _) = &writes[index];
        let previous_end = previous_foa.saturating_add(previous_bytes.len() as u64);
        if previous_end > *foa {
            return Err(PatchError::Overlap {
                index,
                previous_end,
                foa: *foa,
            });
        }
    }
    let mut patched = exe_bytes.to_vec();
    for (foa, bytes) in writes {
        // The range check above pins `foa + len` inside the file, so the
        // u64 -> usize narrowing below cannot truncate.
        let start = *foa as usize;
        patched[start..start + bytes.len()].copy_from_slice(bytes);
    }
    Ok(patched)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn writes(list: &[(u64, &[u8])]) -> Vec<(u64, Vec<u8>)> {
        list.iter()
            .map(|(foa, bytes)| (*foa, bytes.to_vec()))
            .collect()
    }

    fn fixture() -> Vec<u8> {
        (0..0x40u8).collect()
    }

    #[test]
    fn applies_ascending_writes_at_their_offsets() {
        let exe = fixture();
        let patched = apply_patch(
            &exe,
            &writes(&[(0x08, &[0xAA, 0xBB]), (0x10, &[0xCC; 4]), (0x20, &[0xDD])]),
        )
        .expect("patch");
        assert_eq!(patched.len(), exe.len());
        assert_eq!(patched[0x08..0x0A], [0xAA, 0xBB]);
        assert_eq!(patched[0x10..0x14], [0xCC; 4]);
        assert_eq!(patched[0x20], 0xDD);
        assert_eq!(patched[0..0x08], exe[0..0x08]);
        assert_eq!(patched[0x0A..0x10], exe[0x0A..0x10]);
        assert_eq!(patched[0x14..0x20], exe[0x14..0x20]);
        assert_eq!(patched[0x21..], exe[0x21..]);
        assert_eq!(exe[0x08], 0x08, "input must stay untouched");
    }

    #[test]
    fn zero_writes_return_an_unchanged_copy() {
        let exe = fixture();
        assert_eq!(apply_patch(&exe, &[]).expect("no writes"), exe);
    }

    #[test]
    fn write_at_the_last_byte_is_allowed() {
        let exe = fixture();
        let file_len = exe.len() as u64;
        let patched = apply_patch(&exe, &writes(&[(file_len - 1, &[0xFF])])).expect("last byte");
        assert_eq!(patched[file_len as usize - 1], 0xFF);
    }

    #[test]
    fn adjacent_writes_do_not_overlap() {
        let exe = fixture();
        let patched = apply_patch(&exe, &writes(&[(0x08, &[0xAA; 4]), (0x0C, &[0xBB; 4])]))
            .expect("adjacent");
        assert_eq!(patched[0x08..0x0C], [0xAA; 4]);
        assert_eq!(patched[0x0C..0x10], [0xBB; 4]);
        assert_eq!(patched[0..0x08], exe[0..0x08]);
        assert_eq!(patched[0x10..], exe[0x10..]);
    }

    #[test]
    fn unordered_writes_are_rejected() {
        let exe = fixture();
        let error = apply_patch(&exe, &writes(&[(0x20, &[0x01]), (0x08, &[0x02])]))
            .expect_err("unordered writes");
        assert_eq!(error.code(), "patch.not_ascending");
        assert_eq!(error.spec_ref(), "§8.2");
        assert_eq!(
            error,
            PatchError::NotAscending {
                index: 1,
                previous_foa: 0x20,
                foa: 0x08,
            }
        );
    }

    #[test]
    fn duplicate_offsets_are_rejected_as_unordered() {
        let exe = fixture();
        let error = apply_patch(&exe, &writes(&[(0x08, &[0; 2]), (0x08, &[0; 1])]))
            .expect_err("duplicate offsets");
        assert_eq!(error.code(), "patch.not_ascending");
        assert_eq!(error.spec_ref(), "§8.2");
        assert_eq!(
            error,
            PatchError::NotAscending {
                index: 1,
                previous_foa: 0x08,
                foa: 0x08,
            }
        );
    }

    #[test]
    fn overlapping_writes_are_rejected() {
        let exe = fixture();
        let error = apply_patch(&exe, &writes(&[(0x08, &[0; 4]), (0x0A, &[0; 2])]))
            .expect_err("overlapping writes");
        assert_eq!(error.code(), "patch.overlap");
        assert_eq!(error.spec_ref(), "§8.2");
        assert_eq!(
            error,
            PatchError::Overlap {
                index: 1,
                previous_end: 0x0C,
                foa: 0x0A,
            }
        );
    }

    #[test]
    fn out_of_range_writes_are_rejected() {
        let exe = fixture();
        let file_len = exe.len() as u64;
        for (foa, bytes) in [
            (file_len, &[0x01u8][..]),
            (file_len - 1, &[0x01, 0x02][..]),
            (u64::MAX, &[0x01][..]),
        ] {
            let error = apply_patch(&exe, &writes(&[(foa, bytes)])).expect_err("out of range");
            assert_eq!(error.code(), "patch.out_of_range");
            assert_eq!(error.spec_ref(), "§8.2");
        }
    }

    #[test]
    fn empty_write_bytes_are_rejected() {
        let exe = fixture();
        let error = apply_patch(&exe, &writes(&[(0x00, &[])])).expect_err("empty bytes");
        assert_eq!(error.code(), "patch.empty_bytes");
        assert_eq!(error.spec_ref(), "§8.2");
        assert_eq!(error, PatchError::EmptyBytes { index: 0 });
    }
}
