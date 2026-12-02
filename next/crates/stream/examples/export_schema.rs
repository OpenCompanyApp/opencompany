//! Regenerate the checked-in JSON Schema files used by TypeScript consumers.

use std::{error::Error, fs, path::Path};

fn main() -> Result<(), Box<dyn Error>> {
    let destination =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../tests/conformance/stream/schema");
    fs::create_dir_all(&destination)?;
    for (name, schema) in opencompany_stream::schemas() {
        let json = serde_json::to_string_pretty(&schema)?;
        fs::write(
            destination.join(format!("{name}.json")),
            format!("{json}\n"),
        )?;
    }
    Ok(())
}
