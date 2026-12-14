//! Serving the React terminal's built files, as Flask's SPA fallback did.
//!
//! The host answers only what it can answer exactly as Flask would: the root
//! document, files that exist under the build folder, and the 404 for a
//! missing file under `assets/` or `fonts/`. A client-side route such as
//! `/trade/scalper` may share its path with a Flask route, so it still goes to
//! Flask, whose fallback serves the same document.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use bytes::Bytes;
use http::header::{
    CACHE_CONTROL, CONTENT_LENGTH, CONTENT_SECURITY_POLICY, CONTENT_TYPE, ETAG, IF_MODIFIED_SINCE,
    IF_NONE_MATCH, LAST_MODIFIED, REFERRER_POLICY, X_CONTENT_TYPE_OPTIONS, X_FRAME_OPTIONS,
    X_XSS_PROTECTION,
};
use http::{HeaderMap, HeaderValue, Method, Response, StatusCode};
use regex::Regex;

/// Paths Flask keeps for its API; the host never answers them.
const API_PREFIXES: [&str; 3] = ["/api/", "/ft-api/", "/v1/"];

/// Build folders whose missing files get a 404, never the document.
const STATIC_PREFIXES: [&str; 2] = ["assets/", "fonts/"];

/// The body Flask's `jsonify` writes for the fallback's 404.
pub const NOT_FOUND_BODY: &str = "{\"message\":\"Not found\",\"status\":\"error\"}\n";

/// The policy Flask sends, in its order; the nonce joins `script-src`.
const CSP_DIRECTIVES: [(&str, &str); 9] = [
    ("default-src", "'self'"),
    ("script-src", "'self' 'strict-dynamic'"),
    ("style-src", "'self' 'unsafe-inline'"),
    ("img-src", "'self' data: https:"),
    ("connect-src", "'self' ws: wss: http: https:"),
    ("frame-ancestors", "'none'"),
    ("base-uri", "'self'"),
    ("form-action", "'self'"),
    ("report-uri", "/csp-report"),
];

/// What the host does with one request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    /// The document, with a fresh nonce.
    Index,
    /// A file under the build folder.
    File(PathBuf),
    /// A missing file under `assets/` or `fonts/`.
    Missing,
    /// Anything else, for Flask.
    Pass,
}

/// The React terminal's build folder.
#[derive(Debug, Clone)]
pub struct Terminal {
    root: PathBuf,
    index: PathBuf,
    script_tag: Regex,
}

impl Terminal {
    /// Opens a build folder, or returns `None` when it has no `index.html`
    /// (Flask then serves the API only, and so does the host).
    pub fn open(dist: &Path) -> Option<Self> {
        let root = dist.canonicalize().ok()?;
        let index = root.join("index.html");
        if !index.is_file() {
            return None;
        }
        Some(Self {
            root,
            index,
            // An opening <script tag without a nonce= attribute, as csp.py matches it.
            script_tag: Regex::new(r"(?i)<script(?:[^>]*\bnonce=)?").ok()?,
        })
    }

    /// The build folder, resolved.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Decides who answers a request.
    pub fn route(&self, method: &Method, raw_path: &str) -> Route {
        if method != Method::GET && method != Method::HEAD {
            return Route::Pass;
        }
        if API_PREFIXES
            .iter()
            .any(|prefix| raw_path.starts_with(prefix))
        {
            return Route::Pass;
        }
        let Some(path) = percent_decode(raw_path) else {
            return Route::Pass;
        };
        let Some(path) = path.strip_prefix('/') else {
            return Route::Pass;
        };
        if path.is_empty() {
            return Route::Index;
        }
        if let Some(file) = self.resolve(path) {
            let single = file.parent() == Some(self.root.as_path());
            let is_index = file
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.to_lowercase() == "index.html");
            return if single && is_index {
                Route::Index
            } else {
                Route::File(file)
            };
        }
        if STATIC_PREFIXES
            .iter()
            .any(|prefix| path.starts_with(prefix))
        {
            return Route::Missing;
        }
        Route::Pass
    }

    /// An existing file inside the build folder, refusing anything that
    /// could leave it, as werkzeug's `safe_join` does.
    fn resolve(&self, path: &str) -> Option<PathBuf> {
        let mut joined = self.root.clone();
        for part in path.split('/') {
            if part.is_empty() || part == "." {
                continue;
            }
            if part == ".." || part.contains('\\') || part.contains(':') || part.contains('\0') {
                return None;
            }
            joined.push(part);
        }
        let resolved = joined.canonicalize().ok()?;
        (resolved.is_file() && resolved.starts_with(&self.root) && resolved != self.root)
            .then_some(resolved)
    }

    /// The document with `nonce` on every script tag that has none.
    pub fn index_html(&self, nonce: &str) -> std::io::Result<String> {
        let html = std::fs::read_to_string(&self.index)?;
        Ok(self.inject_nonce(&html, nonce))
    }

    fn inject_nonce(&self, html: &str, nonce: &str) -> String {
        let replacement = format!("<script nonce=\"{nonce}\"");
        self.script_tag
            .replace_all(html, |found: &regex::Captures<'_>| {
                let tag = &found[0];
                if tag.len() > "<script".len() {
                    // Already carries a nonce; leave it as it is.
                    tag.to_owned()
                } else {
                    replacement.clone()
                }
            })
            .into_owned()
    }
}

/// A fresh nonce: 16 random bytes in URL-safe base64, like `secrets.token_urlsafe(16)`.
pub fn nonce() -> std::io::Result<String> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes).map_err(std::io::Error::other)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

/// The CSP header value Flask builds for a nonce.
pub fn csp(nonce: &str) -> String {
    CSP_DIRECTIVES
        .iter()
        .map(|(name, sources)| {
            if *name == "script-src" {
                format!("{name} {sources} 'nonce-{nonce}'")
            } else {
                format!("{name} {sources}")
            }
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// The headers Flask's `after_request` hook adds to every response.
pub fn add_security_headers(headers: &mut HeaderMap, nonce: &str) {
    let fixed = [
        (X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (X_FRAME_OPTIONS, "DENY"),
        (X_XSS_PROTECTION, "1; mode=block"),
        (REFERRER_POLICY, "strict-origin-when-cross-origin"),
    ];
    for (name, value) in fixed {
        headers
            .entry(name)
            .or_insert(HeaderValue::from_static(value));
    }
    headers
        .entry("permissions-policy")
        .or_insert(HeaderValue::from_static(
            "camera=(), microphone=(self), geolocation=()",
        ));
    if let Ok(value) = HeaderValue::from_str(&csp(nonce)) {
        headers.entry(CONTENT_SECURITY_POLICY).or_insert(value);
    }
}

/// The media type Python's `mimetypes` gives a file, with the charset Flask adds to text.
pub fn content_type(path: &Path) -> &'static str {
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    match extension.as_str() {
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "html" | "htm" => "text/html; charset=utf-8",
        "svg" => "image/svg+xml; charset=utf-8",
        "txt" => "text/plain; charset=utf-8",
        "json" | "map" => "application/json",
        "webmanifest" => "application/manifest+json",
        "wasm" => "application/wasm",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "ico" => "image/vnd.microsoft.icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        _ => "application/octet-stream",
    }
}

/// A response for a file, answering `If-None-Match` and `If-Modified-Since`
/// with 304 as Flask's `send_from_directory` does.
pub fn file_response(
    path: &Path,
    method: &Method,
    request: &HeaderMap,
) -> std::io::Result<Response<Bytes>> {
    let metadata = std::fs::metadata(path)?;
    let modified = metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH);
    let seconds = modified
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|age| age.as_secs())
        .unwrap_or_default();
    let etag = format!("\"{seconds}-{}\"", metadata.len());
    let last_modified = httpdate::fmt_http_date(modified);

    let not_modified = match request.get(IF_NONE_MATCH).and_then(|v| v.to_str().ok()) {
        Some(tags) => tags
            .split(',')
            .map(|tag| tag.trim().trim_start_matches("W/"))
            .any(|tag| tag == etag || tag == "*"),
        None => request
            .get(IF_MODIFIED_SINCE)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| httpdate::parse_http_date(v).ok())
            .and_then(|since| since.duration_since(SystemTime::UNIX_EPOCH).ok())
            .is_some_and(|since| since.as_secs() >= seconds),
    };

    let mut builder = Response::builder()
        .header(CACHE_CONTROL, "no-cache")
        .header(ETAG, &etag);
    if not_modified {
        builder = builder.status(StatusCode::NOT_MODIFIED);
        return builder.body(Bytes::new()).map_err(std::io::Error::other);
    }
    let body = if method == Method::HEAD {
        Bytes::new()
    } else {
        Bytes::from(std::fs::read(path)?)
    };
    builder
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, content_type(path))
        .header(CONTENT_LENGTH, metadata.len())
        .header(LAST_MODIFIED, last_modified)
        .body(body)
        .map_err(std::io::Error::other)
}

/// The fallback's JSON 404.
pub fn not_found() -> Response<Bytes> {
    let mut response = Response::new(Bytes::from_static(NOT_FOUND_BODY.as_bytes()));
    *response.status_mut() = StatusCode::NOT_FOUND;
    response
        .headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    response
}

/// The document response.
pub fn index_response(html: String, method: &Method) -> Response<Bytes> {
    let length = html.len();
    let body = if method == Method::HEAD {
        Bytes::new()
    } else {
        Bytes::from(html)
    };
    let mut response = Response::new(body);
    let headers = response.headers_mut();
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    headers.insert(CONTENT_LENGTH, HeaderValue::from(length));
    response
}

/// Decodes `%XX` escapes; `None` for a bad escape or text that is not UTF-8.
fn percent_decode(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = raw.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build() -> (tempfile::TempDir, Terminal) {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(dir.path().join("assets")).expect("assets");
        std::fs::write(
            dir.path().join("index.html"),
            "<html><script type=\"module\" src=\"/assets/a.js\"></script><SCRIPT nonce=\"x\"></SCRIPT></html>",
        )
        .expect("index");
        std::fs::write(dir.path().join("assets/a.js"), "x").expect("asset");
        std::fs::write(dir.path().join("favicon.svg"), "<svg/>").expect("icon");
        let terminal = Terminal::open(dir.path()).expect("open");
        (dir, terminal)
    }

    #[test]
    fn routes_like_the_flask_fallback() {
        let (_dir, terminal) = build();
        let get = Method::GET;
        assert_eq!(terminal.route(&get, "/"), Route::Index);
        assert_eq!(terminal.route(&get, "/index.html"), Route::Index);
        // Found only where names ignore case; elsewhere Flask's own
        // fallback answers it with the same document.
        assert!(matches!(
            terminal.route(&get, "/INDEX.HTML"),
            Route::Index | Route::Pass
        ));
        assert!(matches!(
            terminal.route(&get, "/assets/a.js"),
            Route::File(_)
        ));
        assert!(matches!(
            terminal.route(&get, "/assets%2Fa.js"),
            Route::File(_)
        ));
        assert!(matches!(
            terminal.route(&get, "/favicon.svg"),
            Route::File(_)
        ));
        assert_eq!(terminal.route(&get, "/assets/gone.js"), Route::Missing);
        assert_eq!(terminal.route(&get, "/fonts/gone.woff2"), Route::Missing);
        assert_eq!(terminal.route(&get, "/trade/scalper"), Route::Pass);
        assert_eq!(terminal.route(&get, "/api/v1/ping"), Route::Pass);
        assert_eq!(terminal.route(&get, "/v1/auth/status"), Route::Pass);
        assert_eq!(terminal.route(&get, "/ft-api/v1/x"), Route::Pass);
        assert_eq!(terminal.route(&Method::POST, "/"), Route::Pass);
        assert_eq!(terminal.route(&Method::HEAD, "/"), Route::Index);
    }

    #[test]
    fn never_leaves_the_build_folder() {
        let (dir, terminal) = build();
        std::fs::write(dir.path().join("../outside.txt"), "no").ok();
        let get = Method::GET;
        for path in [
            "/../outside.txt",
            "/assets/../../outside.txt",
            "/%2e%2e/outside.txt",
            "/assets/..%2f..%2foutside.txt",
            "/assets\\a.js",
            "/assets/%00",
            "/%zz",
        ] {
            assert!(
                !matches!(terminal.route(&get, path), Route::File(_) | Route::Index),
                "{path} must not be served"
            );
        }
    }

    #[test]
    fn nonce_joins_every_script_without_one() {
        let (_dir, terminal) = build();
        let fresh = nonce().expect("nonce");
        let html = terminal.index_html(&fresh).expect("html");
        assert_eq!(
            html,
            format!(
                "<html><script nonce=\"{fresh}\" type=\"module\" src=\"/assets/a.js\"></script><SCRIPT nonce=\"x\"></SCRIPT></html>"
            )
        );
    }

    #[test]
    fn csp_matches_flask() {
        let first = nonce().expect("nonce");
        assert_eq!(
            csp(&first),
            format!(
                "default-src 'self'; script-src 'self' 'strict-dynamic' 'nonce-{first}'; style-src 'self' 'unsafe-inline'; img-src 'self' data: https:; connect-src 'self' ws: wss: http: https:; frame-ancestors 'none'; base-uri 'self'; form-action 'self'; report-uri /csp-report"
            )
        );
        assert_eq!(first.len(), 22);
        assert_ne!(first, nonce().expect("nonce"));
    }

    #[test]
    fn files_answer_conditional_requests() {
        let (dir, _terminal) = build();
        let path = dir.path().join("assets/a.js");
        let first = file_response(&path, &Method::GET, &HeaderMap::new()).expect("file");
        assert_eq!(first.status(), StatusCode::OK);
        assert_eq!(
            first.headers()[CONTENT_TYPE],
            "text/javascript; charset=utf-8"
        );
        assert_eq!(first.headers()[CACHE_CONTROL], "no-cache");
        assert_eq!(first.body().as_ref(), b"x");
        let mut again = HeaderMap::new();
        again.insert(IF_NONE_MATCH, first.headers()[ETAG].clone());
        let second = file_response(&path, &Method::GET, &again).expect("file");
        assert_eq!(second.status(), StatusCode::NOT_MODIFIED);
        let head = file_response(&path, &Method::HEAD, &HeaderMap::new()).expect("file");
        assert!(head.body().is_empty());
        assert_eq!(head.headers()[CONTENT_LENGTH], "1");
    }
}
