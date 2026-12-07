use super::{HtmlBlock, HtmlBody, HtmlInline};

impl HtmlBody {
    /// Keep quoted labels intelligible to older clients: the wire tree uses ordinary
    /// Text nodes; the quote DTO separately marks protected leaves in document order.
    #[cfg(feature = "server")]
    pub(crate) fn take_quote_literals(&mut self) -> Vec<usize> {
        let mut indices = Vec::new();
        self.visit_quote_text(|index, node| {
            if let HtmlInline::Verbatim(text) = node {
                *node = HtmlInline::Text(std::mem::take(text));
                indices.push(index);
            }
        });
        indices
    }

    pub(crate) fn restore_quote_literals(&mut self, indices: &[usize]) {
        if indices.is_empty() {
            return;
        }
        let mut indices = indices.iter().copied().peekable();
        self.visit_quote_text(|index, node| {
            if indices.next_if_eq(&index).is_some() {
                if let HtmlInline::Text(text) = node {
                    *node = HtmlInline::Verbatim(std::mem::take(text));
                }
            }
        });
    }

    fn visit_quote_text(&mut self, mut visit: impl FnMut(usize, &mut HtmlInline)) {
        fn inline(nodes: &mut [HtmlInline], visit: &mut impl FnMut(&mut HtmlInline)) {
            for node in nodes {
                match node {
                    HtmlInline::Text(_) | HtmlInline::Verbatim(_) => visit(node),
                    HtmlInline::Bold(children)
                    | HtmlInline::Italic(children)
                    | HtmlInline::Strike(children)
                    | HtmlInline::Link { children, .. }
                    | HtmlInline::Mention { children, .. } => inline(children, visit),
                    HtmlInline::Break | HtmlInline::Code(_) | HtmlInline::Emoji { .. } => {}
                }
            }
        }
        fn blocks(nodes: &mut [HtmlBlock], visit: &mut impl FnMut(&mut HtmlInline)) {
            for node in nodes {
                match node {
                    HtmlBlock::Paragraph { children } => inline(children, visit),
                    HtmlBlock::Quote { children } => blocks(children, visit),
                    HtmlBlock::List { items, .. } => {
                        items.iter_mut().for_each(|item| blocks(item, visit))
                    }
                    HtmlBlock::Code { .. } | HtmlBlock::Source { .. } => {}
                }
            }
        }
        let mut index = 0;
        blocks(&mut self.blocks, &mut |node| {
            visit(index, node);
            index += 1;
        });
    }
}
