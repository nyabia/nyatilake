fn main() {
    println!("cargo:rerun-if-changed=migrations");
    if std::env::var_os("CARGO_FEATURE_SERVER").is_some() {
        println!("cargo:rerun-if-changed=plugins/iscat/src");
        println!("cargo:rerun-if-changed=plugins/iscat/manifest.json");
        let dest =
            std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("iscat.wasm");
        let status = std::process::Command::new(std::env::var_os("RUSTC").unwrap())
            .args([
                "--target",
                "wasm32-unknown-unknown",
                "--edition=2021",
                "--crate-type=cdylib",
                "--crate-name=iscat",
                "--cfg",
                "feature=\"guest\"",
                "-C",
                "opt-level=s",
                "-C",
                "panic=abort",
                "-C",
                "strip=symbols",
                "-C",
                "link-arg=--max-memory=4194304",
                "plugins/iscat/src/lib.rs",
                "-o",
            ])
            .arg(dest)
            .status()
            .expect("execute rustc for isCat guest");
        assert!(
            status.success(),
            "isCat guest requires rustup target add wasm32-unknown-unknown"
        );
    }
    if std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("wasm32") {
        println!("cargo:rustc-link-arg=-O0");
    }
}
