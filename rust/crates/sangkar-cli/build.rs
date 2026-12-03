//! Generates the WebUI asset manifest from the locked Vite output in `webui/dist`.
//!
//! Cargo never runs npm: the frontend build is an explicit step (`npm --prefix webui run build`).
//! Without the `webui-assets` feature the manifest is empty and reports itself unavailable, so
//! plain Rust-only builds need no Node and no `dist`. With the feature, a missing or incomplete
//! `dist` fails the build instead of shipping a dashboard that 404s.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"));
    let manifest = if env::var_os("CARGO_FEATURE_WEBUI_ASSETS").is_some() {
        embedded_manifest()
    } else {
        "pub const AVAILABLE: bool = false;\npub static ASSETS: &[Asset] = &[];\n".to_owned()
    };
    fs::write(out_dir.join("webui_assets.rs"), manifest).expect("write webui_assets.rs");
}

fn embedded_manifest() -> String {
    let manifest_dir = env::var("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR");
    let dist = Path::new(&manifest_dir).join("../../../webui/dist");
    let dist = fs::canonicalize(&dist).unwrap_or_else(|_| {
        panic!(
            "webui-assets is enabled but {} is missing; run `npm --prefix webui run build`",
            dist.display()
        )
    });
    println!("cargo:rerun-if-changed={}", dist.display());

    let index = dist.join("index.html");
    if !index.is_file() {
        panic!("webui-assets is enabled but {} is missing", index.display());
    }
    let assets_dir = dist.join("assets");
    let mut files = Vec::new();
    collect_files(&assets_dir, &mut files);
    if files.is_empty() {
        panic!(
            "webui-assets is enabled but {} holds no files",
            assets_dir.display()
        );
    }

    // Exact URLs only. Sorting keeps the generated source byte-identical for an identical dist.
    let mut entries: Vec<(String, PathBuf)> = vec![
        ("/".to_owned(), index.clone()),
        ("/index.html".to_owned(), index.clone()),
    ];
    for file in files {
        let rel = file.strip_prefix(&dist).expect("walked from dist");
        let url = format!(
            "/{}",
            rel.to_str()
                .expect("dist paths are UTF-8")
                .replace('\\', "/")
        );
        entries.push((url, file));
    }
    entries.sort();

    let html = fs::read_to_string(&index).expect("read index.html");
    for reference in asset_references(&html) {
        if !entries.iter().any(|(url, _)| url == reference) {
            panic!(
                "webui-assets: index.html references {reference} which is not in {}",
                assets_dir.display()
            );
        }
    }

    let mut out =
        String::from("pub const AVAILABLE: bool = true;\npub static ASSETS: &[Asset] = &[\n");
    for (url, path) in &entries {
        println!("cargo:rerun-if-changed={}", path.display());
        out.push_str(&format!(
            "    Asset {{ url: {url:?}, content_type: {:?}, body: include_bytes!({:?}) }},\n",
            content_type(path),
            path.display().to_string(),
        ));
    }
    out.push_str("];\n");
    out
}

fn collect_files(dir: &Path, files: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries
        .map(|e| e.expect("read dist entry").path())
        .collect();
    paths.sort();
    for path in paths {
        println!("cargo:rerun-if-changed={}", path.display());
        if path.is_dir() {
            collect_files(&path, files);
        } else if path.is_file() {
            files.push(path);
        } else {
            panic!(
                "webui-assets: {} is neither a file nor a directory",
                path.display()
            );
        }
    }
}

/// Every quoted `/assets/...` value in the entry document. Vite emits its references as quoted attributes.
fn asset_references(html: &str) -> impl Iterator<Item = &str> {
    html.split(['"', '\''])
        .filter(|s| s.starts_with("/assets/"))
}

fn content_type(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        _ => "application/octet-stream",
    }
}
