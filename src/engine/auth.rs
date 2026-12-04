use anyhow::{Context, Result, bail, ensure};
use reqwest::{Client, RequestBuilder};
use serde_json::Value as V;
use std::{
    collections::HashSet,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::Mutex;
const CLIENT: &str = "Iv1.b507a08c87ecfe98";
pub const VERIFY: &str = "https://github.com/login/device";
async fn github(r: RequestBuilder) -> Result<V> {
    Ok(r.timeout(Duration::from_secs(15))
        .header("accept", "application/json")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?)
}
pub async fn login(client: &Client, show: impl FnOnce(String)) -> Result<Arc<Account>> {
    let d = github(
        client
            .post("https://github.com/login/device/code")
            .form(&[("client_id", CLIENT), ("scope", "read:user")]),
    )
    .await?;
    let code = d["user_code"].as_str().context("缺少设备码")?;
    ensure!(
        d["verification_uri"] == VERIFY
            && (4..=32).contains(&code.len())
            && code
                .bytes()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'-'),
        "无效的设备码"
    );
    let device = d["device_code"].as_str().context("缺少设备码")?;
    let deadline =
        Instant::now() + Duration::from_secs(d["expires_in"].as_u64().unwrap_or(0).min(86400));
    let mut interval = d["interval"].as_u64().unwrap_or(5).max(1);
    show(code.into());
    loop {
        ensure!(
            deadline.saturating_duration_since(Instant::now()).as_secs() > interval,
            "设备码已过期"
        );
        tokio::time::sleep(Duration::from_secs(interval)).await;
        let v = github(
            client
                .post("https://github.com/login/oauth/access_token")
                .form(&[
                    ("client_id", CLIENT),
                    ("device_code", device),
                    ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                ]),
        )
        .await?;
        match v["error"].as_str() {
            Some("authorization_pending") => continue,
            Some("slow_down") => {
                interval = (interval + 5).max(v["interval"].as_u64().unwrap_or(0));
                continue;
            }
            Some(_) => bail!("授权取消或设备码已失效"),
            None => {
                let a = Account::new(v["access_token"].as_str().context("缺少登录令牌")?.into());
                a.credential(client, None).await?;
                return Ok(a);
            }
        }
    }
}
pub struct Account {
    pub github: String,
    cache: Mutex<Option<(String, i64)>>,
    pub catalog: Mutex<Option<(Instant, HashSet<String>)>>,
    exchange: String,
}
impl Account {
    pub fn new(github: String) -> Arc<Self> {
        Arc::new(Self {
            github,
            cache: Mutex::new(None),
            catalog: Mutex::new(None),
            exchange: "https://api.github.com/copilot_internal/v2/token".into(),
        })
    }
    #[cfg(test)]
    pub fn mock(exchange: String) -> Arc<Self> {
        let mut a = Self::new("mock".into());
        Arc::get_mut(&mut a).unwrap().exchange = exchange;
        a
    }
    pub async fn credential(&self, client: &Client, rejected: Option<&str>) -> Result<String> {
        let mut cache = self.cache.lock().await;
        let now = chrono::Utc::now().timestamp();
        if let Some((token, exp)) = &*cache
            && *exp > now + 60
            && Some(token.as_str()) != rejected
        {
            return Ok(token.clone());
        }
        let v = github(
            client
                .get(&self.exchange)
                .header("Authorization", format!("token {}", self.github)),
        )
        .await?;
        let token = v["token"]
            .as_str()
            .filter(|s| !s.is_empty())
            .context("缺少 Copilot 令牌")?;
        let exp = v["expires_at"]
            .as_i64()
            .or_else(|| {
                chrono::DateTime::parse_from_rfc3339(v["expires_at"].as_str()?)
                    .ok()
                    .map(|v| v.timestamp())
            })
            .or_else(|| now.checked_add(v["expires_in"].as_i64()?))
            .unwrap_or(0);
        ensure!(exp > now, "Copilot 令牌已过期");
        *cache = Some((token.into(), exp));
        Ok(token.into())
    }
}
