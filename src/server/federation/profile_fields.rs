use crate::{
    models::profile_fields::{
        ProfileField, ProfileFieldInput, ProfileFieldPart, PROFILE_FIELD_LENGTH,
        PROFILE_FIELD_LIMIT,
    },
    server::profile_fields::{push_part, safe_href, visit_plain_parts},
};
use ego_tree::NodeRef;
use scraper::Node;
use serde_json::{json, Value};

const MAX_HTML_BYTES: usize = 8 * 1024;
const MAX_DEPTH: usize = 24;

pub(super) fn project(actor: &Value) -> Option<Vec<ProfileField>> {
    let attachments = match actor.get("attachment") {
        None | Some(Value::Null) => return Some(Vec::new()),
        Some(Value::Array(items)) => items.as_slice(),
        Some(value @ Value::Object(_)) => std::slice::from_ref(value),
        // Linked attachments cannot be interpreted without dereferencing them.
        _ => return None,
    };
    Some(
        attachments
            .iter()
            .filter_map(field)
            .take(PROFILE_FIELD_LIMIT)
            .collect(),
    )
}

fn property_value(value: &Value) -> bool {
    fn matches_type(kind: &Value) -> bool {
        matches!(
            kind.as_str(),
            Some(
                "PropertyValue"
                    | "schema:PropertyValue"
                    | "http://schema.org#PropertyValue"
                    | "http://schema.org/PropertyValue"
                    | "https://schema.org/PropertyValue"
            )
        )
    }
    value.get("type").is_some_and(|kind| {
        matches_type(kind)
            || kind
                .as_array()
                .is_some_and(|kinds| kinds.iter().any(matches_type))
    })
}

fn field(value: &Value) -> Option<ProfileField> {
    if !property_value(value) {
        return None;
    }
    let name = value.get("name")?.as_str()?.trim();
    let name = prefix(name, PROFILE_FIELD_LENGTH);
    if name.is_empty() || name.chars().any(char::is_control) {
        return None;
    }

    let raw = [
        "value",
        "schema:value",
        "http://schema.org#value",
        "http://schema.org/value",
        "https://schema.org/value",
    ]
    .iter()
    .find_map(|key| value.get(*key))?
    .as_str()?;
    let parts = project_value(raw.trim())?;
    Some(ProfileField {
        name: name.to_owned(),
        value: parts,
    })
}

fn project_value(raw: &str) -> Option<Vec<ProfileFieldPart>> {
    if raw.is_empty()
        || raw.len() > MAX_HTML_BYTES
        || raw
            .chars()
            .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
    {
        return None;
    }
    let plain = !raw.contains('<');
    let mut value = ValueText {
        parts: Vec::new(),
        remaining: PROFILE_FIELD_LENGTH,
        plain,
    };
    if plain && !raw.contains('&') {
        value.push_plain(raw);
    } else {
        let document = scraper::Html::parse_fragment(raw);
        value.visit(document.tree.root(), None, 0);
    }

    if let Some(first) = value.parts.first_mut() {
        let start = first.text.len() - first.text.trim_start().len();
        drop(first.text.drain(..start));
    }
    if let Some(last) = value.parts.last_mut() {
        last.text.truncate(last.text.trim_end().len());
    }
    value.parts.retain(|part| !part.text.is_empty());
    (!value.parts.is_empty()).then_some(value.parts)
}

fn prefix(text: &str, count: usize) -> &str {
    &text[..text
        .char_indices()
        .nth(count)
        .map_or(text.len(), |(i, _)| i)]
}

struct ValueText {
    parts: Vec<ProfileFieldPart>,
    remaining: usize,
    plain: bool,
}

impl ValueText {
    fn push(&mut self, text: &str, href: Option<&str>) {
        let text = prefix(text, self.remaining);
        self.remaining -= text.chars().count();
        push_part(&mut self.parts, text, href);
    }

    fn push_plain(&mut self, text: &str) {
        visit_plain_parts(text, |part, href| {
            self.push(part, href);
            self.remaining != 0
        });
    }

    fn visit(&mut self, node: NodeRef<'_, Node>, href: Option<&str>, depth: usize) {
        if self.remaining == 0 || depth > MAX_DEPTH {
            return;
        }
        match node.value() {
            Node::Text(text) if self.plain => self.push_plain(text),
            Node::Text(text) => self.push(text, href),
            Node::Element(el) => match el.name() {
                "script" | "style" | "noscript" | "template" | "iframe" | "object" | "svg"
                | "math" | "form" | "textarea" | "button" | "select" | "audio" | "video" => {}
                "a" => self.children(node, el.attr("href").and_then(safe_href), depth),
                "br" => self.push("\n", href),
                "p" | "div" | "li" => {
                    if self
                        .parts
                        .last()
                        .is_some_and(|part| !part.text.ends_with('\n'))
                    {
                        self.push("\n", href);
                    }
                    self.children(node, href, depth);
                }
                _ => self.children(node, href, depth),
            },
            Node::Document | Node::Fragment => self.children(node, href, depth),
            _ => {}
        }
    }

    fn children(&mut self, node: NodeRef<'_, Node>, href: Option<&str>, depth: usize) {
        for child in node.children() {
            if self.remaining == 0 {
                break;
            }
            self.visit(child, href, depth + 1);
        }
    }
}

pub(super) fn emit(actor: &mut Value, fields: Vec<ProfileFieldInput>) {
    let mut attachments = match actor.get_mut("attachment").map(Value::take) {
        Some(Value::Array(mut values)) => {
            values.retain(|value| !property_value(value));
            values
        }
        Some(value) if !value.is_null() && !property_value(&value) => vec![value],
        _ => Vec::new(),
    };
    attachments.extend(fields.into_iter().map(|field| {
        json!({"type": "PropertyValue", "name": field.name, "value": value_html(&field.value)})
    }));
    actor["attachment"] = Value::Array(attachments);
    actor["@context"].as_array_mut().expect("local actor context").push(json!({
        "schema": "http://schema.org#", "PropertyValue": "schema:PropertyValue", "value": "schema:value"
    }));
}

fn value_html(raw: &str) -> String {
    let mut html = String::with_capacity(raw.len());
    visit_plain_parts(raw, |text, href| {
        if let Some(href) = href {
            html.push_str("<a href=\"");
            escape(&mut html, href);
            html.push_str("\" rel=\"me nofollow noopener noreferrer\">");
            escape(&mut html, text);
            html.push_str("</a>");
        } else {
            escape(&mut html, text);
        }
        true
    });
    html
}

fn escape(output: &mut String, text: &str) {
    for ch in text.chars() {
        match ch {
            '&' => output.push_str("&amp;"),
            '<' => output.push_str("&lt;"),
            '>' => output.push_str("&gt;"),
            '"' => output.push_str("&quot;"),
            _ => output.push(ch),
        }
    }
}

#[cfg(test)]
mod tests;
