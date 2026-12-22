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
    let mut rest = html.as_str();
    while let Some(start) = rest.to_ascii_lowercase().find("<script") {
        let after = &rest[start..];
        let end = after.find('>').expect("unclosed <script tag in index.html");
        let open_tag = &after[..=end].to_ascii_lowercase();
        assert!(
            open_tag.contains("src="),
            "inline <script> without src= found in index.html: {open_tag}"
        );
        rest = &after[end + 1..];
    }
    assert!(
        !html.contains("http://") && !html.contains("https://"),
        "no external CDN in index.html"
    );
    assert!(!html.contains("Văn phòng"), "legacy office text removed from index.html");
    assert!(!js.contains("office.svg"), "pixel office asset removed");
    assert!(!js.contains("Văn phòng"), "legacy office text removed from app.js");
    for forbidden in [
        "data-scroll-locked",
        "block-interactivity",
        "with-scroll-bars-hidden",
        "styleSheet.cssText",
        "react-style-singleton",
        "react-remove-scroll",
    ] {
        assert!(
            !js.contains(forbidden),
            "runtime style-injection library marker {forbidden} must not enter app.js under strict CSP"
        );
    }
    // React 19's own react-dom runtime contains one createElement("style") inside its
    // unused data-precedence stylesheet hoisting branch; any additional occurrence
    // indicates a third-party runtime style injector (e.g., react-style-singleton).
    for (idx, _) in js.match_indices("createElement(\"style\")") {
        let start = idx.saturating_sub(200);
        let ctx = &js[start..idx];
        assert!(
            ctx.contains("data-precedence"),
            "unexpected runtime createElement(\"style\") outside React 19 data-precedence branch: {ctx}"
        );
    }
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
