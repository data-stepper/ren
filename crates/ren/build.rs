use std::fs;
use std::path::Path;

fn main() {
    let manifest = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_else(|_| ".".into());
    let dist = Path::new(&manifest).join("../ren-web/dist");
    if !dist.join("index.html").exists() {
        let _ = fs::create_dir_all(&dist);
        let _ = fs::write(
            dist.join("index.html"),
            "<!doctype html><html><body><h1>ren</h1><p>Run `just web` to build the board.</p></body></html>",
        );
    }
    println!("cargo:rerun-if-changed=../ren-web/dist");
}
