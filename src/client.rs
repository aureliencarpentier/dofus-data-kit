//! HTTP, pagination and progress events.
use std::{collections::HashSet, sync::Arc, time::Duration};

use reqwest::{Client as HttpClient, Url, header::RETRY_AFTER};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, value::RawValue};
use tokio::{
    sync::{Mutex, Semaphore},
    time::{Instant, sleep, sleep_until},
};

use crate::{
    Collection, Error, Filters, RequestContext, Result, TransportKind,
    collections::validate_filters, invalid, json::identity,
};

/// Production DofusDB API.
pub const DEFAULT_BASE_URL: &str = "https://api.dofusdb.fr";
/// Maximum number of records requested per page.
pub const PAGE_SIZE: usize = 50;
const VERSION_ENDPOINT: &str = "/version/";

/// Options shared by all requests made by a client and its clones.
#[derive(Clone, Debug)]
pub struct ApiOptions {
    pub base_url: String,
    pub timeout: Duration,
    pub max_retries: u32,
    pub concurrency: usize,
    pub delay: Duration,
}

impl Default for ApiOptions {
    fn default() -> Self {
        Self {
            base_url: DEFAULT_BASE_URL.into(),
            timeout: Duration::from_secs(30),
            max_retries: 5,
            concurrency: 2,
            delay: Duration::from_millis(150),
        }
    }
}

impl ApiOptions {
    /// Validate options without creating an HTTP client or making requests.
    pub fn validate(&self) -> Result<()> {
        self.validated_base_url().map(|_| ())
    }

    fn validated_base_url(&self) -> Result<Url> {
        let base_url = Url::parse(&self.base_url)
            .map_err(|error| invalid(format!("invalid API base URL: {error}")))?;
        if !matches!(base_url.scheme(), "http" | "https")
            || base_url.host().is_none()
            || base_url.query().is_some()
            || base_url.fragment().is_some()
            || !base_url.username().is_empty()
            || base_url.password().is_some()
        {
            return Err(invalid(
                "API base URL must be an HTTP(S) URL without credentials, query or fragment",
            ));
        }
        if !(1..=64).contains(&self.concurrency)
            || self.timeout.is_zero()
            || self.timeout > Duration::from_secs(86_400)
            || self.max_retries > 20
            || self.delay > Duration::from_secs(86_400)
        {
            return Err(invalid(
                "API options require concurrency 1–64, timeout above zero and at most one day, delay at most one day and at most 20 retries",
            ));
        }
        Ok(base_url)
    }
}

/// Game version reported by the API, independent of the fetcher's version.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct GameVersion {
    pub game_version: String,
}

/// Observable milestones. Library clients choose how and where to display them.
#[derive(Clone, Debug)]
pub enum Event {
    Version {
        game_version: Option<String>,
    },
    Warning {
        message: String,
    },
    Progress {
        collection: &'static str,
        received: usize,
        total: usize,
    },
    Complete {
        collection: &'static str,
        count: usize,
        size_bytes: u64,
        elapsed: Duration,
    },
    Retry {
        endpoint: String,
        attempt: u32,
        wait: Duration,
        reason: String,
    },
}

/// A reusable HTTP client. Clones share connections, concurrency and rate limiting.
#[derive(Clone)]
pub struct Client(Arc<Inner>);

struct Inner {
    base_url: Url,
    options: ApiOptions,
    http: HttpClient,
    slots: Semaphore,
    next_request: Mutex<Instant>,
    events: Box<dyn Fn(Event) + Send + Sync>,
    #[cfg(test)]
    fixture: Option<Box<Fixture>>,
}

#[cfg(test)]
type Fixture = dyn Fn(&str, &[(String, String)]) -> Result<Vec<u8>> + Send + Sync;

#[derive(Deserialize)]
struct Page {
    total: usize,
    limit: usize,
    skip: usize,
    data: Vec<Box<RawValue>>,
}

impl Client {
    /// Build a client without a progress subscriber.
    pub fn new(options: ApiOptions) -> Result<Self> {
        Self::with_events(options, |_| {})
    }

    /// Build a client with a synchronous progress subscriber.
    pub fn with_events(
        options: ApiOptions,
        events: impl Fn(Event) + Send + Sync + 'static,
    ) -> Result<Self> {
        let base_url = options.validated_base_url()?;
        let http = HttpClient::builder()
            .user_agent(concat!(
                env!("CARGO_PKG_NAME"),
                "/",
                env!("CARGO_PKG_VERSION")
            ))
            .timeout(options.timeout)
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .build()
            .map_err(|source| {
                network_error(
                    request_context("HTTP client setup", None, 0),
                    source,
                    options.timeout,
                    false,
                )
                .0
            })?;
        Ok(Self(Arc::new(Inner {
            base_url,
            slots: Semaphore::new(options.concurrency),
            options,
            http,
            next_request: Mutex::new(Instant::now()),
            events: Box::new(events),
            #[cfg(test)]
            fixture: None,
        })))
    }

    #[cfg(test)]
    pub(crate) fn with_fixture(
        fixture: impl Fn(&str, &[(String, String)]) -> Result<Vec<u8>> + Send + Sync + 'static,
    ) -> Self {
        let mut client = Self::new(ApiOptions::default()).unwrap();
        Arc::get_mut(&mut client.0).unwrap().fixture = Some(Box::new(fixture));
        client
    }

    /// Canonical API base URL, with no trailing slash.
    pub fn base_url(&self) -> &str {
        self.0.base_url.as_str().trim_end_matches('/')
    }

    pub(crate) fn concurrency(&self) -> usize {
        self.0.options.concurrency
    }

    pub(crate) fn emit(&self, event: Event) {
        (self.0.events)(event);
    }

    /// Obtain the current game version. A missing or malformed version is an error.
    pub async fn version(&self) -> Result<GameVersion> {
        let (response, context): (Value, _) = self.get(VERSION_ENDPOINT, &[], None).await?;
        let version = response
            .as_str()
            .or_else(|| response.get("version").and_then(Value::as_str))
            .or_else(|| response.get("gameVersion").and_then(Value::as_str))
            .or_else(|| response.pointer("/data/version").and_then(Value::as_str))
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| Error::Contract {
                context,
                reason: "expected a nonempty game version string",
                source: None,
            })?;
        Ok(GameVersion {
            game_version: version.to_owned(),
        })
    }

    /// Fetch pages serially, visiting each validated page as raw JSON objects.
    ///
    /// The callback may have received some records when an error is returned.
    /// Use a staging destination if the records form part of an export.
    pub async fn pages(
        &self,
        collection: &Collection,
        filters: &Filters,
        mut visit: impl FnMut(&[Box<RawValue>]) -> Result<()>,
    ) -> Result<usize> {
        validate_filters(filters)?;
        let mut pagination = Pagination::default();
        loop {
            let query = page_query(collection, filters, pagination.offset);
            let (page, context): (Page, _) = self
                .get(
                    collection.endpoint,
                    &query,
                    Some((collection.name, pagination.offset)),
                )
                .await?;
            pagination
                .advance(collection, &page)
                .map_err(|source| Error::Pagination {
                    context,
                    source: Box::new(source),
                })?;
            visit(&page.data)?;
            self.emit(Event::Progress {
                collection: collection.name,
                received: pagination.offset,
                total: page.total,
            });
            if pagination.offset == page.total {
                return Ok(pagination.offset);
            }
        }
    }

    async fn get<T: DeserializeOwned>(
        &self,
        endpoint: &str,
        query: &[(String, String)],
        page: Option<(&str, usize)>,
    ) -> Result<(T, RequestContext)> {
        #[cfg(test)]
        if let Some(respond) = &self.0.fixture {
            return decode(
                &respond(endpoint, query)?,
                request_context(endpoint, page, 1),
            );
        }
        let url = Url::parse(&format!("{}{endpoint}", self.base_url()))
            .map_err(|error| invalid(format!("invalid endpoint {endpoint:?}: {error}")))?;
        for attempt in 0..=self.0.options.max_retries {
            let context = request_context(endpoint, page, attempt + 1);
            let permit = self
                .0
                .slots
                .acquire()
                .await
                .map_err(|_| invalid("HTTP request queue is closed"))?;
            self.wait_for_slot().await;
            let response = self.0.http.get(url.clone()).query(query).send().await;
            let (error, retryable, retry_after) = match response {
                Ok(response) if response.status().is_success() => match response.bytes().await {
                    Ok(bytes) => {
                        return decode(&bytes, context);
                    }
                    Err(error) => network_error(context, error, self.0.options.timeout, true),
                },
                Ok(response) => {
                    let status = response.status();
                    let retryable = matches!(status.as_u16(), 429 | 500 | 502 | 503 | 504);
                    let retry_after = retryable
                        .then(|| {
                            response
                                .headers()
                                .get(RETRY_AFTER)
                                .and_then(|value| value.to_str().ok())
                                .and_then(retry_after)
                        })
                        .flatten();
                    let hint = match status.as_u16() {
                        429 => "; increase --delay or reduce --concurrency",
                        400 | 422 => "; check the query filters and API compatibility",
                        404 => "; check the API URL and endpoint availability",
                        _ => "",
                    };
                    (
                        Error::Http {
                            context,
                            status,
                            hint,
                        },
                        retryable,
                        retry_after,
                    )
                }
                Err(error) => network_error(context, error, self.0.options.timeout, false),
            };
            if let Some(duration) = retry_after {
                let mut next = self.0.next_request.lock().await;
                let deadline = Instant::now().checked_add(duration).ok_or_else(|| {
                    invalid("server Retry-After exceeds the supported clock range")
                })?;
                *next = (*next).max(deadline);
            }
            drop(permit);
            if !retryable || attempt == self.0.options.max_retries {
                return Err(error);
            }
            let wait = backoff(attempt).max(retry_after.unwrap_or_default());
            self.emit(Event::Retry {
                endpoint: endpoint.into(),
                attempt: attempt + 1,
                wait,
                reason: error.to_string(),
            });
            sleep(wait).await;
        }
        Err(invalid("HTTP request did not complete"))
    }

    async fn wait_for_slot(&self) {
        loop {
            let deadline = {
                let mut next = self.0.next_request.lock().await;
                let now = Instant::now();
                if *next <= now {
                    *next = now + self.0.options.delay;
                    return;
                }
                *next
            };
            sleep_until(deadline).await;
        }
    }
}

fn page_query(collection: &Collection, filters: &Filters, offset: usize) -> Vec<(String, String)> {
    let mut query = vec![
        ("$limit".to_owned(), PAGE_SIZE.to_string()),
        ("$skip".to_owned(), offset.to_string()),
        (format!("$sort[{}]", collection.id_field), "1".into()),
    ];
    query.extend(
        filters
            .iter()
            .flat_map(|(key, values)| values.iter().map(|value| (key.clone(), value.clone()))),
    );
    query
}

#[derive(Default)]
struct Pagination {
    offset: usize,
    expected: Option<usize>,
    seen: HashSet<String>,
}

impl Pagination {
    fn advance(&mut self, collection: &Collection, page: &Page) -> Result<()> {
        let offset = self.offset;
        let fail =
            |reason: &str| invalid(format!("{} at offset {offset}: {reason}", collection.name));
        if page.skip != offset {
            return Err(fail(
                "server returned a different offset; pagination is stalled",
            ));
        }
        if *self.expected.get_or_insert(page.total) != page.total {
            return Err(fail("server changed the collection total"));
        }
        let count = page.data.len();
        if offset > page.total
            || count > page.total - offset
            || count > page.limit
            || count > PAGE_SIZE
        {
            return Err(fail(
                "page size is inconsistent with the advertised limit or total",
            ));
        }
        if count == 0 && offset < page.total {
            return Err(fail("empty page before reaching the advertised total"));
        }
        for record in &page.data {
            let key =
                identity(record, collection.id_field).map_err(|error| fail(&error.to_string()))?;
            if !self.seen.insert(key.clone()) {
                return Err(fail(&format!(
                    "duplicate identifier {key}; the server may have repeated a page"
                )));
            }
        }
        self.offset += count;
        Ok(())
    }
}

fn request_context(endpoint: &str, page: Option<(&str, usize)>, attempts: u32) -> RequestContext {
    RequestContext {
        endpoint: endpoint.into(),
        collection: page.map(|(name, _)| name.into()),
        offset: page.map(|(_, offset)| offset),
        attempts,
    }
}

fn decode<T: DeserializeOwned>(
    bytes: &[u8],
    context: RequestContext,
) -> Result<(T, RequestContext)> {
    match serde_json::from_slice(bytes) {
        Ok(value) => Ok((value, context)),
        Err(source) if source.is_data() => {
            // A type mismatch can occur before a syntax error later in the response.
            if let Err(source) = serde_json::from_slice::<&RawValue>(bytes) {
                return Err(Error::ResponseJson { context, source });
            }
            Err(Error::Contract {
                context,
                reason: if source.to_string().starts_with("missing field") {
                    "missing field in response envelope"
                } else {
                    "unexpected response shape"
                },
                source: Some(source),
            })
        }
        Err(source) => Err(Error::ResponseJson { context, source }),
    }
}

fn has_tls_cause(mut error: &(dyn std::error::Error + 'static)) -> bool {
    loop {
        if error.is::<rustls::Error>() {
            return true;
        }
        let next = error
            .downcast_ref::<std::io::Error>()
            .and_then(std::io::Error::get_ref)
            .map(|inner| inner as &(dyn std::error::Error + 'static))
            .or_else(|| error.source());
        let Some(next) = next else {
            return false;
        };
        error = next;
    }
}

fn network_error(
    context: RequestContext,
    source: reqwest::Error,
    timeout: Duration,
    reading_body: bool,
) -> (Error, bool, Option<Duration>) {
    let (kind, hint) = if source.is_timeout() {
        let phase = if reading_body {
            "reading the response body"
        } else {
            "waiting for response headers"
        };
        (
            TransportKind::Timeout,
            format!(
                " while {phase} ({}s per attempt). Try increasing --timeout or reducing --concurrency",
                timeout.as_secs_f64()
            ),
        )
    } else if source.is_connect() && has_tls_cause(&source) {
        (
            TransportKind::Tls,
            ". Check the API URL and TLS certificate".into(),
        )
    } else if source.is_connect() {
        (
            TransportKind::Connection,
            ". Check the API URL, DNS and TLS configuration".into(),
        )
    } else if reading_body {
        (TransportKind::Read, String::new())
    } else {
        (TransportKind::Request, String::new())
    };
    let retryable = kind != TransportKind::Tls
        && (source.is_timeout() || source.is_connect() || reading_body || source.is_request());
    (
        Error::Network {
            context,
            kind,
            hint,
            source: source.without_url(),
        },
        retryable,
        None,
    )
}

fn backoff(attempt: u32) -> Duration {
    let window = (250 * 2_u64.pow(attempt.min(7))).min(30_000);
    Duration::from_millis(fastrand::u64(window / 2..=window))
}

fn retry_after(value: &str) -> Option<Duration> {
    use chrono::{DateTime, NaiveDateTime, Utc};
    if let Ok(seconds) = value.trim().parse::<u64>() {
        return Some(Duration::from_secs(seconds));
    }
    let value = value.trim();
    let date = DateTime::parse_from_rfc2822(value)
        .ok()
        .map(|date| date.with_timezone(&Utc))
        .or_else(|| {
            NaiveDateTime::parse_from_str(value, "%A, %d-%b-%y %T GMT")
                .ok()
                .map(|date| date.and_utc())
        })
        .or_else(|| {
            NaiveDateTime::parse_from_str(value, "%a %b %e %T %Y")
                .ok()
                .map(|date| date.and_utc())
        })?;
    Some((date - Utc::now()).to_std().unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_filters_and_internal_query_controls() {
        let api = Client::new(ApiOptions {
            base_url: "http://localhost:1234/pre/fix/".into(),
            ..ApiOptions::default()
        })
        .unwrap();
        let collection = &crate::COLLECTIONS[0];
        let filters = crate::collections::parse_filters(&[
            "typeId[$in][]=78".into(),
            "typeId[$in][]=a + &= é".into(),
        ])
        .unwrap();
        let query = page_query(collection, &filters, 12);
        let request = api
            .0
            .http
            .get(format!("{}{}", api.base_url(), collection.endpoint))
            .query(&query)
            .build()
            .unwrap();
        assert_eq!(request.url().path(), "/pre/fix/items");
        assert_eq!(
            request.url().query(),
            Some(
                "%24limit=50&%24skip=12&%24sort%5Bid%5D=1&typeId%5B%24in%5D%5B%5D=78&typeId%5B%24in%5D%5B%5D=a+%2B+%26%3D+%C3%A9"
            )
        );
    }

    #[test]
    fn pagination_advances_by_response_count() {
        let mut pagination = Pagination::default();
        let definition = &crate::COLLECTIONS[0];
        let first =
            serde_json::from_str(r#"{"total":3,"limit":2,"skip":0,"data":[{"id":1}]}"#).unwrap();
        pagination.advance(definition, &first).unwrap();
        assert_eq!(pagination.offset, 1);
        for (page, message) in [
            (
                r#"{"total":3,"limit":2,"skip":0,"data":[{"id":1}]}"#,
                "different offset",
            ),
            (
                r#"{"total":4,"limit":2,"skip":1,"data":[{"id":2}]}"#,
                "changed the collection total",
            ),
            (r#"{"total":3,"limit":2,"skip":1,"data":[]}"#, "empty page"),
            (
                r#"{"total":3,"limit":2,"skip":1,"data":[{"id":1}]}"#,
                "duplicate identifier",
            ),
        ] {
            let page = serde_json::from_str(page).unwrap();
            assert!(
                pagination
                    .advance(definition, &page)
                    .unwrap_err()
                    .to_string()
                    .contains(message)
            );
        }
        let last =
            serde_json::from_str(r#"{"total":3,"limit":2,"skip":1,"data":[{"id":2},{"id":3}]}"#)
                .unwrap();
        pagination.advance(definition, &last).unwrap();
        assert_eq!(pagination.offset, last.total);
    }

    #[test]
    fn backoff_is_bounded_and_retry_after_handles_dates() {
        assert!((125..=250).contains(&backoff(0).as_millis()));
        assert!((15_000..=30_000).contains(&backoff(20).as_millis()));
        assert_eq!(retry_after("2"), Some(Duration::from_secs(2)));
        assert_eq!(
            retry_after("Sun, 06 Nov 1994 08:49:37 GMT"),
            Some(Duration::ZERO)
        );
        assert_eq!(
            retry_after("Sunday, 06-Nov-94 08:49:37 GMT"),
            Some(Duration::ZERO)
        );
        assert_eq!(
            retry_after("Sun Nov  6 08:49:37 1994"),
            Some(Duration::ZERO)
        );
        assert_eq!(retry_after("invalid"), None);
    }
}
