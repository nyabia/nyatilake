use std::collections::HashMap;
use std::fs;
use std::path::{Component, Path, PathBuf};

use syn::ext::IdentExt;
use syn::visit::{self, Visit};
use syn::{Expr, Ident, Item, ItemMod, Meta, UseTree};

const RULE: &str = "server-api-boundary";

#[derive(Default)]
pub(super) struct ServerApi {
    sources: Vec<(PathBuf, Vec<Reference>)>,
}

impl ServerApi {
    pub(super) fn inspect(&mut self, workspace: &Path, path: &Path, file: &syn::File) {
        let normalized;
        let path = if path.components().any(|part| part == Component::ParentDir) {
            normalized = normalize(&workspace.join(path));
            normalized.as_path()
        } else {
            path
        };
        let path = if path.is_absolute() {
            let Ok(relative) = path.strip_prefix(workspace) else {
                return;
            };
            relative
        } else {
            path.strip_prefix(".").unwrap_or(path)
        };
        if !is_server_source(path) {
            return;
        }
        let mut visitor = References::default();
        visitor.visit_file(file);
        if !visitor.found.is_empty() {
            self.sources.push((path.to_path_buf(), visitor.found));
        }
    }

    pub(super) fn report(self, workspace: &Path) -> usize {
        let mut depths = None;
        let mut errors = 0;
        for (path, refs) in self.sources {
            let logical_depths = if refs.iter().any(|r| r.file_depth.is_some()) {
                depths
                    .get_or_insert_with(|| module_depths(workspace))
                    .get(&workspace.join(&path))
            } else {
                None
            };
            let lines = matching_lines(&refs, |required| {
                logical_depths.map_or_else(
                    || required == conventional_depth(&path),
                    |depths| depths.contains(&required),
                )
            });
            for line in lines {
                eprintln!("{}: {line}: error: {RULE} — server code must not use crate::api; import shared types from their feature contracts", path.display());
                errors += 1;
            }
        }
        errors
    }
}

fn is_server_source(path: &Path) -> bool {
    path == Path::new("src/server.rs") || path.starts_with(Path::new("src/server"))
}

fn conventional_depth(path: &Path) -> usize {
    path.components().count() - 1 - usize::from(path.ends_with("mod.rs"))
}

fn matching_lines(refs: &[Reference], at_depth: impl FnMut(usize) -> bool) -> Vec<usize> {
    let mut at_depth = at_depth;
    let mut lines: Vec<_> = refs
        .iter()
        .filter_map(|r| r.file_depth.map_or(true, &mut at_depth).then_some(r.line))
        .collect();
    lines.sort_unstable();
    lines.dedup();
    lines
}

struct Reference {
    line: usize,
    file_depth: Option<usize>,
}

#[derive(Clone, Copy)]
enum Prefix {
    Start,
    Crate,
    Super(usize),
}

#[derive(Default)]
struct References {
    inline_depth: usize,
    found: Vec<Reference>,
}

impl References {
    fn segment(&mut self, prefix: Prefix, ident: &Ident) -> Option<Prefix> {
        match prefix {
            Prefix::Start if *ident == "crate" => return Some(Prefix::Crate),
            Prefix::Start if *ident == "super" => return Some(Prefix::Super(1)),
            Prefix::Super(depth) if *ident == "super" => return Some(Prefix::Super(depth + 1)),
            _ => {}
        }
        if *ident == "api" || *ident == "r#api" {
            let file_depth = match prefix {
                Prefix::Crate => None,
                Prefix::Super(depth) if depth > self.inline_depth => {
                    Some(depth - self.inline_depth)
                }
                _ => return None,
            };
            self.found.push(Reference {
                line: ident.span().start().line,
                file_depth,
            });
        }
        None
    }

    fn use_tree(&mut self, tree: &UseTree, prefix: Prefix) {
        match tree {
            UseTree::Path(path) => {
                if let Some(prefix) = self.segment(prefix, &path.ident) {
                    self.use_tree(&path.tree, prefix);
                }
            }
            UseTree::Group(group) => {
                for branch in &group.items {
                    self.use_tree(branch, prefix);
                }
            }
            UseTree::Name(name) => {
                self.segment(prefix, &name.ident);
            }
            UseTree::Rename(rename) => {
                self.segment(prefix, &rename.ident);
            }
            UseTree::Glob(_) => {}
        }
    }
}

impl<'ast> Visit<'ast> for References {
    fn visit_path(&mut self, path: &'ast syn::Path) {
        if path.leading_colon.is_none() {
            let mut prefix = Prefix::Start;
            for segment in &path.segments {
                let Some(next) = self.segment(prefix, &segment.ident) else {
                    break;
                };
                prefix = next;
            }
        }
        visit::visit_path(self, path);
    }

    fn visit_item_use(&mut self, item: &'ast syn::ItemUse) {
        if item.leading_colon.is_none() {
            self.use_tree(&item.tree, Prefix::Start);
        }
        visit::visit_item_use(self, item);
    }

    fn visit_item_mod(&mut self, item: &'ast ItemMod) {
        let inline = usize::from(item.content.is_some());
        self.inline_depth += inline;
        visit::visit_item_mod(self, item);
        self.inline_depth -= inline;
    }
}

// Resolve logical module depths only when a relative `super::…::api` needs
// them: #[path] can put a module in a different directory from its parent.
fn module_depths(workspace: &Path) -> HashMap<PathBuf, Vec<usize>> {
    let mut modules = ModuleDepths::default();
    for entry in ["src/server.rs", "src/server/mod.rs"] {
        modules.file(workspace.join(entry), 1, false);
    }
    modules.found
}

#[derive(Default)]
struct ModuleDepths {
    active: Vec<PathBuf>,
    found: HashMap<PathBuf, Vec<usize>>,
}

impl ModuleDepths {
    fn file(&mut self, path: PathBuf, depth: usize, override_path: bool) {
        let path = normalize(&path);
        if self.active.contains(&path) {
            return;
        }
        let Ok(source) = fs::read_to_string(&path) else {
            return;
        };
        let Ok(file) = syn::parse_file(&source) else {
            return;
        };
        self.found.entry(path.clone()).or_default().push(depth);
        let parent = path.parent().expect("server module is under src");
        let children = if override_path || path.ends_with("mod.rs") {
            parent.to_path_buf()
        } else {
            path.with_extension("")
        };
        self.active.push(path.clone());
        self.items(&file.items, parent, &children, depth);
        self.active.pop();
    }

    fn items(&mut self, items: &[Item], path_base: &Path, children: &Path, depth: usize) {
        for item in items {
            let Item::Mod(module) = item else { continue };
            let name = module.ident.unraw().to_string();
            let overridden = module_path(module).map(|path| path_base.join(path));
            if let Some((_, items)) = &module.content {
                let dir = overridden.unwrap_or_else(|| children.join(&name));
                self.items(items, &dir, &dir, depth + 1);
            } else if let Some(path) = overridden {
                self.file(path, depth + 1, true);
            } else {
                let file = children.join(format!("{name}.rs"));
                let file = if file.is_file() {
                    file
                } else {
                    children.join(name).join("mod.rs")
                };
                self.file(file, depth + 1, false);
            }
        }
    }
}

fn module_path(module: &ItemMod) -> Option<String> {
    module.attrs.iter().find_map(|attr| {
        let Meta::NameValue(value) = &attr.meta else {
            return None;
        };
        if !value.path.is_ident("path") {
            return None;
        }
        let Expr::Lit(expr) = &value.value else {
            return None;
        };
        let syn::Lit::Str(path) = &expr.lit else {
            return None;
        };
        Some(path.value())
    })
}

fn normalize(path: &Path) -> PathBuf {
    let mut result = PathBuf::new();
    for part in path.components() {
        if part == Component::ParentDir {
            result.pop();
        } else {
            result.push(part.as_os_str());
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::{matching_lines, ServerApi};
    use std::path::Path;

    fn errors(source: &str, depth: usize) -> Vec<usize> {
        let file = syn::parse_file(source).unwrap();
        let mut lint = ServerApi::default();
        lint.inspect(
            Path::new("project"),
            Path::new("src/server/sample.rs"),
            &file,
        );
        lint.sources
            .iter()
            .flat_map(|(_, refs)| matching_lines(refs, |required| required == depth))
            .collect()
    }

    #[test]
    fn flags_explicit_imports_and_qualified_paths() {
        let source = "use crate::api::endpoint;
use crate::{server, api::{self as endpoints, input::Payload}};
use {crate::{api as api_alias, models}, dioxus::server};
use crate::r#api::*;
fn handler(_: Option<crate::api::Payload>) { crate::api::run(); }
type Item = <T as crate::api::Trait>::Item;";
        assert_eq!(errors(source, 2), [1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn flags_super_paths_only_when_they_reach_the_crate_root() {
        let source = "use super::{api as nearby, models};
use super::{super::{api::endpoint, models}};
fn handler(_: super::super::api::Payload) {}
mod nested {
    use super::super::api::nearby;
    fn handler() { super::super::super::api::run(); }
}";
        assert_eq!(errors(source, 2), [2, 3, 6]);
        assert_eq!(errors(source, 1), [1, 5]);
    }

    #[test]
    fn allows_other_api_namespaces_and_non_code() {
        let source = "use crate::{models as api, server::api::Service};
use ::api::External;
use dioxus::server::axum;
// use crate::api::endpoint;
const MENTION: &str = \"crate::api::endpoint\";
fn handler(_: self::api::Payload) { api::serve(); }
";
        assert!(errors(source, 2).is_empty());
    }

    #[test]
    fn scopes_the_lint_to_server_sources() {
        let file = syn::parse_file("use crate::api::endpoint;").unwrap();
        let mut lint = ServerApi::default();
        for path in [
            "src/ui.rs",
            "src/serverish/mod.rs",
            "crates/other/src/server.rs",
        ] {
            lint.inspect(Path::new("project"), Path::new(path), &file);
        }
        assert!(lint.sources.is_empty());

        let expected = [
            "src/server.rs",
            "src/server/mod.rs",
            "src/server/posts/read.rs",
        ]
        .map(Path::new);
        for path in expected {
            lint.inspect(Path::new("project"), path, &file);
        }
        let actual: Vec<_> = lint
            .sources
            .iter()
            .map(|(path, _)| path.as_path())
            .collect();
        assert_eq!(actual, expected);
    }
}
