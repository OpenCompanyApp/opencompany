//! Helpers for the crate's unit tests. Compiled only under `cfg(test)`.

use std::io::{Cursor, Write};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

/// An in-memory zip container. Timestamps are fixed so a case is reproducible.
pub(crate) fn zip(parts: &[(&str, &[u8])], method: CompressionMethod) -> Vec<u8> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(method);
    for (name, body) in parts {
        writer.start_file(*name, options).unwrap();
        writer.write_all(body).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

pub(crate) fn deflated(parts: &[(&str, &[u8])]) -> Vec<u8> {
    zip(parts, CompressionMethod::Deflated)
}

pub(crate) fn stored(parts: &[(&str, &[u8])]) -> Vec<u8> {
    zip(parts, CompressionMethod::Stored)
}
