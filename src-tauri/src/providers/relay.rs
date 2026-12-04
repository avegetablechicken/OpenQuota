//! An official usage request, described once so that it can travel two ways: sent by the
//! official provider itself, or handed to a server that sends it as one of its own credentials
//! (CLIProxyAPI's `api-call`). Both ways hand the answer to the same reading.

use std::collections::HashMap;

use reqwest::{blocking::RequestBuilder, header::HeaderValue, StatusCode};

/// Where a relayed request carries the credential's access token. A direct request puts its own
/// token in its place.
pub const RELAYED_TOKEN: &str = "$TOKEN$";

#[derive(Clone, PartialEq, Eq)]
pub struct UpstreamRequest {
    pub method: &'static str,
    pub url: String,
    pub headers: Vec<(&'static str, String)>,
    /// A JSON body, as text.
    pub body: Option<String>,
}

impl UpstreamRequest {
    pub fn get(url: impl Into<String>) -> Self {
        Self {
            method: "GET",
            url: url.into(),
            headers: Vec::new(),
            body: None,
        }
    }

    pub fn post_json(url: impl Into<String>, body: &serde_json::Value) -> Self {
        Self {
            method: "POST",
            url: url.into(),
            headers: vec![("Content-Type", "application/json".into())],
            body: Some(body.to_string()),
        }
    }

    pub fn bearer(self, token: &str) -> Self {
        self.header("Authorization", format!("Bearer {token}"))
    }

    pub fn header(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.headers.push((name, value.into()));
        self
    }

    /// The headers and body on a request the provider sends itself. The method and URL are the
    /// builder's.
    pub fn apply(&self, mut builder: RequestBuilder) -> RequestBuilder {
        for (name, value) in &self.headers {
            match HeaderValue::from_str(value) {
                Ok(mut value) => {
                    if name.eq_ignore_ascii_case("authorization") {
                        value.set_sensitive(true);
                    }
                    builder = builder.header(*name, value);
                }
                // A value that cannot be a header cannot be sent either; leave it out as a
                // malformed header would be refused.
                Err(_) => continue,
            }
        }
        if let Some(body) = &self.body {
            builder = builder.body(body.clone());
        }
        builder
    }
}

/// A direct request carries its own access token, so the Authorization value never reaches a log.
impl std::fmt::Debug for UpstreamRequest {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let headers: Vec<(&str, &str)> = self
            .headers
            .iter()
            .map(|(name, value)| {
                if name.eq_ignore_ascii_case("authorization") {
                    (*name, "<redacted>")
                } else {
                    (*name, value.as_str())
                }
            })
            .collect();
        formatter
            .debug_struct("UpstreamRequest")
            .field("method", &self.method)
            .field("url", &self.url)
            .field("headers", &headers)
            .field("body", &self.body)
            .finish()
    }
}

/// The answer to an [`UpstreamRequest`], however it travelled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpstreamResponse {
    pub status: StatusCode,
    /// Header names in lower case, each with its first value.
    pub headers: HashMap<String, String>,
    pub body: String,
}

impl UpstreamResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .get(&name.to_ascii_lowercase())
            .map(String::as_str)
    }

    /// The body as JSON; null when it is empty or not JSON.
    pub fn json(&self) -> serde_json::Value {
        serde_json::from_str(&self.body).unwrap_or(serde_json::Value::Null)
    }
}

/// Sends one request as a credential and returns its answer, or why the relay could not.
pub type RelaySend<'a> = &'a dyn Fn(&UpstreamRequest) -> Result<UpstreamResponse, String>;

/// An account's reading, as its official provider reads it, from requests a relay sent.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Reading {
    pub plan: Option<String>,
    pub quotas: Vec<crate::models::QuotaWindow>,
    pub value_metrics: Vec<crate::models::ValueMetric>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadingError {
    /// The upstream refused the credential's token. The relay renews its credentials itself,
    /// so the account must be signed in again where the relay keeps it.
    SignInAgain,
    /// The relay or the upstream failed; the message is safe to show.
    Failed(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_direct_request_carries_its_headers_and_hides_its_token() {
        let request = UpstreamRequest::post_json("https://example.test/a", &serde_json::json!({}))
            .bearer("secret")
            .header("Accept", "application/json");
        let built = request
            .apply(reqwest::blocking::Client::new().post(&request.url))
            .build()
            .unwrap();
        let authorization = built.headers().get("authorization").unwrap();
        assert!(authorization.is_sensitive());
        assert_eq!(authorization, "Bearer secret");
        assert_eq!(built.headers()["accept"], "application/json");
        assert_eq!(built.headers()["content-type"], "application/json");
        assert_eq!(built.body().unwrap().as_bytes(), Some(&b"{}"[..]));
        let debug = format!("{request:?}");
        assert!(!debug.contains("secret"));
        assert!(debug.contains("application/json"));
    }
}
