//! Random identifiers shared by application services and their transports.
pub fn random_identifier() -> Result<String, getrandom::Error> {
    let mut bytes = [0; 16];
    getrandom::getrandom(&mut bytes)?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Ok(uuid::Uuid::from_bytes(bytes).to_string())
}

#[cfg(test)]
mod tests {
    #[test]
    fn identifiers_keep_the_existing_v4_wire_format() {
        let identifier = super::random_identifier().unwrap();
        let parsed = uuid::Uuid::parse_str(&identifier).unwrap();
        assert_eq!(identifier.len(), 36);
        assert_eq!(parsed.get_version_num(), 4);
        assert_eq!(parsed.get_variant(), uuid::Variant::RFC4122);
        assert_eq!(parsed.to_string(), identifier);
    }
}
