use anyhow::{anyhow, bail, Context, Result};
use once_cell::sync::Lazy;
use regex::Regex;
use reqwest::blocking::Client;
use reqwest::header::{ACCEPT, ACCEPT_LANGUAGE, COOKIE, USER_AGENT};
use scraper::{Html, Selector};
use std::collections::{HashMap, HashSet};

static ITEM_ID_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"/marketplace/item/([0-9]+)").expect("valid item id regex"));
static PRICE_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(?ix)
            ^
            (
                free
                |
                (?:[$€£]|ca\$|c\$|a\$)?
                \s*
                \d[\d,]*(?:\.\d{2})?
                (?:\s*(?:usd|eur|gbp|cad|aud|nzd))?
            )
            $
        ",
    )
    .expect("valid price regex")
});

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Listing {
    pub id: String,
    pub keyword: String,
    pub title: String,
    pub price: String,
    pub url: String,
}

pub fn fetch_keyword_listings(
    client: &Client,
    keyword: &str,
    cookie_header: &str,
    user_agent: &str,
) -> Result<Vec<Listing>> {
    let url = "https://www.facebook.com/marketplace/search";
    let mut request = client
        .get(url)
        .query(&[("query", keyword)])
        .header(
            ACCEPT,
            "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
        )
        .header(ACCEPT_LANGUAGE, "en-US,en;q=0.9")
        .header(USER_AGENT, user_agent);

    if !cookie_header.trim().is_empty() {
        request = request.header(COOKIE, cookie_header.trim());
    }

    let response = request.send().context("request to Facebook failed")?;
    let status = response.status();
    let final_url = response.url().to_string();
    let body = response.text().context("failed to read response body")?;

    if !status.is_success() {
        bail!("Facebook returned HTTP {status}");
    }

    if looks_like_login_page(&final_url, &body) {
        bail!(
            "Facebook returned a login/home page. Add valid logged-in cookies (for example c_user and xs)."
        );
    }

    let listings = parse_marketplace_html(&body, keyword);
    if listings.is_empty() {
        return Err(anyhow!(
            "No listings parsed. Facebook markup may have changed or the request was blocked."
        ));
    }

    Ok(listings)
}

fn looks_like_login_page(final_url: &str, body: &str) -> bool {
    if final_url == "https://www.facebook.com/" {
        return true;
    }

    let checks = [
        "Log Into Facebook",
        "Create new account",
        "meta property=\"og:url\" content=\"https://www.facebook.com/\"",
    ];
    checks.iter().any(|needle| body.contains(needle))
}

pub fn parse_marketplace_html(html: &str, keyword: &str) -> Vec<Listing> {
    let document = Html::parse_document(html);
    let anchor_selector =
        Selector::parse(r#"a[href*="/marketplace/item/"]"#).expect("valid CSS selector");
    let mut listings_by_id: HashMap<String, Listing> = HashMap::new();
    let mut seen_href = HashSet::new();

    for anchor in document.select(&anchor_selector) {
        let Some(href) = anchor.value().attr("href") else {
            continue;
        };

        let normalized_href = normalize_href(href);
        let Some(id) = extract_item_id(&normalized_href) else {
            continue;
        };

        if !seen_href.insert(normalized_href.clone()) {
            continue;
        }

        let text_chunks = collect_text_chunks(&anchor.text().collect::<Vec<_>>().join(" "));
        let (title, price) = extract_title_and_price(&text_chunks);

        let listing = Listing {
            id: id.clone(),
            keyword: keyword.to_owned(),
            title,
            price,
            url: normalized_href,
        };
        listings_by_id.entry(id).or_insert(listing);
    }

    let mut listings: Vec<Listing> = listings_by_id.into_values().collect();
    listings.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase()));
    listings
}

fn normalize_href(href: &str) -> String {
    if href.starts_with("http://") || href.starts_with("https://") {
        href.to_string()
    } else {
        format!("https://www.facebook.com{href}")
    }
}

fn extract_item_id(url: &str) -> Option<String> {
    ITEM_ID_RE
        .captures(url)
        .and_then(|captures| captures.get(1).map(|item| item.as_str().to_owned()))
}

fn collect_text_chunks(text_blob: &str) -> Vec<String> {
    let collapsed = text_blob
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .trim()
        .to_owned();

    if collapsed.is_empty() {
        return Vec::new();
    }

    collapsed
        .split(" · ")
        .flat_map(|piece| piece.split(" - "))
        .flat_map(|piece| piece.split("  "))
        .map(str::trim)
        .filter(|piece| !piece.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

fn extract_title_and_price(chunks: &[String]) -> (String, String) {
    let mut price = "Unknown".to_string();
    let mut title = "Untitled listing".to_string();

    for chunk in chunks {
        if price == "Unknown" {
            let mut split = chunk.splitn(2, ' ');
            let first = split.next().unwrap_or_default();
            if looks_like_price(first) {
                price = first.to_owned();
                if let Some(rest) = split.next() {
                    let rest = rest.trim();
                    if is_probable_title(rest) {
                        title = rest.to_owned();
                        break;
                    }
                }
                continue;
            }
        }

        if price == "Unknown" && looks_like_price(chunk) {
            price = chunk.clone();
            continue;
        }

        if is_probable_title(chunk) {
            title = chunk.clone();
            break;
        }
    }

    if title == "Untitled listing" {
        if let Some(first) = chunks.first() {
            title = first.clone();
        }
    }

    (title, price)
}

fn looks_like_price(text: &str) -> bool {
    let lowered = text.to_lowercase();
    if lowered.contains(" to ") && lowered.contains('$') {
        return true;
    }
    PRICE_RE.is_match(lowered.trim())
}

fn is_probable_title(text: &str) -> bool {
    if text.len() < 3 || looks_like_price(text) {
        return false;
    }

    let lowered = text.to_lowercase();
    let blocked = [
        "listed",
        "miles away",
        "pickup",
        "delivery",
        "new",
        "used",
        "save",
    ];

    !blocked.iter().any(|needle| lowered == *needle)
}

#[cfg(test)]
mod tests {
    use super::{parse_marketplace_html, Listing};

    fn first(listings: Vec<Listing>) -> Listing {
        listings
            .into_iter()
            .next()
            .expect("expected at least one listing")
    }

    #[test]
    fn parses_listing_anchor() {
        let html = r#"
            <html>
                <body>
                    <a href="/marketplace/item/12345/">
                        <span>$180</span>
                        <span>Vintage Desk</span>
                    </a>
                </body>
            </html>
        "#;

        let listing = first(parse_marketplace_html(html, "desk"));
        assert_eq!(listing.id, "12345");
        assert_eq!(listing.keyword, "desk");
        assert_eq!(listing.price, "$180");
        assert_eq!(listing.title, "Vintage Desk");
        assert_eq!(
            listing.url,
            "https://www.facebook.com/marketplace/item/12345/"
        );
    }

    #[test]
    fn deduplicates_same_item_id() {
        let html = r#"
            <a href="/marketplace/item/555/"><span>$40</span><span>Chair</span></a>
            <a href="/marketplace/item/555/?ref=dup"><span>$40</span><span>Chair</span></a>
        "#;
        let listings = parse_marketplace_html(html, "chair");
        assert_eq!(listings.len(), 1);
        assert_eq!(listings[0].id, "555");
    }
}
