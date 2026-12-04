mod adapter;
mod auth;
mod catalog;
mod proxy;
mod store;
mod stream;
use anyhow::{Context, Result};
use auth::Account;
use axum::Router;
use hyper_util::{rt::TokioIo, service::TowerToHyperService};
use serde_json::{Value as V, json};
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
    client: reqwest::Client,
    base: String,
    key: String,
    account: Arc<RwLock<Option<Arc<Account>>>>,
    db: store::Store,
}
impl Shared {
    fn new(dir: &Path, key: String, account: Option<Arc<Account>>) -> Result<Self> {
        Ok(Self {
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
fn settings_port(path: &Path) -> Result<u16> {
    if let Some(v) = std::env::var_os("COPILOT_PROXY_PORT") {
        return v
            .to_string_lossy()
            .parse::<u16>()
            .ok()
            .filter(|n| *n > 0)
            .context("无效的 COPILOT_PROXY_PORT");
    }
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice::<V>(&bytes)?["port"]
            .as_u64()
            .and_then(|n| u16::try_from(n).ok())
            .filter(|n| *n > 0)
            .context("保存的端口无效"),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(4141),
        Err(e) => Err(e.into()),
    }
}
fn save_port(path: &Path, p: u16) -> Result<()> {
    use io::Write;
    let mut f = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    write!(f, "{}", json!({"port":p}))?;
    f.persist(path)?;
    Ok(())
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
    let mut listener = Listener::new();
    let mut stopped = false;
    let mut busy = false;
    let mut code = String::new();
    let init = settings_port(&path);
    let mut port = *init.as_ref().unwrap_or(&4141);
    let mut message = match init {
        Ok(_) => listener.change(&st, port, || Ok(())).await.err(),
        Err(e) => Some(e),
    }
    .map(|e| e.to_string())
    .unwrap_or_default();
    loop {
        let _=events.send(json!({"event":"state","running":listener.port.is_some(),"port":port,"connected":st.account.read().unwrap().is_some(),"busy":busy,"code":code,"message":message}));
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
                        "port" => {
                            let p = c["port"]
                                .as_u64()
                                .and_then(|n| u16::try_from(n).ok())
                                .filter(|n| *n > 0)
                                .context("无效端口")?;
                            if stopped {
                                save_port(&path, p)?
                            } else {
                                listener.change(&st, p, || save_port(&path, p)).await?
                            }
                            port = p;
                            message = "端口已保存".into()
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
