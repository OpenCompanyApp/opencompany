//! Content detection, inside the sandbox.
//!
//! [`crate::sniff`] names the container in the server process; this module opens the
//! containers to find out *which* docx, pptx, xlsx, xls, xlsb or ods it is, so it runs
//! in the child like every other parser. The result is the resolved kind an
//! [`crate::Extraction`] reports when the caller asked for [`DocumentKind::Auto`].

use crate::archive::{Archive, ArchiveCaps};
use crate::error::DocumentError;
use crate::kind::{DocumentKind, Magic, sniff};
use calamine::{Reader, Xls};
use std::io::Cursor;

/// Cap for the two small parts that identify a zip container.
const CONTROL_PART_CAP: u64 = 1024 * 1024;

const ODS_MIME: &[u8] = b"application/vnd.oasis.opendocument.spreadsheet";

pub(crate) fn detect(bytes: &[u8], caps: ArchiveCaps) -> Result<DocumentKind, DocumentError> {
    match sniff(bytes) {
        Magic::Pdf => Ok(DocumentKind::Pdf),
        Magic::Zip => zip_kind(bytes, caps),
        Magic::Ole2 => ole2_kind(bytes),
        Magic::Png | Magic::Jpeg | Magic::Gif | Magic::Webp | Magic::Bmp | Magic::Tiff => {
            Ok(DocumentKind::Image)
        }
        Magic::Text => Ok(DocumentKind::Csv),
        Magic::Unknown => Err(DocumentError::Unsupported {
            reason: "not a recognised document format".into(),
        }),
    }
}

/// OOXML and ODF files are all zip containers. ODF announces itself with a `mimetype`
/// part, OOXML with the content types of its main part. Some producers leave the content
/// types out or trim them, so the well-known main parts are a second witness.
fn zip_kind(bytes: &[u8], caps: ArchiveCaps) -> Result<DocumentKind, DocumentError> {
    let mut archive = Archive::open(bytes, caps)?;
    if archive
        .read_capped("mimetype", 4096)?
        .is_some_and(|mime| mime == ODS_MIME)
    {
        return Ok(DocumentKind::Ods);
    }
    if let Some(types) = archive.read_capped("[Content_Types].xml", CONTROL_PART_CAP)? {
        let types = String::from_utf8_lossy(&types);
        for (marker, kind) in [
            ("wordprocessingml.document.main+xml", DocumentKind::Docx),
            ("presentationml.slide.main+xml", DocumentKind::Pptx),
            ("spreadsheetml.sheet.main+xml", DocumentKind::Xlsx),
            (
                "spreadsheetml.sheet.macroEnabled.main+xml",
                DocumentKind::Xlsx,
            ),
            ("spreadsheetml.sheet.template.main+xml", DocumentKind::Xlsx),
            (
                "ms-excel.sheet.binary.macroEnabled.main+xml",
                DocumentKind::Xlsb,
            ),
        ] {
            if types.contains(marker) {
                return Ok(kind);
            }
        }
    }
    for (part, kind) in [
        ("word/document.xml", DocumentKind::Docx),
        ("ppt/presentation.xml", DocumentKind::Pptx),
        ("xl/workbook.xml", DocumentKind::Xlsx),
        ("xl/workbook.bin", DocumentKind::Xlsb),
        ("content.xml", DocumentKind::Ods),
    ] {
        if archive.contains(part) {
            return Ok(kind);
        }
    }
    Err(DocumentError::Unsupported {
        reason: "a zip archive that is not a Word, PowerPoint, Excel or OpenDocument file".into(),
    })
}

/// OLE2 compound files hold the legacy Office formats and the encrypted wrapper of a
/// password-protected OOXML file. Only Excel 97-2003 workbooks are projected; the
/// others are named so the reader knows what they are.
fn ole2_kind(bytes: &[u8]) -> Result<DocumentKind, DocumentError> {
    // Stream names are stored as UTF-16LE; `EncryptedPackage` only exists on that wrapper.
    if contains_utf16(bytes, "EncryptedPackage") {
        return Err(DocumentError::Encrypted);
    }
    match Xls::new(Cursor::new(bytes)) {
        Ok(_) => Ok(DocumentKind::Xls),
        Err(_) => Err(DocumentError::Unsupported {
            reason: "an OLE2 compound file that is not an Excel 97-2003 workbook \
                (legacy Word and PowerPoint files are not supported)"
                .into(),
        }),
    }
}

/// Whether the UTF-16LE encoding of `text` occurs anywhere in `bytes`.
fn contains_utf16(bytes: &[u8], text: &str) -> bool {
    let pattern: Vec<u8> = text
        .encode_utf16()
        .flat_map(|unit| unit.to_le_bytes())
        .collect();
    bytes.len() >= pattern.len() && bytes.windows(pattern.len()).any(|window| window == pattern)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn other_containers_are_named_not_guessed() {
        assert!(matches!(
            detect(b"\x00\x01\x02\x03", ArchiveCaps::default()),
            Err(DocumentError::Unsupported { .. })
        ));
        assert_eq!(
            detect(b"%PDF-1.4", ArchiveCaps::default()).unwrap(),
            DocumentKind::Pdf
        );
        assert_eq!(
            detect(b"a,b\n", ArchiveCaps::default()).unwrap(),
            DocumentKind::Csv
        );
        assert_eq!(
            detect(b"RIFF\0\0\0\0WEBP", ArchiveCaps::default()).unwrap(),
            DocumentKind::Image
        );
    }

    // OOXML and ODF files are all zip containers; the content types are the first
    // witness and the well-known main part the second.
    #[test]
    fn office_zips_are_told_apart_by_content_types_and_by_their_main_parts() {
        let cases = [
            (
                (
                    "[Content_Types].xml",
                    &b"<Types><Override PartName=\"/word/document.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml\"/></Types>"[..],
                ),
                DocumentKind::Docx,
            ),
            (("[Content_Types].xml", &b"presentationml.slide.main+xml"[..]), DocumentKind::Pptx),
            (("[Content_Types].xml", &b"spreadsheetml.sheet.macroEnabled.main+xml"[..]), DocumentKind::Xlsx),
            (("[Content_Types].xml", &b"ms-excel.sheet.binary.macroEnabled.main+xml"[..]), DocumentKind::Xlsb),
            (("xl/workbook.xml", b"<workbook/>".as_slice()), DocumentKind::Xlsx),
            (("xl/workbook.bin", b"workbook".as_slice()), DocumentKind::Xlsb),
            (("word/document.xml", b"<document/>".as_slice()), DocumentKind::Docx),
            (("ppt/presentation.xml", b"<presentation/>".as_slice()), DocumentKind::Pptx),
        ];
        for ((name, body), expected) in cases {
            let bytes = crate::tests_support::deflated(&[(name, body)]);
            assert_eq!(
                detect(&bytes, ArchiveCaps::default()).unwrap(),
                expected,
                "{name}"
            );
        }
        let ods = crate::tests_support::stored(&[
            ("mimetype", ODS_MIME),
            ("content.xml", b"<office:document-content/>"),
        ]);
        assert_eq!(
            detect(&ods, ArchiveCaps::default()).unwrap(),
            DocumentKind::Ods
        );
        let plain = crate::tests_support::deflated(&[("readme.txt", b"hello")]);
        assert!(matches!(
            detect(&plain, ArchiveCaps::default()),
            Err(DocumentError::Unsupported { .. })
        ));
    }

    // A password-protected docx is an OLE2 wrapper around an encrypted package; without
    // this check it would be misreported as an unsupported legacy workbook.
    #[test]
    fn an_encrypted_office_wrapper_is_reported_as_encrypted() {
        let mut bytes = vec![0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1];
        bytes.extend_from_slice(&[0u8; 80]);
        for unit in "EncryptedPackage".encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        bytes.extend_from_slice(&[0u8; 64]);
        assert_eq!(
            detect(&bytes, ArchiveCaps::default()).unwrap_err(),
            DocumentError::Encrypted
        );
    }
}
