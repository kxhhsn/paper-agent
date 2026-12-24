//! Address rules for every kind of endpoint a user can configure.

use std::net::IpAddr;

use crate::util::{Fail, Res, is_fake_ip, is_public_ip, is_token};

/// The pieces of an absolute URL, split without normalising anything.
pub struct Parts<'a> {
    pub scheme: String,
    pub netloc: &'a str,
    pub path: &'a str,
    pub query: Option<&'a str>,
    pub fragment: Option<&'a str>,
}

impl<'a> Parts<'a> {
    pub fn split(url: &'a str) -> Option<Self> {
        let (scheme, rest) = url.split_once("://")?;
        let (rest, fragment) = match rest.split_once('#') {
            Some((a, b)) => (a, Some(b)),
            None => (rest, None),
        };
        let (rest, query) = match rest.split_once('?') {
            Some((a, b)) => (a, Some(b)),
            None => (rest, None),
        };
        let cut = rest.find('/').unwrap_or(rest.len());
        Some(Self { scheme: scheme.to_ascii_lowercase(), netloc: &rest[..cut], path: &rest[cut..], query, fragment })
    }

    pub fn has_user(&self) -> bool {
        self.netloc.contains('@')
    }

    /// Host in lower case without brackets, or `None` when the port is invalid.
    pub fn host_port(&self) -> Option<(String, Option<u16>)> {
        let host = self.netloc.rsplit_once('@').map_or(self.netloc, |(_, h)| h);
        let (name, port) = if let Some(rest) = host.strip_prefix('[') {
            let (name, tail) = rest.split_once(']')?;
            (name, tail.strip_prefix(':').or(tail.is_empty().then_some(""))?)
        } else {
            host.split_once(':').unwrap_or((host, ""))
        };
        let port = match port {
            "" => None,
            digits if digits.bytes().all(|b| b.is_ascii_digit()) => Some(digits.parse().ok()?),
            _ => return None,
        };
        (!name.is_empty()).then(|| (name.to_ascii_lowercase(), port))
    }

    pub fn host(&self) -> Option<String> {
        self.host_port().map(|(host, _)| host)
    }
}

/// Base address of the local Ollama or quote service.
pub fn plain_base(value: &str) -> Res<String> {
    let trimmed = value.trim();
    if value.chars().count() > 500 {
        return Err(Fail::Input("接口地址无效。".into()));
    }
    let valid = Parts::split(trimmed).is_some_and(|p| {
        matches!(p.scheme.as_str(), "http" | "https")
            && p.host().is_some()
            && !p.has_user()
            && p.query.is_none_or(str::is_empty)
            && p.fragment.is_none_or(str::is_empty)
            && !trimmed.contains(char::is_whitespace)
    });
    if !valid {
        return Err(Fail::Input("接口地址必须是 HTTP 或 HTTPS 基础地址，不能包含账号、密钥或查询参数。".into()));
    }
    Ok(trimmed.trim_end_matches('/').to_string())
}

/// Base address of an online AI provider. A pasted full endpoint is shortened.
pub fn online_base(value: &str) -> Res<String> {
    let bad = || {
        Fail::Input(
            "请填写有效的 AI 服务地址。公网服务须使用 HTTPS，自己网络里的可以用 HTTP；不要包含账号、参数或密钥。"
                .into(),
        )
    };
    let mut value = value.trim().trim_end_matches('/');
    for suffix in ["/chat/completions", "/audio/transcriptions", "/audio/speech", "/models"] {
        if let Some(short) = value.strip_suffix(suffix) {
            value = short.trim_end_matches('/');
            break;
        }
    }
    if !is_token(value, 500) || value.contains(['\\', '?', '#']) {
        return Err(bad());
    }
    let parts = Parts::split(value).ok_or_else(bad)?;
    let (_, port) = parts.host_port().ok_or_else(bad)?;
    if parts.has_user()
        || port == Some(0)
        || parts.netloc.ends_with(':')
        || parts.netloc.contains('%')
        || !(parts.scheme == "https" || (parts.scheme == "http" && is_own_network(value)))
    {
        return Err(bad());
    }
    Ok(format!("{}://{}{}", parts.scheme, parts.netloc.to_ascii_lowercase(), parts.path))
}

/// Address of a radio station or of a file on a music server.
pub fn stream(value: &str) -> Res<String> {
    let value = value.trim();
    let bad = || Fail::Input("请填写电台或音频的完整网址，以 http:// 或 https:// 开头。".into());
    let parts = Parts::split(value).ok_or_else(bad)?;
    let known = matches!(parts.scheme.as_str(), "http" | "https");
    if !known
        || value.chars().count() > 3000
        || parts.host_port().is_none_or(|(_, port)| port == Some(0))
        || parts.has_user()
        || value.chars().any(|c| c.is_whitespace() || c.is_control() || c == '\\')
    {
        return Err(bad());
    }
    Ok(value.split('#').next().unwrap_or(value).to_string())
}

/// Whether an address belongs to this computer or the network at home, as far
/// as its name tells.
pub fn is_own_network(address: &str) -> bool {
    let Some(host) = Parts::split(address).and_then(|p| p.host()) else { return false };
    let host = host.trim_end_matches('.');
    match host.parse::<IpAddr>() {
        Ok(ip) => !is_public_ip(ip),
        Err(_) => {
            !host.contains('.')
                || [".local", ".localhost", ".internal", ".lan", ".home.arpa"].iter().any(|s| host.ends_with(s))
        }
    }
}

/// Whether a media host may be contacted at this resolved address.
///
/// Local proxies in fake-IP mode answer with 198.18.0.0/15, which never belongs
/// to a LAN service, so those answers are accepted as well.
pub fn media_address_allowed(ip: IpAddr) -> bool {
    is_public_ip(ip) || is_fake_ip(ip)
}

/// Address of an MCP service. Its query may hold the key the service gave to
/// the user, as with several map services.
pub fn service(value: &str) -> Res<String> {
    let value = value.trim();
    let bad = || Fail::Mcp("请填写服务的完整网址，以 https:// 开头；自己网络里的服务可以用 http://。".into());
    let parts = Parts::split(value).ok_or_else(bad)?;
    let (_, port) = parts.host_port().ok_or_else(bad)?;
    if !is_token(value, 2000) || value.contains('\\') || parts.has_user() || port == Some(0) {
        return Err(bad());
    }
    match parts.scheme.as_str() {
        "https" => {}
        "http" if is_own_network(value) => {}
        "http" => return Err(Fail::Mcp("公网上的服务须使用 https://，否则密钥会被别人看到。".into())),
        _ => return Err(bad()),
    }
    Ok(value.split('#').next().unwrap_or(value).to_string())
}

/// A user's own endpoint; it may live anywhere they choose.
pub fn custom_query(value: &str) -> Res<()> {
    let ok = Parts::split(value).is_some_and(|p| {
        matches!(p.scheme.as_str(), "http" | "https")
            && p.host().is_some()
            && !p.has_user()
            && p.fragment.is_none_or(str::is_empty)
    });
    if ok {
        Ok(())
    } else {
        Err(Fail::Input("接口网址必须是 HTTP 或 HTTPS 地址，不能包含账号或片段。".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stations_and_networks() {
        for ok in [
            "http://1.2.3.4:8000/live",
            " https://a.b/x.m3u8?format=aac ",
            "http://192.168.1.5:8000/;",
            "http://nas:4533/x#y",
        ] {
            assert!(stream(ok).is_ok(), "{ok}");
        }
        for bad in ["", "ftp://a.b/", "http://u:p@a.b/", "http://", "http://a b/", "a.b/live", "http://a.b:0/"] {
            assert!(stream(bad).is_err(), "{bad}");
        }
        assert_eq!(stream("http://a.b/x#y").unwrap(), "http://a.b/x");
        for own in
            ["http://192.168.1.5/", "http://nas:4533", "http://music.local/", "http://127.0.0.1:1/", "http://[::1]/"]
        {
            assert!(is_own_network(own), "{own}");
        }
        for far in ["http://example.org/", "https://8.8.8.8/"] {
            assert!(!is_own_network(far), "{far}");
        }
    }

    #[test]
    fn services_in_the_own_network_may_use_plain_http() {
        assert_eq!(online_base("http://192.168.1.20:8080/v1/").unwrap(), "http://192.168.1.20:8080/v1");
        assert_eq!(online_base("http://nas:1234/v1/chat/completions").unwrap(), "http://nas:1234/v1");
        assert!(online_base("http://api.example.com/v1").is_err());
        assert!(online_base("https://api.example.com/v1").is_ok());
    }
}
