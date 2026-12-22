//! Small helpers shared by the Win32 modules.

/// Encodes `text` as a null-terminated UTF-16 buffer.
pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Copies `text` into a fixed-size UTF-16 field, truncating and
/// null-terminating it.
pub fn copy_wide<const N: usize>(dst: &mut [u16; N], text: &str) {
    dst.fill(0);
    let slots = dst.iter_mut().take(N.saturating_sub(1));
    for (slot, unit) in slots.zip(text.encode_utf16()) {
        *slot = unit;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_wide_null_terminates_and_truncates() {
        let mut dst = [0xAAAAu16; 4];
        copy_wide(&mut dst, "abcdef");

        assert_eq!(dst, [b'a' as u16, b'b' as u16, b'c' as u16, 0]);
    }

    #[test]
    fn copy_wide_clears_a_previous_longer_value() {
        let mut dst = [0u16; 8];
        copy_wide(&mut dst, "longer");
        copy_wide(&mut dst, "hi");

        assert_eq!(&dst[..3], &[b'h' as u16, b'i' as u16, 0]);
        assert!(dst[3..].iter().all(|&unit| unit == 0));
    }
}
