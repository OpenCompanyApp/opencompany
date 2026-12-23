//! Build the executable Ruby paths and documentation from the same authorized
//! registry descriptors. The VFS reference supplies Ruby aliases and order.

use std::{collections::BTreeMap, fmt::Write};

use opencompany_ai::ToolDefinition;
use serde_json::{Map, Value};

/// PHP-recorded metadata for ported structured capabilities. The registry
/// still decides which descriptors are executable and visible in this run.
pub(crate) fn php_metadata() -> &'static Value {
    static DATA: std::sync::LazyLock<Value> = std::sync::LazyLock::new(|| {
        serde_json::from_str(include_str!(
            "../../../../../tests/conformance/code-mode/php-eval-capabilities.json"
        ))
        .unwrap_or_default()
    });
    &DATA
}

const PHP_UNKNOWN_COLUMN_PROMISE: &str = "New columns are auto-created for unknown keys.";
const AVOK_ROW_EDIT_RULES: &str = "Unknown keys require a separate table schema change. Get the row with get_rows or search_rows in the same script first.";

/// Build the registry descriptor from the recorded PHP schema. An update
/// cannot implicitly acquire the authority to change a table schema.
pub(crate) fn php_definition(name: &str) -> Option<ToolDefinition> {
    let descriptor = &php_metadata()[name];
    let mut parameters = descriptor["schema"].clone();
    if name == "update_table_row" {
        let description = parameters["properties"]["data"]["description"].as_str()?;
        parameters["properties"]["data"]["description"] =
            Value::String(description.replace(PHP_UNKNOWN_COLUMN_PROMISE, AVOK_ROW_EDIT_RULES));
    }
    Some(ToolDefinition {
        name: name.into(),
        description: descriptor["description"].as_str()?.into(),
        parameters,
    })
}

/// A Ruby capability binds to the underlying registry name and argument schema.
pub(super) struct Function<'a> {
    definition: &'a ToolDefinition,
    parameters: Vec<(String, &'a str)>,
    pub read_only: bool,
    defaults: Map<String, Value>,
    summary: &'a str,
    canonical: String,
}

impl Function<'_> {
    pub(super) fn slug(&self) -> &str {
        &self.definition.name
    }

    /// Shell effects follow the parsed command. A direct preview contributes
    /// observations but no committed effect.
    pub(super) fn mutates(&self, arguments: &Value) -> bool {
        if self.slug() == "vfs_exec" {
            return arguments["command"]
                .as_str()
                .and_then(vfs_shell::write_action)
                .is_some()
                && arguments["dry_run"] != true;
        }
        !self.read_only && arguments["dry_run"] != true
    }

    /// Normalize Ruby keywords and legacy positional arguments to the exact
    /// registered JSON schema. The registry performs the final validation.
    pub(super) fn arguments(&self, args: Vec<Value>) -> Option<Value> {
        let mut output = self.defaults.clone();
        if let [Value::Object(keywords)] = args.as_slice() {
            for (key, value) in keywords {
                let (_, name) = self.parameters.iter().find(|(ruby, _)| ruby == key)?;
                if self.include_argument(name, value) {
                    output.insert((*name).into(), value.clone());
                }
            }
        } else {
            if args.len() > self.parameters.len() {
                return None;
            }
            for ((_, name), value) in self.parameters.iter().zip(args) {
                if self.include_argument(name, &value) {
                    output.insert((*name).into(), value);
                }
            }
        }
        Some(Value::Object(output))
    }

    /// PHP treats optional nil values as omitted. Keep required and
    /// explicitly nullable arguments subject to the registry schema.
    fn include_argument(&self, name: &str, value: &Value) -> bool {
        if !value.is_null()
            || (!self.slug().starts_with("vfs_") && php_metadata()[self.slug()].is_null())
            || self.definition.parameters["required"]
                .as_array()
                .is_some_and(|required| required.iter().any(|key| key == name))
        {
            return true;
        }
        let kind = &self.definition.parameters["properties"][name]["type"];
        if let Some(types) = kind.as_array() {
            return types.iter().any(|kind| kind == "null");
        }
        kind.as_str().is_none_or(|kind| kind == "null")
    }

    fn signature(&self, path: &str) -> String {
        let required = self.definition.parameters["required"].as_array();
        let args = self
            .parameters
            .iter()
            .map(|(ruby, name)| {
                if required
                    .is_some_and(|required| required.iter().any(|key| key.as_str() == Some(*name)))
                {
                    format!("{ruby}:")
                } else {
                    format!("{ruby}: optional")
                }
            })
            .collect::<Vec<_>>()
            .join(", ");
        format!("app.{path}({args})")
    }

    /// Render schema metadata as the PHP Code Mode parameter table.
    fn details(&self, doc: &mut String) {
        let effect = match (self.slug(), self.read_only) {
            ("vfs_exec", _) => "per_command",
            (_, true) => "read",
            (_, false) => "write",
        };
        let _ = writeln!(doc, "**Effect:** `{effect}`\n");
        if self.parameters.is_empty() {
            doc.push_str("*No parameters.*\n");
        } else {
            doc.push_str("| Parameter | Type | Required | Description |\n|-----------|------|----------|-------------|\n");
            let required = self.definition.parameters["required"].as_array();
            for (ruby, name) in &self.parameters {
                let property = &self.definition.parameters["properties"][name];
                let kind = property["type"].as_str().unwrap_or("value");
                let required = required
                    .is_some_and(|required| required.iter().any(|key| key.as_str() == Some(*name)));
                let mut description = property["description"]
                    .as_str()
                    .unwrap_or_default()
                    .replace('|', "\\|");
                if let Some(choices) = property["enum"].as_array() {
                    let choices = choices
                        .iter()
                        .map(|value| {
                            format!(
                                "`{}`",
                                value
                                    .as_str()
                                    .map_or_else(|| value.to_string(), str::to_owned)
                            )
                        })
                        .collect::<Vec<_>>()
                        .join(", ");
                    let _ = write!(description, " Values: {choices}");
                }
                let required = if required { "yes" } else { "no" };
                let _ = writeln!(doc, "| {ruby} | {kind} | {required} | {description} |");
            }
        }
        if self.slug() == "vfs_exec" {
            doc.push_str("\n**Returns:** `object` — Keys: `ok`, `exit_code`, `stdout`, `cwd`.\n");
        } else if self.slug().starts_with("vfs_") {
            doc.push_str("\n**Returns:** `object` — Keys: `ok`, `result`.\n");
        } else if let Some(kind) = php_metadata()[self.slug()]["returns"]["type"].as_str() {
            let returns = &php_metadata()[self.slug()]["returns"];
            let _ = write!(doc, "\n**Returns:** `{kind}`");
            if let Some(description) = returns["description"].as_str() {
                let _ = write!(doc, " — {description}");
            }
            if let Some(properties) = returns["keys"].as_array() {
                let keys = properties
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join("`, `");
                let _ = write!(doc, " Keys: `{keys}`.");
            }
            doc.push('\n');
        } else {
            doc.push_str("\n**Returns:** provider-defined JSON-compatible value.\n");
        }
    }
}

/// One permission-filtered snapshot for model documentation and guest dispatch.
pub(super) type Catalog<'a> = BTreeMap<String, Function<'a>>;

pub(super) fn build<'a>(
    definitions: &'a [ToolDefinition],
    read_only: impl Fn(&str) -> bool,
) -> laravel::Result<Catalog<'a>> {
    let vfs = &vfs_shell::reference()
        .map_err(|error| laravel::Error::msg(error.message))?
        .code_catalog;
    let mut catalog = BTreeMap::new();
    for definition in definitions {
        let slug = definition.name.as_str();
        // Code Mode tools cannot recursively acquire another guest budget.
        if slug.starts_with("code_") {
            continue;
        }
        let vfs_spec = vfs["functions"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|spec| spec["tool"] == slug);
        let php = &php_metadata()[slug];
        let php_path = php["namespace"]
            .as_str()
            .zip(php["name"].as_str())
            .map(|(namespace, name)| format!("{namespace}.{name}"));
        let canonical = vfs_spec
            .and_then(|spec| spec["name"].as_str())
            .and_then(|path| path.strip_prefix("app."))
            .map_or_else(
                || php_path.unwrap_or_else(|| ruby_path(slug)),
                str::to_owned,
            );
        let summary = vfs_spec
            .and_then(|spec| spec["summary"].as_str())
            .unwrap_or_else(|| definition.description.lines().next().unwrap_or_default());
        let build = |defaults| Function {
            definition,
            parameters: parameters(
                definition,
                vfs_spec.and_then(|spec| spec["signature"].as_str()),
            ),
            read_only: read_only(slug),
            defaults,
            summary,
            canonical: canonical.clone(),
        };
        let (namespace, _) = canonical.rsplit_once('.').unwrap_or(("tools", slug));
        // Reserve stable exact names before inserting short forms or aliases.
        catalog.insert(format!("{namespace}.{slug}"), build(Map::new()));
        let vfs_target = slug.strip_prefix("vfs_").map(|name| format!("vfs.{name}"));
        if let Some(path) = &vfs_target {
            catalog
                .entry(path.clone())
                .or_insert_with(|| build(Map::new()));
        }
        catalog
            .entry(canonical.clone())
            .or_insert_with(|| build(Map::new()));
        if let Some(aliases) = vfs["aliases"].as_object() {
            for (alias, value) in aliases {
                if value["target"]
                    .as_str()
                    .and_then(|target| target.strip_prefix("app."))
                    .is_some_and(|target| {
                        target == canonical || vfs_target.as_deref() == Some(target)
                    })
                    && let Some(alias) = alias.strip_prefix("app.")
                {
                    catalog.entry(alias.to_owned()).or_insert_with(|| {
                        build(value["defaults"].as_object().cloned().unwrap_or_default())
                    });
                }
            }
        }
    }
    let collisions: Vec<_> = catalog
        .iter()
        .filter_map(|(path, function)| {
            let own_path = catalog
                .get(&function.canonical)
                .is_some_and(|target| target.slug() == function.slug());
            (!own_path).then(|| path.clone())
        })
        .collect();
    for path in collisions {
        if let Some(function) = catalog.get_mut(&path) {
            function.canonical = path;
        }
    }
    Ok(catalog)
}

fn ruby_path(slug: &str) -> String {
    if let Some(mcp) = slug.strip_prefix("mcp_")
        && let Some((server, tool)) = mcp.split_once("__")
    {
        return format!("mcp.{server}.{tool}");
    }
    // Avok registry slugs use either a namespace prefix or a verb prefix.
    // The exact slug remains available in each namespace.
    match slug.split_once('_') {
        Some((verb @ ("read" | "send" | "search" | "list" | "create" | "update"), rest)) => {
            let resource = rest.split('_').next().unwrap_or(rest);
            let namespace = match resource {
                "message" | "channel" => "chat",
                other => other,
            };
            format!("{namespace}.{verb}_{rest}")
        }
        Some((namespace, function)) => format!("{namespace}.{function}"),
        None => format!("tools.{slug}"),
    }
}

fn parameters<'a>(
    definition: &'a ToolDefinition,
    signature: Option<&str>,
) -> Vec<(String, &'a str)> {
    let mut ordered: Vec<_> = definition.parameters["properties"]
        .as_object()
        .into_iter()
        .flatten()
        // Shell dry-run needs an independent overlay. Direct text edit
        // previews are pure mount operations and can safely see drafts.
        .filter(|(key, _)| definition.name != "vfs_exec" || key.as_str() != "dry_run")
        .map(|(key, _)| (snake_case(key), key.as_str()))
        .collect();
    if let Some(php) = php_metadata()[&definition.name]["parameters"].as_array() {
        ordered.sort_by_key(|(ruby, _)| {
            php.iter()
                .position(|parameter| parameter["name"] == *ruby)
                .unwrap_or(usize::MAX)
        });
    }
    if let Some(signature) = signature
        .and_then(|text| text.split_once('('))
        .and_then(|(_, args)| args.strip_suffix(')'))
    {
        let positions: Vec<_> = signature
            .split(',')
            .filter_map(|arg| arg.trim().strip_suffix(':'))
            .collect();
        ordered.sort_by_key(|(ruby, _)| {
            positions
                .iter()
                .position(|key| key == ruby)
                .unwrap_or(usize::MAX)
        });
    }
    ordered
}

fn snake_case(key: &str) -> String {
    let mut ruby = String::new();
    for character in key.chars() {
        if character.is_ascii_uppercase() {
            ruby.push('_');
            ruby.push(character.to_ascii_lowercase());
        } else {
            ruby.push(character);
        }
    }
    ruby
}

fn namespace(path: &str) -> &str {
    path.rsplit_once('.')
        .map_or(path, |(namespace, _)| namespace)
}

fn primary<'a, 'b>(catalog: &'b Catalog<'a>) -> impl Iterator<Item = (&'b str, &'b Function<'a>)> {
    catalog
        .iter()
        .filter(|(path, entry)| **path == entry.canonical)
        .map(|(path, entry)| (path.as_str(), entry))
}

/// Read the same namespace/function Markdown structure used by PHP. Guide
/// content is grounded in the capabilities and staging behavior of this host.
pub(super) fn read(catalog: &Catalog<'_>, page: &str) -> String {
    let page = page.strip_prefix("app.").unwrap_or(page);
    match page {
        "context" => return "# Context\n\nAgent Code Mode executes inside the current run. Workspace access is the intersection of the agent's and represented human's permissions.".into(),
        "errors" => return "# Errors\n\nIf a callback fails, inspect the receipt before retrying. An unsuccessful execution discards all staged writes. Approval applies to the complete staged set.".into(),
        "examples" => {
            return include_str!("../../../code-docs/examples.md").into();
        }
        "overview" => {
            let spaces: std::collections::BTreeSet<_> = primary(catalog).map(|(path, _)| namespace(path)).collect();
            let lines = spaces.into_iter().map(|ns| format!("**app.{ns}** — {}", namespace_description(ns))).collect::<Vec<_>>().join("\n\n");
            return format!("Available Code Mode API namespaces:\n\n{lines}\n\nUse `code_read_doc` to inspect a namespace before calling its functions.\n\nSupplementary docs: overview, context, errors, examples");
        }
        _ => {}
    }
    if let Some(function) = catalog.get(page) {
        let mut doc = format!(
            "# {}\n\n{}\n\n",
            function.signature(page),
            function.definition.description
        );
        function.details(&mut doc);
        let slug = function.slug();
        let _ = write!(doc, "\n*(Maps to tool: `{slug}`)*");
        let exact = format!("{}.{slug}", namespace(page));
        if exact != page {
            let _ = write!(
                doc,
                "\nStable exact capability: `app.call(\"{exact}\", ...)`. Uses the same keywords and permissions."
            );
        }
        return doc;
    }
    let mut matching = catalog
        .iter()
        .filter(|(path, _)| namespace(path) == page)
        .peekable();
    if matching.peek().is_none() {
        return format!(
            "Page '{page}' not found. Use code_read_doc(page: \"overview\") for available pages."
        );
    }
    let mut doc = format!("# app.{page} — {}\n\n", namespace_description(page));
    for (path, function) in matching
        .filter(|(path, function)| **path == function.canonical || !function.defaults.is_empty())
    {
        let _ = writeln!(
            doc,
            "## {}\n\n{}\n",
            function.signature(path),
            function.summary
        );
        function.details(&mut doc);
        doc.push('\n');
    }
    if page == "vfs" {
        doc.push_str(VFS_GUIDE);
    }
    doc
}

const VFS_GUIDE: &str = r#"---

## Browse and page workspace data

- Use `app.vfs.ls(path: "/")` to discover available mounts.
- Read table rows from `/tables/<table>/rows.ndjson`. Pass `next_cursor` back as `cursor:` until it is nil. Parse each line with `JSON.parse`.
- Search document text with `app.vfs.grep(pattern: "refund", paths: ["/docs"])`. Inspect the matching paths with `app.vfs.stat`.
- For a table update, patch `/tables/<table>/rows/by-id/<row-id>.json` with a JSON object containing `data` for the changed fields and `base` for the values you read.
- Create a list item by writing Markdown with YAML front matter containing `title` to `/lists/projects/<list>/new.md`.

Script writes in Docs, Tables and Lists use one private view. Use VFS reads to inspect the staged result. Code Mode publishes the whole set after a successful exit and parks the full set when a human decision is required. Leave `idempotency_key` out of scripted writes. The runtime binds retry receipts to the callback slot.
"#;

fn namespace_description(namespace: &str) -> &str {
    if let Some(description) = php_metadata()
        .as_object()
        .into_iter()
        .flat_map(|data| data.values())
        .find(|entry| entry["namespace"] == namespace)
        .and_then(|entry| entry["namespace_description"].as_str())
    {
        return description;
    }
    match namespace {
        "vfs" => "Browse, search and edit the virtual workspace filesystem.",
        "chat" => "Read and participate in workspace conversations.",
        _ => "Registered workspace capabilities.",
    }
}

/// Search function names, namespaces, parameter names and descriptions.
pub(super) fn search(catalog: &Catalog<'_>, query: &str, limit: usize) -> String {
    let query_lower = query.to_lowercase();
    let mut results = Vec::new();
    for (path, function) in primary(catalog) {
        let (ns, name) = path.rsplit_once('.').unwrap_or(("", path));
        let description = function.definition.description.to_lowercase();
        let score = query_lower.split_whitespace().map(|word| {
            let name_score = if name == word { 10 } else { 5 * usize::from(name.contains(word)) };
            name_score + 3 * usize::from(ns.contains(word)) + 2 * usize::from(description.contains(word))
                + function.parameters.iter().map(|(ruby, key)| {
                    usize::from(ruby.contains(word))
                        + usize::from(function.definition.parameters["properties"][key]["description"]
                            .as_str().is_some_and(|description| description.to_lowercase().contains(word)))
                }).sum::<usize>()
        }).sum::<usize>() + 5 * usize::from(description.contains(&query_lower));
        if score > 0 {
            results.push((score, path, function));
        }
    }
    results.sort_by_key(|(score, _, _)| std::cmp::Reverse(*score));
    results.truncate(limit);
    if results.is_empty() {
        return format!("No results found for '{query}'.");
    }
    let mut doc = format!("Found {} result(s) for '{query}':\n\n", results.len());
    for (_, path, function) in results {
        let _ = writeln!(
            doc,
            "**{}** — {}\n",
            function.signature(path),
            function.summary
        );
    }
    doc
}

#[cfg(test)]
mod tests {
    use super::{ToolDefinition, build, read, search};
    use serde_json::json;

    #[test]
    fn vfs_specs_supply_alias_defaults_and_ruby_keyword_spelling() {
        let reference = vfs_shell::reference().expect("bundled VFS specs");
        let definitions: Vec<_> = ["vfs_read", "vfs_rg", "vfs_exec"]
            .into_iter()
            .map(|name| {
                let descriptor = &reference.tools[name];
                ToolDefinition {
                    name: name.into(),
                    description: descriptor["description"]
                        .as_str()
                        .expect("tool descriptor")
                        .into(),
                    parameters: descriptor["schema"].clone(),
                }
            })
            .collect();
        let catalog = build(&definitions, |_| true).expect("authorized catalog");
        assert_eq!(
            catalog["vfs.cat"].arguments(vec![json!({"path": "/docs", "max_bytes": 64})]),
            Some(json!({"path": "/docs", "maxBytes": 64, "raw": true}))
        );
        assert_eq!(
            catalog["vfs.grep"].arguments(vec![json!({"pattern": "refund"})]),
            Some(json!({"pattern": "refund", "regex": false}))
        );
        assert_eq!(catalog["vfs.shell"].slug(), catalog["vfs.exec"].slug());
        assert_eq!(
            catalog["vfs.read"].arguments(vec![
                json!({"path": "/tables/deals/rows.ndjson", "cursor": null})
            ]),
            Some(json!({"path": "/tables/deals/rows.ndjson"}))
        );

        let doc = read(&catalog, "app.vfs.read");
        assert!(doc.starts_with("# app.vfs.read(path:"));
        assert!(doc.contains("| max_bytes | integer | no |"));
        assert!(doc.contains("*(Maps to tool: `vfs_read`)*"));
        assert!(search(&catalog, "rg", 2).contains("app.vfs.rg"));
    }
    #[test]
    fn ported_function_docs_match_php_with_the_schema_edit_boundary() {
        let metadata = super::php_metadata().as_object().unwrap();
        let definitions: Vec<_> = metadata
            .keys()
            .map(|name| super::php_definition(name).unwrap())
            .collect();
        let catalog = build(&definitions, |slug| {
            !matches!(slug, "update_table_row" | "create_list_item")
        })
        .unwrap();
        for (slug, item) in super::php_metadata().as_object().unwrap() {
            let path = format!(
                "{}.{}",
                item["namespace"].as_str().unwrap(),
                item["name"].as_str().unwrap()
            );
            let expected = item["doc"].as_str().unwrap().replace(
                super::PHP_UNKNOWN_COLUMN_PROMISE,
                super::AVOK_ROW_EDIT_RULES,
            );
            assert_eq!(read(&catalog, &path), expected, "{slug}");
        }
    }
}
