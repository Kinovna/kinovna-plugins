//! Images in messages (pasted from the clipboard, dragged in, or picked). The client shrinks them before
//! sending and posts them as a `data:` URL; the plugin stores each under its own key and the message
//! holds only its id. The sandboxed page may display `data:` images (CSP `img-src`).

use uuid::Uuid;

/// Longest `data:` URL of one image (base64 ≈ 2 MB of data).
pub const DATA_MAX: usize = 2_800_000;

const TYPES: [&str; 4] = ["png", "jpeg", "webp", "gif"];

/// Image key in the plugin storage.
pub fn key(id: Uuid) -> String {
    format!("img/{id}")
}

/// Why an image cannot be accepted (the UI translates the code).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Invalid {
    /// Not an image in a supported format.
    Format,
    TooLarge,
}

impl Invalid {
    pub fn code(self) -> &'static str {
        match self {
            Self::Format => "image_format",
            Self::TooLarge => "image_too_large",
        }
    }
}

/// Validates `data:image/<type>;base64,<data>` (type, size, base64 characters).
pub fn validate(data: &str) -> Result<(), Invalid> {
    if data.len() > DATA_MAX {
        return Err(Invalid::TooLarge);
    }
    let rest = data.strip_prefix("data:image/").ok_or(Invalid::Format)?;
    let (kind, payload) = rest.split_once(";base64,").ok_or(Invalid::Format)?;
    let valid = TYPES.contains(&kind)
        && !payload.is_empty()
        && payload
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='));
    if valid { Ok(()) } else { Err(Invalid::Format) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_base64_images() {
        assert_eq!(validate("data:image/webp;base64,UklGRg=="), Ok(()));
        assert_eq!(validate("data:image/png;base64,iVBOR+/w"), Ok(()));
        assert_eq!(
            validate("data:image/svg+xml;base64,PHN2Zz4="),
            Err(Invalid::Format),
            "svg could carry scripts"
        );
        assert_eq!(validate("data:image/png;base64,"), Err(Invalid::Format));
        assert_eq!(validate("data:image/png;base64,a\"b"), Err(Invalid::Format));
        assert_eq!(validate("https://x/a.png"), Err(Invalid::Format));
        let big = format!("data:image/png;base64,{}", "A".repeat(DATA_MAX));
        assert_eq!(validate(&big), Err(Invalid::TooLarge));
    }
}
