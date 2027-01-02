//! Identifier formatting is independent of the caller's entropy source and host features.
pub fn uuid_v4(mut bytes: [u8; 16]) -> String {
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    uuid::Uuid::from_bytes(bytes).to_string()
}

#[cfg(test)]
mod tests {
    #[test]
    fn existing_version_and_variant_bits_preserve_the_other_entropy_bytes() {
        assert_eq!(
            super::uuid_v4([0; 16]),
            "00000000-0000-4000-8000-000000000000"
        );
        assert_eq!(
            super::uuid_v4([255; 16]),
            "ffffffff-ffff-4fff-bfff-ffffffffffff"
        );
    }
}
