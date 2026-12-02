use std::{borrow::Cow, fmt};

pub(super) fn pairs(query: &str) -> impl Iterator<Item = (Cow<'_, str>, Cow<'_, str>)> {
    url::form_urlencoded::parse(query.as_bytes())
}

pub(super) fn write_pairs<const N: usize>(f: &mut fmt::Formatter<'_>, fields: [(&str, &str); N]) -> fmt::Result {
    let mut separator = "";
    for (key, value) in fields.into_iter().filter(|(_, value)| !value.is_empty()) {
        write!(f, "{separator}{key}=")?;
        separator = "&";

        for chunk in url::form_urlencoded::byte_serialize(value.as_bytes()) {
            f.write_str(chunk)?;
        }
    }
    Ok(())
}

pub(super) fn search_term(value: &str) -> String {
    let term = value.trim();
    let end = term.char_indices().nth(100).map_or(term.len(), |(end, _)| end);
    term[..end].trim_end().to_owned()
}

#[cfg(test)]
mod tests {
    use super::super::Route;

    #[test]
    fn standard_urls_preserve_escaped_query_values() {
        let search = "/search?tab=notes&q=fish%26chips+%2B+100%25+%23+%EA%B3%A0%EC%96%91%EC%9D%B4";
        let encoded = format!("{search}#ignored");
        let route = encoded.parse::<Route>().unwrap();
        assert_eq!(route.to_string(), search);

        let admin = "/admin?section=emojis&tab=remote&q=fish%26tab%3Dmanual%26group%3Dc%3Afoo";
        let route = admin.parse::<Route>().unwrap();
        assert_eq!(route.to_string(), admin);
    }
}
