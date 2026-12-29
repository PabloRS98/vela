//! Search engine presets and omnibox user-input normalization.

use serde::{Deserialize, Serialize};
use url::Url;

/// Built-in, deal-free search engine presets offered in the first-run selector.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SearchEngine {
    #[default]
    DuckDuckGo,
    BraveSearch,
    Startpage,
    Google,
    Custom {
        name: String,
        template: String,
    },
}

impl SearchEngine {
    /// Returns the display name shown in Settings and the first-run picker.
    pub fn display_name(&self) -> &str {
        match self {
            Self::DuckDuckGo => "DuckDuckGo",
            Self::BraveSearch => "Brave Search",
            Self::Startpage => "Startpage",
            Self::Google => "Google",
            Self::Custom { name, .. } => name.as_str(),
        }
    }

    /// Returns the URL template containing `{query}`.
    pub fn template(&self) -> &str {
        match self {
            Self::DuckDuckGo => "https://duckduckgo.com/?q={query}",
            Self::BraveSearch => "https://search.brave.com/search?q={query}",
            Self::Startpage => "https://www.startpage.com/do/search?q={query}",
            Self::Google => "https://www.google.com/search?q={query}",
            Self::Custom { template, .. } => template.as_str(),
        }
    }
}

/// Normalizes raw address bar text into a navigable `Url`.
///
/// - Preserves explicit `http://`, `https://`, `about:`, and `file://` URLs.
/// - Upgrades bare domains (`example.com`, `rust-lang.org/learn`) to `https://`.
/// - Upgrades `localhost` / `localhost:port` and IPv4 `host:port` to `http://`.
/// - Turns everything else into a percent-encoded query using `search_template`.
pub fn normalize_user_input(raw: &str, search_template: &str) -> Url {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Url::parse("about:blank").expect("about:blank is always valid");
    }

    if let Ok(parsed) = Url::parse(trimmed)
        && matches!(parsed.scheme(), "http" | "https" | "about" | "file")
    {
        return parsed;
    }

    let has_whitespace = trimmed.chars().any(char::is_whitespace);
    if !has_whitespace {
        if (trimmed == "localhost"
            || trimmed.starts_with("localhost:")
            || trimmed.starts_with("localhost/")
            || trimmed.starts_with("127.0.0.1"))
            && let Ok(url) = Url::parse(&format!("http://{trimmed}"))
        {
            return url;
        }

        if looks_like_domain(trimmed)
            && let Ok(url) = Url::parse(&format!("https://{trimmed}"))
        {
            return url;
        }
    }

    let encoded = percent_encode_query(trimmed);
    let search_url = search_template.replace("{query}", &encoded);
    Url::parse(&search_url)
        .unwrap_or_else(|_| Url::parse(&format!("https://duckduckgo.com/?q={encoded}")).unwrap())
}

fn looks_like_domain(input: &str) -> bool {
    let host = input.split('/').next().unwrap_or(input);
    let host = host.split(':').next().unwrap_or(host);
    host.contains('.') && !host.starts_with('.') && !host.ends_with('.')
}

fn percent_encode_query(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            b' ' => out.push('+'),
            b => {
                out.push('%');
                out.push(hex_upper(b >> 4));
                out.push(hex_upper(b & 0x0F));
            }
        }
    }
    out
}

fn hex_upper(nibble: u8) -> char {
    match nibble {
        0..=9 => (b'0' + nibble) as char,
        10..=15 => (b'A' + (nibble - 10)) as char,
        _ => unreachable!(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DDG: &str = "https://duckduckgo.com/?q={query}";

    #[test]
    fn preserves_explicit_urls() {
        assert_eq!(
            normalize_user_input("https://www.rust-lang.org/", DDG).as_str(),
            "https://www.rust-lang.org/"
        );
        assert_eq!(
            normalize_user_input("http://example.com/test", DDG).as_str(),
            "http://example.com/test"
        );
        assert_eq!(
            normalize_user_input("about:blank", DDG).as_str(),
            "about:blank"
        );
    }

    #[test]
    fn upgrades_bare_domains_to_https() {
        assert_eq!(
            normalize_user_input("example.com", DDG).as_str(),
            "https://example.com/"
        );
        assert_eq!(
            normalize_user_input("rust-lang.org/learn", DDG).as_str(),
            "https://rust-lang.org/learn"
        );
    }

    #[test]
    fn upgrades_localhost_to_http() {
        assert_eq!(
            normalize_user_input("localhost:3000/app", DDG).as_str(),
            "http://localhost:3000/app"
        );
        assert_eq!(
            normalize_user_input("127.0.0.1:8080", DDG).as_str(),
            "http://127.0.0.1:8080/"
        );
    }

    #[test]
    fn encodes_search_queries() {
        assert_eq!(
            normalize_user_input("rust webview2 tutorial", DDG).as_str(),
            "https://duckduckgo.com/?q=rust+webview2+tutorial"
        );
        assert_eq!(
            normalize_user_input("c++ & rust", DDG).as_str(),
            "https://duckduckgo.com/?q=c%2B%2B+%26+rust"
        );
    }

    #[test]
    fn empty_input_returns_about_blank() {
        assert_eq!(normalize_user_input("   ", DDG).as_str(), "about:blank");
    }
}
