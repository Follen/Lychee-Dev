use crate::{Error, Result};
use bytes::Bytes;
use reqwest::{Client, RequestBuilder, StatusCode};
use std::{collections::HashMap, sync::Mutex, time::Duration};

#[derive(Debug)]
pub(crate) struct HttpClient(Client);

impl HttpClient {
    pub(crate) fn new(connect: Duration, read: Duration) -> Result<Self> {
        Ok(Self(
            Client::builder()
                .user_agent(concat!("lycheedev/", env!("CARGO_PKG_VERSION")))
                .connect_timeout(connect)
                .read_timeout(read)
                .build()?,
        ))
    }

    pub(crate) fn request(&self, url: &str) -> Result<RequestBuilder> {
        require_network()?;
        Ok(self.0.get(url))
    }

    pub(crate) async fn get_bytes(&self, url: &str, max: usize) -> Result<Bytes> {
        let response = self.request(url)?.send().await?.error_for_status()?;
        read_body_bounded(response, max).await
    }

    pub(crate) async fn get_bytes_with_retry(
        &self,
        url: &str,
        max: usize,
        attempts: usize,
    ) -> Result<Bytes> {
        self.get_bytes_with_accept(url, None, max, attempts).await
    }

    pub(crate) async fn get_bytes_with_accept(
        &self,
        url: &str,
        accept: Option<&str>,
        max: usize,
        attempts: usize,
    ) -> Result<Bytes> {
        let mut budget = usize::MAX;
        self.get_bytes_in_window(url, accept, max, attempts, &mut budget)
            .await
    }

    /// Charge partial responses as well as successful pages to the caller's window.
    pub(crate) async fn get_bytes_in_window(
        &self,
        url: &str,
        accept: Option<&str>,
        max: usize,
        attempts: usize,
        budget: &mut usize,
    ) -> Result<Bytes> {
        let mut remaining = attempts.saturating_sub(1);
        let mut delay = Duration::from_millis(150);
        loop {
            let mut request = self.request(url)?;
            if let Some(value) = accept {
                request = request.header(reqwest::header::ACCEPT, value);
            }
            let result = async {
                let response = request.send().await?.error_for_status()?;
                let limit = max.min(*budget);
                let mut available = limit;
                let body = read_body_counted(response, &mut available).await;
                *budget -= limit - available;
                body
            }
            .await;
            match result {
                Err(Error::Http(error)) if remaining > 0 && transient(&error) => {
                    remaining -= 1;
                    tokio::time::sleep(delay).await;
                    delay = Duration::from_millis(400);
                }
                result => return result,
            }
        }
    }
}

fn transient(error: &reqwest::Error) -> bool {
    error.is_timeout()
        || error.is_connect()
        || error.is_body()
        || error.is_decode()
        || error
            .status()
            .is_some_and(|s| s.is_server_error() || s == StatusCode::TOO_MANY_REQUESTS)
}

pub(crate) fn require_network() -> Result<()> {
    if lychee_core::is_offline() {
        Err(Error::Missing(
            "offline cache entry (LYCHEEDEV_OFFLINE)".into(),
        ))
    } else {
        Ok(())
    }
}

#[derive(Debug)]
pub(crate) struct HostPool {
    bases: Vec<String>,
    penalties: Mutex<HashMap<String, u32>>,
}

const FORBIDDEN: u32 = 100;

impl HostPool {
    pub(crate) fn new(bases: Vec<String>) -> Self {
        Self {
            bases,
            penalties: Mutex::default(),
        }
    }

    fn ordered_bases(&self) -> Vec<&str> {
        let penalties = self.penalties.lock().expect("CDN host penalties poisoned");
        let mut order: Vec<_> = self.bases.iter().map(String::as_str).collect();
        order.sort_by_key(|base| penalties.get(*base).copied().unwrap_or_default());
        order
    }

    pub(crate) async fn try_hosts<'a, T, F: Future<Output = Result<T>>>(
        &'a self,
        missing: String,
        stop: impl Fn(&Error) -> bool,
        mut fetch: impl FnMut(&'a str) -> F,
    ) -> Result<T> {
        require_network()?;
        let mut last = Error::Missing(missing.clone());
        let mut saw_missing = false;
        for base in self.ordered_bases() {
            if saw_missing
                && self
                    .penalties
                    .lock()
                    .expect("CDN host penalties poisoned")
                    .get(base)
                    == Some(&FORBIDDEN)
            {
                continue;
            }
            match fetch(base).await {
                Ok(value) => return Ok(value),
                Err(error) if stop(&error) => return Err(error),
                Err(Error::Missing(_)) => saw_missing = true,
                Err(error) => {
                    let mut penalties = self.penalties.lock().expect("CDN host penalties poisoned");
                    let penalty = penalties.entry(base.to_owned()).or_default();
                    if is_forbidden(&error) {
                        *penalty = FORBIDDEN;
                    } else if *penalty < FORBIDDEN {
                        *penalty = (*penalty + 10).min(50);
                    }
                    remember_host_error(&mut last, error);
                }
            }
        }
        if saw_missing && is_forbidden(&last) {
            Err(Error::Missing(missing))
        } else {
            Err(last)
        }
    }
}

fn is_forbidden(error: &Error) -> bool {
    matches!(error, Error::Http(e) if matches!(e.status(), Some(StatusCode::FORBIDDEN | StatusCode::UNAVAILABLE_FOR_LEGAL_REASONS)))
}

pub(crate) fn remember_host_error(last: &mut Error, error: Error) {
    if matches!(last, Error::Missing(_))
        || (!matches!(last, Error::Invalid(_)) && !is_forbidden(&error))
    {
        *last = error;
    }
}

pub(crate) async fn read_body_bounded(
    response: reqwest::Response,
    mut max: usize,
) -> Result<Bytes> {
    read_body_counted(response, &mut max).await
}

async fn read_body_counted(
    mut response: reqwest::Response,
    available: &mut usize,
) -> Result<Bytes> {
    let content_length = response.content_length();
    if content_length.is_some_and(|len| len > *available as u64) {
        return Err(Error::Limit("HTTP response bytes"));
    }
    let Some(first) = response.chunk().await? else {
        return Ok(Bytes::new());
    };
    let mut charge = |len: usize| -> Result<()> {
        *available = available
            .checked_sub(len)
            .ok_or(Error::Limit("HTTP response bytes"))?;
        Ok(())
    };
    charge(first.len())?;
    let Some(second) = response.chunk().await? else {
        return Ok(first);
    };
    charge(second.len())?;
    let hint = content_length.unwrap_or_default() as usize;
    let mut bytes = Vec::with_capacity(hint.max(first.len() + second.len()));
    bytes.extend_from_slice(&first);
    bytes.extend_from_slice(&second);
    while let Some(chunk) = response.chunk().await? {
        charge(chunk.len())?;
        bytes.extend_from_slice(&chunk);
    }
    Ok(Bytes::from(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
    };

    #[tokio::test]
    async fn a_partial_body_counts_toward_the_window_after_retry() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let url = format!("http://{}/hotfixes", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            for (length, body) in [(4, "ab"), (5, "abcde")] {
                let (mut stream, _) = listener.accept().unwrap();
                let _headers: Vec<_> = BufReader::new(&stream)
                    .lines()
                    .map_while(std::result::Result::ok)
                    .take_while(|s| !s.is_empty())
                    .collect();
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}"
                )
                .unwrap();
                if body.len() != length {
                    stream.flush().unwrap();
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        });
        let http = HttpClient::new(Duration::from_secs(1), Duration::from_secs(2)).unwrap();
        let mut budget = 6;
        assert!(matches!(
            http.get_bytes_in_window(&url, Some("text/html"), 6, 2, &mut budget)
                .await,
            Err(Error::Limit(_))
        ));
        assert_eq!(budget, 4);
        server.join().unwrap();
    }

    #[tokio::test]
    async fn retries_transient_responses_and_preserves_permanent_errors_and_limits() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let url = format!("http://{}/metadata", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            for (status, body) in [
                ("429 Too Many Requests", ""),
                ("503 Unavailable", ""),
                ("200 OK", "ok"),
                ("404 Not Found", ""),
                ("403 Forbidden", ""),
                ("200 OK", "oversize"),
            ] {
                let (mut socket, _) = listener.accept().unwrap();
                let headers: Vec<_> = BufReader::new(&socket)
                    .lines()
                    .map_while(|line| {
                        let line = line.unwrap();
                        (!line.is_empty()).then_some(line.to_ascii_lowercase())
                    })
                    .collect();
                assert!(headers.contains(&format!(
                    "user-agent: lycheedev/{}",
                    env!("CARGO_PKG_VERSION")
                )));
                write!(
                    socket,
                    "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
        });
        let client = HttpClient::new(Duration::from_secs(2), Duration::from_secs(2)).unwrap();
        assert_eq!(
            &client.get_bytes_with_retry(&url, 2, 3).await.unwrap()[..],
            b"ok"
        );
        for status in [StatusCode::NOT_FOUND, StatusCode::FORBIDDEN] {
            assert!(
                matches!(client.get_bytes_with_retry(&url, 2, 3).await, Err(Error::Http(e)) if e.status() == Some(status))
            );
        }
        assert!(matches!(
            client.get_bytes_with_retry(&url, 2, 3).await,
            Err(Error::Limit(_))
        ));
        server.join().unwrap();
    }
}
