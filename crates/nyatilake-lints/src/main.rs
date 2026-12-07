//! `just lint`가 도는 프로젝트 전용 린트. xtask 패턴의 도구 바이너리.
//!
//! 룰: readable-code-breath-inbetween
//!   함수 본문에서 주석 전용 줄은 없던 줄로 치고, 빈 줄 없이 연속 30줄이 있으면
//!   경고한다. 3줄 넘는 rsx 트리는 Markup의 숨구멍으로 빈 줄처럼 리셋한다.
//!   경고는 차단하지 않는다(exit 0). 지시문·면제 없음.
//!
//! raw SQL은 Clippy `disallowed_methods`가 막는다(clippy.toml 참고). 복잡한
//! 질의는 가장 좁은 함수/문장에 `#[expect(clippy::disallowed_methods, reason=...)]`로
//! 이유를 남긴다.

use std::fs;
use std::path::Path;
use std::process::ExitCode;

use syn::visit::{self, Visit};

mod server_api;

const RUN_LIMIT: usize = 30;
const RULE: &str = "readable-code-breath-inbetween";
const MESSAGE: &str = "no breathy code, like, codes without any paragraph struggles human to read. make it readable by forming paragraphs utilizing empty lines to easily readable by human beings.";

/// 함수 본문(중괄호)의 라인 범위. 1-기반, 여는·닫는 중괄호 라인은 본문 바깥으로 본다.
struct Bodies {
    ranges: Vec<(usize, usize)>,
    rsx: Vec<(usize, usize)>,
}

impl<'v> Visit<'v> for Bodies {
    fn visit_item_fn(&mut self, node: &'v syn::ItemFn) {
        let span = node.block.brace_token.span.join();
        self.ranges.push((span.start().line, span.end().line));
        visit::visit_item_fn(self, node);
    }

    fn visit_macro(&mut self, node: &'v syn::Macro) {
        if node.path.segments.last().is_some_and(|s| s.ident == "rsx") {
            let span = match &node.delimiter {
                syn::MacroDelimiter::Paren(t) => t.span.join(),
                syn::MacroDelimiter::Brace(t) => t.span.join(),
                syn::MacroDelimiter::Bracket(t) => t.span.join(),
            };
            self.rsx.push((span.start().line, span.end().line));
        }
        visit::visit_macro(self, node);
    }
}

fn collect_files(path: &Path, out: &mut Vec<std::path::PathBuf>) {
    if path.is_file() {
        if path.extension().is_some_and(|e| e == "rs") {
            out.push(path.to_path_buf());
        }
        return;
    }
    let Ok(entries) = fs::read_dir(path) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        if name == "target" || name == ".git" {
            continue;
        }
        if path.is_dir() {
            collect_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// 본문 라인(0-기반 인덱스)에서 주석 줄을 건너뛰며, 빈 줄 리셋 없는 연속 RUN_LIMIT 도달 지점을 수집한다.
/// 3줄 이상 넘는 rsx 트리는 그 자체로 Markup의 숨구멍(중첩 구조)으로, 빈 줄과 같이 리셋으로 취급한다.
fn breath_runs(
    lines: &[&str],
    body_start: usize,
    body_end: usize,
    rsx: &[(usize, usize)],
) -> Vec<usize> {
    let mut found = Vec::new();
    let mut run = 0usize;
    let mut emitted = false;
    let mut in_block_comment = false;

    for index in body_start + 1..body_end {
        let Some(line) = lines.get(index) else { break };
        let number = index + 1;
        if rsx
            .iter()
            .any(|(start, end)| end - start >= 2 && number > *start && number <= *end)
        {
            run = 0;
            emitted = false;
            continue;
        }
        let trimmed = line.trim_start();

        if in_block_comment {
            match line.find("*/") {
                Some(end) if !line[end + 2..].trim().is_empty() => {}
                _ => continue,
            }
            in_block_comment = false;
        }
        if trimmed.starts_with("//") {
            continue;
        }
        if trimmed.starts_with("/*") {
            match line.find("*/") {
                Some(end) if !line[end + 2..].trim().is_empty() => {}
                Some(_) => continue,
                None => {
                    in_block_comment = true;
                    continue;
                }
            }
        }

        if trimmed.is_empty() {
            run = 0;
            emitted = false;
        } else {
            run += 1;
            if run >= RUN_LIMIT && !emitted {
                found.push(index);
                emitted = true;
            }
        }
    }
    found
}

fn lint_file(path: &Path, workspace: &Path, server_api: &mut server_api::ServerApi) -> Vec<usize> {
    let Ok(source) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(file) = syn::parse_file(&source) else {
        println!(
            "{}:1: note: {RULE} — syn이 해석하지 못해 이 파일은 검사하지 않았습니다.",
            path.display()
        );
        return Vec::new();
    };
    server_api.inspect(workspace, path, &file);
    let lines: Vec<&str> = source.lines().collect();
    let mut bodies = Bodies {
        ranges: Vec::new(),
        rsx: Vec::new(),
    };
    bodies.visit_file(&file);

    let mut found = Vec::new();
    for &(start, end) in &bodies.ranges {
        found.extend(breath_runs(&lines, start - 1, end - 1, &bodies.rsx));
    }
    found.sort_unstable();
    found.dedup();
    found
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let roots: Vec<&str> = if args.is_empty() {
        vec!["src", "crates"]
    } else {
        args.iter().map(String::as_str).collect()
    };

    let mut files = Vec::new();
    for root in roots {
        collect_files(Path::new(root), &mut files);
    }
    files.sort();

    let workspace = std::env::current_dir().expect("lint requires a working directory");
    let mut server_api = server_api::ServerApi::default();

    let mut total = 0usize;
    for path in &files {
        for index in lint_file(path, &workspace, &mut server_api) {
            total += 1;
            println!(
                "{}: {}: warning: {RULE} — {MESSAGE}",
                path.display(),
                index + 1
            );
        }
    }
    println!("nyatilake-lints: {total} warnings ({RULE}, {RUN_LIMIT}줄)");
    let errors = server_api.report(&workspace);
    if errors > 0 {
        eprintln!("nyatilake-lints: {errors} errors");
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
