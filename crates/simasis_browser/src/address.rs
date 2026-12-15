use url::Url;

/// What an address bar entry means: an address, or words to search for.
pub fn resolve(text: &str) -> Option<String> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    if let Ok(url) = Url::parse(text)
        && allowed(&url)
        && url.host_str().is_some()
    {
        return Some(url.into());
    }
    let host = text.split(['/', '?', '#']).next().unwrap_or_default();
    let name = host
        .rsplit_once(':')
        .filter(|(_, port)| port.parse::<u16>().is_ok())
        .map_or(host, |(name, _)| name);
    let local = name == "localhost"
        || name.ends_with(".localhost")
        || name.ends_with(".test")
        || name.parse::<std::net::Ipv4Addr>().is_ok()
        || (name.starts_with('[') && name.ends_with(']'));
    let looks_like_host = !text.contains(char::is_whitespace)
        && (local || (name.contains('.') && !name.starts_with('.') && !name.ends_with('.')));
    if looks_like_host {
        let scheme = if local { "http" } else { "https" };
        if let Ok(url) = Url::parse(&format!("{scheme}://{text}")) {
            return Some(url.into());
        }
    }
    Some(format!(
        "https://www.google.com/search?q={}",
        urlencoding::encode(text)
    ))
}

/// Pages can only take the tab to other web pages, never to local files or other apps.
pub fn allowed(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_and_searches() {
        for (typed, expected) in [
            ("https://example.com/a?b=c", "https://example.com/a?b=c"),
            ("example.com", "https://example.com/"),
            ("localhost:3000/app", "http://localhost:3000/app"),
            ("127.0.0.1:8080", "http://127.0.0.1:8080/"),
            ("shop.test", "http://shop.test/"),
            ("example.com:8443/x", "https://example.com:8443/x"),
            (
                "rust lifetimes",
                "https://www.google.com/search?q=rust%20lifetimes",
            ),
            (
                "what is node.js",
                "https://www.google.com/search?q=what%20is%20node.js",
            ),
        ] {
            assert_eq!(resolve(typed).as_deref(), Some(expected), "{typed}");
        }
        assert_eq!(resolve("  "), None);
    }

    #[test]
    fn other_schemes_never_open() {
        for typed in [
            "file:///etc/passwd",
            "javascript:alert(1)",
            "zed://settings",
        ] {
            let address = resolve(typed).unwrap_or_default();
            assert!(
                address.starts_with("https://www.google.com/"),
                "{typed}: {address}"
            );
        }
    }
}
