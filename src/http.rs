//! HTTP clients for the three kinds of peers.
//!
//! None of them follows redirects on its own: a redirect could carry a key or
//! a question to an address the user never configured.

use std::net::SocketAddr;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use bytes::{Bytes, BytesMut};
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::redirect::Policy;
use reqwest::{Client, ClientBuilder, RequestBuilder, Response};
use serde_json::Value;

use crate::urls;

const AGENT: &str = concat!("PaperAgent/", env!("CARGO_PKG_VERSION"));

#[derive(Default)]
pub struct Http {
    lan: OnceLock<Client>,
    web: OnceLock<Client>,
    media: OnceLock<Client>,
    github: OnceLock<Client>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HttpError {
    /// Connecting, sending or reading failed, including time-outs.
    Failed,
    TooLarge,
    NotJson,
}

/// Fails every lookup, so that tests cannot reach the internet.
struct NoNames;

impl Resolve for NoNames {
    fn resolve(&self, _: Name) -> Resolving {
        Box::pin(std::future::ready(Err("offline".into())))
    }
}

fn builder() -> ClientBuilder {
    static PROVIDER: OnceLock<()> = OnceLock::new();
    PROVIDER.get_or_init(|| {
        // The alternative brings post-quantum key exchange but needs CMake and
        // several megabytes more.
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
    Client::builder().user_agent(AGENT).redirect(Policy::none()).pool_idle_timeout(Duration::from_secs(50))
}

/// Online services are reached the way the rest of the desktop does it.
fn proxied(builder: ClientBuilder) -> ClientBuilder {
    if cfg!(not(target_os = "linux")) || crate::proxy::from_environment() {
        return builder;
    }
    builder.proxy(reqwest::Proxy::custom(|_| crate::proxy::current()))
}

impl Http {
    /// A client for tests: only addresses on this computer or in the LAN work.
    pub fn offline() -> Self {
        let none = || builder().no_proxy().dns_resolver(Arc::new(NoNames)).build().expect("HTTP client");
        Self { lan: OnceLock::new(), web: none().into(), media: none().into(), github: none().into() }
    }

    /// Services on this computer or in the LAN; never through a proxy.
    pub fn lan(&self) -> &Client {
        self.lan
            .get_or_init(|| builder().no_proxy().connect_timeout(Duration::from_secs(3)).build().expect("HTTP client"))
    }

    /// Online services; uses the system's proxy settings.
    pub fn web(&self) -> &Client {
        self.web
            .get_or_init(|| proxied(builder()).connect_timeout(Duration::from_secs(6)).build().expect("HTTP client"))
    }

    /// Releases on GitHub, whose downloads are redirected to another host.
    /// What arrives is checked against its published checksum.
    pub fn github(&self) -> &Client {
        self.github.get_or_init(|| {
            let follow = Policy::custom(|attempt| {
                if attempt.previous().len() > 5 || attempt.url().scheme() != "https" {
                    attempt.stop()
                } else {
                    attempt.follow()
                }
            });
            proxied(builder()).redirect(follow).connect_timeout(Duration::from_secs(12)).build().expect("HTTP client")
        })
    }

    /// Public media. Host names must resolve to Internet addresses.
    pub fn media(&self) -> &Client {
        self.media.get_or_init(|| {
            proxied(builder())
                .connect_timeout(Duration::from_secs(7))
                .dns_resolver(Arc::new(PublicOnly))
                .build()
                .expect("HTTP client")
        })
    }
}

struct PublicOnly;

impl Resolve for PublicOnly {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(async move {
            let host = name.as_str().to_string();
            // A proxy on this computer. Addresses of stations never get here
            // with this name.
            if host == "localhost" {
                let local = tokio::net::lookup_host((host.as_str(), 0)).await?.collect::<Vec<_>>();
                return Ok(Box::new(local.into_iter()) as Addrs);
            }
            let found: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), 0)).await?.collect();
            if found.is_empty() || !found.iter().all(|a| urls::media_address_allowed(a.ip())) {
                return Err("host does not resolve to a public address".into());
            }
            Ok(Box::new(found.into_iter()) as Addrs)
        })
    }
}

/// Read a body, giving up as soon as it exceeds `limit`.
pub async fn body(mut response: Response, limit: usize) -> Result<Bytes, HttpError> {
    if response.content_length().is_some_and(|n| n > limit as u64) {
        return Err(HttpError::TooLarge);
    }
    let mut data = BytesMut::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| HttpError::Failed)? {
        if data.len() + chunk.len() > limit {
            return Err(HttpError::TooLarge);
        }
        data.extend_from_slice(&chunk);
    }
    Ok(data.freeze())
}

/// Send a request and read the status with a bounded JSON body. A body that is
/// not JSON is reported as `Value::Null` for errors and refused for success.
pub async fn json(request: RequestBuilder, limit: usize) -> Result<(u16, Value), HttpError> {
    let response = request.send().await.map_err(|_| HttpError::Failed)?;
    let status = response.status();
    let raw = body(response, limit).await?;
    match serde_json::from_slice(&raw) {
        Ok(value) => Ok((status.as_u16(), value)),
        Err(_) if status.is_success() => Err(HttpError::NotJson),
        Err(_) => Ok((status.as_u16(), Value::Null)),
    }
}
