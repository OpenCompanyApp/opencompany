//! Deterministic agent avatars rendered from a digest. The renderer never
//! interpolates names or request strings into SVG markup.

use std::fmt::Write as _;

use sha2::{Digest, Sha256};

/// Public asset namespace, reserved ahead of SPA navigation.
pub(crate) const PREFIX: &str = "/agent-avatars";

/// Give a new agent a stable, cacheable asset URL without a filesystem write.
pub(crate) fn url(seed: &str) -> String {
    format!(
        "{PREFIX}/{}.svg",
        hex::encode(Sha256::digest(seed.as_bytes()))
    )
}

/// Render only fixed geometry from exactly 32 digest bytes.
pub(crate) fn svg(asset: &str) -> Option<String> {
    let digest: [u8; 32] = hex::decode(asset.strip_suffix(".svg")?)
        .ok()?
        .try_into()
        .ok()?;
    let hue = u32::from(digest[0]) * 360 / 256;
    let mut svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="128" height="128" viewBox="0 0 128 128"><rect width="128" height="128" rx="22" fill="hsl({hue},35%,14%)"/><g fill="hsl({hue},75%,66%)">"#
    );
    for row in 0..5 {
        for column in 0..5 {
            let pattern = digest[1 + row * 3 + column.min(4 - column)];
            if !pattern.is_multiple_of(3) || (row, column) == (2, 2) {
                let x = 20 + column * 18;
                let y = 20 + row * 18;
                write!(
                    svg,
                    r#"<rect x="{x}" y="{y}" width="16" height="16" rx="{}"/>"#,
                    2 + pattern % 7
                )
                .ok()?;
            }
        }
    }
    svg.push_str("</g></svg>");
    Some(svg)
}
