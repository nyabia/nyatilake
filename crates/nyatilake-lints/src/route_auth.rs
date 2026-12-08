use syn::{
    parse::{Parse, ParseStream},
    punctuated::Punctuated,
    spanned::Spanned,
    visit::Visit,
    FnArg, ItemFn, LitStr, Token, Type,
};

pub(super) const RULE: &str = "server-route-auth-policy";

pub(super) fn violations(file: &syn::File) -> Vec<usize> {
    let mut routes = Routes::default();
    routes.visit_file(file);
    routes.violations
}

#[derive(Default)]
struct Routes {
    violations: Vec<usize>,
}

impl<'ast> Visit<'ast> for Routes {
    fn visit_item_fn(&mut self, function: &'ast ItemFn) {
        for attr in &function.attrs {
            let Some(method) = attr
                .path()
                .segments
                .last()
                .map(|part| part.ident.to_string())
            else {
                continue;
            };
            if !matches!(
                method.as_str(),
                "get" | "post" | "put" | "patch" | "delete" | "server"
            ) {
                continue;
            }
            if method == "server"
                || !attr
                    .parse_args::<Route>()
                    .is_ok_and(|route| route.has_policy(&method))
            {
                self.violations.push(attr.span().start().line);
            }
        }
        syn::visit::visit_item_fn(self, function);
    }
}

struct Route {
    path: LitStr,
    args: Punctuated<FnArg, Token![,]>,
}

impl Parse for Route {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let path = input.parse()?;
        let args = if input.is_empty() {
            Punctuated::new()
        } else {
            input.parse::<Token![,]>()?;
            Punctuated::parse_terminated(input)?
        };
        Ok(Self { path, args })
    }
}

impl Route {
    fn has_policy(&self, method: &str) -> bool {
        let mut policies = self.args.iter().filter_map(|arg| {
            let FnArg::Typed(arg) = arg else { return None };
            let Type::Path(ty) = arg.ty.as_ref() else {
                return None;
            };
            let name = ty.path.segments.last()?.ident.to_string();
            matches!(
                name.as_str(),
                "Public"
                    | "OptionalViewer"
                    | "Member"
                    | "Admin"
                    | "SameOrigin"
                    | "MemberMutation"
                    | "AdminMutation"
            )
            .then_some(name)
        });
        let Some(policy) = policies.next() else {
            return false;
        };
        if policies.next().is_some() {
            return false;
        }

        let path = self.path.value();
        if path.starts_with("/api/admin/") {
            return policy
                == if method == "get" {
                    "Admin"
                } else {
                    "AdminMutation"
                };
        }
        if method == "get" {
            return matches!(
                policy.as_str(),
                "Public" | "OptionalViewer" | "Member" | "Admin"
            );
        }
        matches!(
            policy.as_str(),
            "SameOrigin" | "MemberMutation" | "AdminMutation"
        ) || (method == "post" && path == "/api/notes/lookup" && policy == "Member")
    }
}

#[cfg(test)]
mod tests {
    use super::violations;

    #[test]
    fn server_route_policy_rejects_missing_downgraded_or_non_csrf_guards() {
        let file = syn::parse_file(
            r#"
#[get("/api/example")]
async fn missing() {}
#[post("/api/admin/example", viewer: MemberMutation)]
async fn downgraded_admin() {}
#[post("/api/write", viewer: Member)]
async fn missing_origin() {}
#[post("/api/notes/lookup", viewer: Member)]
async fn read_only_post() {}
#[post("/api/login", _: SameOrigin)]
async fn login() {}
#[dioxus::prelude::get("/api/example", _: OptionalViewer)]
async fn optional_viewer() {}
#[post("/api/admin/example", _: AdminMutation)]
async fn admin_write() {}
"#,
        )
        .unwrap();
        assert_eq!(violations(&file), [2, 4, 6]);
    }
}
