use syn::spanned::Spanned;
use syn::visit::{self, Visit};

pub(super) const RULE: &str = "readable-code-breath-inbetween";
pub(super) const LIMIT: usize = 10;

pub(super) fn warnings(source: &str, file: &syn::File) -> Vec<usize> {
    // syn::parse_file removes the BOM and shebang before assigning token spans.
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    let source = file
        .shebang
        .as_deref()
        .map_or(source, |s| &source[s.len()..]);
    let mut paragraphs = Paragraphs {
        source,
        markup: 0,
        warnings: Vec::new(),
    };
    paragraphs.visit_file(file);
    paragraphs.warnings.sort_unstable();
    paragraphs.warnings.dedup();
    paragraphs.warnings
}

struct Paragraphs<'a> {
    source: &'a str,
    markup: usize,
    warnings: Vec<usize>,
}

impl<'ast> Visit<'ast> for Paragraphs<'_> {
    fn visit_block(&mut self, block: &'ast syn::Block) {
        if block.stmts.len() < LIMIT {
            visit::visit_block(self, block);
            return;
        }

        let mut steps = 0;
        let mut previous_end = None;
        for stmt in &block.stmts {
            let markup_before = self.markup;
            self.visit_stmt(stmt);

            let span = stmt.span();
            let range = span.byte_range();
            if previous_end.is_some_and(|end| blank_line(&self.source[end..range.start])) {
                steps = 0;
            }
            previous_end = Some(range.end);
            if self.markup != markup_before || matches!(stmt, syn::Stmt::Item(_)) {
                steps = 0;
                continue;
            }

            steps += 1;
            if steps == LIMIT {
                self.warnings.push(span.start().line);
            }
        }
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        if mac.path.segments.last().is_some_and(|s| s.ident == "rsx") {
            let span = mac.delimiter.span();
            if span.close().end().line - span.open().start().line >= 3 {
                self.markup += 1;
            }
        }
        visit::visit_macro(self, mac);
    }
}

// Only trivia between sibling statements reaches here. A newline inside a
// block comment cannot separate paragraphs, even when comments are nested.
fn blank_line(gap: &str) -> bool {
    let mut bytes = gap.bytes().peekable();
    let mut depth = 0;
    let mut after_newline = false;
    while let Some(b) = bytes.next() {
        match (b, bytes.peek(), depth) {
            (b'/', Some(b'*'), _) => {
                bytes.next();
                depth += 1;
                after_newline = false;
            }
            (b'*', Some(b'/'), 1..) => {
                bytes.next();
                depth -= 1;
            }
            (_, _, 1..) => {}
            (b'/', Some(b'/'), 0) => {
                after_newline = bytes.by_ref().any(|c| c == b'\n');
            }
            (b'\n', _, 0) if after_newline => return true,
            (b'\n', _, 0) => after_newline = true,
            _ => {}
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(source: &str) -> Vec<usize> {
        warnings(source, &syn::parse_file(source).unwrap())
    }

    #[test]
    fn long_query_and_literal_are_each_one_step() {
        let fields = "    .filter(active)\n".repeat(40);
        let sql = "select id\n\n".repeat(40);
        let source =
            format!("fn read() {{\nlet rows = query\n{fields}.load();\nrun(r#\"{sql}\"#);\n}}");
        assert!(check(&source).is_empty());
    }

    #[test]
    fn warns_once_per_paragraph_at_the_tenth_statement() {
        let steps = "act();\n".repeat(LIMIT + 2);
        let source = format!("impl Job {{ fn run(&self) {{\n{steps}\n{steps}}} }}");
        assert_eq!(check(&source), [11, 24]);
    }

    #[test]
    fn comments_are_not_paragraphs_and_offsets_survive_unicode_and_crlf() {
        let steps = "확인();\r\n".repeat(LIMIT - 1);
        let comments = "/* outer\r\n/* inner */\r\n\r\n*/\r\n// 한 줄\r\n";
        let source =
            format!("\u{feff}#!/bin/tool\r\nfn run() {{\r\n{steps}{comments}finish();\r\n}}");
        assert_eq!(check(&source), [17]);
        assert!(check(&source.replace("finish();", "  \r\nfinish();")).is_empty());
    }

    #[test]
    fn checks_nested_blocks_independently() {
        let outer = "setup();\n".repeat(LIMIT - 2);
        let inner = "work();\n".repeat(LIMIT);
        let source = format!(
            "trait Job {{ fn run() {{\n{outer}let task = || {{\n{inner}}};\nfinish();\n}} }}"
        );
        assert_eq!(check(&source), [20, 22]);
        assert_eq!(check(&source.replace(&outer, "")), [12]);
    }

    #[test]
    fn only_markup_exceeding_three_lines_separates_steps() {
        let steps = "setup();\n".repeat(LIMIT - 1);
        let source = format!(
            "fn draw() {{\n{steps}let view = ui::rsx! {{\ndiv {{}}\n}};\nrender(view);\n}}"
        );
        assert_eq!(check(&source), [11]);
        assert!(check(&source.replace("div {}", "div {}\nspan {}")).is_empty());
    }
}
