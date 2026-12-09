//! Finding, downloading and checking a newer pAutofill for desktop.
//!
//! Releases are the `desktop-vX.Y.Z` releases of the GitHub repository. Each carries one file
//! per system and a `SHA256SUMS` file listing them, which a download must match. Installing
//! the file is the app's job; this module only gets it onto disk, checked.

use std::{fmt, path::Path, time::Duration};

use futures_util::StreamExt as _;
use reqwest::{Client, redirect::Policy};
use serde::Deserialize;
use sha2::{Digest as _, Sha256};
use tokio::io::AsyncWriteExt as _;

/// Where releases are listed. Extension and receiver releases share the repository, so the
/// list is read rather than asking for "latest".
pub const RELEASES: &str =
    "https://api.github.com/repos/Papamo-Development/pAutofill/releases?per_page=30";
/// The tag prefix of desktop releases.
const TAG: &str = "desktop-v";
/// The checksum file every desktop release carries.
pub const SUMS: &str = "SHA256SUMS";
/// The largest download accepted, well above a release's size.
const MAX_BYTES: u64 = 200 * 1024 * 1024;

/// A version as `major.minor.patch`, compared number by number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(pub u64, pub u64, pub u64);

impl Version {
    /// Reads `1.2.3`. Anything else, such as `1.2.3-beta` or `1.2`, is not a version here, so
    /// pre-releases are never offered.
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split('.').map(|part| {
            (!part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
                .then(|| part.parse().ok())
                .flatten()
        });
        let version = Self(parts.next()??, parts.next()??, parts.next()??);
        parts.next().is_none().then_some(version)
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

/// The file a system installs from, as the release workflow names it.
pub fn asset_name(version: Version, system: System) -> String {
    match system {
        System::Mac => format!("pAutofill-{version}-macos.dmg"),
        System::Windows => format!("pAutofill-{version}-windows-x64-setup.exe"),
    }
}

/// The systems that have something to install.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum System {
    Mac,
    Windows,
}

/// A newer release, with where to get its file and checksums.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Update {
    pub version: Version,
    /// The file's name, which `SHA256SUMS` lists it under.
    pub name: String,
    pub url: String,
    pub sums_url: String,
    /// The release's page, for when the app cannot install it itself.
    pub page: String,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("could not reach GitHub to check for updates")]
    Network(#[from] reqwest::Error),
    #[error("GitHub answered {0} when checking for updates")]
    Status(u16),
    #[error("the update's list of releases could not be read")]
    Listing,
    #[error("the release has no checksum for {0}")]
    NoChecksum(String),
    #[error("the downloaded update does not match its checksum")]
    Mismatch,
    #[error("the update is larger than expected")]
    TooLarge,
    #[error("could not save the update: {0}")]
    Disk(#[from] std::io::Error),
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    html_url: String,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
}

/// The newest desktop release in a GitHub release list that is newer than `current` and has
/// both this system's file and checksums.
pub fn newest(listing: &str, current: Version, system: System) -> Result<Option<Update>, Error> {
    let releases: Vec<Release> = serde_json::from_str(listing).map_err(|_| Error::Listing)?;
    Ok(releases
        .into_iter()
        .filter(|r| !r.draft && !r.prerelease)
        .filter_map(|r| {
            let version = Version::parse(r.tag_name.strip_prefix(TAG)?)?;
            (version > current).then_some(())?;
            let name = asset_name(version, system);
            let url = |wanted: &str| {
                r.assets
                    .iter()
                    .find(|a| a.name == wanted)
                    .map(|a| a.browser_download_url.clone())
            };
            Some(Update {
                version,
                url: url(&name)?,
                sums_url: url(SUMS)?,
                name,
                page: r.html_url,
            })
        })
        .max_by_key(|u| u.version))
}

/// The SHA-256 a `sha256sum` style listing gives for `name`, as 32 bytes.
pub fn checksum(sums: &str, name: &str) -> Option<[u8; 32]> {
    sums.lines().find_map(|line| {
        let (hex, file) = line.trim().split_once(char::is_whitespace)?;
        // `sha256sum` marks binary mode with a `*` before the name.
        (file.trim_start().trim_start_matches('*') == name).then_some(())?;
        let mut out = [0u8; 32];
        (hex.len() == 64).then_some(())?;
        for (byte, pair) in out.iter_mut().zip(hex.as_bytes().chunks(2)) {
            *byte = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
        }
        Some(out)
    })
}

/// A client for GitHub and its download host: it follows redirects, but only over HTTPS and
/// only to GitHub's own hosts.
pub fn client() -> Result<Client, reqwest::Error> {
    Client::builder()
        .redirect(Policy::custom(|attempt| {
            let allowed = attempt.url().scheme() == "https"
                && attempt.url().host_str().is_some_and(|host| {
                    host == "github.com"
                        || host.ends_with(".github.com")
                        || host.ends_with(".githubusercontent.com")
                });
            if attempt.previous().len() > 5 || !allowed {
                attempt.stop()
            } else {
                attempt.follow()
            }
        }))
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(600))
        .user_agent(concat!("pautofill-desktop/", env!("CARGO_PKG_VERSION")))
        .build()
}

/// Asks GitHub for a release newer than `current`.
pub async fn check(
    client: &Client,
    current: Version,
    system: System,
) -> Result<Option<Update>, Error> {
    let response = client
        .get(RELEASES)
        .header("accept", "application/vnd.github+json")
        .send()
        .await?;
    if !response.status().is_success() {
        return Err(Error::Status(response.status().as_u16()));
    }
    newest(&response.text().await?, current, system)
}

/// Downloads an update to `to` and checks it against the release's checksums. On any failure
/// the partial file is removed.
pub async fn download(client: &Client, update: &Update, to: &Path) -> Result<(), Error> {
    let result = fetch(client, update, to).await;
    if result.is_err() {
        let _ = tokio::fs::remove_file(to).await;
    }
    result
}

async fn fetch(client: &Client, update: &Update, to: &Path) -> Result<(), Error> {
    let sums = client.get(&update.sums_url).send().await?;
    if !sums.status().is_success() {
        return Err(Error::Status(sums.status().as_u16()));
    }
    let expected = checksum(&sums.text().await?, &update.name)
        .ok_or_else(|| Error::NoChecksum(update.name.clone()))?;

    let response = client.get(&update.url).send().await?;
    if !response.status().is_success() {
        return Err(Error::Status(response.status().as_u16()));
    }
    if response.content_length().is_some_and(|n| n > MAX_BYTES) {
        return Err(Error::TooLarge);
    }
    let mut file = tokio::fs::File::create(to).await?;
    let mut hash = Sha256::new();
    let mut size = 0u64;
    let mut body = response.bytes_stream();
    while let Some(chunk) = body.next().await {
        let chunk = chunk?;
        size += chunk.len() as u64;
        if size > MAX_BYTES {
            return Err(Error::TooLarge);
        }
        hash.update(&chunk);
        file.write_all(&chunk).await?;
    }
    file.flush().await?;
    if hash.finalize().as_slice() != expected {
        return Err(Error::Mismatch);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listing(releases: &[(&str, bool, &[&str])]) -> String {
        let releases: Vec<_> = releases
            .iter()
            .map(|(tag, pre, assets)| {
                serde_json::json!({
                    "tag_name": tag,
                    "draft": false,
                    "prerelease": pre,
                    "html_url": format!("https://github.com/x/y/releases/tag/{tag}"),
                    "assets": assets.iter().map(|name| serde_json::json!({
                        "name": name,
                        "browser_download_url": format!("https://github.com/x/y/releases/download/{tag}/{name}"),
                    })).collect::<Vec<_>>(),
                })
            })
            .collect();
        serde_json::to_string(&releases).unwrap()
    }

    #[test]
    fn versions() {
        assert_eq!(Version::parse("0.1.12"), Some(Version(0, 1, 12)));
        assert!(Version(0, 1, 12) > Version(0, 1, 2));
        assert!(Version(1, 0, 0) > Version(0, 99, 99));
        for bad in [
            "0.1",
            "0.1.2.3",
            "0.1.2-beta",
            "v0.1.2",
            "0..1",
            "a.b.c",
            "",
        ] {
            assert_eq!(Version::parse(bad), None, "{bad}");
        }
        assert_eq!(Version(0, 2, 0).to_string(), "0.2.0");
    }

    #[test]
    fn picks_the_newest_desktop_release_with_this_systems_file() {
        let list = listing(&[
            ("extension-v0.9.1", false, &["pautofill-chrome.zip"]),
            (
                "desktop-v0.3.0-beta",
                false,
                &["pAutofill-0.3.0-beta-macos.dmg", SUMS],
            ),
            ("desktop-v0.2.5", true, &["pAutofill-0.2.5-macos.dmg", SUMS]),
            // Windows only: not for a Mac.
            (
                "desktop-v0.2.1",
                false,
                &["pAutofill-0.2.1-windows-x64-setup.exe", SUMS],
            ),
            (
                "desktop-v0.2.0",
                false,
                &[
                    "pAutofill-0.2.0-macos.dmg",
                    "pAutofill-0.2.0-windows-x64-setup.exe",
                    SUMS,
                ],
            ),
            // No checksums: skipped.
            ("desktop-v0.1.9", false, &["pAutofill-0.1.9-macos.dmg"]),
            (
                "desktop-v0.1.2",
                false,
                &["pAutofill-0.1.2-macos.dmg", SUMS],
            ),
        ]);
        let mac = newest(&list, Version(0, 1, 2), System::Mac)
            .unwrap()
            .unwrap();
        assert_eq!(mac.version, Version(0, 2, 0));
        assert_eq!(mac.name, "pAutofill-0.2.0-macos.dmg");
        assert!(
            mac.url
                .ends_with("/desktop-v0.2.0/pAutofill-0.2.0-macos.dmg")
        );
        assert!(mac.sums_url.ends_with("/desktop-v0.2.0/SHA256SUMS"));

        let windows = newest(&list, Version(0, 1, 2), System::Windows)
            .unwrap()
            .unwrap();
        assert_eq!(windows.version, Version(0, 2, 1));

        assert_eq!(newest(&list, Version(0, 2, 0), System::Mac).unwrap(), None);
        assert!(newest("not json", Version(0, 1, 0), System::Mac).is_err());
    }

    #[test]
    fn reads_checksums() {
        let a = "7e8eb82d57b7c52c0fc1ff196637033bcd51e9d3ec065e7471154244224542fd";
        let sums = format!(
            "{a}  pAutofill-0.2.0-macos.dmg\n{}  *pAutofill-0.2.0-windows-x64-setup.exe\n",
            "00".repeat(32)
        );
        let mac = checksum(&sums, "pAutofill-0.2.0-macos.dmg").unwrap();
        assert_eq!(mac[0], 0x7e);
        assert_eq!(mac[31], 0xfd);
        assert_eq!(
            checksum(&sums, "pAutofill-0.2.0-windows-x64-setup.exe"),
            Some([0; 32])
        );
        assert_eq!(checksum(&sums, "pAutofill-0.2.0-macos"), None);
        assert_eq!(checksum("zz  x.dmg", "x.dmg"), None);
    }

    #[tokio::test]
    async fn downloads_and_checks_the_file() {
        use tokio::{
            io::{AsyncReadExt as _, AsyncWriteExt as _},
            net::TcpListener,
        };
        let body = b"the update".to_vec();
        let hex = crate::js::hex(&Sha256::digest(&body));
        let good = format!("{hex}  app.dmg\n");
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let served = body.clone();
        tokio::spawn(async move {
            loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = [0u8; 1024];
                let n = socket.read(&mut request).await.unwrap();
                let path = String::from_utf8_lossy(&request[..n])
                    .split(' ')
                    .nth(1)
                    .unwrap_or("")
                    .to_owned();
                let content = match path.as_str() {
                    "/good" => good.clone().into_bytes(),
                    "/bad" => format!("{}  app.dmg\n", "00".repeat(32)).into_bytes(),
                    _ => served.clone(),
                };
                let head = format!(
                    "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    content.len()
                );
                socket.write_all(head.as_bytes()).await.unwrap();
                socket.write_all(&content).await.unwrap();
            }
        });
        let dir = std::env::temp_dir().join(format!("pautofill-update-test-{port}"));
        std::fs::create_dir_all(&dir).unwrap();
        let to = dir.join("app.dmg");
        let update = |sums: &str| Update {
            version: Version(9, 9, 9),
            name: "app.dmg".into(),
            url: format!("http://127.0.0.1:{port}/file"),
            sums_url: format!("http://127.0.0.1:{port}/{sums}"),
            page: String::new(),
        };
        let client = Client::new();
        download(&client, &update("good"), &to).await.unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), body);
        assert!(matches!(
            download(&client, &update("bad"), &to).await,
            Err(Error::Mismatch)
        ));
        assert!(!to.exists(), "a file that fails its check is removed");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
