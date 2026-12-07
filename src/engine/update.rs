//! Release metadata uses the current GitHub session; package downloads stay anonymous.
use anyhow::{Context, Result, bail, ensure};
use reqwest::{Client, RequestBuilder};
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    cmp::Ordering,
    io::Write,
    path::{Path, PathBuf},
    time::Duration,
};

const API: &str = "https://api.github.com/repos/dianhsu/copilot-proxy-rs/releases/latest";
const DOWNLOAD: &str = "https://github.com/dianhsu/copilot-proxy-rs/releases/download";
const MAX_SIZE: u64 = 512 * 1024 * 1024;

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}
#[derive(Deserialize)]
struct Asset {
    name: String,
    digest: Option<String>,
    size: u64,
}
fn platform_suffix(os: &str, arch: &str) -> Option<&'static str> {
    Some(match (os, arch) {
        ("windows", "x86_64") => "windows-x64.msi",
        ("windows", "aarch64") => "windows-arm64.msi",
        ("macos", "aarch64") => "macos-arm64.dmg",
        ("linux", "x86_64") => "linux-x64.deb",
        ("linux", "aarch64") => "linux-arm64.deb",
        _ => return None,
    })
}
fn compare(r: &Release, current: &str) -> Result<(String, bool)> {
    let tag = &r.tag_name;
    let latest = Version::parse(tag.strip_prefix('v').unwrap_or(tag)).context("发布版本号无效")?;
    ensure!(
        !r.draft && !r.prerelease && latest.pre.is_empty(),
        "没有可用的正式版本"
    );
    Ok(match latest.cmp_precedence(&Version::parse(current)?) {
        Ordering::Greater => (format!("发现新版本 v{latest}"), true),
        Ordering::Equal => ("当前已是最新稳定版".into(), false),
        Ordering::Less => (format!("当前版本高于已发布的稳定版 v{latest}"), false),
    })
}
struct Package {
    tag: String,
    name: String,
    sha256: String,
    size: u64,
}
fn package(r: Release, suffix: &str) -> Result<Package> {
    let name = format!("copilot-proxy-{}-{suffix}", r.tag_name);
    let legacy = format!("copilot-proxy-{suffix}");
    let asset = r
        .assets
        .iter()
        .find(|a| a.name == name)
        .or_else(|| r.assets.iter().find(|a| a.name == legacy))
        .context("此版本没有适合当前系统的安装包")?;
    let sha256 = asset
        .digest
        .as_deref()
        .and_then(|d| d.strip_prefix("sha256:"))
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .context("安装包缺少有效的 SHA-256 校验值")?;
    ensure!((1..=MAX_SIZE).contains(&asset.size), "安装包大小无效");
    Ok(Package {
        tag: r.tag_name,
        name: asset.name.clone(),
        size: asset.size,
        sha256: sha256.to_owned(),
    })
}
pub(super) fn release_request(client: &Client, github_token: Option<&str>) -> RequestBuilder {
    let request = client
        .get(API)
        .header("Accept", "application/vnd.github+json")
        .timeout(Duration::from_secs(15));
    match github_token {
        Some(token) => request.bearer_auth(token),
        None => request,
    }
}
async fn latest(request: RequestBuilder) -> Result<Release> {
    let r = request
        .send()
        .await
        .context("无法连接 GitHub，请检查网络后重试")?;
    match r.status().as_u16() {
        200 => r.json().await.context("无法读取 GitHub 版本信息"),
        401 => bail!("GitHub 授权无效，请重新连接账号后重试"),
        404 => bail!("未找到正式发布版本"),
        403 | 429 => bail!("GitHub 拒绝或限制了请求，请稍后重试"),
        code => bail!("GitHub 返回 HTTP {code}，请稍后重试"),
    }
}
async fn save(mut response: reqwest::Response, pkg: &Package, dir: &Path) -> Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    let mut hash = Sha256::new();
    let mut received = 0u64;
    while let Some(bytes) = response.chunk().await? {
        received += bytes.len() as u64;
        ensure!(received <= pkg.size, "下载超过预期大小");
        tmp.write_all(&bytes)?;
        hash.update(&bytes);
    }
    ensure!(
        received == pkg.size && format!("{:x}", hash.finalize()).eq_ignore_ascii_case(&pkg.sha256),
        "安装包校验失败，请重试"
    );
    let path = dir.join(&pkg.name);
    tmp.persist(&path).context("无法保存已校验的安装包")?;
    Ok(path)
}
// Only return a local installer path after checking the exact version the user selected.
pub async fn run(
    request: RequestBuilder,
    selected: Option<&str>,
    dir: &Path,
) -> Result<(String, Option<String>, Option<PathBuf>)> {
    let release = latest(request).await?;
    let (message, newer) = compare(&release, env!("CARGO_PKG_VERSION"))?;
    if !newer {
        return Ok((message, None, None));
    }
    let suffix = platform_suffix(std::env::consts::OS, std::env::consts::ARCH)
        .context("当前平台暂无安装包")?;
    let pkg = package(release, suffix)?;
    let Some(tag) = selected else {
        return Ok((message, Some(pkg.tag), None));
    };
    ensure!(tag == pkg.tag, "发布版本已变更，请重新检查更新");
    let client = Client::builder()
        .user_agent("copilot-proxy-updater")
        .https_only(true)
        .timeout(Duration::from_secs(300))
        .build()?;
    let response = client
        .get(format!("{DOWNLOAD}/{}/{}", pkg.tag, pkg.name))
        .send()
        .await?
        .error_for_status()?;
    let path = save(response, &pkg, &dir.join("updates")).await?;
    Ok((
        format!("下载完成，SHA-256 校验通过：{}", path.display()),
        None,
        Some(path),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str) -> Release {
        Release {
            tag_name: tag.into(),
            draft: false,
            prerelease: false,
            assets: vec![],
        }
    }

    #[test]
    fn release_auth_is_per_request() {
        use reqwest::header::AUTHORIZATION;
        let client = Client::new();
        let signed_in = release_request(&client, Some("test-session"))
            .build()
            .unwrap();
        assert_eq!(signed_in.url().as_str(), API);
        assert_eq!(signed_in.headers()[AUTHORIZATION], "Bearer test-session");
        let signed_out = release_request(&client, None).build().unwrap();
        assert!(!signed_out.headers().contains_key(AUTHORIZATION));
    }
    #[test]
    fn offers_only_newer_stable_versions() {
        assert!(compare(&release("v0.1.10"), "0.1.9").unwrap().1);
        for tag in ["v0.1.9", "v0.1.8"] {
            assert!(!compare(&release(tag), "0.1.9").unwrap().1);
        }
        for r in [
            release("v1.0.0-rc.1"),
            release("../../other"),
            Release {
                draft: true,
                ..release("v1.0.0")
            },
            Release {
                prerelease: true,
                ..release("v1.0.0")
            },
        ] {
            assert!(compare(&r, "0.1.3").is_err());
        }
    }
    fn with_asset(name: &str) -> Release {
        Release {
            assets: vec![Asset {
                name: name.into(),
                size: 3,
                digest: Some(format!("sha256:{:x}", Sha256::digest(b"abc"))),
            }],
            ..release("v1.2.3")
        }
    }
    #[test]
    fn selects_only_matching_assets_with_a_checksum() {
        let suffix = platform_suffix("windows", "aarch64").unwrap();
        for name in [
            "copilot-proxy-v1.2.3-windows-arm64.msi",
            "copilot-proxy-windows-arm64.msi",
        ] {
            assert_eq!(package(with_asset(name), suffix).unwrap().name, name);
        }
        assert!(package(with_asset("copilot-proxy-windows-x64.msi"), suffix).is_err());
        let mut r = with_asset("copilot-proxy-windows-arm64.msi");
        r.assets[0].digest = None;
        assert!(package(r, suffix).is_err());
        assert!(platform_suffix("macos", "x86_64").is_none());
    }
    #[tokio::test]
    async fn publishes_only_complete_verified_files() {
        let dir = tempfile::tempdir().unwrap();
        let pkg = package(
            with_asset("copilot-proxy-windows-x64.msi"),
            "windows-x64.msi",
        )
        .unwrap();
        for body in ["ab", "abcd", "xyz"] {
            let response = axum::http::Response::new(body).into();
            assert!(save(response, &pkg, dir.path()).await.is_err());
            assert_eq!(dir.path().read_dir().unwrap().count(), 0);
        }
        let path = save(axum::http::Response::new("abc").into(), &pkg, dir.path())
            .await
            .unwrap();
        assert_eq!(std::fs::read(path).unwrap(), b"abc");
    }
}
