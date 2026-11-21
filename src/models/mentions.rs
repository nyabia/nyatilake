use std::collections::BTreeSet;

pub fn mention_handles(text: &str) -> Vec<String> {
    use nyatilake_mfm::Node;
    fn visit(nodes: &[Node], handles: &mut BTreeSet<String>) {
        for node in nodes {
            match node {
                Node::Mention(handle) => {
                    handles.insert(handle.trim_start_matches('@').to_ascii_lowercase());
                }
                Node::Bold(children)
                | Node::Italic(children)
                | Node::Strike(children)
                | Node::Small(children)
                | Node::Quote(children)
                | Node::Center(children)
                | Node::Link { children, .. }
                | Node::Function { children, .. } => visit(children, handles),
                _ => {}
            }
        }
    }
    let mut handles = BTreeSet::new();
    visit(&nyatilake_mfm::parse(text).nodes, &mut handles);
    handles.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_mentions_follow_the_rendered_mfm_and_keep_the_authority() {
        let text = "@Reader **@cat@art.example** @reader @bird@localhost:8181. `@ignored` <plain>@ignored2</plain> name@email.test";
        assert_eq!(
            mention_handles(text),
            ["bird@localhost:8181", "cat@art.example", "reader"]
        );
        assert!(mention_handles("@friend@").is_empty());
    }
}
