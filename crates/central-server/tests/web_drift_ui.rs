use std::path::PathBuf;

fn dist_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("web/dist")
}

#[test]
fn dist_bundle_wires_drift_endpoints_and_omits_legacy_office_and_cdn() {
    let html =
        std::fs::read_to_string(dist_dir().join("index.html")).expect("read dist/index.html");
    let css = std::fs::read_to_string(dist_dir().join("assets/app.css"))
        .expect("read dist/assets/app.css");
    let js =
        std::fs::read_to_string(dist_dir().join("assets/app.js")).expect("read dist/assets/app.js");

    assert!(html.contains("/app/assets/app.js"), "index loads app.js");
    assert!(html.contains("/app/assets/app.css"), "index loads app.css");
    assert!(!html.contains("<style"), "no inline <style> in index.html");
    assert!(
        !html.contains("http://") && !html.contains("https://"),
        "no external CDN in index.html"
    );
    assert!(!js.contains("office.svg"), "pixel office asset removed");
    assert!(
        css.contains("[data-theme=light]") || css.contains("[data-theme=\"light\"]"),
        "light theme tokens bundled"
    );

    for endpoint in [
        "/drift/check",
        "/drift-policy",
        "/restart",
        "/reverify",
        "/repair",
        "/discard",
    ] {
        assert!(js.contains(endpoint), "bundle missing endpoint {endpoint}");
    }
}
