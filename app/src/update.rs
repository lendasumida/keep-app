//! Avisa quando há uma versão nova nas Releases do GitHub.

use serde::Deserialize;

use crate::server::http_agent;

/// `dono/repositorio`, fixado pelo workflow de publicação.
const REPOSITORY: Option<&str> = option_env!("KEEP_GITHUB_REPOSITORY");

#[derive(Clone, Debug)]
pub struct Release {
    pub version: String,
    pub url: String,
}

/// `None` quando não há novidade, o build é local ou o GitHub não respondeu.
pub fn check() -> Option<Release> {
    #[derive(Deserialize)]
    struct Latest {
        tag_name: String,
        html_url: String,
    }
    let repository = REPOSITORY.filter(|r| !r.is_empty())?;
    let mut response = http_agent()
        .get(format!("https://api.github.com/repos/{repository}/releases/latest"))
        .header("Accept", "application/vnd.github+json")
        .call()
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let latest: Latest = response.body_mut().read_json().ok()?;
    let version = latest.tag_name.trim_start_matches('v').to_owned();
    (is_newer(&version, env!("CARGO_PKG_VERSION"))
        && latest.html_url.starts_with("https://github.com/"))
    .then_some(Release { version, url: latest.html_url })
}

/// Compara versões `x.y.z`; qualquer coisa diferente disso é ignorada.
fn is_newer(candidate: &str, current: &str) -> bool {
    let parse = |version: &str| -> Option<[u64; 3]> {
        let mut parts = version.split('.').map(|p| p.parse().ok());
        let parsed = [parts.next()??, parts.next()??, parts.next()??];
        parts.next().is_none().then_some(parsed)
    };
    matches!((parse(candidate), parse(current)), (Some(a), Some(b)) if a > b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_numerically() {
        assert!(is_newer("0.10.0", "0.9.5"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("0.0.9", "0.1.0"));
        assert!(!is_newer("1.0.0-beta", "0.1.0"));
        assert!(!is_newer("1.0", "0.1.0"));
    }
}
