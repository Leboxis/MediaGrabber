use std::time::{Duration, Instant};

use percent_encoding::{utf8_percent_encode, AsciiSet, CONTROLS};
use reqwest::header::{
    HeaderMap, HeaderName, HeaderValue, ACCEPT, ACCEPT_LANGUAGE, AUTHORIZATION, CONTENT_ENCODING,
    CONTENT_LENGTH, CONTENT_RANGE, LOCATION, RANGE, REFERER, USER_AGENT as UA_HEADER,
};
use reqwest::redirect::Policy;
use reqwest::{Client, Response, StatusCode};
use serde_json::Value;
use tokio::sync::Mutex;
use url::Url;

use crate::config::AppConfig;
use crate::error::{AppError, AppResult};

pub const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

const REFERER_ENCODE_SET: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'<')
    .add(b'>')
    .add(b'`')
    .add(b'{')
    .add(b'}')
    .add(b'|')
    .add(b'\\')
    .add(b'^');

pub fn is_retryable_status(status: u16) -> bool {
    matches!(status, 408 | 429 | 500 | 502 | 503 | 504)
}

pub fn safe_referer(referer: &str) -> String {
    if referer.is_empty() {
        return "https://x-fetish.tube/".to_string();
    }
    utf8_percent_encode(referer, REFERER_ENCODE_SET).to_string()
}

pub fn urlparse_host(raw: &str) -> String {
    Url::parse(raw)
        .ok()
        .and_then(|u| u.host_str().map(|h| h.to_string()))
        .unwrap_or_else(|| "localhost".to_string())
}

fn is_maintenance_redirect(original_url: &str, resp: &Response) -> bool {
    let final_url = resp.url().as_str();
    if final_url == original_url {
        return false;
    }
    let path = resp.url().path().to_ascii_lowercase();
    path.ends_with("/maint.mp4") || path.ends_with("/maintenance-vid.mp4")
}

#[derive(Debug, Clone, Copy)]
pub struct ProbeResult {
    pub accepts_ranges: bool,
    pub total_size: Option<u64>,
    pub status: u16,
}

pub struct RateLimiter {
    interval: Duration,
    last: Mutex<Option<Instant>>,
}

impl RateLimiter {
    pub fn new(rate_per_s: f64) -> Self {
        let interval = if rate_per_s > 0.0 {
            Duration::from_secs_f64(1.0 / rate_per_s)
        } else {
            Duration::ZERO
        };
        Self {
            interval,
            last: Mutex::new(None),
        }
    }

    pub async fn wait(&self) {
        if self.interval.is_zero() {
            return;
        }
        let target = {
            let mut guard = self.last.lock().await;
            let now = Instant::now();
            let slot = guard.map(|prev| prev + self.interval).unwrap_or(now);
            *guard = Some(slot.max(now));
            slot
        };
        let now = Instant::now();
        if target > now {
            tokio::time::sleep(target - now).await;
        }
    }
}

pub struct HttpSession {
    pub cfg: AppConfig,
    pub client: Client,
    pub no_redirect_client: Client,
    page_limiter: RateLimiter,
}

impl HttpSession {
    pub fn new(cfg: AppConfig, unlimited: bool) -> AppResult<Self> {
        let mut default_headers = HeaderMap::new();
        default_headers.insert(UA_HEADER, HeaderValue::from_static(USER_AGENT));
        default_headers.insert(ACCEPT_LANGUAGE, HeaderValue::from_static("en-US,en;q=0.9"));

        let connect_timeout = Duration::from_secs_f64(cfg.download.timeout_s.max(5.0));
        let idle_per_host = if unlimited { 256 } else { 16 };

        let client = Client::builder()
            .cookie_store(true)
            .default_headers(default_headers.clone())
            .connect_timeout(connect_timeout)
            .read_timeout(Duration::from_secs(60))
            .pool_max_idle_per_host(idle_per_host)
            .pool_idle_timeout(Duration::from_secs(90))
            .tcp_keepalive(Duration::from_secs(30))
            .http2_adaptive_window(true)
            .tcp_nodelay(true)
            .redirect(Policy::limited(10))
            .build()?;

        let no_redirect_client = Client::builder()
            .cookie_store(true)
            .default_headers(default_headers)
            .connect_timeout(connect_timeout)
            .read_timeout(Duration::from_secs(60))
            .pool_max_idle_per_host(16)
            .pool_idle_timeout(Duration::from_secs(90))
            .tcp_keepalive(Duration::from_secs(30))
            .http2_adaptive_window(true)
            .tcp_nodelay(true)
            .redirect(Policy::none())
            .build()?;

        let page_limiter = RateLimiter::new(cfg.download.page_rate_limit_per_sec);
        Ok(Self {
            cfg,
            client,
            no_redirect_client,
            page_limiter,
        })
    }

    pub async fn get_page(&self, url: &str) -> AppResult<String> {
        self.get_page_limited(url, &self.page_limiter).await
    }

    /// Fetches a page through a separate limiter, allowing a site-specific rate.
    pub async fn get_page_limited(&self, url: &str, limiter: &RateLimiter) -> AppResult<String> {
        let retries = self.cfg.download.retries.max(1);
        let base = self.cfg.download.backoff_base_s.max(1.0);
        let mut last_err: Option<String> = None;
        let mut last_status: Option<u16> = None;

        for attempt in 1..=retries {
            limiter.wait().await;
            match self.client.get(url).send().await {
                Ok(resp) => {
                    let status = resp.status().as_u16();
                    if is_retryable_status(status) {
                        last_err = Some(format!("HTTP {status}"));
                        last_status = Some(status);
                    } else if status >= 400 {
                        return Err(AppError::page_fetch(
                            format!("HTTP {status} pour {url}"),
                            Some(status),
                        ));
                    } else {
                        match resp.text().await {
                            Ok(text) => return Ok(text),
                            Err(exc) => {
                                last_err = Some(exc.to_string());
                                last_status = None;
                            }
                        }
                    }
                }
                Err(exc) => {
                    last_err = Some(exc.to_string());
                    last_status = exc.status().map(|s| s.as_u16());
                }
            }
            if attempt < retries {
                tokio::time::sleep(Duration::from_secs_f64(base * attempt as f64)).await;
            }
        }
        Err(AppError::page_fetch(
            format!(
                "échec après {retries} tentatives : {url} ({})",
                last_err.unwrap_or_default()
            ),
            last_status,
        ))
    }

    pub async fn get_raw_no_redirect(&self, url: &str) -> AppResult<(u16, Option<String>, String)> {
        self.page_limiter.wait().await;
        let resp = self.no_redirect_client.get(url).send().await?;
        let status = resp.status().as_u16();
        let location = resp
            .headers()
            .get(LOCATION)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string());
        let text = if status < 300 {
            resp.text().await.unwrap_or_default()
        } else {
            String::new()
        };
        Ok((status, location, text))
    }

    pub async fn get_json(&self, url: &str) -> AppResult<Value> {
        let host = urlparse_host(url);
        let referer = format!("https://{host}/");
        self.get_json_with_headers(url, &[("Referer", &referer)])
            .await
    }

    pub async fn get_json_with_headers(
        &self,
        url: &str,
        extra_headers: &[(&str, &str)],
    ) -> AppResult<Value> {
        let retries = self.cfg.download.retries.max(1);
        let base = self.cfg.download.backoff_base_s.max(1.0);
        let mut last_err: Option<String> = None;
        let mut last_status: Option<u16> = None;

        for attempt in 1..=retries {
            let mut req = self.client.get(url).header(ACCEPT, "application/json");
            for (k, v) in extra_headers {
                if let (Ok(name), Ok(val)) = (
                    HeaderName::from_bytes(k.as_bytes()),
                    HeaderValue::from_str(v),
                ) {
                    req = req.header(name, val);
                }
            }
            match req.send().await {
                Ok(resp) => {
                    let status = resp.status().as_u16();
                    if is_retryable_status(status) {
                        last_err = Some(format!("HTTP {status}"));
                        last_status = Some(status);
                    } else if status >= 400 {
                        return Err(AppError::page_fetch(
                            format!("HTTP {status} pour {url}"),
                            Some(status),
                        ));
                    } else {
                        match resp.json::<Value>().await {
                            Ok(val) => return Ok(val),
                            Err(exc) => {
                                last_err = Some(exc.to_string());
                                last_status = None;
                            }
                        }
                    }
                }
                Err(exc) => {
                    last_err = Some(exc.to_string());
                    last_status = exc.status().map(|s| s.as_u16());
                }
            }
            if attempt < retries {
                tokio::time::sleep(Duration::from_secs_f64(base * attempt as f64)).await;
            }
        }
        Err(AppError::page_fetch(
            format!(
                "échec après {retries} tentatives : {url} ({})",
                last_err.unwrap_or_default()
            ),
            last_status,
        ))
    }

    pub async fn post_json(
        &self,
        url: &str,
        body: &Value,
        extra_headers: &[(&str, &str)],
    ) -> AppResult<Value> {
        let host = urlparse_host(url);
        let default_ref = format!("https://{host}/");
        let retries = self.cfg.download.retries.max(1);
        let base = self.cfg.download.backoff_base_s.max(1.0);
        let mut last_err: Option<String> = None;
        let mut last_status: Option<u16> = None;

        for attempt in 1..=retries {
            let mut req = self
                .client
                .post(url)
                .header(ACCEPT, "application/json")
                .header(REFERER, &default_ref)
                .json(body);
            for (k, v) in extra_headers {
                if let (Ok(name), Ok(val)) = (
                    HeaderName::from_bytes(k.as_bytes()),
                    HeaderValue::from_str(v),
                ) {
                    req = req.header(name, val);
                }
            }
            match req.send().await {
                Ok(resp) => {
                    let status = resp.status().as_u16();
                    if is_retryable_status(status) {
                        last_err = Some(format!("HTTP {status}"));
                        last_status = Some(status);
                    } else if status >= 400 {
                        return Err(AppError::page_fetch(
                            format!("HTTP {status} pour {url}"),
                            Some(status),
                        ));
                    } else {
                        match resp.json::<Value>().await {
                            Ok(val) => return Ok(val),
                            Err(exc) => {
                                last_err = Some(exc.to_string());
                                last_status = None;
                            }
                        }
                    }
                }
                Err(exc) => {
                    last_err = Some(exc.to_string());
                    last_status = exc.status().map(|s| s.as_u16());
                }
            }
            if attempt < retries {
                tokio::time::sleep(Duration::from_secs_f64(base * attempt as f64)).await;
            }
        }
        Err(AppError::page_fetch(
            format!(
                "échec après {retries} tentatives : {url} ({})",
                last_err.unwrap_or_default()
            ),
            last_status,
        ))
    }

    pub async fn get_api(
        &self,
        url: &str,
        token: Option<&str>,
        extra_headers: &[(&str, &str)],
    ) -> AppResult<Value> {
        let retries = self.cfg.download.retries.max(1);
        let base = self.cfg.download.backoff_base_s.max(1.0);
        let mut last_err: Option<String> = None;
        let mut last_status: Option<u16> = None;

        for attempt in 1..=retries {
            let mut req = self.client.get(url).header(ACCEPT, "application/json");
            if let Some(tok) = token {
                if !tok.is_empty() {
                    req = req.header(AUTHORIZATION, format!("Bearer {tok}"));
                }
            }
            for (k, v) in extra_headers {
                if let (Ok(name), Ok(val)) = (
                    HeaderName::from_bytes(k.as_bytes()),
                    HeaderValue::from_str(v),
                ) {
                    req = req.header(name, val);
                }
            }
            match req.send().await {
                Ok(resp) => {
                    let status = resp.status().as_u16();
                    if is_retryable_status(status) {
                        last_err = Some(format!("HTTP {status}"));
                        last_status = Some(status);
                    } else if status >= 400 {
                        return Err(AppError::page_fetch(
                            format!("HTTP {status} pour {url}"),
                            Some(status),
                        ));
                    } else {
                        match resp.json::<Value>().await {
                            Ok(val) => return Ok(val),
                            Err(exc) => {
                                last_err = Some(exc.to_string());
                                last_status = None;
                            }
                        }
                    }
                }
                Err(exc) => {
                    last_err = Some(exc.to_string());
                    last_status = exc.status().map(|s| s.as_u16());
                }
            }
            if attempt < retries {
                tokio::time::sleep(Duration::from_secs_f64(base * attempt as f64)).await;
            }
        }
        Err(AppError::page_fetch(
            format!(
                "échec après {retries} tentatives : {url} ({})",
                last_err.unwrap_or_default()
            ),
            last_status,
        ))
    }

    pub async fn probe_range(&self, url: &str, referer: &str) -> AppResult<ProbeResult> {
        let retries = self.cfg.download.retries;
        let base = self.cfg.download.backoff_base_s.max(0.5);

        for attempt in 0..=retries {
            match self.probe_range_once(url, referer).await {
                Ok(res) => return Ok(res),
                Err(AppError::MediaForbidden(u)) => return Err(AppError::MediaForbidden(u)),
                Err(err) => {
                    let retryable = match &err {
                        AppError::Http(_) => true,
                        AppError::PageFetch { status_code, .. } => {
                            status_code.is_some_and(is_retryable_status)
                        }
                        _ => false,
                    };
                    if !retryable || attempt >= retries {
                        return Err(err);
                    }
                    let delay = base * 2f64.powi(attempt.min(6) as i32);
                    tokio::time::sleep(Duration::from_secs_f64(delay)).await;
                }
            }
        }
        Err(AppError::page_fetch(
            format!("sonde impossible : {url}"),
            None,
        ))
    }

    async fn probe_range_once(&self, url: &str, referer: &str) -> AppResult<ProbeResult> {
        let resp = self
            .client
            .get(url)
            .header(REFERER, safe_referer(referer))
            .header(RANGE, "bytes=0-0")
            .send()
            .await?;

        if is_maintenance_redirect(url, &resp) {
            return Err(AppError::page_fetch(
                format!("serveur en maintenance ({})", resp.url()),
                Some(503),
            ));
        }

        let status = resp.status();
        if status == StatusCode::FORBIDDEN {
            return Err(AppError::MediaForbidden(url.to_string()));
        }
        if status == StatusCode::PARTIAL_CONTENT {
            let total = resp
                .headers()
                .get(CONTENT_RANGE)
                .and_then(|v| v.to_str().ok())
                .and_then(|cr| cr.rsplit('/').next())
                .and_then(|s| s.trim().parse::<u64>().ok());
            return Ok(ProbeResult {
                accepts_ranges: true,
                total_size: total,
                status: 206,
            });
        }
        if status == StatusCode::OK {
            let total = resp
                .headers()
                .get(CONTENT_LENGTH)
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.trim().parse::<u64>().ok());
            return Ok(ProbeResult {
                accepts_ranges: false,
                total_size: total,
                status: 200,
            });
        }
        if status == StatusCode::RANGE_NOT_SATISFIABLE {
            let cr = resp
                .headers()
                .get(CONTENT_RANGE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            if cr.ends_with("/0") {
                return Ok(ProbeResult {
                    accepts_ranges: false,
                    total_size: Some(0),
                    status: 416,
                });
            }
        }
        Err(AppError::page_fetch(
            format!("HTTP {}", status.as_u16()),
            Some(status.as_u16()),
        ))
    }

    pub async fn open_range_stream(
        &self,
        url: &str,
        referer: &str,
        start: u64,
        end: u64,
    ) -> AppResult<Response> {
        let resp = self
            .client
            .get(url)
            .header(REFERER, safe_referer(referer))
            .header(RANGE, format!("bytes={start}-{end}"))
            .send()
            .await?;

        if is_maintenance_redirect(url, &resp) {
            return Err(AppError::page_fetch(
                format!("serveur en maintenance ({})", resp.url()),
                Some(503),
            ));
        }

        let status = resp.status();
        if status == StatusCode::FORBIDDEN {
            return Err(AppError::MediaForbidden(url.to_string()));
        }
        if status != StatusCode::PARTIAL_CONTENT {
            return Err(AppError::page_fetch(
                format!("HTTP {} (206 attendu)", status.as_u16()),
                Some(status.as_u16()),
            ));
        }

        let cr = resp
            .headers()
            .get(CONTENT_RANGE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        let expected = format!("bytes {start}-{end}/");
        if !cr.starts_with(&expected) {
            return Err(AppError::page_fetch(
                format!("Content-Range inattendu '{cr}' (attendu '{expected}')"),
                Some(206),
            ));
        }
        Ok(resp)
    }

    pub async fn open_full_stream(
        &self,
        url: &str,
        referer: &str,
        resume_from: u64,
    ) -> AppResult<(Response, Option<u64>)> {
        let mut request = self.client.get(url).header(REFERER, safe_referer(referer));
        if resume_from > 0 {
            request = request.header(RANGE, format!("bytes={resume_from}-"));
        }
        let resp = request.send().await?;

        if is_maintenance_redirect(url, &resp) {
            return Err(AppError::page_fetch(
                format!("serveur en maintenance ({})", resp.url()),
                Some(503),
            ));
        }

        let status = resp.status();
        if status == StatusCode::FORBIDDEN {
            return Err(AppError::MediaForbidden(url.to_string()));
        }

        let stream_total = if resume_from > 0 && status == StatusCode::PARTIAL_CONTENT {
            let content_range = resp
                .headers()
                .get(CONTENT_RANGE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            let expected = format!("bytes {resume_from}-");
            if !content_range.starts_with(&expected) {
                return Err(AppError::page_fetch(
                    format!("Content-Range inattendu '{content_range}' (attendu '{expected}')"),
                    Some(status.as_u16()),
                ));
            }
            content_range
                .rsplit('/')
                .next()
                .and_then(|s| s.trim().parse::<u64>().ok())
        } else if status == StatusCode::OK {
            if resp.headers().contains_key(CONTENT_ENCODING) {
                None
            } else {
                resp.headers()
                    .get(CONTENT_LENGTH)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.trim().parse::<u64>().ok())
            }
        } else {
            return Err(AppError::page_fetch(
                format!("HTTP {} (200 ou 206 attendu)", status.as_u16()),
                Some(status.as_u16()),
            ));
        };
        Ok((resp, stream_total))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[tokio::test]
    async fn rate_limiter_keeps_minimum_spacing() {
        let limiter = RateLimiter::new(100.0);
        let start = Instant::now();
        for _ in 0..4 {
            limiter.wait().await;
        }
        assert!(
            start.elapsed() >= Duration::from_millis(25),
            "4 appels à 100/s doivent durer au moins 25 ms"
        );
    }

    #[tokio::test]
    async fn rate_limiter_allows_overlapping_waits() {
        let limiter = Arc::new(RateLimiter::new(20.0));
        let start = Instant::now();
        let mut handles = Vec::new();
        for _ in 0..4 {
            let l = Arc::clone(&limiter);
            handles.push(tokio::spawn(async move {
                l.wait().await;
            }));
        }
        for h in handles {
            h.await.unwrap();
        }
        let elapsed = start.elapsed();
        assert!(
            elapsed >= Duration::from_millis(150),
            "le débit reste limité : {elapsed:?}"
        );
        assert!(
            elapsed < Duration::from_millis(400),
            "les attentes doivent se chevaucher : {elapsed:?}"
        );
    }
}
