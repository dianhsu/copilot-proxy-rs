use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{
    io::{self, Write},
    path::Path,
};

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub port: u16,
    pub timeout_seconds: u64,
    pub start_proxy: bool,
    pub usage_period: String,
    pub errors_only: bool,
    #[serde(flatten)]
    extra: Map<String, Value>,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            port: 4141,
            timeout_seconds: 240,
            start_proxy: true,
            usage_period: "day".into(),
            errors_only: true,
            extra: Map::new(),
        }
    }
}
impl Settings {
    fn validate(&self) -> Result<()> {
        ensure!(self.port > 0, "端口范围为 1 至 65535");
        ensure!(
            (1..=3600).contains(&self.timeout_seconds),
            "超时范围为 1 至 3600 秒"
        );
        ensure!(
            matches!(
                self.usage_period.as_str(),
                "hour" | "day" | "month" | "total"
            ),
            "无效的统计周期"
        );
        Ok(())
    }
    pub fn load(path: &Path) -> Result<Self> {
        match std::fs::read(path) {
            Ok(bytes) => {
                let settings: Self =
                    serde_json::from_slice(&bytes).context("无法读取 settings.json")?;
                settings.validate()?;
                Ok(settings)
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.into()),
        }
    }
    pub fn save(&self, path: &Path) -> Result<()> {
        self.validate()?;
        let mut f = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
        serde_json::to_writer_pretty(&mut f, self)?;
        f.flush()?;
        f.persist(path)?;
        Ok(())
    }
    pub fn changed(&self, field: &str, value: &Value) -> Result<Self> {
        ensure!(
            matches!(
                field,
                "port" | "timeout_seconds" | "start_proxy" | "usage_period" | "errors_only"
            ),
            "未知设置"
        );
        let mut v = serde_json::to_value(self)?;
        v[field] = value.clone();
        let next: Self = serde_json::from_value(v).context("无效的设置值")?;
        next.validate()?;
        Ok(next)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn updates_preserve_legacy_port_and_unknown_fields() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        std::fs::write(&path, r#"{"port":4234,"custom":11}"#).unwrap();
        let v = Settings::load(&path).unwrap();
        assert_eq!(v.timeout_seconds, 240);
        let v = v.changed("start_proxy", &json!(false)).unwrap();
        v.save(&path).unwrap();
        assert!(v.changed("timeout_seconds", &json!(0)).is_err());
        let v = Settings::load(&path).unwrap();
        assert!(!v.start_proxy);
        assert_eq!(v.port, 4234);
        assert_eq!(v.extra["custom"], 11);
    }
}
