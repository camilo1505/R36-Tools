use std::io::Read;
use std::time::Duration;

const CLIENT_NAME: &str = "R36Tools";
const CONNECT_TIMEOUT_SECS: u64 = 30;
const READ_TIMEOUT_SECS: u64 = 60;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub body: Vec<u8>,
    pub retry_after_secs: Option<u64>,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub content_type: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpError {
    pub message: String,
}

pub trait HttpTransport: Send + Sync {
    fn get(&self, url: &str, headers: &[(&str, &str)]) -> Result<HttpResponse, HttpError>;
}

pub struct UreqTransport {
    agent: ureq::Agent,
}

impl UreqTransport {
    pub fn new() -> Self {
        // No overall request timeout: LaunchBox archives exceed 100 MiB and
        // images are read incrementally, so only connect and per-read timeouts
        // are applied.
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(CONNECT_TIMEOUT_SECS))
            .timeout_read(Duration::from_secs(READ_TIMEOUT_SECS))
            .redirects(5)
            .user_agent(CLIENT_NAME)
            .build();
        Self { agent }
    }
}

impl Default for UreqTransport {
    fn default() -> Self {
        Self::new()
    }
}

impl HttpTransport for UreqTransport {
    fn get(&self, url: &str, headers: &[(&str, &str)]) -> Result<HttpResponse, HttpError> {
        let mut request = self.agent.get(url);
        for (name, value) in headers {
            request = request.set(name, value);
        }

        let response = match request.call() {
            Ok(response) => response,
            Err(ureq::Error::Status(_status, response)) => response,
            Err(ureq::Error::Transport(transport)) => {
                // Keep the message generic: never echo the URL or any header value.
                return Err(HttpError {
                    message: format!("network error ({})", transport.kind()),
                });
            }
        };

        let status = response.status();
        let content_type = response.header("content-type").map(str::to_string);
        let retry_after_secs = response
            .header("retry-after")
            .and_then(|value| value.trim().parse::<u64>().ok());
        let etag = response.header("etag").map(str::to_string);
        let last_modified = response.header("last-modified").map(str::to_string);

        let mut body = Vec::new();
        response
            .into_reader()
            .read_to_end(&mut body)
            .map_err(|_| HttpError {
                message: "failed to read response body".to_string(),
            })?;

        Ok(HttpResponse {
            status,
            body,
            retry_after_secs,
            etag,
            last_modified,
            content_type,
        })
    }
}

pub trait Clock: Send + Sync {
    fn now_epoch_ms(&self) -> u64;
    fn sleep_ms(&self, ms: u64);
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now_epoch_ms(&self) -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_millis() as u64)
            .unwrap_or(0)
    }

    fn sleep_ms(&self, ms: u64) {
        std::thread::sleep(Duration::from_millis(ms));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ureq_transport_reports_generic_errors_for_bad_url() {
        let transport = UreqTransport::new();
        let error = transport.get("not-a-url", &[]).unwrap_err();
        assert!(!error.message.is_empty());
        assert!(!error.message.contains("not-a-url"));
    }

    #[test]
    fn system_clock_advances() {
        let clock = SystemClock;
        let before = clock.now_epoch_ms();
        clock.sleep_ms(2);
        assert!(clock.now_epoch_ms() >= before);
    }
}
