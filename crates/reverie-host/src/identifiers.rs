//! Random identifiers shared by application services and their transports.
pub fn random_identifier() -> Result<String, getrandom::Error> {
    let mut bytes = [0; 16];
    getrandom::getrandom(&mut bytes)?;
    Ok(reverie_contracts::identifiers::uuid_v4(bytes))
}
