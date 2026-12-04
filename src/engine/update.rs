//! Read-only, on-demand check. No account credentials or proxy key are sent.
use anyhow::{Context, Result, bail, ensure};
use reqwest::Client;
use semver::Version;
use serde::Deserialize;
use std::{cmp::Ordering, time::Duration};

const API: &str = "https://api.github.com/repos/dianhsu/copilot-proxy-rs/releases/latest";
const RELEASES: &str = "https://github.com/dianhsu/copilot-proxy-rs/releases/tag";
#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
}
fn compare(r: Release, current: &str) -> Result<(String, Option<String>)> {
    let tag = r.tag_name;
    let latest = Version::parse(tag.strip_prefix('v').unwrap_or(&tag)).context("发布版本号无效")?;
    ensure!(
        !r.draft && !r.prerelease && latest.pre.is_empty(),
        "没有可用的正式版本"
    );
    Ok(match latest.cmp_precedence(&Version::parse(current)?) {
        Ordering::Greater => (
            format!("发现新版本 v{latest}"),
            Some(format!("{RELEASES}/{tag}")),
        ),
        Ordering::Equal => ("当前已是最新稳定版".into(), None),
        Ordering::Less => (format!("当前版本高于已发布的稳定版 v{latest}"), None),
    })
}
pub async fn check(client: &Client) -> Result<(String, Option<String>)> {
    let r = client
        .get(API)
        .header("Accept", "application/vnd.github+json")
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .context("无法连接 GitHub，请检查网络后重试")?;
    match r.status().as_u16() {
        200 => compare(
            r.json().await.context("无法读取 GitHub 版本信息")?,
            env!("CARGO_PKG_VERSION"),
        ),
        404 => bail!("未找到正式发布版本"),
        403 | 429 => bail!("GitHub 拒绝或限制了请求，请稍后重试"),
        code => bail!("GitHub 返回 HTTP {code}，请稍后重试"),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn release(tag: &str) -> Release {
        Release {
            tag_name: tag.into(),
            draft: false,
            prerelease: false,
        }
    }
    #[test]
    fn compares_numeric_versions_and_links_only_newer() {
        assert_eq!(
            compare(release("v0.1.10"), "0.1.9").unwrap().1.unwrap(),
            format!("{RELEASES}/v0.1.10")
        );
        for tag in ["v0.1.9", "v0.1.8"] {
            assert!(compare(release(tag), "0.1.9").unwrap().1.is_none())
        }
    }
    #[test]
    fn rejects_nonstable_or_malformed_releases() {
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
            assert!(compare(r, "0.1.3").is_err())
        }
    }
}
