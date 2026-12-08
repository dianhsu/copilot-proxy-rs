mod adapter;
mod auth;
mod catalog;
mod codex_setup;
mod proxy;
mod store;
mod stream;
mod update;
use crate::settings::Settings;
use anyhow::{Context, Result};
use auth::Account;
use axum::Router;
use hyper_util::{rt::TokioIo, service::TowerToHyperService};
use serde_json::{Value as V, json};
use std::sync::atomic::{AtomicU64, Ordering};
use std::{
    io,
    path::{Path, PathBuf},
    sync::{Arc, RwLock, mpsc::Sender},
    time::Duration,
};
use tokio::{
    net::TcpListener,
    sync::mpsc::{UnboundedReceiver, unbounded_channel},
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;
#[derive(Clone)]
struct Shared {
    timeout: Arc<AtomicU64>,
    client: reqwest::Client,
    base: String,
    key: String,
    account: Arc<RwLock<Option<Arc<Account>>>>,
    db: store::Store,
}
impl Shared {
    fn new(dir: &Path, key: String, account: Option<Arc<Account>>) -> Result<Self> {
        Ok(Self {
            timeout: Arc::new(AtomicU64::new(Settings::default().timeout_seconds)),
            client: reqwest::Client::builder()
                .user_agent("copilot-local-proxy")
                .timeout(Duration::from_secs(240))
                .redirect(reqwest::redirect::Policy::none())
                .build()?,
            base: "https://api.githubcopilot.com".into(),
            key,
            account: Arc::new(RwLock::new(account)),
            db: store::Store::open(&dir.join("usage.sqlite"))?,
        })
    }
}
struct Listener {
    accept: Option<JoinHandle<()>>,
    port: Option<u16>,
    connections: CancellationToken,
}
impl Listener {
    fn new() -> Self {
        Self {
            accept: None,
            port: None,
            connections: CancellationToken::new(),
        }
    }
    async fn change(
        &mut self,
        st: &Shared,
        p: u16,
        persist: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        anyhow::ensure!(p > 0, "请输入 1 至 65535 的端口号");
        if self.port == Some(p) {
            return persist();
        }
        let tcp = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, p))
            .await
            .map_err(|e| {
                if e.kind() == io::ErrorKind::AddrInUse {
                    anyhow::anyhow!("端口已占用，请选择其他端口")
                } else {
                    e.into()
                }
            })?;
        persist()?;
        self.stop_accept().await;
        let app = Router::new().fallback(proxy::handle).with_state(st.clone());
        let all = self.connections.clone();
        self.accept = Some(tokio::spawn(async move {
            loop {
                let Ok((sock, _)) = tcp.accept().await else {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                };
                let stop = all.child_token();
                let svc = TowerToHyperService::new(app.clone());
                tokio::spawn(async move {
                    tokio::select! {_=stop.cancelled()=>(),_=hyper::server::conn::http1::Builder::new().serve_connection(TokioIo::new(sock),svc)=>()}
                });
            }
        }));
        self.port = Some(p);
        Ok(())
    }
    async fn stop_accept(&mut self) {
        if let Some(h) = self.accept.take() {
            h.abort();
            let _ = h.await;
        }
        self.port = None
    }
    async fn stop(&mut self) {
        self.stop_accept().await;
        self.connections.cancel();
        self.connections = CancellationToken::new()
    }
}
enum Login {
    Code(String),
    Done(Result<Arc<Account>>),
}
pub async fn run(
    dir: PathBuf,
    session: V,
    mut cmds: UnboundedReceiver<V>,
    events: Sender<V>,
) -> Result<()> {
    let key = session["key"]
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| {
            format!(
                "dcp_{}{}",
                uuid::Uuid::new_v4().simple(),
                uuid::Uuid::new_v4().simple()
            )
        });
    let st = Shared::new(
        &dir,
        key,
        session["token"].as_str().map(|t| Account::new(t.into())),
    )?;
    if session["key"].is_null() {
        let _ = events.send(json!({"event":"save","session":{"key":st.key}}));
    }
    let path = dir.join("settings.json");
    let (l_tx, mut l_rx) = unbounded_channel();
    let mut codex_setup = codex_setup::Setup::default();
    let mut update_task: Option<JoinHandle<()>> = None;
    let mut listener = Listener::new();
    let mut stopped;
    let mut busy = false;
    let mut code = String::new();
    let mut settings = Settings::load(&path)?;
    st.timeout
        .store(settings.timeout_seconds, Ordering::Relaxed);
    let override_raw = std::env::var_os("COPILOT_PROXY_PORT");
    let init = match &override_raw {
        Some(v) => v
            .to_string_lossy()
            .parse::<u16>()
            .ok()
            .filter(|n| *n > 0)
            .context("无效的 COPILOT_PROXY_PORT"),
        None => Ok(settings.port),
    };
    let mut port = *init.as_ref().unwrap_or(&settings.port);
    stopped = !settings.start_proxy;
    let mut message = match init {
        Ok(_) if !stopped => listener.change(&st, port, || Ok(())).await.err(),
        Ok(_) => None,
        Err(e) => Some(e),
    }
    .map(|e| e.to_string())
    .unwrap_or_default();
    loop {
        let _=events.send(json!({"event":"state","running":listener.port.is_some(),"port":port,"settings":settings,"port_override":override_raw.is_some(),"data_dir":dir,"connected":st.account.read().unwrap().is_some(),"busy":busy,"code":code,"message":message}));
        enum Event {
            Login(Login),
            Command(V),
        }
        let event = tokio::select! {Some(l)=l_rx.recv()=>Event::Login(l),c=cmds.recv()=>match c{Some(c)=>Event::Command(c),None=>break}};
        match event {
            Event::Login(l) => {
                match l {
                    Login::Code(c) => {
                        code = c;
                        message = "请在 GitHub 授权页输入设备码".into();
                        let _ = events.send(json!({"event":"browser"}));
                    }
                    Login::Done(result) => {
                        busy = false;
                        code.clear();
                        match result {
                            Ok(a) => {
                                let _=events.send(json!({"event":"save","session":{"key":st.key,"token":a.github}}));
                                *st.account.write().unwrap() = Some(a);
                                message = "Copilot 已连接".into()
                            }
                            Err(e) => message = e.to_string(),
                        }
                    }
                }
            }
            Event::Command(c) => {
                let result: Result<()> = async {
                    match adapter::s(&c["op"]) {
                        "start" => {
                            listener.change(&st, port, || Ok(())).await?;
                            stopped = false;
                            message.clear()
                        }
                        "stop" => {
                            listener.stop().await;
                            stopped = true;
                            message.clear()
                        }
                        "setting" | "port" => {
                            let (field, value) = if c["op"] == "port" {
                                ("port", &c["port"])
                            } else {
                                (adapter::s(&c["field"]), &c["value"])
                            };
                            let next = settings.changed(field, value)?;
                            if field == "port" && override_raw.is_none() {
                                if stopped {
                                    next.save(&path)?
                                } else {
                                    listener.change(&st, next.port, || next.save(&path)).await?
                                }
                                port = next.port;
                            } else {
                                next.save(&path)?;
                            }
                            st.timeout.store(next.timeout_seconds, Ordering::Relaxed);
                            settings = next;
                            message = if field == "port" && override_raw.is_some() {
                                "默认端口已保存，本次运行仍由环境变量指定端口"
                            } else {
                                "设置已保存"
                            }
                            .into();
                        }
                        "codex_prepare" | "codex_apply" | "codex_restore" => {
                            let id=c["id"].as_u64().unwrap_or_default();
                            let result=match adapter::s(&c["op"]) {
                                "codex_prepare"=>codex_setup.prepare(id,listener.port,&st,events.clone()).map(|()|None),
                                "codex_apply"=>codex_setup.apply(id,adapter::s(&c["model"]),listener.port,&st).map(Some),
                                _=>codex_setup.restore().map(Some),
                            };
                            if let Some(message)=result.unwrap_or_else(|e|Some(e.to_string())) {
                                events.send(json!({"event":"codex_setup","id":id,"result":{"message":message,"undo":codex_setup.can_restore()}}))?;
                            }
                        }
                        "check_update" | "download_update" => {
                            if update_task.as_ref().is_none_or(JoinHandle::is_finished) {
                                let selected = if c["op"] == "download_update" {
                                    Some(c["tag"].as_str().context("未选择更新版本")?.to_owned())
                                } else { None };
                                // The API client does not follow redirects. Read the current account
                                // for this request only; never hold its lock across network I/O.
                                let request = update::release_request(&st.client,
                                    st.account.read().unwrap().as_ref().map(|a| a.github.as_str()));
                                let dir = dir.clone();
                                let tx = events.clone();
                                update_task = Some(tokio::spawn(async move {
                                    let (message, tag, installer) = update::run(request, selected.as_deref(), &dir).await.unwrap_or_else(|e| (format!("更新失败：{e}"), None, None));
                                    let _ = tx.send(json!({"event":"update_result", "message":message, "tag":tag, "installer":installer}));
                                }));
                            }
                        }
                        "copy" => {
                            events.send(json!({"event":"key","key":st.key}))?;
                            message = "已复制本地 API Key".into()
                        }
                        "login" if !busy && st.account.read().unwrap().is_none() => {
                            busy = true;
                            message = "正在获取设备码…".into();
                            let tx = l_tx.clone();
                            let client = st.client.clone();
                            tokio::spawn(async move {
                                let result = auth::login(&client, |c| {
                                    let _ = tx.send(Login::Code(c));
                                })
                                .await;
                                let _ = tx.send(Login::Done(result));
                            });
                        }
                        "logout" if !busy => {
                            *st.account.write().unwrap() = None;
                            let was_running = listener.port.is_some();
                            listener.stop().await;
                            events.send(json!({"event":"save","session":{"key":st.key}}))?;
                            if was_running {
                                listener.change(&st, port, || Ok(())).await?
                            }
                            message = "已退出登录".into()
                        }
                        "logs" | "usage" => {
                            events.send(st.db.report(&c)?)?;
                        }
                        _ => (),
                    }
                    Ok(())
                }
                .await;
                if let Err(e) = result {
                    message = e.to_string()
                }
            }
        }
    }
    listener.stop().await;
    Ok(())
}
#[cfg(test)]
mod tests;
