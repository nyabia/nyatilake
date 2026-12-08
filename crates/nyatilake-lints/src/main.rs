//! `just lint`가 도는 프로젝트 전용 린트. xtask 패턴의 도구 바이너리.
//!
//! 가독성은 경고로만 알리고, 서버의 API 경계 위반은 실패로 처리한다.
//!
//! raw SQL은 Clippy `disallowed_methods`가 막는다(clippy.toml 참고). 복잡한
//! 질의는 가장 좁은 함수/문장에 `#[expect(clippy::disallowed_methods, reason=...)]`로
//! 이유를 남긴다.

use std::fs;
use std::path::Path;
use std::process::ExitCode;

mod readability;
mod server_api;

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

fn lint_file(path: &Path, workspace: &Path, server_api: &mut server_api::ServerApi) -> Vec<usize> {
    let Ok(source) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(file) = syn::parse_file(&source) else {
        println!(
            "{}:1: note: syn이 해석하지 못해 이 파일은 검사하지 않았습니다.",
            path.display()
        );
        return Vec::new();
    };
    server_api.inspect(workspace, path, &file);
    readability::warnings(&source, &file)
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
        for line in lint_file(path, &workspace, &mut server_api) {
            total += 1;
            println!(
                "{}:{line}: warning: {} — 빈 줄 없이 {}개 문장이 이어집니다. 역할이 바뀌는 문장 앞에서 문단을 나누세요.",
                path.display(), readability::RULE, readability::LIMIT
            );
        }
    }
    println!("nyatilake-lints: {total} warnings ({})", readability::RULE);
    let errors = server_api.report(&workspace);
    if errors > 0 {
        eprintln!("nyatilake-lints: {errors} errors");
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
