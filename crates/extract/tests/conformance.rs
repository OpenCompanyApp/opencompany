//! The conformance vectors: real documents with their recorded projections.
//!
//! Every file under `tests/conformance/extract/documents` is extracted through the
//! real sandbox (`oc-extract-worker`) with `DocumentKind::Auto`, and the result must
//! equal the recorded file of the same name under `expected/`. A recorded file is
//! either an extraction or an error, so a document that must be refused is pinned too.
//!
//! Set `OC_RECORD_EXPECTED=1` to rewrite the expected files after a deliberate change
//! in how text is rendered (bump `EXTRACTOR_VERSION` first, so cached projections are
//! recomputed), then read the diff before committing it.

use opencompany_extract::{
    DocumentError, DocumentKind, ExtractError, Extraction, Extractor, cache_key,
};
use opencompany_sandbox::{Limits, Worker};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const FIXTURES: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../tests/conformance/extract"
);
const WORKER: &str = env!("CARGO_BIN_EXE_oc-extract-worker");

/// What a recorded file holds.
#[derive(Debug, Serialize, Deserialize)]
#[serde(untagged)]
enum Expected {
    Error { error: DocumentError },
    Ok(Extraction),
}

fn documents() -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(Path::new(FIXTURES).join("documents"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_file())
        .collect();
    files.sort();
    files
}

fn expected_path(document: &Path) -> PathBuf {
    Path::new(FIXTURES).join("expected").join(format!(
        "{}.json",
        document.file_name().unwrap().to_string_lossy()
    ))
}

fn extract(path: &Path) -> Result<Extraction, ExtractError> {
    let bytes = std::fs::read(path).unwrap();
    // Legacy CSV has no signature. Use the extension as the caller's format hint.
    let kind = DocumentKind::from_path(path)
        .filter(|kind| *kind == DocumentKind::Csv)
        .unwrap_or(DocumentKind::Auto);
    Extractor::new(Worker::Binary(WORKER.into())).extract(&bytes, kind, &Limits::default())
}

fn pretty(expected: &Expected) -> String {
    let mut json = serde_json::to_string_pretty(expected).unwrap();
    json.push('\n');
    json
}

#[test]
fn documents_match_their_recorded_projections() {
    let record = std::env::var_os("OC_RECORD_EXPECTED").is_some();
    let documents = documents();
    assert!(
        documents.len() >= 15,
        "fixtures are missing: found {}",
        documents.len()
    );
    for document in &documents {
        let name = document.file_name().unwrap().to_string_lossy();
        let actual = extract(document);
        // Every projection must carry the identity the cache relies on.
        if let Ok(extraction) = &actual {
            assert_eq!(
                extraction.cache_key,
                cache_key(&extraction.content_hash, extraction.kind),
                "{name}"
            );
            assert_ne!(extraction.kind, DocumentKind::Auto, "{name}");
            assert_eq!(
                extraction.content_hash.len(),
                64,
                "{name}: content hash is hex SHA-256"
            );
        }
        let actual = match &actual {
            Ok(extraction) => Expected::Ok(extraction.clone()),
            Err(ExtractError::Document(error)) => Expected::Error {
                error: error.clone(),
            },
            Err(other) => panic!("{name}: a sandbox failure, not a document result: {other}"),
        };
        if record {
            std::fs::write(expected_path(document), pretty(&actual)).unwrap();
            continue;
        }
        let expected: Expected = serde_json::from_str(
            &std::fs::read_to_string(expected_path(document)).unwrap_or_else(|error| {
                panic!("{name}: no recorded projection (run with OC_RECORD_EXPECTED=1): {error}")
            }),
        )
        .unwrap();
        assert_eq!(
            serde_json::to_value(&actual).unwrap(),
            serde_json::to_value(&expected).unwrap(),
            "{name}"
        );
    }
}

#[test]
fn every_recorded_projection_belongs_to_a_document() {
    let expected: Vec<String> = std::fs::read_dir(Path::new(FIXTURES).join("expected"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .map(|path| path.file_stem().unwrap().to_string_lossy().into_owned())
        .collect();
    let documents: Vec<String> = documents()
        .iter()
        .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    for name in expected {
        assert!(
            documents.contains(&name),
            "expected/{name}.json has no document"
        );
    }
}
