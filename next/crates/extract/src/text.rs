//! Helpers shared by the extractors: text decoding, the output budget, Markdown
//! rendering and namespace-aware XML reading.

use crate::error::DocumentError;
use quick_xml::events::{BytesRef, BytesStart, Event};
use quick_xml::name::{NamespaceResolver, QName, ResolveResult};
use quick_xml::{NsReader, XmlVersion};
use std::borrow::Cow;

/// Decodes bytes as text for a passthrough projection. A byte-order mark decides the
/// encoding; without one, valid UTF-8 is taken as is and anything else is read as
/// Windows-1252, the de-facto encoding of legacy CSV exports. Returns the text and the
/// encoding it was transcoded from, when that was not UTF-8.
pub(crate) fn decode_text(bytes: &[u8]) -> (String, Option<String>) {
    if let Some((encoding, bom)) = encoding_rs::Encoding::for_bom(bytes) {
        let (text, _, _) = encoding.decode(&bytes[bom..]);
        let transcoded =
            (encoding != encoding_rs::UTF_8).then(|| encoding.name().to_ascii_lowercase());
        return (text.into_owned(), transcoded);
    }
    match std::str::from_utf8(bytes) {
        Ok(text) => (text.to_string(), None),
        Err(_) => {
            let (text, _, _) = encoding_rs::WINDOWS_1252.decode(bytes);
            (text.into_owned(), Some("windows-1252".to_string()))
        }
    }
}

/// The output cap, checked by extractors as they build a projection so a document that
/// cannot fit is refused before all the work is done.
#[derive(Clone, Copy, Debug)]
pub(crate) struct OutputBudget {
    limit: u64,
}

impl OutputBudget {
    pub(crate) fn new(limit: u64) -> Self {
        Self { limit }
    }

    /// The cap in bytes.
    pub(crate) fn limit(self) -> u64 {
        self.limit
    }

    /// Fails once `len` bytes of projection exceed the cap.
    pub(crate) fn check(self, len: usize) -> Result<(), DocumentError> {
        if len as u64 > self.limit {
            return Err(DocumentError::OutputTooLarge { limit: self.limit });
        }
        Ok(())
    }
}

/// Renders rows as a GitHub-style Markdown pipe table. The first row is the header.
/// Cell text loses line breaks to `<br>` and has pipes escaped, so a cell can never
/// spill into another column.
pub(crate) fn markdown_table(rows: &[Vec<String>]) -> String {
    let Some(first) = rows.first() else {
        return String::new();
    };
    let columns = rows.iter().map(Vec::len).max().unwrap_or(first.len());
    if columns == 0 {
        return String::new();
    }
    let mut out = String::new();
    for (number, row) in rows.iter().enumerate() {
        out.push('|');
        for column in 0..columns {
            out.push(' ');
            out.push_str(&markdown_cell(row.get(column).map_or("", String::as_str)));
            out.push_str(" |");
        }
        out.push('\n');
        if number == 0 {
            out.push('|');
            for _ in 0..columns {
                out.push_str(" --- |");
            }
            out.push('\n');
        }
    }
    out
}

fn markdown_cell(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '|' => out.push_str("\\|"),
            '\n' | '\r' => out.push_str("<br>"),
            _ => out.push(character),
        }
    }
    out.trim().to_string()
}

/// Namespace bindings in scope at the current XML event.
#[derive(Clone, Copy)]
pub(crate) struct Namespaces<'a>(&'a NamespaceResolver);

impl Namespaces<'_> {
    /// Whether an element has the expected expanded name.
    pub(crate) fn is(self, name: QName<'_>, namespace: &str, local: &str) -> bool {
        let (resolved, name) = self.0.resolve_element(name);
        name.as_ref() == local && matches_namespace(resolved, namespace)
    }

    /// Unprefixed attributes do not inherit an element's default namespace.
    pub(crate) fn is_attribute(self, name: QName<'_>, namespace: &str, local: &str) -> bool {
        let (resolved, name) = self.0.resolve_attribute(name);
        name.as_ref() == local && matches_namespace(resolved, namespace)
    }
}

/// Matches a known namespace URI or a genuinely unqualified name.
fn matches_namespace(resolved: ResolveResult<'_>, namespace: &str) -> bool {
    match resolved {
        ResolveResult::Bound(uri) => uri.as_ref() == namespace,
        ResolveResult::Unbound => namespace.is_empty(),
        ResolveResult::Unknown(_) => false,
    }
}

/// Resolves built-in and numeric references. Document-defined entities are never expanded.
pub(crate) fn reference(raw: &BytesRef<'_>) -> Result<char, DocumentError> {
    if let Some(value) = raw
        .resolve_char_ref()
        .map_err(|error| xml_error("invalid XML character reference", error))?
    {
        return Ok(value);
    }
    quick_xml::escape::resolve_xml_entity(raw.as_ref())
        .and_then(|value| value.chars().next())
        .ok_or_else(|| DocumentError::Malformed {
            detail: "unsupported XML entity reference".into(),
        })
}

/// A pull reader over one XML part. Office parts are UTF-8 by definition, so the part
/// is validated once and then read in place. Maps syntax errors to
/// [`DocumentError::Malformed`] and keeps the namespace context of the current element.
pub(crate) struct Xml<'a> {
    reader: NsReader<&'a [u8]>,
}

impl<'a> Xml<'a> {
    pub(crate) fn new(bytes: &'a [u8]) -> Result<Self, DocumentError> {
        let text = std::str::from_utf8(bytes)
            .map_err(|error| xml_error("the XML part is not UTF-8", error))?;
        let mut reader = NsReader::from_str(text);
        let config = reader.config_mut();
        // Whitespace inside `<w:t>` is significant (`xml:space="preserve"`), so nothing
        // is trimmed at the reader level. Real files carry comments that do not meet
        // the strict comment grammar; they are skipped either way.
        config.trim_text(false);
        config.check_comments = false;
        Ok(Self { reader })
    }

    /// The next event and its associated namespace scope.
    pub(crate) fn read(&mut self) -> Result<Event<'a>, DocumentError> {
        self.reader
            .read_event()
            .map_err(|error| xml_error("the XML could not be parsed", error))
    }

    pub(crate) fn namespaces(&self) -> Namespaces<'_> {
        Namespaces(self.reader.resolver())
    }

    /// The value of attribute `namespace:local` of `start`, unescaped.
    pub(crate) fn attribute<'e>(
        &self,
        start: &'e BytesStart<'a>,
        namespace: &str,
        local: &str,
    ) -> Result<Option<Cow<'e, str>>, DocumentError> {
        for attribute in start.attributes() {
            let attribute =
                attribute.map_err(|error| xml_error("an XML attribute is malformed", error))?;
            if self
                .namespaces()
                .is_attribute(attribute.key, namespace, local)
            {
                return attribute
                    .normalized_value(XmlVersion::Implicit1_0)
                    .map(Some)
                    .map_err(|error| xml_error("an XML attribute is malformed", error));
            }
        }
        Ok(None)
    }

    /// The value of attribute `local` in whichever of `namespaces` declares it,
    /// unescaped. For formats that spread attributes over several namespaces.
    pub(crate) fn attribute_in<'e>(
        &self,
        start: &'e BytesStart<'a>,
        namespaces: &[&str],
        local: &str,
    ) -> Result<Option<Cow<'e, str>>, DocumentError> {
        for namespace in namespaces {
            if let Some(value) = self.attribute(start, namespace, local)? {
                return Ok(Some(value));
            }
        }
        Ok(None)
    }
}

/// Turns an XML parser error into a malformed-document error with a bounded message.
pub(crate) fn xml_error(what: &str, error: impl std::fmt::Display) -> DocumentError {
    crate::error::malformed(what, &error)
}

/// Folds every run of whitespace into one space and trims.
pub(crate) fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_decoding_follows_the_bom_then_utf8_then_windows_1252() {
        assert_eq!(decode_text(b"a,b\n"), ("a,b\n".into(), None));
        assert_eq!(decode_text("café".as_bytes()), ("café".into(), None));
        // The mark is removed, not kept as a character.
        assert_eq!(decode_text("\u{feff}x".as_bytes()), ("x".into(), None));
        assert_eq!(
            decode_text(&[0xff, 0xfe, 0x41, 0x00]),
            ("A".into(), Some("utf-16le".into()))
        );
        assert_eq!(
            decode_text(&[0xfe, 0xff, 0x00, 0x41]),
            ("A".into(), Some("utf-16be".into()))
        );
        assert_eq!(
            decode_text(&[0x63, 0x61, 0x66, 0xe9]),
            ("café".into(), Some("windows-1252".into()))
        );
    }

    #[test]
    fn budget_refuses_only_past_the_cap() {
        let budget = OutputBudget::new(10);
        budget.check(10).unwrap();
        assert_eq!(budget.limit(), 10);
        assert!(matches!(
            budget.check(11),
            Err(DocumentError::OutputTooLarge { limit: 10 })
        ));
    }

    // A cell must never break out of its column or row, whatever the document holds.
    #[test]
    fn markdown_table_escapes_pipes_and_newlines_and_pads_short_rows() {
        let table = markdown_table(&[
            vec!["name".into(), "a|b".into()],
            vec!["line\nbreak".into()],
            vec![],
        ]);
        assert_eq!(
            table,
            "| name | a\\|b |\n| --- | --- |\n| line<br>break |  |\n|  |  |\n"
        );
        assert_eq!(markdown_table(&[]), "");
        assert_eq!(markdown_table(&[vec![]]), "");
    }

    // Files choose their own prefixes; matching must go through the declared namespace,
    // and text and attributes come back unescaped.
    #[test]
    fn xml_matching_goes_through_declared_namespaces() {
        let mut xml = Xml::new(
            r#"<root xmlns:zz="urn:one" xmlns="urn:zero"><zz:t a="x&amp;y" zz:c="p&amp;q">x&amp;y<!-- note --></zz:t><t/></root>"#
                .as_bytes(),
        )
        .unwrap();
        let Event::Start(root) = xml.read().unwrap() else {
            panic!("root")
        };
        assert!(xml.namespaces().is(root.name(), "urn:zero", "root"));
        let Event::Start(text) = xml.read().unwrap() else {
            panic!("text")
        };
        assert!(xml.namespaces().is(text.name(), "urn:one", "t"));
        assert!(!xml.namespaces().is(text.name(), "urn:zero", "t"));
        assert_eq!(
            xml.attribute(&text, "", "a").unwrap().as_deref(),
            Some("x&y")
        );
        assert_eq!(xml.attribute(&text, "", "missing").unwrap(), None);
        assert_eq!(
            xml.attribute_in(&text, &["urn:nope", ""], "a")
                .unwrap()
                .as_deref(),
            Some("x&y")
        );
        assert_eq!(xml.attribute_in(&text, &["urn:nope"], "a").unwrap(), None);
        // A prefixed attribute resolves through its prefix; an unprefixed one is in no
        // namespace, even though its element has a default namespace.
        assert_eq!(
            xml.attribute(&text, "urn:one", "c").unwrap().as_deref(),
            Some("p&q")
        );
        assert_eq!(xml.attribute(&text, "urn:zero", "a").unwrap(), None);
        let Event::Text(raw) = xml.read().unwrap() else {
            panic!("content")
        };
        assert_eq!(raw.xml10_content(), "x");
        let Event::GeneralRef(entity) = xml.read().unwrap() else {
            panic!("reference")
        };
        assert_eq!(reference(&entity).unwrap(), '&');
        let Event::Text(raw) = xml.read().unwrap() else {
            panic!("remaining text")
        };
        assert_eq!(raw.xml10_content(), "y");
        assert!(matches!(xml.read().unwrap(), Event::Comment(_)));
        assert!(matches!(xml.read().unwrap(), Event::End(_)));
        let Event::Empty(bare) = xml.read().unwrap() else {
            panic!("bare")
        };
        assert!(xml.namespaces().is(bare.name(), "urn:zero", "t"));
    }

    #[test]
    fn broken_or_non_utf8_xml_is_a_malformed_error() {
        // The mismatch only shows at the closing tag, three events in.
        let mut xml = Xml::new(b"<a><b></a>").unwrap();
        let mut outcome = Ok(());
        for _ in 0..4 {
            outcome = xml.read().map(|_| ());
            if outcome.is_err() {
                break;
            }
        }
        assert!(
            matches!(outcome, Err(DocumentError::Malformed { .. })),
            "{outcome:?}"
        );
        assert!(matches!(
            Xml::new(b"<a>\xff</a>").err(),
            Some(DocumentError::Malformed { .. })
        ));
        // An undeclared entity in an attribute is a well-formedness error.
        let mut xml = Xml::new(b"<a b=\"&nope;\"/>").unwrap();
        let Event::Empty(start) = xml.read().unwrap() else {
            panic!("element")
        };
        assert!(matches!(
            xml.attribute(&start, "", "b"),
            Err(DocumentError::Malformed { .. })
        ));
    }
}
