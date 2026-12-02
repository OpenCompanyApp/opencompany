//! Protect the persistence boundary as new handlers, domains, and models land.
//! Parse Rust syntax so aliases or multiline imports do not escape the check.

use std::{fs, path::Path};

use syn::{Ident, ItemUse, UseTree, visit::Visit};

#[derive(Default)]
struct DatabaseAccess {
    identifiers: Vec<String>,
}

impl DatabaseAccess {
    fn check(&mut self, ident: &Ident) {
        let name = ident.to_string();
        if matches!(
            name.trim_start_matches("r#"),
            "db" | "sqlx" | "laravel_database" | "laravel_rust_database" | "Model" | "QueryBuilder"
        ) {
            self.identifiers.push(name);
        }
    }

    fn import(&mut self, tree: &UseTree) {
        match tree {
            UseTree::Path(path) => {
                if path.ident == "model" {
                    self.identifiers.push(path.ident.to_string());
                }
                self.import(&path.tree);
            }
            UseTree::Group(group) => group.items.iter().for_each(|item| self.import(item)),
            UseTree::Glob(_) => self.identifiers.push("glob import".into()),
            UseTree::Name(name) if name.ident == "model" => self.identifiers.push("model".into()),
            UseTree::Rename(name) if name.ident == "model" => self.identifiers.push("model".into()),
            UseTree::Name(_) | UseTree::Rename(_) => (),
        }
    }
}

impl<'ast> Visit<'ast> for DatabaseAccess {
    fn visit_ident(&mut self, ident: &'ast Ident) {
        self.check(ident);
    }

    fn visit_item_use(&mut self, item: &'ast ItemUse) {
        self.import(&item.tree);
        syn::visit::visit_item_use(self, item);
    }

    fn visit_macro(&mut self, invocation: &'ast syn::Macro) {
        use syn::ext::IdentExt;

        self.visit_path(&invocation.path);
        for token in invocation.tokens.clone() {
            if let Ok(ident) = syn::parse::Parser::parse2(Ident::parse_any, token.into()) {
                self.check(&ident);
            }
        }
    }

    fn visit_path(&mut self, path: &'ast syn::Path) {
        // Fully qualified calls into Laravel's model namespace bypass scope too.
        if path
            .segments
            .iter()
            .zip(path.segments.iter().skip(1))
            .any(|(a, b)| a.ident == "laravel" && b.ident == "model")
        {
            self.identifiers.push("laravel::model".into());
        }
        syn::visit::visit_path(self, path);
    }
}

fn check_directory(root: &Path, dir: &Path, failures: &mut Vec<String>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            check_directory(root, &path, failures);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            let name = path.strip_prefix(root).unwrap().to_string_lossy();
            let text = fs::read_to_string(&path).unwrap();
            let ast = syn::parse_file(&text).unwrap_or_else(|error| panic!("{name}: {error}"));

            // Keep the exception to the one embedding macro at application bootstrap.
            let mut visit = DatabaseAccess::default();
            if name == "models/installation.rs" {
                let mut functions = ast.items.iter().filter_map(|item| match item {
                    syn::Item::Fn(function) => Some(&function.sig.ident),
                    _ => None,
                });
                assert_eq!(
                    functions.next().map(ToString::to_string).as_deref(),
                    Some("account_flags")
                );
                assert!(functions.next().is_none());
                continue;
            }
            if name == "models/workspace_scope/query.rs" {
                assert_scoped_entry_points(&ast);
                continue;
            }
            if name == "app.rs" {
                let text = text.replace("laravel::db::migrations!", "embedded_migrations!");
                visit.visit_file(&syn::parse_file(&text).unwrap());
            } else {
                visit.visit_file(&ast);
            }
            if !visit.identifiers.is_empty() {
                failures.push(format!("{name}: {}", visit.identifiers.join(", ")));
            }
        }
    }
}

fn assert_scoped_entry_points(ast: &syn::File) {
    for item in &ast.items {
        let syn::Item::Fn(function) = item else {
            continue;
        };
        if matches!(function.vis, syn::Visibility::Inherited) {
            continue;
        }
        let Some(syn::FnArg::Typed(argument)) = function.sig.inputs.first() else {
            panic!(
                "{} requires a workspace scope as its first argument",
                function.sig.ident
            );
        };
        let syn::Type::Reference(reference) = argument.ty.as_ref() else {
            panic!("{} must borrow its workspace scope", function.sig.ident);
        };
        assert!(
            matches!(reference.elem.as_ref(), syn::Type::Path(path) if path.path.is_ident("WorkspaceScope")),
            "{} requires a workspace scope as its first argument",
            function.sig.ident
        );
    }
}

#[test]
fn runtime_database_access_is_confined_to_scoped_repositories() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut failures = Vec::new();
    check_directory(&src, &src, &mut failures);
    assert!(
        failures.is_empty(),
        "Use a workspace repository for application data:\n{}",
        failures.join("\n")
    );
}

#[test]
fn aliased_imports_and_qualified_calls_are_recognized() {
    let ast = syn::parse_file(
        r#"
        use laravel::{db as platform, model::{find as load}};
        fn bypass() {
            laravel :: db :: table("workspace_disks");
            laravel :: model :: query::<Disk>();
        }
    "#,
    )
    .unwrap();
    let mut visit = DatabaseAccess::default();
    visit.visit_file(&ast);
    visit.identifiers.sort_unstable();
    assert_eq!(visit.identifiers, ["db", "db", "laravel::model", "model"]);
}
