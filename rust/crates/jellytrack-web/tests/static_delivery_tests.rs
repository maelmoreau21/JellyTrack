//! Delivery of the bundled interface: compression, revalidation, page fallback, headers.

#![allow(clippy::unwrap_used, clippy::panic)]

#[path = "support/client.rs"]
mod client;

use std::io::Read as _;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::header::{
    ACCEPT_ENCODING, ALLOW, CACHE_CONTROL, CONTENT_ENCODING, CONTENT_TYPE, ETAG, IF_NONE_MATCH,
};
use axum::http::{HeaderMap, Method, Request, StatusCode};
use axum::middleware::from_fn;
use axum::routing::get;
use flate2::read::GzDecoder;
use jellytrack_web::compression::compress_api_middleware;
use tower::ServiceExt as _;

use client::Client;

async fn call(
    router: &Router,
    method: Method,
    uri: &str,
    encoding: &str,
    etag: &str,
) -> (StatusCode, HeaderMap, Vec<u8>) {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header(ACCEPT_ENCODING, encoding)
        .header(IF_NONE_MATCH, etag)
        .body(Body::empty())
        .unwrap();
    let response = router.clone().oneshot(request).await.unwrap();
    let (status, headers) = (response.status(), response.headers().clone());
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    (status, headers, body.to_vec())
}

fn unzip(data: &[u8]) -> Vec<u8> {
    let mut plain = Vec::new();
    GzDecoder::new(data).read_to_end(&mut plain).unwrap();
    plain
}

/// Every file named by the entry page, which must not contain any inline script.
fn page_files(html: &str) -> Vec<&str> {
    for script in html.split("<script").skip(1) {
        let (attributes, rest) = script.split_once('>').unwrap();
        assert!(attributes.contains("src="), "inline script: {attributes}");
        assert!(rest.trim_start().starts_with("</script>"), "inline script");
    }
    let mut files = Vec::new();
    for attribute in ["src=\"", "href=\""] {
        files.extend(
            html.split(attribute)
                .skip(1)
                .map(|rest| rest.split('"').next().unwrap()),
        );
    }
    files.retain(|file| file.starts_with('/') && file.len() > 1);
    files
}

#[tokio::test]
async fn pages_and_their_files_are_delivered_compressed_and_revalidated() {
    let router = Client::sqlite().await.router;

    // Pages with a dot in their name are still pages.
    for page in [
        "/",
        "/users/123",
        "/media/artist/Daft.Punk",
        "/settings/plugin/security",
    ] {
        let (status, headers, body) = call(&router, Method::GET, page, "gzip", "").await;
        assert_eq!(status, StatusCode::OK, "{page}");
        assert!(
            headers[CONTENT_TYPE]
                .to_str()
                .unwrap()
                .starts_with("text/html")
        );
        assert!(!headers.contains_key(CONTENT_ENCODING) && !headers.contains_key(ETAG));
        assert!(
            String::from_utf8(body).unwrap().contains("JellyTrack"),
            "{page}"
        );
    }
    for missing in ["/assets/not-found.js", "/_app/missing-module.js"] {
        let (status, _, body) = call(&router, Method::GET, missing, "", "").await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{missing}");
        assert!(
            !String::from_utf8(body).unwrap().contains("<html"),
            "{missing}"
        );
    }

    let (_, _, page) = call(&router, Method::GET, "/", "", "").await;
    let page = String::from_utf8(page).unwrap();
    let files = page_files(&page);
    assert!(files.iter().any(|file| file.contains(".js")), "{page}");
    for file in files.into_iter().chain(["/assets/messages/fr.json"]) {
        let (status, headers, plain) =
            call(&router, Method::GET, file, "gzip;q=0, *;q=1", "").await;
        assert_eq!(status, StatusCode::OK, "{file}");
        assert!(!headers.contains_key(CONTENT_ENCODING), "{file}");
        let Some(plain_tag) = headers.get(ETAG) else {
            continue; // Images are sent as they are.
        };

        let (_, headers, packed) = call(&router, Method::GET, file, "gzip", "").await;
        let tag = headers[ETAG].to_str().unwrap();
        let compressed = headers.contains_key(CONTENT_ENCODING);
        assert_eq!(tag != plain_tag, compressed, "{file}");
        if compressed {
            assert!(packed.len() < plain.len(), "{file}");
            assert!(unzip(&packed) == plain, "{file}");
        }
        for sent in [
            tag.to_owned(),
            format!("W/{tag}"),
            format!("\"old\", {tag}"),
        ] {
            let (status, headers, body) = call(&router, Method::GET, file, "gzip", &sent).await;
            assert_eq!(
                (status, body.len()),
                (StatusCode::NOT_MODIFIED, 0),
                "{file} {sent}"
            );
            assert!(headers.contains_key(CACHE_CONTROL), "{file}");
        }
        // The compressed tag does not validate the plain file.
        if compressed {
            let (status, _, body) = call(&router, Method::GET, file, "", tag).await;
            assert!(status == StatusCode::OK && body == plain, "{file}");
        }
        let (status, _, body) = call(&router, Method::HEAD, file, "gzip", "").await;
        assert_eq!((status, body.len()), (StatusCode::OK, 0), "{file}");
    }
}

/// A plugin set up with the address of a page must not believe that its events are saved.
#[tokio::test]
async fn pages_refuse_plugin_events_and_name_the_right_address() {
    let router = Client::sqlite().await.router;
    for page in ["/", "/dashboard", "/settings/plugin"] {
        let (status, headers, body) = call(&router, Method::POST, page, "", "").await;
        assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED, "{page}");
        assert_eq!(headers[ALLOW], "GET, HEAD");
        assert!(
            String::from_utf8(body)
                .unwrap()
                .contains("/api/plugin/events")
        );
    }
    for address in ["/api/plugin/events", "/api/webhook/jellyfin"] {
        let (status, _, body) = call(&router, Method::GET, address, "", "").await;
        assert_eq!(status, StatusCode::OK, "{address}");
        assert!(
            String::from_utf8(body)
                .unwrap()
                .contains(r#""endpoint":"/api/plugin/events""#)
        );
        let (status, _, _) = call(&router, Method::OPTIONS, address, "", "").await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{address}");
    }
}

#[tokio::test]
async fn compression_never_changes_an_answer() {
    const LARGE: usize = (64 << 20) + 10;
    let answer = |status: StatusCode, size: usize| {
        get(move || async move {
            let headers = [
                (CONTENT_TYPE, "application/json"),
                (CACHE_CONTROL, "no-store"),
            ];
            (status, headers, vec![b' '; size])
        })
    };
    let router = Router::new()
        .route("/api/history", answer(StatusCode::OK, 100_000))
        .route("/api/large", answer(StatusCode::OK, LARGE))
        .route("/api/refused", answer(StatusCode::UNAUTHORIZED, 100_000))
        .route("/api/logs/export", answer(StatusCode::OK, 100_000))
        .layer(from_fn(compress_api_middleware));
    for (uri, encoding, status, size, compressed) in [
        ("/api/history", "gzip", StatusCode::OK, 100_000, true),
        ("/api/history", "gzip;q=0", StatusCode::OK, 100_000, false),
        ("/api/large", "gzip", StatusCode::OK, LARGE, true),
        (
            "/api/refused",
            "gzip",
            StatusCode::UNAUTHORIZED,
            100_000,
            false,
        ),
        ("/api/logs/export", "gzip", StatusCode::OK, 100_000, false),
    ] {
        let (got, headers, mut body) = call(&router, Method::GET, uri, encoding, "").await;
        assert_eq!(got, status, "{uri}");
        assert_eq!(headers[CACHE_CONTROL], "no-store", "{uri}");
        assert_eq!(headers.contains_key(CONTENT_ENCODING), compressed, "{uri}");
        if compressed {
            body = unzip(&body);
        }
        assert_eq!(body.len(), size, "{uri}");
    }
}
