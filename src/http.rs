use std::{
    io::{Read, Write},
    net::TcpStream,
    time::Duration,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UrlParts {
    pub host: String,
    pub port: u16,
    pub path: String,
}

pub fn post_json(url: &str, bearer: &str, body: &str, timeout_secs: u64) -> Result<String, String> {
    post_json_with_proxy(url, bearer, body, timeout_secs, None)
}

pub fn post_json_with_proxy(
    url: &str,
    bearer: &str,
    body: &str,
    timeout_secs: u64,
    proxy: Option<&str>,
) -> Result<String, String> {
    if url.starts_with("https://") {
        return post_json_ureq(url, bearer, body, timeout_secs, proxy);
    }
    let parts = parse_http_url(url)?;
    let proxy_parts = match proxy {
        Some(proxy) if !proxy.trim().is_empty() => Some(parse_http_url(proxy)?),
        _ => None,
    };
    let connect_host = proxy_parts.as_ref().unwrap_or(&parts);
    let mut stream =
        TcpStream::connect((&connect_host.host[..], connect_host.port)).map_err(|e| {
            format!(
                "connect {}:{} failed: {e}",
                connect_host.host, connect_host.port
            )
        })?;
    let timeout = Some(Duration::from_secs(timeout_secs));
    stream.set_read_timeout(timeout).ok();
    stream.set_write_timeout(timeout).ok();

    let auth = if bearer.trim().is_empty() {
        String::new()
    } else {
        format!("Authorization: Bearer {bearer}\r\n")
    };
    let request = format!(
        "POST {} HTTP/1.1\r\n\
         Host: {}\r\n\
         Content-Type: application/json\r\n\
         Accept: application/json\r\n\
         Connection: close\r\n\
         {}\
         Content-Length: {}\r\n\r\n{}",
        if proxy_parts.is_some() {
            url
        } else {
            &parts.path
        },
        parts.host,
        auth,
        body.as_bytes().len(),
        body
    );

    stream
        .write_all(request.as_bytes())
        .map_err(|e| format!("failed to write HTTP request: {e}"))?;

    let mut response = Vec::new();
    stream
        .read_to_end(&mut response)
        .map_err(|e| format!("failed to read HTTP response: {e}"))?;
    decode_response(&response)
}

pub fn get_text(url: &str, timeout_secs: u64, max_bytes: usize) -> Result<String, String> {
    if url.starts_with("https://") {
        return get_text_ureq(url, timeout_secs, max_bytes);
    }
    let parts = parse_http_url(url)?;
    let mut stream = TcpStream::connect((&parts.host[..], parts.port))
        .map_err(|e| format!("connect {}:{} failed: {e}", parts.host, parts.port))?;
    let timeout = Some(Duration::from_secs(timeout_secs));
    stream.set_read_timeout(timeout).ok();
    stream.set_write_timeout(timeout).ok();
    let request = format!(
        "GET {} HTTP/1.1\r\nHost: {}\r\nAccept: text/*, application/json, application/xml, application/xhtml+xml, */*\r\nConnection: close\r\n\r\n",
        parts.path, parts.host
    );
    stream
        .write_all(request.as_bytes())
        .map_err(|e| format!("failed to write HTTP request: {e}"))?;
    let mut response = Vec::new();
    stream
        .take(max_bytes as u64 + 8192)
        .read_to_end(&mut response)
        .map_err(|e| format!("failed to read HTTP response: {e}"))?;
    decode_response(&response).map(|s| truncate(&s, max_bytes))
}

#[cfg(feature = "https")]
fn post_json_ureq(
    url: &str,
    bearer: &str,
    body: &str,
    timeout_secs: u64,
    proxy: Option<&str>,
) -> Result<String, String> {
    let mut config = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(timeout_secs)))
        .proxy(None);
    if let Some(proxy) = proxy.filter(|value| !value.trim().is_empty()) {
        let proxy =
            ureq::Proxy::new(proxy).map_err(|e| format!("invalid HTTPS proxy {proxy:?}: {e}"))?;
        config = config.proxy(Some(proxy));
    }
    let config = config.build();
    let agent: ureq::Agent = config.into();
    let mut request = agent
        .post(url)
        .header("Content-Type", "application/json")
        .header("Accept", "application/json");
    if !bearer.trim().is_empty() {
        request = request.header("Authorization", &format!("Bearer {bearer}"));
    }
    let mut response = request
        .send(body)
        .map_err(|e| format!("HTTPS request failed: {e}"))?;
    response
        .body_mut()
        .read_to_string()
        .map_err(|e| format!("failed to read HTTPS response: {e}"))
}

#[cfg(feature = "https")]
fn get_text_ureq(url: &str, timeout_secs: u64, max_bytes: usize) -> Result<String, String> {
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(timeout_secs)))
        .proxy(None)
        .build();
    let agent: ureq::Agent = config.into();
    let mut response = agent
        .get(url)
        .header(
            "Accept",
            "text/*, application/json, application/xml, application/xhtml+xml, */*",
        )
        .call()
        .map_err(|e| format!("HTTPS GET failed: {e}"))?;
    response
        .body_mut()
        .with_config()
        .limit(max_bytes as u64)
        .read_to_string()
        .map_err(|e| format!("failed to read HTTPS response: {e}"))
}

#[cfg(not(feature = "https"))]
fn get_text_ureq(_url: &str, _timeout_secs: u64, _max_bytes: usize) -> Result<String, String> {
    Err("https:// fetch_url requires building with --features https".into())
}

#[cfg(not(feature = "https"))]
fn post_json_ureq(
    _url: &str,
    _bearer: &str,
    _body: &str,
    _timeout_secs: u64,
    _proxy: Option<&str>,
) -> Result<String, String> {
    Err("https:// endpoints require building with --features https; local LM Studio http:// endpoints work in the default static build".into())
}

pub fn parse_http_url(url: &str) -> Result<UrlParts, String> {
    let rest = url
        .strip_prefix("http://")
        .ok_or_else(|| "only http:// endpoints are supported in this build".to_string())?;
    let (authority, path) = match rest.split_once('/') {
        Some((a, p)) => (a, format!("/{p}")),
        None => (rest, "/".to_string()),
    };
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) if !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()) => {
            let port = p
                .parse::<u16>()
                .map_err(|_| format!("invalid port in URL: {url}"))?;
            (h.to_string(), port)
        }
        _ => (authority.to_string(), 80),
    };
    if host.is_empty() {
        return Err(format!("invalid URL: {url}"));
    }
    Ok(UrlParts { host, port, path })
}

pub fn host_from_url(url: &str) -> Option<String> {
    if let Ok(parts) = parse_http_url(url) {
        return Some(parts.host);
    }
    let rest = url.strip_prefix("https://")?;
    let authority = rest.split('/').next().unwrap_or(rest);
    let host = match authority.rsplit_once(':') {
        Some((host, port)) if port.chars().all(|c| c.is_ascii_digit()) => host,
        _ => authority,
    };
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

fn decode_response(raw: &[u8]) -> Result<String, String> {
    let text = String::from_utf8_lossy(raw);
    let (head, body) = text
        .split_once("\r\n\r\n")
        .ok_or_else(|| "malformed HTTP response".to_string())?;
    let status = head.lines().next().unwrap_or("");
    let code = status
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);
    let mut body = body.to_string();
    if head
        .to_ascii_lowercase()
        .contains("transfer-encoding: chunked")
    {
        body = decode_chunked(&body)?;
    }
    if !(200..300).contains(&code) {
        return Err(format!("HTTP {code}: {}", truncate(&body, 2000)));
    }
    Ok(body)
}

fn decode_chunked(body: &str) -> Result<String, String> {
    let mut out = String::new();
    let mut rest = body;
    loop {
        let Some((size_line, after_size)) = rest.split_once("\r\n") else {
            return Err("malformed chunked response".into());
        };
        let size_hex = size_line.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(size_hex, 16)
            .map_err(|_| format!("invalid chunk size: {size_hex:?}"))?;
        if size == 0 {
            break;
        }
        if after_size.len() < size + 2 {
            return Err("truncated chunked response".into());
        }
        out.push_str(&after_size[..size]);
        rest = &after_size[size + 2..];
    }
    Ok(out)
}

fn truncate(s: &str, max: usize) -> String {
    if s.len() <= max {
        s.to_string()
    } else {
        format!("{}...[truncated]", &s[..max])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_local_http_url() {
        let got = parse_http_url("http://127.0.0.1:1234/v1/chat/completions").unwrap();
        assert_eq!(got.host, "127.0.0.1");
        assert_eq!(got.port, 1234);
        assert_eq!(got.path, "/v1/chat/completions");
    }
}
