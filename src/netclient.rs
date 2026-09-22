use std::io::Read;
use std::time::Duration;

pub const MAX_RESPONSE_BYTES: u64 = 64 * 1024 * 1024;

pub fn agent(timeout_secs: u64) -> ureq::Agent {
    ureq::AgentBuilder::new().timeout(Duration::from_secs(timeout_secs)).redirects(0).build()
}

pub fn is_local_url(url: &str) -> bool {
    let parsed = match url::Url::parse(url) {
        Ok(u) => u,
        Err(_) => return false,
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return false;
    }
    match parsed.host() {
        Some(url::Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(a)) => a.is_loopback(),
        Some(url::Host::Ipv6(a)) => a.is_loopback(),
        None => false,
    }
}

pub fn require_local(urls: &[Option<&str>], allow_remote: bool) -> Result<(), String> {
    if allow_remote {
        return Ok(());
    }
    for u in urls.iter().flatten() {
        if !is_local_url(u) {
            return Err(format!("{u} is not on this machine; query text (and at ingest, document text) would leave it. Pass --allow-remote-endpoints to accept that"));
        }
    }
    Ok(())
}

pub fn json_body(resp: ureq::Response) -> Result<serde_json::Value, String> {
    let status = resp.status();
    if !(200..300).contains(&status) {
        return Err(format!("HTTP {status}; redirects are not followed, so the endpoint must answer at the URL given"));
    }
    let mut buf = Vec::new();
    resp.into_reader().take(MAX_RESPONSE_BYTES + 1).read_to_end(&mut buf).map_err(|e| format!("reading the response: {e}"))?;
    if buf.len() as u64 > MAX_RESPONSE_BYTES {
        return Err(format!("response exceeds {} MiB", MAX_RESPONSE_BYTES >> 20));
    }
    serde_json::from_slice(&buf).map_err(|e| format!("response is not JSON: {e}"))
}
