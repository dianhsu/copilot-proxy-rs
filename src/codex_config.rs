//! Edit only the user config and the exact `copilot_proxy` provider, never another alias.
use anyhow::{Context, Result, ensure};
use directories::BaseDirs;
use std::{
    fs,
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
};
use toml_edit::{Array, DocumentMut, Item, Table, TableLike, value};

pub const ID: &str = "copilot_proxy";
pub const TOKEN_ARG: &str = "--print-codex-token";
pub fn path() -> Result<PathBuf> {
    let home = match std::env::var_os("CODEX_HOME").filter(|p| !p.is_empty()) {
        Some(p) => PathBuf::from(p),
        None => BaseDirs::new()
            .context("无法定位用户目录")?
            .home_dir()
            .join(".codex"),
    };
    ensure!(home.is_absolute(), "CODEX_HOME 必须是绝对路径");
    Ok(home.join("config.toml"))
}
fn read(path: &Path) -> Result<Option<String>> {
    match fs::symlink_metadata(path) {
        Ok(m) => ensure!(m.is_file(), "配置不是普通文件（不覆盖符号链接）"),
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    }
    Ok(Some(fs::read_to_string(path)?))
}
fn doc(raw: Option<&str>) -> Result<DocumentMut> {
    raw.unwrap_or_default()
        .trim_start_matches('\u{feff}')
        .parse()
        .map_err(|_| anyhow::anyhow!("配置文件不是有效 TOML，未覆盖原文件"))
}
fn sub<'a>(parent: &'a mut dyn TableLike, key: &str) -> Result<&'a mut dyn TableLike> {
    parent
        .entry(key)
        .or_insert(Item::Table(Table::new()))
        .as_table_like_mut()
        .with_context(|| format!("{key} 必须是配置表"))
}
fn put(t: &mut dyn TableLike, k: &str, mut v: Item) {
    if let Some(old) = t.get(k).and_then(Item::as_value)
        && let Some(new) = v.as_value_mut()
    {
        if old.as_str().zip(new.as_str()).is_some_and(|(a, b)| a == b)
            || old
                .as_integer()
                .zip(new.as_integer())
                .is_some_and(|(a, b)| a == b)
            || old
                .as_bool()
                .zip(new.as_bool())
                .is_some_and(|(a, b)| a == b)
        {
            return;
        }
        *new.decor_mut() = old.decor().clone();
    }
    // Replacing the whole keyed entry would discard comments attached to its key.
    if let Some(slot) = t.get_mut(k) {
        *slot = v;
    } else {
        t.insert(k, v);
    }
}
pub struct Draft {
    pub path: PathBuf,
    original: Option<String>,
    pub provider: String,
    pub current_model: String,
}
impl Draft {
    pub fn load(path: PathBuf) -> Result<Self> {
        let original = read(&path)?;
        let parsed = doc(original.as_deref())?;
        let get = |k: &str| {
            parsed
                .get(k)
                .and_then(Item::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        Ok(Self {
            provider: get("model_provider"),
            current_model: get("model"),
            path,
            original,
        })
    }
    fn render(
        &self,
        port: u16,
        model: &str,
        exe: &str,
        check_auth: impl FnOnce(Option<&str>) -> Result<()>,
    ) -> Result<String> {
        ensure!(port != 0 && !model.trim().is_empty(), "缺少端口或模型");
        let mut d = doc(self.original.as_deref())?;
        let root = d.as_table_mut();
        let provider = sub(sub(root, "model_providers")?, ID)?;
        ensure!(
            ![
                "credential_file",
                "experimental_bearer_token",
                "aws",
                "gateway_oauth"
            ]
            .iter()
            .any(|k| provider.contains_key(k))
                && !provider
                    .get("requires_openai_auth")
                    .is_some_and(|v| v.as_bool() != Some(false)),
            "同名 provider 已有其他认证方式，请先检查配置"
        );
        let env = provider
            .get("env_key")
            .map(|v| {
                v.as_str()
                    .filter(|s| !s.is_empty())
                    .context("env_key 配置无效")
            })
            .transpose()?;
        ensure!(
            env.is_none() || !provider.contains_key("auth"),
            "同名 provider 的 env_key 与 auth 冲突"
        );
        let use_command = env.is_none();
        check_auth(env)?;
        put(provider, "name", value("Copilot Proxy"));
        put(
            provider,
            "base_url",
            value(format!("http://127.0.0.1:{port}/v1")),
        );
        put(
            provider,
            "model_catalog_url",
            value(format!("http://127.0.0.1:{port}/codex/models")),
        );
        put(provider, "wire_api", value("responses"));
        if use_command {
            let auth = sub(provider, "auth")?;
            put(auth, "command", value(exe));
            if !auth.get("args").and_then(Item::as_array).is_some_and(|a| {
                a.len() == 1 && a.get(0).and_then(|v| v.as_str()) == Some(TOKEN_ARG)
            }) {
                let mut args = Array::new();
                args.push(TOKEN_ARG);
                put(auth, "args", value(args));
            }
            put(auth, "timeout_ms", value(5000));
            put(auth, "refresh_interval_ms", value(0));
        }
        put(
            sub(root, "features")?,
            "api_key_model_discovery",
            value(true),
        );
        put(root, "model_provider", value(ID));
        put(root, "model", value(model));
        let mut result = d.to_string();
        if self
            .original
            .as_deref()
            .is_some_and(|s| s.starts_with('\u{feff}'))
        {
            result.insert(0, '\u{feff}');
        }
        Ok(result)
    }
    pub fn apply(
        &self,
        port: u16,
        model: &str,
        exe: &str,
        check_auth: impl FnOnce(Option<&str>) -> Result<()>,
    ) -> Result<Option<Undo>> {
        let rendered = self.render(port, model, exe, check_auth)?;
        ensure!(
            read(&self.path)? == self.original,
            "配置已被修改，请重新加载"
        );
        if self.original.as_ref() == Some(&rendered) {
            return Ok(None);
        }
        let dir = self.path.parent().context("无效的配置目录")?;
        fs::create_dir_all(dir)?;
        let backup = if let Some(original) = &self.original {
            let mut f = tempfile::Builder::new()
                .prefix("config.before-copilot-proxy-")
                .suffix(".toml.bak")
                .tempfile_in(dir)?;
            f.write_all(original.as_bytes())?;
            f.as_file().sync_all()?;
            Some(f.keep()?.1)
        } else {
            None
        };
        write(&self.path, &rendered)?;
        Ok(Some(Undo {
            path: self.path.clone(),
            before: self.original.clone(),
            after: rendered,
            backup,
        }))
    }
}
fn write(path: &Path, content: &str) -> Result<()> {
    let mut f = tempfile::NamedTempFile::new_in(path.parent().context("配置目录不存在")?)?;
    f.write_all(content.as_bytes())?;
    f.as_file().sync_all()?;
    f.persist(path)?;
    Ok(())
}
pub struct Undo {
    path: PathBuf,
    before: Option<String>,
    after: String,
    pub backup: Option<PathBuf>,
}
impl Undo {
    pub fn restore(&self) -> Result<()> {
        ensure!(
            read(&self.path)?.as_ref() == Some(&self.after),
            "配置已有后续修改，未覆盖；请手动对照备份"
        );
        if let Some(before) = &self.before {
            write(&self.path, before)
        } else {
            fs::remove_file(&self.path)?;
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const EXE: &str = r"C:\Program Files\Copilot Proxy\copilot-proxy-rs.exe";
    const EXISTING: &str = "# keep this comment\nmodel = 'before'\nmodel_provider = 'local-4141'\n[model_providers.local-4141]\nname = 'old'\nbase_url = 'http://127.0.0.1:4141/v1'\nenv_key = 'OTHER_KEY'\n[features]\nkeep_feature = true\n";
    fn load(original: Option<&str>) -> (tempfile::TempDir, Draft) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        if let Some(raw) = original {
            fs::write(&path, raw).unwrap();
        }
        (dir, Draft::load(path).unwrap())
    }
    #[test]
    fn same_address_different_name_is_not_reused() {
        let (_dir, draft) = load(Some(EXISTING));
        let edit = draft
            .apply(4141, "new", EXE, |env| {
                assert!(env.is_none());
                Ok(())
            })
            .unwrap()
            .unwrap();
        let again = Draft::load(draft.path.clone()).unwrap();
        let raw = again.original.as_deref().unwrap();
        assert!(raw.contains("# keep this comment"));
        let d = doc(Some(raw)).unwrap();
        let p = &d["model_providers"][ID];
        assert_eq!(p["auth"]["command"].as_str(), Some(EXE));
        assert_eq!(p["auth"]["args"][0].as_str(), Some(TOKEN_ARG));
        assert_eq!(
            p["model_catalog_url"].as_str(),
            Some("http://127.0.0.1:4141/codex/models")
        );
        assert_eq!(p["wire_api"].as_str(), Some("responses"));
        assert_eq!(d["model_provider"].as_str(), Some(ID));
        assert_eq!(d["model"].as_str(), Some("new"));
        assert_eq!(
            d["features"]["api_key_model_discovery"].as_bool(),
            Some(true)
        );
        assert_eq!(d["features"]["keep_feature"].as_bool(), Some(true));
        assert_eq!(
            d["model_providers"]["local-4141"].to_string(),
            doc(Some(EXISTING)).unwrap()["model_providers"]["local-4141"].to_string()
        );
        assert!(again.apply(4141, "new", EXE, |_| Ok(())).unwrap().is_none());
        assert_eq!(
            fs::read_to_string(edit.backup.as_ref().unwrap()).unwrap(),
            EXISTING
        );
        edit.restore().unwrap();
        assert_eq!(fs::read_to_string(&draft.path).unwrap(), EXISTING);
    }
    #[test]
    fn same_name_with_env_key_keeps_auth_when_port_changes() {
        let (_dir, draft) = load(Some(
            "[model_providers.copilot_proxy]\nenv_key='PROXY_KEY'\nstream_max_retries=2\nbase_url='http://127.0.0.1:4141/v1'\n",
        ));
        let r = draft
            .render(4142, "m", EXE, |env| {
                assert_eq!(env, Some("PROXY_KEY"));
                Ok(())
            })
            .unwrap();
        let d = doc(Some(&r)).unwrap();
        let p = &d["model_providers"][ID];
        assert!(p.get("auth").is_none());
        assert_eq!(p["env_key"].as_str(), Some("PROXY_KEY"));
        assert_eq!(p["stream_max_retries"].as_integer(), Some(2));
        assert_eq!(p["base_url"].as_str(), Some("http://127.0.0.1:4142/v1"));
    }
    #[test]
    fn failure_or_external_edits_do_not_overwrite_config() {
        let (_dir, draft) = load(None);
        assert!(
            draft
                .apply(4141, "m", EXE, |_| anyhow::bail!("unavailable"))
                .is_err()
        );
        assert!(!draft.path.exists());
        let undo = draft.apply(4141, "m", EXE, |_| Ok(())).unwrap().unwrap();
        undo.restore().unwrap();
        assert!(!draft.path.exists());
        let undo = draft.apply(4141, "m", EXE, |_| Ok(())).unwrap().unwrap();
        fs::write(&draft.path, "# user change").unwrap();
        assert!(undo.restore().is_err());
        assert!(draft.apply(4141, "m", EXE, |_| Ok(())).is_err());
        assert_eq!(fs::read_to_string(draft.path).unwrap(), "# user change");
    }
}
