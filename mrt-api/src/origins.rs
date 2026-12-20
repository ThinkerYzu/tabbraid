// Each viewer owns its API processes, including replacements. Install the same
// immutable policy before creating stores, direct channels or worker threads.
use std::sync::OnceLock;
use url::Url;

static POLICY: OnceLock<Vec<url::Origin>> = OnceLock::new();

fn parse(raw: &str) -> Option<Vec<url::Origin>> {
    let entries: Vec<String> = serde_json::from_str(raw).ok()?;
    entries
        .into_iter()
        .map(|entry| {
            let authority = entry.split_once("://")?.1;
            if authority.contains(['*', '/', '?', '#', '@', '\\'])
                || authority.ends_with(':')
                || entry.chars().any(|c| c.is_control() || c.is_whitespace())
            {
                return None;
            }
            let url = Url::parse(&entry).ok()?;
            (url.scheme() == "https").then(|| url.origin())
        })
        .collect()
}

pub fn install() {
    if let Some(raw) = std::env::var_os("API_HTTPS_ORIGINS") {
        let Some(list) = raw.to_str().and_then(parse) else {
            eprintln!("Invalid HTTPS origin list");
            std::process::exit(2);
        };
        POLICY.set(list).unwrap();
    }
}

pub fn restricted() -> bool {
    POLICY.get().is_some()
}

pub fn permits(url: &Url) -> bool {
    POLICY.get().is_none_or(|list| {
        url.scheme() == "https"
            && url.username().is_empty()
            && url.password().is_none()
            && list.contains(&url.origin())
    })
}
