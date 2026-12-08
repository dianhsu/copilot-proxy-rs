use directories::ProjectDirs;
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io,
    path::PathBuf,
    sync::mpsc::{self, Receiver},
};
fn session_entry() -> std::result::Result<keyring::Entry, keyring::Error> {
    keyring::Entry::new("io.dianhsu.copilot-proxy-gpui", "session")
}
/// Read only the proxy key; this mode must not start a service or take its lock.
pub fn codex_key() -> anyhow::Result<String> {
    anyhow::ensure!(
        cfg!(any(windows, target_os = "macos"))
            && std::env::var_os("COPILOT_PROXY_EPHEMERAL").is_none(),
        "系统凭据库不可用，无法配置命令认证"
    );
    let raw = session_entry()?
        .get_password()
        .map_err(|_| anyhow::anyhow!("无法读取代理凭据"))?;
    #[derive(serde::Deserialize)]
    struct Local {
        key: String,
    }
    let saved: Local = serde_json::from_str(&raw).map_err(|_| anyhow::anyhow!("代理凭据无效"))?;
    anyhow::ensure!(
        !saved.key.is_empty() && saved.key.bytes().all(|b| b.is_ascii_graphic()),
        "本地代理 Key 无效"
    );
    Ok(saved.key)
}
pub struct Service {
    worker: Option<std::thread::JoinHandle<()>>,
    input: Option<tokio::sync::mpsc::UnboundedSender<Value>>,
    pub events: Receiver<Value>,
    _lock: File,
    vault: Option<keyring::Entry>,
    pub notice: String,
}
impl Service {
    pub fn start() -> Result<Self, Box<dyn std::error::Error>> {
        let dirs =
            ProjectDirs::from("io", "Dianhsu", "CopilotProxyGPUI").ok_or("找不到用户目录")?;
        let custom_dir = std::env::var_os("COPILOT_PROXY_DATA_DIR").map(PathBuf::from);
        let dir = custom_dir.as_deref().unwrap_or(dirs.data_local_dir());
        fs::create_dir_all(dir)?;
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join("service.lock"))?;
        match lock.try_lock() {
            Ok(()) => (),
            Err(std::fs::TryLockError::WouldBlock) => {
                #[cfg(windows)]
                return Err(
                    "已有实例在运行。请关闭本窗口，右键托盘图标选择「退出代理」，然后重新打开。"
                        .into(),
                );
                #[cfg(not(windows))]
                return Err("已有实例在运行，请先退出再重新打开。".into());
            }
            Err(std::fs::TryLockError::Error(e)) => {
                return Err(format!("无法锁定数据目录：{e}").into());
            }
        }
        let mut vault = if std::env::var_os("COPILOT_PROXY_EPHEMERAL").is_none()
            && cfg!(any(target_os = "macos", target_os = "windows"))
        {
            session_entry().ok()
        } else {
            None
        };
        let mut session = Value::Null;
        if let Some(entry) = &vault {
            match entry.get_password() {
                Ok(raw) => {
                    session = serde_json::from_str(&raw)?;
                    if session["key"].as_str().is_none_or(str::is_empty) {
                        return Err("保存的凭据无效".into());
                    }
                }
                Err(keyring::Error::NoEntry) => (),
                Err(_) => vault = None,
            }
        }
        let dir = dir.to_owned();
        let (input, commands) = tokio::sync::mpsc::unbounded_channel();
        let (sender, events) = mpsc::channel();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()?;
        let worker = std::thread::Builder::new()
            .name("copilot-proxy".into())
            .spawn(move || {
                let result =
                    runtime.block_on(crate::engine::run(dir, session, commands, sender.clone()));
                let _ = sender
                    .send(json!({"event":"exit","message":result.err().map(|e| e.to_string())}));
            })?;
        let notice = if vault.is_none() {
            "系统凭据库不可用：仅本次运行有效"
        } else {
            ""
        }
        .into();
        Ok(Self {
            worker: Some(worker),
            input: Some(input),
            events,
            _lock: lock,
            vault,
            notice,
        })
    }
    pub fn send(&mut self, data: Value) -> io::Result<()> {
        self.input
            .as_ref()
            .unwrap()
            .send(data)
            .map_err(|_| io::Error::other("后台已退出"))
    }
    pub fn save(&mut self, session: &Value) {
        if let Some(v) = &self.vault
            && v.set_password(&session.to_string()).is_err()
        {
            self.notice = "系统凭据保存失败；下次启动前请检查钥匙串".into();
        }
    }
}
impl Drop for Service {
    fn drop(&mut self) {
        self.input.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
