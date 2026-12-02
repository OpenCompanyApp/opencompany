//! PHP `HtmlPageExtractor`: HTML to LLM-friendly Markdown.
//!
//! The extractor is a DOM walk with a small tag table, not a converter: it
//! removes navigation, chrome and hidden subtrees, picks the first plausible
//! content root, and renders headings, lists, emphasis, code and links while
//! passing everything else through as text. Tables lose their structure and
//! images disappear; that is how the PHP runtime behaved and what the agent
//! tools' section ids were generated from.
//!
//! Text is decoded twice on purpose. The parser decodes entities once, and
//! the PHP code ran `html_entity_decode` over the result; pages that show
//! escaped markup therefore come out double-decoded. The port keeps that.
//!
//! Parsing itself uses an HTML5 parser (html5ever). The PHP runtime used
//! libxml2's HTML 4 parser, which recovers from invalid nesting differently
//! (`<section>` inside an unclosed `<p>`, an unclosed `<b>` across `<p>`, a
//! newline right after `<pre>`, `&#0;`). Well-formed pages produce identical
//! trees; the differences on broken markup are listed in
//! `tests/conformance/web/README.md`.

use ego_tree::NodeRef;
use scraper::{ElementRef, Html, Node};

use crate::php_compat::{
    collapse_blank_lines, collapse_whitespace, entities::html_entity_decode, trim,
};
use crate::value_objects::{ExtractedPage, JsonMap};

use super::markdown::MarkdownPageExtractor;

/// Converts an HTML document to Markdown, metadata, an outline and sections.
#[derive(Debug, Clone, Copy)]
pub struct HtmlPageExtractor {
    markdown: MarkdownPageExtractor,
}

impl Default for HtmlPageExtractor {
    fn default() -> Self {
        HtmlPageExtractor {
            markdown: MarkdownPageExtractor,
        }
    }
}

/// Elements the PHP query removed before anything else was read.
const NOISE_ELEMENTS: [&str; 12] = [
    "script", "style", "noscript", "svg", "canvas", "iframe", "nav", "footer", "aside", "form",
    "button", "template",
];

/// The content-root queries of the PHP extractor, in priority order.
const CONTENT_ROOTS: [Root; 7] = [
    Root::Tag("main"),
    Root::Role("main"),
    Root::Tag("article"),
    Root::Class("content"),
    Root::Class("post"),
    Root::Class("entry"),
    Root::Tag("body"),
];

enum Root {
    Tag(&'static str),
    Role(&'static str),
    Class(&'static str),
}

impl HtmlPageExtractor {
    /// Extracts `html` as a page at `url`.
    ///
    /// Invalid HTML is recovered by the parser. Invalid UTF-8 must be repaired
    /// by the caller ([`crate::php_compat::utf8::utf8_to_utf8`]); this takes a
    /// string, so the bytes are already text.
    #[must_use]
    pub fn extract(&self, html: &str, url: &str) -> ExtractedPage {
        let mut document = Html::parse_document(html);
        remove_noise(&mut document.tree);
        let tree = &document.tree;
        let root = tree.root();

        let title = first_element(root, |element| element.value().name() == "title")
            .map(|element| trim(&collapse_whitespace(&text_content(*element))).to_owned());
        let metadata = metadata(root, url, title.as_deref());
        let content_root =
            content_root(root).unwrap_or_else(|| document_element(root).unwrap_or(root));

        let rendered = node_to_markdown(content_root, 0);
        let markdown = collapse_blank_lines(trim(&rendered));

        self.markdown.extract(
            &markdown,
            title.as_deref().filter(|title| !title.is_empty()),
            &metadata,
        )
    }
}

/// Every element in document order.
fn elements(root: NodeRef<'_, Node>) -> Vec<ElementRef<'_>> {
    root.descendants().filter_map(ElementRef::wrap).collect()
}

fn first_element<'a>(
    root: NodeRef<'a, Node>,
    matches: impl Fn(ElementRef<'a>) -> bool,
) -> Option<ElementRef<'a>> {
    root.descendants()
        .filter_map(ElementRef::wrap)
        .find(|element| matches(*element))
}

/// Removes script, style, navigation, forms, hidden subtrees and the rest of
/// the PHP noise query from the tree, so that nothing downstream sees them:
/// not the title, not the metadata, not the content root.
fn remove_noise(tree: &mut ego_tree::Tree<Node>) {
    let noise: Vec<_> = tree
        .root()
        .descendants()
        .filter_map(ElementRef::wrap)
        .filter(|element| {
            NOISE_ELEMENTS.contains(&element.value().name())
                || element.attr("hidden").is_some()
                || element.attr("aria-hidden") == Some("true")
        })
        .map(|element| element.id())
        .collect();

    for id in noise {
        if let Some(mut node) = tree.get_mut(id) {
            node.detach();
        }
    }
}

/// PHP `metadata()`: the page URL, the title, every `<meta>` with a name or
/// property and a non-empty content (later ones win), then the canonical link.
fn metadata(root: NodeRef<'_, Node>, url: &str, title: Option<&str>) -> JsonMap {
    let mut metadata = JsonMap::new();
    metadata.insert("canonical_url".to_owned(), url.into());

    if let Some(title) = title.filter(|title| !title.is_empty()) {
        metadata.insert("title".to_owned(), title.into());
    }

    for element in elements(root)
        .into_iter()
        .filter(|element| element.value().name() == "meta")
    {
        let name = element
            .attr("name")
            .filter(|name| !name.is_empty())
            .or_else(|| element.attr("property"))
            .unwrap_or_default()
            .to_ascii_lowercase();
        let content = trim(element.attr("content").unwrap_or_default());
        if !name.is_empty() && !content.is_empty() {
            metadata.insert(name, content.to_owned().into());
        }
    }

    if let Some(canonical) = first_element(root, |element| {
        element.value().name() == "link"
            && element
                .attr("rel")
                .is_some_and(|rel| rel.eq_ignore_ascii_case("canonical"))
    })
    .and_then(|link| link.attr("href"))
    .map(trim)
    .filter(|href| !href.is_empty())
    {
        metadata.insert("canonical_url".to_owned(), canonical.to_owned().into());
    }

    metadata
}

/// PHP `contentRoot()`: the first match of the first query that has one.
fn content_root(root: NodeRef<'_, Node>) -> Option<NodeRef<'_, Node>> {
    let elements = elements(root);
    let matches = |element: &ElementRef<'_>, query: &Root| match query {
        Root::Tag(tag) => element.value().name() == *tag,
        Root::Role(role) => element.attr("role") == Some(*role),
        Root::Class(token) => element
            .attr("class")
            .is_some_and(|class| class_tokens(class).any(|t| t == *token)),
    };

    CONTENT_ROOTS
        .iter()
        .find_map(|query| elements.iter().find(|element| matches(element, query)))
        .map(|element| **element)
}

/// The document element (`<html>`), the PHP fallback when even `<body>` is
/// missing.
fn document_element(root: NodeRef<'_, Node>) -> Option<NodeRef<'_, Node>> {
    root.children()
        .find_map(ElementRef::wrap)
        .map(|element| *element)
}

/// Class tokens as XPath `normalize-space(@class)` split them: runs of XML
/// whitespace separate tokens.
fn class_tokens(class: &str) -> impl Iterator<Item = &str> {
    class
        .split([' ', '\t', '\r', '\n'])
        .filter(|token| !token.is_empty())
}

/// DOM `textContent`: every text node below `node`, in document order.
fn text_content(node: NodeRef<'_, Node>) -> String {
    ElementRef::wrap(node)
        .map(|element| element.text().collect())
        .unwrap_or_default()
}

/// PHP `nodeToMarkdown()`.
fn node_to_markdown(node: NodeRef<'_, Node>, depth: usize) -> String {
    // Bound recursion on untrusted markup. Keep text below the rendering depth.
    if depth >= 128 {
        return collapse_whitespace(&text_content(node));
    }
    match node.value() {
        Node::Text(text) => collapse_whitespace(&html_entity_decode(text)),
        Node::Element(_) => {
            // An element node always wraps; the fallback only keeps this total.
            let Some(element) = ElementRef::wrap(node) else {
                return children_to_markdown(node, depth);
            };
            let rendered = children_to_markdown(node, depth);
            let children = trim(&rendered);

            match element.value().name() {
                "h1" => format!("\n# {children}\n\n"),
                "h2" => format!("\n## {children}\n\n"),
                "h3" => format!("\n### {children}\n\n"),
                "h4" => format!("\n#### {children}\n\n"),
                "h5" => format!("\n##### {children}\n\n"),
                "h6" => format!("\n###### {children}\n\n"),
                "p" | "div" | "section" | "article" | "header" => {
                    if children.is_empty() {
                        String::new()
                    } else {
                        format!("\n{children}\n\n")
                    }
                }
                "br" => "\n".to_owned(),
                "li" => {
                    if children.is_empty() {
                        String::new()
                    } else {
                        format!("- {children}\n")
                    }
                }
                "ul" | "ol" => format!("\n{children}\n"),
                "a" => link_markdown(element, children),
                "strong" | "b" => wrapped(children, "**"),
                "em" | "i" => wrapped(children, "_"),
                "code" => wrapped(children, "`"),
                "pre" => {
                    if children.is_empty() {
                        String::new()
                    } else {
                        format!("\n```\n{}\n```\n\n", text_content(node))
                    }
                }
                _ => children.to_owned(),
            }
        }
        // Comments, doctypes and processing instructions have no text; the
        // document and fragment nodes only forward to their children.
        _ => children_to_markdown(node, depth),
    }
}

fn children_to_markdown(node: NodeRef<'_, Node>, depth: usize) -> String {
    let mut out = String::new();
    for child in node.children() {
        out.push_str(&node_to_markdown(child, depth + 1));
    }
    out
}

fn wrapped(children: &str, marker: &str) -> String {
    if children.is_empty() {
        String::new()
    } else {
        format!("{marker}{children}{marker}")
    }
}

/// PHP `linkMarkdown()`: a link with text and an `href` becomes Markdown; a
/// link missing either is just its text.
fn link_markdown(element: ElementRef<'_>, text: &str) -> String {
    let href = trim(element.attr("href").unwrap_or_default());
    if href.is_empty() || text.is_empty() {
        return text.to_owned();
    }
    format!("[{text}]({href})")
}
