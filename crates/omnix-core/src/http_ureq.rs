//! `Http` fuori da Windows, su `ureq`.

use std::time::Duration;

use ureq::tls::{RootCerts, TlsConfig};
use ureq::Agent;

use super::Response;

pub struct Http {
    agent: Agent,
}

impl Http {
    pub fn new(ignore_cert: bool) -> Result<Http, String> {
        let tls = TlsConfig::builder().root_certs(RootCerts::PlatformVerifier).disable_verification(ignore_cert).build();
        let agent: Agent = Agent::config_builder()
            .user_agent("Omnix/1.0")
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(10)))
            .timeout_global(Some(Duration::from_secs(120)))
            .tls_config(tls)
            .build()
            .into();
        Ok(Http { agent })
    }

    pub fn request(&self, method: &str, url: &str, headers: &[(&str, &str)], body: &[u8]) -> Result<Response, String> {
        let mut req = ureq::http::Request::builder().method(method).uri(url);
        for (k, v) in headers {
            req = req.header(*k, *v);
        }
        let req = req.body(body.to_vec()).map_err(|e| tf!("URL non valido ({url}): {}", "Invalid URL ({url}): {}", e))?;
        let mut resp = self.agent.run(req).map_err(|e| {
            let mut m = tf!("Richiesta a {url} fallita: {}", "Request to {url} failed: {}", e);
            if matches!(e, ureq::Error::Tls(_) | ureq::Error::Rustls(_)) {
                m.push_str(t!(" (certificato non attendibile: abilita \"Ignora errori certificato\")", " (untrusted certificate: enable \"Ignore certificate errors\")"));
            }
            m
        })?;
        let status = resp.status().as_u16() as u32;
        let body = resp.body_mut().with_config().limit(512 * 1024 * 1024).read_to_vec().map_err(|e| tf!("Risposta da {url}: {}", "Response from {url}: {}", e))?;
        Ok(Response { status, body })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    #[ignore] // richiede rete: cargo test -- --ignored
    fn https_get() {
        let h = super::Http::new(false).unwrap();
        let r = h.request("GET", "https://www.microsoft.com/robots.txt", &[], &[]).unwrap();
        assert_eq!(r.status, 200);
        assert!(r.text().to_lowercase().contains("user-agent"));
    }
}
