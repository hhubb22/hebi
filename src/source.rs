//! Byte offsets and ranges in a document source.

use core::ops::Range;

/// Returns a half-open byte range within the source, or `None` if the range
/// exceeds the source bounds or overflows. An empty range at EOF is valid.
///
/// Offsets remain 64-bit even on wasm32.
pub fn checked_range(source_len: u64, offset: u64, len: u64) -> Option<Range<u64>> {
    let end = offset.checked_add(len)?;
    (end <= source_len).then_some(offset..end)
}

#[cfg(test)]
mod tests {
    use super::checked_range;

    #[test]
    fn accepts_exact_end_and_empty_read_at_eof() {
        assert_eq!(checked_range(8, 3, 5), Some(3..8));
        assert_eq!(checked_range(8, 8, 0), Some(8..8));
    }

    #[test]
    fn rejects_out_of_bounds_and_overflow() {
        assert_eq!(checked_range(8, 3, 6), None);
        assert_eq!(checked_range(8, 9, 0), None);
        assert_eq!(checked_range(u64::MAX, u64::MAX, 1), None);
    }

    #[test]
    fn preserves_offsets_above_four_gibibytes() {
        let offset = 1_u64 << 32;
        assert_eq!(
            checked_range(offset + 1, offset, 1),
            Some(offset..offset + 1)
        );
    }
}

mod bytes;
pub use bytes::*;
