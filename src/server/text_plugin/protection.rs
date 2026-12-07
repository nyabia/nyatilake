use nyatilake_mfm::Node;

pub(super) fn preserves_structure(input: &str, output: &str) -> bool {
    if input == output {
        return true;
    }
    let input = nyatilake_mfm::parse(input);
    let output = nyatilake_mfm::parse(output);
    !input.limited && !output.limited && same_nodes(&input.nodes, &output.nodes)
}

fn same_nodes(left: &[Node], right: &[Node]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .all(|(left, right)| match (left, right) {
                (Node::Text(_), Node::Text(_)) => true,
                (Node::Bold(a), Node::Bold(b))
                | (Node::Italic(a), Node::Italic(b))
                | (Node::Strike(a), Node::Strike(b))
                | (Node::Small(a), Node::Small(b))
                | (Node::Quote(a), Node::Quote(b))
                | (Node::Center(a), Node::Center(b)) => same_nodes(a, b),
                (
                    Node::Link {
                        url: a,
                        children: ac,
                        silent: as_,
                    },
                    Node::Link {
                        url: b,
                        children: bc,
                        silent: bs,
                    },
                ) => a == b && as_ == bs && same_nodes(ac, bc),
                (
                    Node::Function {
                        effect: a,
                        children: ac,
                    },
                    Node::Function {
                        effect: b,
                        children: bc,
                    },
                ) => a == b && same_nodes(ac, bc),
                _ => left == right,
            })
}

#[cfg(test)]
mod tests {
    use super::preserves_structure;

    #[test]
    fn guest_cannot_add_or_retarget_markup() {
        let original = "hello @author https://example.org/a `code` :emoji:";
        assert!(preserves_structure(
            original,
            "goodbye @author https://example.org/a `code` :emoji:"
        ));
        for (old, new) in [
            ("@author", "@other"),
            ("https://example.org/a", "https://example.org/b"),
            ("`code`", "`changed`"),
            (":emoji:", ":other:"),
            ("hello", "**bold**"),
            ("hello", "hello\nnext"),
        ] {
            assert!(
                !preserves_structure(original, &original.replace(old, new)),
                "{old} -> {new}"
            );
        }
    }
}
