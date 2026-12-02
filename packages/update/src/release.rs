//! What a channel offers this board: GitHub's release JSON, trimmed.
//!
//! stable = the latest published release (GitHub's /releases/latest never
//! returns a pre-release); dev = the rolling `dev` pre-release images.yml
//! refreshes from main. Either way the board's image is the asset
//! `<image>-<board>-<version>.zip`: openHC's own (`openhc-…` on openHC's
//! releases) or, on a box running openhc-debian, that repo's
//! (`openhc-debian-…`).
use serde::{Deserialize, Serialize};

pub const REPO: &str = "The1TrueJoe/openHC";
pub const DEBIAN_REPO: &str = "The1TrueJoe/openhc-debian";
/// The add-on openhc-debian boxes get Home Assistant / Music Assistant from
/// (the flasher's Home Assistant choice), re-added after an update.
pub const ADDON_REPO: &str = "The1TrueJoe/c4-ea-homeassistant";
pub const ADDON_ASSET: &str = "openhc-ha.tar.gz";

/// Where a box's images come from.
#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    pub repo: &'static str,
    /// The asset name's first part: `openhc` or `openhc-debian`.
    pub prefix: &'static str,
}
pub const OPENHC: Source = Source { repo: REPO, prefix: "openhc" };
pub const DEBIAN: Source = Source { repo: DEBIAN_REPO, prefix: "openhc-debian" };

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Default, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    /// Published releases.
    #[default]
    Stable,
    /// The rolling dev pre-release: main's latest build for each board.
    Dev,
}

impl Channel {
    pub fn parse(s: &str) -> Option<Channel> {
        match s.trim().to_ascii_lowercase().as_str() {
            "stable" => Some(Channel::Stable),
            "dev" => Some(Channel::Dev),
            _ => None,
        }
    }
    pub fn api_url(self, repo: &str) -> String {
        match self {
            Channel::Stable => format!("https://api.github.com/repos/{repo}/releases/latest"),
            Channel::Dev => format!("https://api.github.com/repos/{repo}/releases/tags/dev"),
        }
    }
}

#[derive(Deserialize, Serialize, Clone, Debug, PartialEq, utoipa::ToSchema)]
pub struct Asset {
    pub name: String,
    // GitHub's asset also has `url` (the API's); an alias for it would make
    // every real release a duplicate-field error.
    #[serde(rename = "browser_download_url")]
    pub url: String,
    #[serde(default)]
    pub size: u64,
}

#[derive(Deserialize, Default)]
pub struct GhRelease {
    #[serde(default)]
    pub assets: Vec<Asset>,
}

/// The version an asset carries if it is THIS board's image. Board names share
/// prefixes (ea1-v2 / ea1-v2-poe), so after `<prefix>-<board>-` what follows
/// must look like a version — a release tag (v1.2.0, 2026.10), `<sha>-dev`
/// (openHC's dev builds) or `<sha>` (openhc-debian's) — not the rest of a
/// longer board name.
pub fn version_for(asset: &str, prefix: &str, board: &str) -> Option<String> {
    let v = asset.strip_prefix(&format!("{prefix}-{board}-"))?.strip_suffix(".zip")?;
    let tag = v.strip_prefix('v').unwrap_or(v);
    let is_tag = tag.chars().next().is_some_and(|c| c.is_ascii_digit());
    let sha = |s: &str| s.len() >= 7 && s.chars().all(|c| c.is_ascii_hexdigit());
    let is_dev = v.strip_suffix("-dev").is_some_and(sha) || sha(v);
    (is_tag || is_dev).then(|| v.to_string())
}

/// This board's image on a release, with its version.
pub fn pick(rel: &GhRelease, src: &Source, board: &str) -> Option<(Asset, String)> {
    rel.assets.iter().find_map(|a| version_for(&a.name, src.prefix, board).map(|v| (a.clone(), v)))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn a(n: &str) -> Asset {
        Asset { name: n.into(), url: format!("https://x/{n}"), size: 1 }
    }
    #[test]
    fn picks_this_boards_image_only() {
        let rel = GhRelease {
            assets: vec![a("openhc-ea1-v2-poe-1a2b3c4-dev.zip"), a("openhc-ea1-v2-9f8e7d6-dev.zip"), a("openhc-hc800-d7893a7-dev.zip")],
        };
        assert_eq!(pick(&rel, &OPENHC, "ea1-v2").unwrap().1, "9f8e7d6-dev");
        assert_eq!(pick(&rel, &OPENHC, "ea1-v2-poe").unwrap().1, "1a2b3c4-dev");
        assert_eq!(pick(&rel, &OPENHC, "hc800").unwrap().1, "d7893a7-dev");
        assert!(pick(&rel, &OPENHC, "ca1").is_none());
        assert!(pick(&rel, &DEBIAN, "hc800").is_none());
    }
    #[test]
    fn picks_openhc_debians_image() {
        let rel = GhRelease {
            assets: vec![a("openhc-debian-ea1-v2-poe-ed72662.zip"), a("openhc-debian-hc800-ed72662.zip"), a("openhc-hc800-d7893a7-dev.zip")],
        };
        assert_eq!(pick(&rel, &DEBIAN, "hc800").unwrap().1, "ed72662");
        assert_eq!(pick(&rel, &OPENHC, "hc800").unwrap().1, "d7893a7-dev");
        assert!(pick(&rel, &DEBIAN, "ea1-v2").is_none());
        assert_eq!(version_for("openhc-debian-hc800-v0.2.0.zip", "openhc-debian", "hc800").as_deref(), Some("v0.2.0"));
    }
    #[test]
    fn release_versions() {
        assert_eq!(version_for("openhc-ca1-v1.2.0.zip", "openhc", "ca1").as_deref(), Some("v1.2.0"));
        assert_eq!(version_for("openhc-ca1-2026.10.zip", "openhc", "ca1").as_deref(), Some("2026.10"));
        assert!(version_for("openhc-ca1-notes.zip", "openhc", "ca1").is_none());
        assert!(version_for("ohc-flasher-v1.2.0-linux", "openhc", "ca1").is_none());
    }
    #[test]
    fn parses_githubs_asset_json() {
        let j = r#"{"assets":[{"url":"https://api.github.com/repos/x/releases/assets/1","name":"openhc-hc250-a058d1c-dev.zip","size":7,"browser_download_url":"https://github.com/x/openhc-hc250-a058d1c-dev.zip"}]}"#;
        let rel: GhRelease = serde_json::from_str(j).unwrap();
        let (a, v) = pick(&rel, &OPENHC, "hc250").unwrap();
        assert_eq!((a.url.as_str(), v.as_str()), ("https://github.com/x/openhc-hc250-a058d1c-dev.zip", "a058d1c-dev"));
    }
    #[test]
    fn channels() {
        assert_eq!(Channel::parse(" Dev "), Some(Channel::Dev));
        assert!(Channel::parse("beta").is_none());
        assert!(Channel::Stable.api_url(REPO).ends_with("/openHC/releases/latest"));
        assert!(Channel::Dev.api_url(DEBIAN_REPO).ends_with("/openhc-debian/releases/tags/dev"));
    }
}
