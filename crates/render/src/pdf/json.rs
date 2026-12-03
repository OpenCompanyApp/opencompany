//! JSON loading for the Typst world under either serde_json number mode.

use std::sync::LazyLock;

use typst::Library;
use typst::diag::{LineCol, LoadError, LoadedWithin, bail};
use typst::foundations::{
    Array, Binding, Dict, Func, NativeFunc, NativeFuncData, NativeFuncPtr, Value,
};
use typst::loading::{DataSource, Load};
use typst::syntax::Spanned;

/// Typst 0.15 reads JSON straight into Typst values. With arbitrary precision
/// enabled, Serde presents decimals as marker maps and Typst mistakes them for
/// dictionaries. Replace just the decoder and keep Typst's argument contract,
/// file loading, diagnostics, and `json.encode`.
static JSON: LazyLock<NativeFuncData> = LazyLock::new(|| {
    let original = typst::loading::json::data();
    NativeFuncData {
        function: NativeFuncPtr(&|engine, _, args| {
            let source: Spanned<DataSource> = args.expect("source")?;
            args.take().finish()?;
            let loaded = source.load(engine.world)?;
            let raw = loaded.data.as_slice();

            if raw.starts_with(b"\xef\xbb\xbf") {
                bail!(
                    LoadError::text(
                        LineCol::one_based(1, 1),
                        "failed to parse JSON",
                        "unexpected Byte Order Mark",
                    )
                    .within(&loaded)
                    .with_hint("JSON requires UTF-8 without a BOM")
                );
            }

            let json = serde_json::from_slice(raw)
                .map_err(|error| {
                    LoadError::text(
                        LineCol::one_based(error.line(), error.column()),
                        "failed to parse JSON",
                        error,
                    )
                })
                .within(&loaded)?;
            to_typst(json)
                .map_err(|error| LoadError::binary("failed to parse JSON", error))
                .within(&loaded)
        }),
        name: original.name,
        title: original.title,
        docs: original.docs,
        def_site: original.def_site,
        keywords: original.keywords,
        contextual: original.contextual,
        scope: LazyLock::new(&|| typst::loading::json::data().scope.clone()),
        params: LazyLock::new(&|| typst::loading::json::data().params.clone()),
        returns: LazyLock::new(&|| typst::loading::json::data().returns.clone()),
    }
});

/// Install the same decoder under `json` and `std.json` in this world's library.
pub(super) fn install(library: &mut Library) {
    library
        .global
        .scope_mut()
        .bind("json".into(), Binding::detached(Func::from(&*JSON)));
    library.std = Binding::detached(library.global.clone());
}

/// Convert decoded scalars explicitly so numbers reach Typst as integers or
/// finite floats. Typst rounds numbers outside the signed integer range.
fn to_typst(json: serde_json::Value) -> Result<Value, &'static str> {
    use serde_json::Value as Json;

    Ok(match json {
        Json::Null => Value::None,
        Json::Bool(value) => Value::Bool(value),
        Json::String(text) => Value::Str(text.into()),
        Json::Number(number) => match number.as_i64() {
            Some(integer) => Value::Int(integer),
            None => Value::Float(number.as_f64().ok_or("number is outside Typst's range")?),
        },
        Json::Array(values) => Value::Array(
            values
                .into_iter()
                .map(to_typst)
                .collect::<Result<Array, _>>()?,
        ),
        Json::Object(fields) => Value::Dict(
            fields
                .into_iter()
                .map(|(key, value)| Ok((key.into(), to_typst(value)?)))
                .collect::<Result<Dict, &'static str>>()?,
        ),
    })
}
