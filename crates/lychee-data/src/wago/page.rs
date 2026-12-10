//! Extract and validate Wago's Inertia bootstrap document.
use super::Row;
use crate::{Error, Result};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;

/// A validated provider page before local filtering.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Page {
    /// Provider page number (one-based).
    pub current_page: u32,
    /// Last available page at fetch time.
    pub last_page: u32,
    /// Provider's page size.
    pub per_page: u32,
    /// Candidate count across all provider pages.
    pub total: u64,
    /// Next link checked against the query origin and search.
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub next_page_url: Option<String>,
    /// Physical rows in provider order.
    pub data: Vec<Row>,
}

#[derive(Deserialize)]
struct Bootstrap {
    component: String,
    props: Props,
}
#[derive(Deserialize)]
struct Props {
    hotfixes: Page,
}

fn entities(input: &str) -> Cow<'_, str> {
    if !input.contains('&') {
        return Cow::Borrowed(input);
    }
    let mut output = String::with_capacity(input.len());
    let mut rest = input;
    while let Some((prefix, tail)) = rest.split_once('&') {
        output.push_str(prefix);
        let end = tail
            .bytes()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == b'#')
            .count();
        let name = &tail[..end];
        let entity = match name {
            "quot" => Some('"'),
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "apos" => Some('\''),
            "nbsp" => Some('\u{a0}'),
            _ if name.starts_with("#x") || name.starts_with("#X") => {
                u32::from_str_radix(&name[2..], 16)
                    .ok()
                    .and_then(char::from_u32)
            }
            _ => name
                .strip_prefix('#')
                .and_then(|n| n.parse().ok())
                .and_then(char::from_u32),
        };
        if let Some(c) = entity
            && tail.as_bytes().get(end) == Some(&b';')
        {
            output.push(c);
            rest = &tail[end + 1..];
        } else {
            output.push('&');
            rest = tail;
        }
    }
    output.push_str(rest);
    Cow::Owned(output)
}

fn trim_space(s: &str) -> &str {
    s.trim_start_matches(|c: char| c.is_ascii_whitespace())
}

fn tag_end(s: &str) -> Option<usize> {
    let mut quote = None;
    for (i, b) in s.bytes().enumerate() {
        match quote {
            Some(q) if b == q => quote = None,
            None if matches!(b, b'"' | b'\'') => quote = Some(b),
            None if b == b'>' => return Some(i),
            _ => {}
        }
    }
    None
}

fn app_payload(mut attrs: &str) -> Option<&str> {
    attrs = trim_space(attrs);
    // Wago normally puts these two attributes first.
    for prefix in ["id=\"app\" data-page=", "id='app' data-page="] {
        if let Some(rest) = attrs.strip_prefix(prefix)
            && let Some(quote @ (b'\'' | b'"')) = rest.bytes().next()
        {
            return rest[1..].split_once(char::from(quote)).map(|(v, _)| v);
        }
    }
    let mut app = false;
    let mut page = None;
    while !attrs.is_empty() {
        let end = attrs
            .find(|c: char| c.is_ascii_whitespace() || matches!(c, '=' | '/'))
            .unwrap_or(attrs.len());
        if end == 0 {
            break;
        }
        let name = &attrs[..end];
        attrs = trim_space(&attrs[end..]);
        let Some(rest) = attrs.strip_prefix('=') else {
            continue;
        };
        attrs = trim_space(rest);
        let value;
        if let Some(quote @ (b'\'' | b'"')) = attrs.bytes().next() {
            (value, attrs) = attrs[1..].split_once(char::from(quote))?;
        } else {
            let end = attrs
                .find(|c: char| c.is_ascii_whitespace())
                .unwrap_or(attrs.len());
            (value, attrs) = attrs.split_at(end);
        }
        if name.eq_ignore_ascii_case("id") {
            app = value == "app";
        }
        if name.eq_ignore_ascii_case("data-page") {
            page = Some(value);
        }
        attrs = trim_space(attrs);
    }
    app.then_some(page).flatten()
}

fn payload(mut html: &str) -> Option<&str> {
    while let Some((_, tag)) = html.split_once('<') {
        if let Some(comment) = tag.strip_prefix("!--") {
            html = comment.split_once("-->")?.1;
            continue;
        }
        let end = tag_end(tag)?;
        let (inside, rest) = tag.split_at(end);
        html = &rest[1..];
        let name_end = inside
            .find(|c: char| c.is_ascii_whitespace() || c == '/')
            .unwrap_or(inside.len());
        let name = &inside[..name_end];
        if name.eq_ignore_ascii_case("div") {
            if let Some(value) = app_payload(&inside[name_end..]) {
                return Some(value);
            }
        } else if name.eq_ignore_ascii_case("script") || name.eq_ignore_ascii_case("style") {
            let close = if name.eq_ignore_ascii_case("script") {
                "</script"
            } else {
                "</style"
            };
            let i = html
                .match_indices("</")
                .find(|(i, _)| {
                    html.get(*i..*i + close.len())
                        .is_some_and(|s| s.eq_ignore_ascii_case(close))
                })?
                .0;
            html = &html[i..];
        }
    }
    None
}

impl Page {
    pub(super) fn validate(&self, base: &Url, search: Option<&str>) -> Result<()> {
        let bad = |why| Error::Protocol(format!("Wago page {}: {why}", self.current_page));
        if self.current_page == 0
            || self.last_page == 0
            || !(1..=256).contains(&self.per_page)
            || self.data.len() > self.per_page as usize
        {
            return Err(bad("invalid pagination bounds"));
        }
        if self.current_page > self.last_page && !self.data.is_empty() {
            return Err(bad("records beyond last page"));
        }
        if self.current_page <= self.last_page
            && self.total == 0
            && (self.current_page != 1 || self.last_page != 1 || !self.data.is_empty())
        {
            return Err(bad("inconsistent empty result"));
        }
        if self.current_page >= self.last_page {
            if self.next_page_url.is_some() {
                return Err(bad("unexpected next page"));
            }
        } else {
            let link = self
                .next_page_url
                .as_deref()
                .and_then(|s| base.join(s).ok())
                .ok_or_else(|| bad("missing or invalid next page URL"))?;
            let mut page = None;
            let mut query = None;
            for (k, v) in link.query_pairs() {
                match k.as_ref() {
                    "page" if page.is_none() => page = Some(v),
                    "search" if query.is_none() => query = Some(v),
                    _ => return Err(bad("unexpected next page parameters")),
                }
            }
            if link.origin() != base.origin()
                || link.path() != "/hotfixes"
                || link.fragment().is_some()
                || !link.username().is_empty()
                || link.password().is_some()
                || page.and_then(|s| s.parse::<u32>().ok()) != Some(self.current_page + 1)
                || query.as_deref() != search
            {
                return Err(bad("next page URL disagrees with query"));
            }
        }
        Ok(())
    }
}

/// Extract the Hotfixes component and verify pagination against the requested endpoint.
pub fn parse_page(html: &str, base_url: &str, search: Option<&str>) -> Result<Page> {
    let base = Url::parse(base_url).map_err(|e| Error::Protocol(e.to_string()))?;
    let raw =
        payload(html).ok_or_else(|| Error::Protocol("missing Wago div#app[data-page]".into()))?;
    let boot: Bootstrap = serde_json::from_str(&entities(raw))
        .map_err(|e| Error::Protocol(format!("invalid Wago page: {e}")))?;
    if boot.component != "Hotfixes" {
        return Err(Error::Protocol(format!(
            "unexpected Wago component {:?}",
            boot.component
        )));
    }
    let page = boot.props.hotfixes;
    page.validate(&base, search)?;
    Ok(page)
}
