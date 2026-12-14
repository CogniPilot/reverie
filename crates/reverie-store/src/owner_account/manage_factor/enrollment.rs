//! Browser and CLI use the same authenticator enrollment URI and QR code.
use crate::{error::Result, owner_account::invalid};
use qrcode::{QrCode, render::svg};
use serde::Serialize;
use std::fmt::Write;

#[derive(Serialize)]
pub struct Enrollment {
    secret: String,
    url: String,
    qr: String,
}

impl Enrollment {
    pub(super) fn new(secret: String, username: &str) -> Result<Self> {
        let mut label = String::from("Reverie%3A");
        for byte in username.bytes() {
            if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
                label.push(char::from(byte));
            } else {
                write!(label, "%{byte:02X}").map_err(|_| invalid())?;
            }
        }
        let url = format!(
            "otpauth://totp/{label}?secret={secret}&issuer=Reverie&algorithm=SHA1&digits=6&period=30"
        );
        let qr = QrCode::new(url.as_bytes())
            .map_err(|_| invalid())?
            .render::<svg::Color<'_>>()
            .min_dimensions(220, 220)
            .build();
        Ok(Self { secret, url, qr })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enrollment_uri_preserves_the_account_and_qr_contains_no_raw_label() {
        let enrollment =
            Enrollment::new("ABCDEFGHIJKLMNOPQRSTUVWXYZ234567".to_owned(), "a:b <é>").unwrap();
        assert_eq!(
            enrollment.url,
            "otpauth://totp/Reverie%3Aa%3Ab%20%3C%C3%A9%3E?secret=ABCDEFGHIJKLMNOPQRSTUVWXYZ234567&issuer=Reverie&algorithm=SHA1&digits=6&period=30"
        );
        assert!(enrollment.qr.contains("<svg"));
        assert!(enrollment.qr.contains("<path"));
        assert!(!enrollment.qr.contains("<é>"));
    }
}
