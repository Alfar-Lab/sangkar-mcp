//! Serves the bundled dashboard from the compile-time manifest that `build.rs` generates. Nothing is
//! read from disk at runtime, so a request can only ever name a file the build put in the manifest.

include!(concat!(env!("OUT_DIR"), "/webui_assets.rs"));

#[derive(Debug, PartialEq, Eq)]
pub struct Asset {
    pub url: &'static str,
    pub content_type: &'static str,
    pub body: &'static [u8],
}

#[derive(Debug, PartialEq, Eq)]
pub enum Served<'a> {
    /// The build has no bundle. The transport answers 503 instead of a dashboard that cannot load.
    Unavailable,
    Found(&'a Asset),
    NotFound,
}

/// `path` is the raw origin-form path without the query. The transport strips the query first.
#[must_use]
pub fn serve(path: &str) -> Served<'static> {
    serve_from(AVAILABLE, ASSETS, path)
}

/// Exact string match only. No prefix, normalisation, or decoding, so `..` and `//` never resolve.
fn serve_from<'a>(available: bool, manifest: &'a [Asset], path: &str) -> Served<'a> {
    if !available {
        return Served::Unavailable;
    }
    manifest
        .iter()
        .find(|asset| asset.url == path)
        .map_or(Served::NotFound, Served::Found)
}

#[cfg(test)]
mod tests {
    use super::*;

    static SYNTHETIC: [Asset; 1] = [Asset {
        url: "/assets/app.js",
        content_type: "text/javascript; charset=utf-8",
        body: b"x",
    }];

    #[test]
    fn unavailable_build_serves_nothing() {
        assert_eq!(serve_from(false, &SYNTHETIC, "/"), Served::Unavailable);
        assert_eq!(
            serve_from(false, &SYNTHETIC, "/assets/app.js"),
            Served::Unavailable
        );
    }

    #[test]
    fn only_exact_manifest_urls_resolve() {
        let Served::Found(asset) = serve_from(true, &SYNTHETIC, "/assets/app.js") else {
            panic!("manifest URL must resolve");
        };
        assert_eq!(asset.content_type, "text/javascript; charset=utf-8");
        for path in [
            "/assets/../assets/app.js",
            "/assets//app.js",
            "/assets/app.js/",
            "/assets/app.js?v=1",
            "/assets/APP.js",
            "/../Cargo.toml",
            "assets/app.js",
            "",
        ] {
            assert_eq!(
                serve_from(true, &SYNTHETIC, path),
                Served::NotFound,
                "{path}"
            );
        }
    }

    #[cfg(not(feature = "webui-assets"))]
    #[test]
    fn default_build_signals_unavailable() {
        assert_eq!(serve("/"), Served::Unavailable);
    }

    #[cfg(feature = "webui-assets")]
    #[test]
    fn bundled_manifest_serves_index_and_its_assets() {
        let Served::Found(index) = serve("/") else {
            panic!("index must be bundled")
        };
        assert_eq!(index.content_type, "text/html; charset=utf-8");
        let html = std::str::from_utf8(index.body).expect("index is UTF-8");
        assert!(html.contains("/assets/"), "index references bundled assets");
        for asset in ASSETS.iter().filter(|a| a.url.starts_with("/assets/")) {
            assert!(
                matches!(serve(asset.url), Served::Found(_)),
                "{}",
                asset.url
            );
        }
    }
}
