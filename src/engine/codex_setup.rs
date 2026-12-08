use super::{Shared, proxy};
use crate::codex_config::{Draft, Undo};
use anyhow::{Context, Result, ensure};
use axum::{
    body::{Body, to_bytes},
    extract::State,
    http::Request,
};
use serde_json::{Value, json};
use std::sync::{Arc, mpsc::Sender};

#[derive(Default)]
pub(super) struct Setup {
    preview: Option<(u64, u16, Arc<super::Account>, Draft)>,
    undo: Option<Undo>,
}
impl Setup {
    pub fn prepare(
        &mut self,
        id: u64,
        port: Option<u16>,
        st: &Shared,
        events: Sender<Value>,
    ) -> Result<()> {
        self.preview = None;
        let port = port.context("请先启动代理")?;
        let account = st
            .account
            .read()
            .unwrap()
            .clone()
            .context("请先连接 GitHub")?;
        let draft = Draft::load(crate::codex_config::path()?)?;
        let current = draft.current_model.clone();
        let provider = draft.provider.clone();
        let path = draft.path.clone();
        self.preview = Some((id, port, account, draft));
        let st = st.clone();
        tokio::spawn(async move {
            let result: Result<Vec<String>> = async {
                // Dispatch to our own catalog handler; never send the local key to another listener.
                let req = Request::builder()
                    .uri("/codex/models")
                    .header("Authorization", format!("Bearer {}", st.key))
                    .body(Body::empty())?;
                let response = proxy::handle(State(st), req).await;
                ensure!(
                    response.status().is_success(),
                    "读取模型目录失败（HTTP {}）",
                    response.status()
                );
                let v: Value = serde_json::from_slice(
                    &to_bytes(response.into_body(), 8 * 1024 * 1024).await?,
                )?;
                let models: Vec<_> = v["models"]
                    .as_array()
                    .context("模型目录无效")?
                    .iter()
                    .filter_map(|m| m["slug"].as_str().map(str::to_owned))
                    .collect();
                ensure!(!models.is_empty(), "当前账号没有可用于 Codex 的模型");
                Ok(models)
            }
            .await;
            let event = match result {
                Ok(models) => {
                    json!({"models":models,"current":current,"provider":provider,"path":path,"port":port})
                }
                Err(e) => json!({"message":e.to_string()}),
            };
            let _ = events.send(json!({"event":"codex_setup","id":id,"result":event}));
        });
        Ok(())
    }
    pub fn apply(
        &mut self,
        id: u64,
        model: &str,
        port: Option<u16>,
        st: &Shared,
    ) -> Result<String> {
        let (ticket, old_port, account, draft) = self.preview.take().context("请先加载模型列表")?;
        ensure!(
            ticket == id
                && Some(old_port) == port
                && st
                    .account
                    .read()
                    .unwrap()
                    .as_ref()
                    .is_some_and(|a| Arc::ptr_eq(a, &account)),
            "代理端口或账号已变化，请重新加载"
        );
        let exe = std::env::current_exe()?;
        let edit = draft.apply(
            old_port,
            model,
            exe.to_str().context("程序路径不能写入 TOML")?,
            |env| {
                let key = if let Some(name) = env {
                    std::env::var(name).map_err(|_| {
                        anyhow::anyhow!("已有 env_key，但代理进程读不到对应环境变量")
                    })?
                } else {
                    crate::service::codex_key()?
                };
                ensure!(key == st.key, "现有认证与运行中的代理不匹配，未写入配置");
                Ok(())
            },
        )?;
        let Some(edit) = edit else {
            return Ok("配置已匹配，无需重复写入".into());
        };
        let mut msg = "已配置 copilot_proxy。请重新打开 Codex 并新建聊天验证。".to_owned();
        if let Some(path) = &edit.backup {
            msg.push_str(&format!(" 备份：{}", path.display()));
        }
        self.undo = Some(edit);
        Ok(msg)
    }
    pub fn restore(&mut self) -> Result<String> {
        self.undo.as_ref().context("没有可撤销的写入")?.restore()?;
        self.undo = None;
        Ok("已恢复本次配置前的状态".into())
    }
    pub fn can_restore(&self) -> bool {
        self.undo.is_some()
    }
}
