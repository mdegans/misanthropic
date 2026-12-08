//! Who may talk to the backend. It serves the whole prompt (an agent's
//! memory included) and drives the conversation, so only the frontend may,
//! from this machine:
//!
//! - **Host.** A request's `Host` must name this server by a loopback name
//!   (or the bind address) and its port. A page on another site that
//!   rebinds its DNS name to 127.0.0.1 still sends its own name, and is
//!   refused.
//! - **Content type.** Every `POST` must be `application/json`. A
//!   cross-origin JSON request always preflights, so the browser asks the
//!   CORS policy first; a form or `text/plain` "simple" request never gets
//!   through.
//! - **Origin.** CORS grants only the frontend's origins (`--allow-origin`).

use std::net::{IpAddr, SocketAddr};

use axum::{
    body::Body,
    extract::{Request, State},
    http::{header, HeaderValue, Method, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};

/// The origins the frontend is served from by default (`dx serve --port
/// 8080`, as the READMEs say).
pub const DEFAULT_ORIGINS: [&str; 2] =
    ["http://127.0.0.1:8080", "http://localhost:8080"];

/// The `Host` values accepted.
#[derive(Debug, Clone)]
pub struct Guard {
    hosts: Vec<String>,
}

impl Guard {
    /// Accept this server's loopback names, and its bind address, on the
    /// port it is bound to.
    pub fn new(bound: SocketAddr) -> Self {
        let port = bound.port();
        let mut hosts: Vec<String> = ["127.0.0.1", "localhost", "[::1]"]
            .iter()
            .map(|name| format!("{name}:{port}"))
            .collect();
        let ip = match bound.ip() {
            IpAddr::V4(ip) => ip.to_string(),
            IpAddr::V6(ip) => format!("[{ip}]"),
        };
        if !bound.ip().is_unspecified() {
            hosts.push(format!("{ip}:{port}"));
        }
        hosts.dedup();
        Self { hosts }
    }

    fn host_ok(&self, host: Option<&HeaderValue>) -> bool {
        host.and_then(|h| h.to_str().ok()).is_some_and(|h| {
            self.hosts.iter().any(|ok| ok.eq_ignore_ascii_case(h))
        })
    }
}

/// The CORS layer granting only `origins`. Every origin must be a valid
/// header value; `main` checks them when parsing the flag.
pub fn cors(origins: &[HeaderValue]) -> tower_http::cors::CorsLayer {
    tower_http::cors::CorsLayer::new()
        .allow_origin(tower_http::cors::AllowOrigin::list(
            origins.iter().cloned(),
        ))
        .allow_methods([Method::GET, Method::POST, Method::OPTIONS])
        .allow_headers([header::CONTENT_TYPE])
}

/// Refuse a foreign `Host`, and a `POST` that is not JSON.
pub async fn check(
    State(guard): State<Guard>,
    request: Request<Body>,
    next: Next,
) -> Response {
    if !guard.host_ok(request.headers().get(header::HOST)) {
        log::warn!("refused a request for a foreign Host");
        return (
            StatusCode::MISDIRECTED_REQUEST,
            "this server answers only to its own loopback address",
        )
            .into_response();
    }
    if request.method() == Method::POST {
        let json = request
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| {
                v.split(';').next().is_some_and(|t| {
                    t.trim().eq_ignore_ascii_case("application/json")
                })
            });
        if !json {
            return (
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "POST bodies must be application/json",
            )
                .into_response();
        }
    }
    next.run(request).await
}
