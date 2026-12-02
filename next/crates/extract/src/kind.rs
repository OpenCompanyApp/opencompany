//! Document kinds and the cheap magic-byte sniff.
//!
//! [`DocumentKind`] names what an extraction assumes about bytes. `Auto` lets the child
//! decide. The file extension is the usual source of a kind
//! ([`DocumentKind::from_path`]); when the extension is missing or lying, `Auto`
//! detects the format from content inside the sandbox.
//!
//! [`sniff`] is the one piece of content inspection that is safe in the server process:
//! fixed-offset byte comparisons and a UTF-8 validity scan, no parser of any kind. It
//! tells a `file` command what something is without running an extraction. Anything
//! deeper (which flavour of zip, which flavour of OLE2) is a parser and runs in the
//! child.

use serde::{Deserialize, Serialize};
use std::path::Path;

/// What the bytes are assumed to be.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DocumentKind {
    /// Detect from content. Never appears on an [`crate::Extraction`], which always
    /// reports the resolved kind.
    Auto,
    /// Portable Document Format.
    Pdf,
    /// Word Processing ML (Word 2007 and later).
    Docx,
    /// Presentation ML (PowerPoint 2007 and later).
    Pptx,
    /// Spreadsheet ML (Excel 2007 and later).
    Xlsx,
    /// BIFF8 workbook (Excel 97 to 2003).
    Xls,
    /// BIFF12 binary workbook (Excel 2007 and later).
    Xlsb,
    /// OpenDocument Spreadsheet.
    Ods,
    /// Delimited text, passed through unchanged.
    Csv,
    /// A raster image: only dimensions, format and colour type are read.
    Image,
}

impl DocumentKind {
    /// The kind for a file extension, without its dot and case-insensitive. `None` for
    /// extensions that are not projected (plain text, legacy `.doc` and `.ppt`, unknown):
    /// pass [`DocumentKind::Auto`] then and let content decide.
    pub fn from_extension(extension: &str) -> Option<Self> {
        let kind = match extension.to_ascii_lowercase().as_str() {
            "pdf" => Self::Pdf,
            "docx" => Self::Docx,
            "pptx" => Self::Pptx,
            "xlsx" | "xlsm" | "xltx" | "xltm" => Self::Xlsx,
            "xls" => Self::Xls,
            "xlsb" => Self::Xlsb,
            "ods" => Self::Ods,
            "csv" | "tsv" => Self::Csv,
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "tif" | "tiff" => Self::Image,
            _ => return None,
        };
        Some(kind)
    }

    /// The kind for a path's extension.
    pub fn from_path(path: &Path) -> Option<Self> {
        let extension = path.extension()?.to_str()?;
        Self::from_extension(extension)
    }

    /// The wire name, matching the serde representation.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Pdf => "pdf",
            Self::Docx => "docx",
            Self::Pptx => "pptx",
            Self::Xlsx => "xlsx",
            Self::Xls => "xls",
            Self::Xlsb => "xlsb",
            Self::Ods => "ods",
            Self::Csv => "csv",
            Self::Image => "image",
        }
    }
}

/// What the first bytes of a file say it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Magic {
    /// `%PDF-`.
    Pdf,
    /// A zip container; which flavour (docx, pptx, xlsx, ods) needs the child.
    Zip,
    /// An OLE2 compound file; which flavour (xls, doc, ppt, encrypted package) needs the child.
    Ole2,
    /// PNG.
    Png,
    /// JPEG.
    Jpeg,
    /// GIF.
    Gif,
    /// WebP.
    Webp,
    /// BMP.
    Bmp,
    /// TIFF.
    Tiff,
    /// Decodable text without NUL bytes.
    Text,
    /// Nothing recognised.
    Unknown,
}

const PDF_SIGNATURE: &[u8] = b"%PDF-";

/// How far into a file the PDF signature may sit. The format allows leading bytes.
const PDF_SIGNATURE_WINDOW: usize = 1024;

/// Sniffs the kind from leading bytes. Linear in the input length at worst (the text
/// check) and parser-free.
pub fn sniff(bytes: &[u8]) -> Magic {
    // Acrobat tolerates junk before the signature, so some producers prepend it.
    let window = &bytes[..bytes.len().min(PDF_SIGNATURE_WINDOW)];
    if window
        .windows(PDF_SIGNATURE.len())
        .any(|w| w == PDF_SIGNATURE)
    {
        return Magic::Pdf;
    }
    if matches!(
        bytes,
        [0x50, 0x4b, 0x03, 0x04, ..] | [0x50, 0x4b, 0x05, 0x06, ..] | [0x50, 0x4b, 0x07, 0x08, ..]
    ) {
        return Magic::Zip;
    }
    if matches!(bytes, [0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1, ..]) {
        return Magic::Ole2;
    }
    if matches!(bytes, [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, ..]) {
        return Magic::Png;
    }
    if matches!(bytes, [0xff, 0xd8, 0xff, ..]) {
        return Magic::Jpeg;
    }
    if matches!(bytes, [b'G', b'I', b'F', b'8', b'7' | b'9', b'a', ..]) {
        return Magic::Gif;
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Magic::Webp;
    }
    if matches!(bytes, [b'B', b'M', ..]) {
        return Magic::Bmp;
    }
    if matches!(
        bytes,
        [b'I', b'I', 0x2a, 0x00, ..] | [b'M', b'M', 0x00, b'*', ..]
    ) {
        return Magic::Tiff;
    }
    if !bytes.is_empty() && !bytes.contains(&0) && std::str::from_utf8(bytes).is_ok() {
        return Magic::Text;
    }
    Magic::Unknown
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extensions_map_to_kinds_and_are_case_insensitive() {
        assert_eq!(DocumentKind::from_extension("PDF"), Some(DocumentKind::Pdf));
        assert_eq!(
            DocumentKind::from_extension("XLSX"),
            Some(DocumentKind::Xlsx)
        );
        assert_eq!(
            DocumentKind::from_extension("xlsm"),
            Some(DocumentKind::Xlsx)
        );
        assert_eq!(
            DocumentKind::from_extension("jpeg"),
            Some(DocumentKind::Image)
        );
        // Legacy Word and PowerPoint are OLE2 files this crate does not project; text
        // files are read directly by the VFS. Both defer to content.
        for extension in ["doc", "ppt", "txt", "md", "", "tar.gz"] {
            assert_eq!(DocumentKind::from_extension(extension), None, "{extension}");
        }
        assert_eq!(
            DocumentKind::from_path(Path::new("/files/Report.PDF")),
            Some(DocumentKind::Pdf)
        );
        assert_eq!(DocumentKind::from_path(Path::new("/files/noext")), None);
    }

    #[test]
    fn wire_names_match_the_serde_representation() {
        for kind in [
            DocumentKind::Auto,
            DocumentKind::Pdf,
            DocumentKind::Docx,
            DocumentKind::Pptx,
            DocumentKind::Xlsx,
            DocumentKind::Xls,
            DocumentKind::Xlsb,
            DocumentKind::Ods,
            DocumentKind::Csv,
            DocumentKind::Image,
        ] {
            assert_eq!(kind.as_str(), serde_json::to_value(kind).unwrap());
        }
    }

    // The sniff drives `file` output for untrusted uploads in the server process, so
    // it must recognise every leading-byte shape it promises and nothing else.
    #[test]
    fn sniff_recognises_signatures_including_a_delayed_pdf_header() {
        assert_eq!(sniff(b"%PDF-1.7\n"), Magic::Pdf);
        let mut delayed = vec![0xff; 1000];
        delayed.extend_from_slice(b"%PDF-1.4");
        assert_eq!(sniff(&delayed), Magic::Pdf);
        let mut too_late = vec![0xff; 1030];
        too_late.extend_from_slice(b"%PDF-1.4");
        assert_eq!(sniff(&too_late), Magic::Unknown);

        assert_eq!(sniff(b"PK\x03\x04rest"), Magic::Zip);
        assert_eq!(sniff(b"PK\x05\x06"), Magic::Zip);
        assert_eq!(
            sniff([0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1].as_slice()),
            Magic::Ole2
        );
        assert_eq!(
            sniff(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0]),
            Magic::Png
        );
        assert_eq!(sniff(&[0xff, 0xd8, 0xff, 0xe0]), Magic::Jpeg);
        assert_eq!(sniff(b"GIF89a"), Magic::Gif);
        assert_eq!(sniff(b"RIFF\0\0\0\0WEBPVP8 "), Magic::Webp);
        // A RIFF container that is not WebP is nothing this crate projects.
        assert_eq!(sniff(b"RIFF\0\0\0\0WAVE"), Magic::Unknown);
        assert_eq!(sniff(b"BM\x00\x00"), Magic::Bmp);
        assert_eq!(sniff(b"II*\0"), Magic::Tiff);
        assert_eq!(sniff(b"MM\0*"), Magic::Tiff);
    }

    #[test]
    fn text_needs_valid_utf8_and_no_nul_bytes() {
        assert_eq!(sniff(b"a,b,c\n"), Magic::Text);
        assert_eq!(sniff("café, naïf\n".as_bytes()), Magic::Text);
        assert_eq!(sniff(b""), Magic::Unknown);
        assert_eq!(sniff(b"a\0b"), Magic::Unknown);
        assert_eq!(sniff(&[0xff, 0xfe, 0x00, 0x41]), Magic::Unknown);
    }
}
