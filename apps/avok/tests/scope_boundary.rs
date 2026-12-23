//! CI guard for ORM execution. Models may declare columns and relationships,
//! but the framework's generated unscoped methods are public.

use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

use syn::{ExprMethodCall, ItemUse, UseTree, visit::Visit};

/// Framework symbols that describe queries and models without executing them.
const MODEL_DESCRIPTORS: &[&str] = &[
    "model",
    "Column",
    "Model",
    "BelongsTo",
    "BelongsToMany",
    "HasOne",
    "HasMany",
    "HasManyThrough",
    "HasOneThrough",
    "MorphOne",
    "MorphMany",
    "MorphTo",
    "MorphToMany",
    "Meta",
    "ModelKey",
    "JoinRow",
    "join_row",
];
const QUERY_DESCRIPTORS: &[&str] = &[
    "col",
    "Condition",
    "Direction",
    "Expr",
    "FromRow",
    "Json",
    "IntoColumn",
    "IntoCondition",
    "IntoExpr",
    "Order",
    "OrderColumn",
    "Value",
];

const UNASSOCIATED: &[&str] = &[
    "query",
    "all",
    "first_where",
    "raw",
    "find",
    "find_or_fail",
    "find_many",
    "create",
    "create_many",
    "destroy",
    "first_or_create",
    "update_or_create",
    "insert",
    "upsert",
    "on",
    "on_write_connection",
    "table",
    "__query",
];

// These are executed directly on an ORM record. Builder-only methods
// such as insert cannot be reached without acquiring a raw builder.
const INSTANCE_IO: &[&str] = &[
    "update",
    "update_values",
    "increment",
    "decrement",
    "delete",
    "delete_quietly",
    "fresh",
    "refresh",
    "load",
    "load_missing",
    "load_count",
    "load_exists",
    "replicate",
];

struct Audit<'a> {
    inside_models: bool,
    bootstrap: bool,
    config: bool,
    relations: &'a BTreeSet<String>,
    failures: Vec<String>,
}

impl Audit<'_> {
    fn check_path(&mut self, path: &[String]) {
        let segments: Vec<_> = path
            .iter()
            .map(|name| name.trim_start_matches("r#"))
            .collect();
        let symbol = segments.last().copied().unwrap_or_default();
        let namespace = segments
            .iter()
            .position(|name| matches!(*name, "db" | "model"));
        let safe_descriptor = namespace.is_some_and(|index| {
            let names = if segments[index] == "db" {
                QUERY_DESCRIPTORS
            } else {
                MODEL_DESCRIPTORS
            };
            self.inside_models && segments.len() == index + 2 && names.contains(&symbol)
        });
        let db_path = namespace.is_some_and(|i| {
            segments[i] == "db"
                || i.checked_sub(1)
                    .is_some_and(|prev| segments[prev] == "laravel")
        });
        let workspace_helper =
            segments.contains(&"WorkspaceScope") || segments.contains(&"ScopedQuery");
        let scoped_entry_point = workspace_helper && self.inside_models;
        let associated_io =
            segments.len() > 1 && (UNASSOCIATED.contains(&symbol) || INSTANCE_IO.contains(&symbol));
        // File cleanup is a storage operation. Require its exact fully
        // qualified type so this cannot exempt an ORM delete.
        let storage_delete = segments == ["laravel", "storage", "Disk", "delete"];
        if (db_path && !safe_descriptor)
            || segments.iter().any(|name| {
                matches!(
                    *name,
                    "tokio_postgres" | "laravel_database" | "laravel_rust_database"
                )
            })
            || segments == ["laravel"]
            || (!self.inside_models && matches!(symbol, "model" | "ScopedQuery" | "ScopedChanges"))
            || (associated_io && !scoped_entry_point && !storage_delete)
            || (self.inside_models && symbol.starts_with("__") && segments.len() > 1)
        {
            self.failures.push(segments.join("::"));
        }
    }

    fn import(&mut self, tree: &UseTree, path: &mut Vec<String>) {
        match tree {
            UseTree::Path(item) => {
                path.push(item.ident.to_string());
                self.import(&item.tree, path);
                path.pop();
            }
            UseTree::Group(group) => group.items.iter().for_each(|item| self.import(item, path)),
            UseTree::Glob(_) => self.failures.push("glob import".into()),
            UseTree::Name(item) => self.import_name(&item.ident.to_string(), path),
            UseTree::Rename(item) => self.import_name(&item.ident.to_string(), path),
        }
    }

    fn import_name(&mut self, name: &str, path: &mut Vec<String>) {
        if name == "self" {
            self.check_path(path);
        } else {
            path.push(name.to_owned());
            self.check_path(path);
            path.pop();
        }
    }
}

impl<'ast> Visit<'ast> for Audit<'_> {
    fn visit_item_use(&mut self, item: &'ast ItemUse) {
        self.import(&item.tree, &mut Vec::new());
    }

    fn visit_item_extern_crate(&mut self, item: &'ast syn::ItemExternCrate) {
        self.check_path(&[item.ident.to_string()]);
    }

    fn visit_path(&mut self, path: &'ast syn::Path) {
        self.check_path(
            &path
                .segments
                .iter()
                .map(|p| p.ident.to_string())
                .collect::<Vec<_>>(),
        );
        syn::visit::visit_path(self, path);
    }

    fn visit_expr_method_call(&mut self, call: &'ast ExprMethodCall) {
        let method = call.method.to_string();
        let name = method.trim_start_matches("r#");
        // Configuration uses builders with names such as table(). The
        // framework namespaces and raw constructors are still checked there.
        if (!self.config && self.relations.contains(name))
            || INSTANCE_IO.contains(&name)
            || (self.inside_models && name == "create")
            || (!self.inside_models
                && call.turbofish.is_some()
                && matches!(name, "query" | "find" | "create" | "update" | "delete"))
        {
            self.failures.push(format!(".{name}()"));
        }
        syn::visit::visit_expr_method_call(self, call);
    }

    fn visit_macro(&mut self, invocation: &'ast syn::Macro) {
        if self.bootstrap
            && invocation
                .path
                .segments
                .iter()
                .map(|p| p.ident.to_string())
                .eq(["laravel", "db", "migrations"])
        {
            return;
        }
        self.visit_path(&invocation.path);
        let tokens = invocation.tokens.to_string().replace("r#", "");
        // Inspect nested macro code too. The path and call patterns are the
        // spelling produced by proc_macro2, including its delimiter spacing.
        if [
            "db ::",
            "tokio_postgres ::",
            "laravel_database ::",
            "laravel_rust_database ::",
        ]
        .iter()
        .any(|path| tokens.contains(path))
            || UNASSOCIATED.iter().chain(INSTANCE_IO).any(|name| {
                tokens.contains(&format!(":: {name}")) || tokens.contains(&format!(". {name} ("))
            })
            || self
                .relations
                .iter()
                .any(|name| tokens.contains(&format!(". {name} (")))
        {
            self.failures.push("database access in macro input".into());
        }
        if invocation.path.is_ident("include") {
            self.failures.push("unscanned source include".into());
        }
    }
}

fn sources(dir: &Path) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            paths.extend(sources(&path));
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            paths.push(path);
        }
    }
    paths
}

fn relation_names(files: &[(String, syn::File)]) -> BTreeSet<String> {
    #[derive(Default)]
    struct Relations(BTreeSet<String>);

    impl<'ast> Visit<'ast> for Relations {
        fn visit_field(&mut self, field: &'ast syn::Field) {
            if field.attrs.iter().any(|attr| {
                attr.path().get_ident().is_some_and(|ident| {
                    let name = ident.to_string();
                    name.starts_with("belongs_to")
                        || name.starts_with("has_")
                        || name.starts_with("morph_")
                })
            }) && let Some(name) = &field.ident
            {
                self.0.insert(name.to_string());
            }
        }
    }

    let mut relations = Relations::default();
    for (name, ast) in files {
        if name.starts_with("models/") {
            relations.visit_file(ast);
        }
    }
    relations.0
}

fn audit(ast: &syn::File, name: &str, relations: &BTreeSet<String>) -> Vec<String> {
    let mut audit = Audit {
        inside_models: name.starts_with("models/"),
        bootstrap: name == "app.rs",
        config: name.starts_with("config/"),
        relations,
        failures: Vec::new(),
    };
    audit.visit_file(ast);
    audit.failures
}

#[test]
fn runtime_database_access_is_confined_to_scoped_repositories() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let files: Vec<_> = sources(&src)
        .into_iter()
        .map(|path| {
            let name = path
                .strip_prefix(&src)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            let ast = syn::parse_file(&fs::read_to_string(path).unwrap())
                .unwrap_or_else(|error| panic!("{name}: {error}"));
            (name, ast)
        })
        .collect();
    let relations = relation_names(&files);

    // Amend only with review. The first file implements the workspace scope.
    let exceptions = [
        "models/workspace_scope/mod.rs",
        // The event store's fixed queries take a WorkspaceScope and use an explicit
        // PostgreSQL transaction to hold its workspace counter lock through commit.
        "models/workspace_scope/event_store.rs",
        // LISTEN needs a session that Laravel's connections do not offer. It
        // receives wakeups and never reads or writes a row.
        "models/workspace_scope/listener.rs",
        // Fixed, tenant-bound pgvector and full-text operations need native SQL.
        "models/workspace_scope/memory_index.rs",
        // Typed reads of a JSON cell need native casts. This file only builds
        // expressions with bound parameters for a scoped query.
        "models/tables/cells.rs",
        // Installation-wide reads and writes, one file per subject.
        "models/global_tables/accounts.rs",
        "models/global_tables/credentials.rs",
        "models/global_tables/documents.rs",
        "models/global_tables/fixtures.rs",
        "models/global_tables/ingress.rs",
        "models/global_tables/invitations.rs",
        "models/global_tables/maintenance.rs",
        "models/global_tables/mod.rs",
        "models/global_tables/people.rs",
        "models/global_tables/workspaces.rs",
    ];
    let failures: Vec<_> = files
        .iter()
        .filter(|(name, _)| !exceptions.contains(&name.as_str()))
        .flat_map(|(name, ast)| {
            audit(ast, name, &relations)
                .into_iter()
                .map(move |failure| format!("{name}: {failure}"))
        })
        .collect();
    assert!(
        failures.is_empty(),
        "Use a scoped area repository for data access:\n{}",
        failures.join("\n")
    );
}

#[test]
fn area_models_can_declare_relationships_and_use_scoped_queries() {
    let ast = syn::parse_file(
        r#"
        use laravel::{db::Condition, model::{model, Column, BelongsTo}};
        #[model]
        struct View { #[belongs_to] table: BelongsTo<Table> }
        async fn scoped(scope: &WorkspaceScope) {
            scope.query::<View>().filter(View::name.eq("value")).first().await;
            WorkspaceScope::delete::<View>(scope, id).await;
        }
    "#,
    )
    .unwrap();
    assert!(audit(&ast, "models/tables/mod.rs", &BTreeSet::new()).is_empty());
    assert!(!audit(&ast, "http/handlers/tables.rs", &BTreeSet::new()).is_empty());
}

#[test]
fn rejects_aliases_native_queries_and_unscoped_model_writes_in_area_modules() {
    let cases = [
        "use laravel::{db as platform};",
        "use laravel as framework;",
        "use laravel::db::table as load;",
        "use laravel::db::query;",
        "fn bypass() { let load = Disk::query; }",
        "fn bypass() { Disk::find(id); }",
        "fn bypass() { Disk::all(); }",
        "fn bypass() { wrap!({ let load = Disk::query; }); }",
        "fn bypass() { Expr::raw(sql); }",
        "fn bypass() { row.update(); }",
        "fn bypass() { row.load(Relation); }",
        "fn bypass() { row.delete(); }",
        "fn bypass() { row.table(); }",
        "fn bypass() { wrap!({ laravel::db::table(\"workspace_disks\") }); }",
        "fn bypass() { laravel::model::create!(Disk { name }); }",
    ];
    let relations = BTreeSet::from(["table".into()]);
    for case in cases {
        let ast = syn::parse_file(case).unwrap();
        assert!(
            !audit(&ast, "models/workspaces/mod.rs", &relations).is_empty(),
            "{case}"
        );
    }
}

#[test]
fn allows_collection_and_configuration_methods_without_opening_raw_access() {
    let relations = BTreeSet::from(["table".into()]);
    let safe = syn::parse_file(
        r#"
        fn configure() {
            names.insert("example");
            database_queue.table("web_jobs");
            application_builder.create();
        }
    "#,
    )
    .unwrap();
    assert!(audit(&safe, "config/mod.rs", &relations).is_empty());
    let unsafe_query =
        syn::parse_file("fn bypass() { laravel::db::table(\"workspace_disks\"); }").unwrap();
    assert!(!audit(&unsafe_query, "config/mod.rs", &relations).is_empty());
}
