use super::*;
use axum::{
    Json,
    body::{Body, Bytes, to_bytes},
    extract::{Request, State},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use futures_util::StreamExt;
use std::sync::atomic::{AtomicUsize, Ordering};
use tempfile::tempdir;
fn chat(v: V) -> (V, adapter::Names) {
    adapter::to_chat(&v).unwrap()
}
#[test]
fn optional_search() {
    for choice in [V::Null, json!("auto"), json!("none")] {
        let (c, _) = chat(
            json!({"input":"hi","tools":[{"type":"web_search_preview"}],"parallel_tool_calls":true,"tool_choice":choice}),
        );
        assert!(
            c.get("tools").is_none()
                && c.get("tool_choice").is_none()
                && c.get("parallel_tool_calls").is_none()
        );
    }
}
#[test]
fn forced_search_and_invalid_input() {
    for p in [
        json!({"tools":[{"type":"web_search"}],"tool_choice":"required"}),
        json!({"tool_choice":{"type":"web_search"}}),
        json!({"store":true}),
        json!({"previous_response_id":"prev"}),
        json!({"tools":[{"type":"file_search"}]}),
        json!({"reasoning":{"summary":"auto"}}),
    ] {
        let mut p = p;
        p["input"] = json!("hi");
        assert!(adapter::to_chat(&p).is_err());
    }
}
#[test]
fn namespace_history_choice_and_json() {
    let r = json!({"input":[{"type":"function_call","namespace":"fs","name":"read","call_id":"c","arguments":"{}"},{"type":"function_call_output","call_id":"c","output":"ok"}],"instructions":"system","tools":[{"type":"function","name":"read"},{"type":"namespace","name":"fs","tools":[{"type":"function","name":"read"}]}],"tool_choice":{"type":"function","name":"read","namespace":"fs"}});
    let (c, n) = chat(r.clone());
    let wire = &c["tools"][1]["function"]["name"];
    assert_ne!(wire, "read");
    assert_eq!(*wire, c["tool_choice"]["function"]["name"]);
    assert_eq!(*wire, c["messages"][1]["tool_calls"][0]["function"]["name"]);
    assert_eq!(c["messages"][2]["tool_call_id"], "c");
    let resp=adapter::from_chat(&r,&json!({"choices":[{"finish_reason":"tool_calls","message":{"tool_calls":[{"id":"c","function":{"name":wire,"arguments":"{}"}}]}}]}),&n).unwrap();
    assert_eq!(resp["output"][0]["namespace"], "fs");
    assert_eq!(resp["output"][0]["name"], "read");
}
#[test]
fn content_and_parameters() {
    let (c, _) = chat(
        json!({"model":"m","input":[{"role":"user","content":[{"type":"input_image","image_url":"https://example.org/i"}]}],"client_metadata":{"a":1},"max_output_tokens":9,"text":{"format":{"type":"json_schema","name":"a","schema":{}}},"reasoning":{"effort":"medium"}}),
    );
    assert_eq!(
        c["messages"][0]["content"][0]["image_url"]["detail"],
        "auto"
    );
    assert!(c.get("client_metadata").is_none());
    assert_eq!(c["max_completion_tokens"], 9);
    assert_eq!(c["reasoning_effort"], "medium");
    assert_eq!(c["response_format"]["json_schema"]["name"], "a");
}
#[test]
fn multiline_fragmented_utf8_frames() {
    let mut f = stream::Frames::default();
    let mut out = vec![];
    for b in "data: 中\r\ndata: 文\r\n\r\ndata: two\n\n".as_bytes() {
        out.extend(f.feed(&[*b]).unwrap())
    }
    assert_eq!(out, ["中\n文", "two"]);
}
#[test]
fn parallel_stream() {
    let mut c = stream::Convert::new(
        &json!({"model":"m"}),
        [("wire".into(), json!({"namespace":"fs","name":"read"}))].into(),
    );
    let mut out = c.start();
    for d in [
        json!({"content":"hi"}),
        json!({"tool_calls":[{"index":0,"id":"a","function":{"name":"wi"}},{"index":1,"id":"b","function":{"name":"other","arguments":"{"}}]}),
        json!({"tool_calls":[{"index":0,"function":{"name":"re","arguments":"{}"}},{"index":1,"function":{"arguments":"}"}}]}),
    ] {
        out += &c.push(json!({"choices":[{"delta":d}]})).unwrap()
    }
    out += &c
        .push(json!({"choices":[{"finish_reason":"tool_calls"}],"usage":{"total_tokens":7}}))
        .unwrap();
    out += &c.end().unwrap();
    let ev = stream::Frames::default().feed(out.as_bytes()).unwrap();
    for (i, e) in ev.iter().enumerate() {
        assert_eq!(serde_json::from_str::<V>(e).unwrap()["sequence_number"], i)
    }
    assert!(out.contains("response.function_call_arguments.delta"));
    assert_eq!(c.response["output"][2]["namespace"], "fs");
    assert_eq!(c.response["usage"]["total_tokens"], 7);
    assert_eq!(c.response["status"], "completed");
}
#[test]
fn incomplete_and_truncated_stream() {
    let mut c = stream::Convert::new(&V::Null, Default::default());
    assert!(c.end().is_err());
    assert!(c.fail().contains("response.failed"));
    let mut c = stream::Convert::new(&V::Null, Default::default());
    c.push(json!({"choices":[{"finish_reason":"length"}]}))
        .unwrap();
    assert!(c.end().unwrap().contains("max_output_tokens"));
}
#[test]
fn catalog_filters_limits_and_prices() {
    let m = json!({"id":"m","supported_endpoints":["/chat/completions"],"capabilities":{"supports":{"tool_calls":true,"vision":true,"reasoning_effort":["medium","x"]},"limits":{"max_context_window_tokens":12000,"max_prompt_tokens":11000,"max_output_tokens":2000}},"billing":{"token_prices":{"batch_size":100000,"default":{"input_price":30,"max_prompt_tokens":200000},"long_context":{"input_price":60}}}});
    let mut disabled = m.clone();
    disabled["policy"] = json!({"state":"disabled"});
    let c = catalog::catalog(&[disabled, m.clone(), m, json!({"id":"x"})]);
    assert_eq!(c["models"].as_array().unwrap().len(), 1);
    let m = &c["models"][0];
    assert_eq!(m["context_window"], 10000);
    assert_eq!(m["supported_reasoning_levels"].as_array().unwrap().len(), 1);
    assert!(adapter::s(&m["description"]).contains("默认 输入 $3；输入超过 200000 tokens 输入 $6"));
}
#[test]
fn sqlite_unknown_counts_filters_and_reopen() {
    let d = tempdir().unwrap();
    let p = d.path().join("usage.sqlite");
    let db = store::Store::open(&p).unwrap();
    for (model, usage) in [
        ("m", json!({"prompt_tokens":3,"completion_tokens":4})),
        ("m", V::Null),
        ("other", V::Null),
    ] {
        let mut t = store::Trace::new(db.clone(), "POST", "/v1/responses");
        t.reason = None;
        t.model = Some(model.into());
        t.usage(&json!({"usage":usage}));
    }
    drop(db);
    let db = store::Store::open(&p).unwrap();
    for period in ["hour", "day", "month", "total"] {
        let r = db.report(&json!({"period":period,"model":"m"})).unwrap();
        assert_eq!(r["rows"][0]["requests"], 2);
        assert_eq!(r["rows"][0]["missing"], 1);
        assert_eq!(r["rows"][0]["tokens"], 7)
    }
    assert!(
        db.report(&json!({"op":"logs","errors":true})).unwrap()["rows"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn client_disconnects_are_logged_but_not_failures() {
    let dir = tempdir().unwrap();
    let db = store::Store::open(&dir.path().join("usage.sqlite")).unwrap();
    for (status, error) in [
        (499, None),
        (200, None),
        (200, Some("upstream_stream_failed")),
        (503, Some("upstream_http_503")),
    ] {
        let mut t = store::Trace::new(db.clone(), "POST", "/v1/responses");
        t.model = Some("m".into());
        t.status = status;
        if let Some(reason) = error {
            t.reason = Some(reason.into());
        }
    }
    let logs = |errors| {
        db.report(&json!({"op":"logs", "errors":errors})).unwrap()["rows"]
            .as_array()
            .unwrap()
            .clone()
    };
    let all = logs(false);
    assert_eq!(all.len(), 4);
    assert_eq!(
        all.iter()
            .filter(|r| r["reason"] == "client_disconnected")
            .count(),
        2
    );
    let errors = logs(true);
    assert_eq!(errors.len(), 2);
    assert_eq!(errors[0]["reason"], "upstream_http_503");
    assert_eq!(errors[1]["reason"], "upstream_stream_failed");
    let usage = db.report(&json!({"period":"total"})).unwrap();
    assert_eq!(usage["rows"][0]["requests"], 4);
    assert_eq!(usage["rows"][0]["failed"], 2);
}

// Real TCP loopback on both sides: no GitHub account or external network needed.
#[derive(Default)]
struct Mock {
    exchanges: AtomicUsize,
    models: AtomicUsize,
    chats: AtomicUsize,
    release_stream: tokio::sync::Notify,
}
async fn exchange(State(m): State<Arc<Mock>>) -> Json<V> {
    let n = m.exchanges.fetch_add(1, Ordering::SeqCst);
    Json(json!({"token":format!("mock{n}"),"expires_in":3600}))
}
async fn models(State(m): State<Arc<Mock>>, req: Request) -> Response {
    m.models.fetch_add(1, Ordering::SeqCst);
    if req.headers()["authorization"] == "Bearer mock0" {
        return axum::http::StatusCode::UNAUTHORIZED.into_response();
    }
    Json(json!({"data":[{"id":"chat","supported_endpoints":["/chat/completions"]}]}))
        .into_response()
}
async fn generation(State(m): State<Arc<Mock>>, req: Request) -> Response {
    let chat = req.uri().path() == "/chat/completions";
    let b: V = serde_json::from_slice(&to_bytes(req.into_body(), 1 << 20).await.unwrap()).unwrap();
    if chat {
        m.chats.fetch_add(1, Ordering::SeqCst);
    }
    if b["model"] == "reject" || (!chat && b["model"] == "fallback") {
        return (axum::http::StatusCode::BAD_REQUEST,Json(json!({"error":{"code":if b["model"]=="reject"{"context_length_exceeded"}else{"unsupported_api_for_model"},"message":"private prompt"}}))).into_response();
    }
    if b["stream"] == true {
        let body = Body::from_stream(
            async_stream::stream! {yield Ok::<_,io::Error>(Bytes::from_static(b"data: {\"choices\":[{\"delta\":{\"content\":\"A\"}}]}\n\n"));m.release_stream.notified().await;yield Ok(Bytes::from_static(b"data: {\"choices\":[{\"finish_reason\":\"stop\"}],\"usage\":{\"total_tokens\":4}}\n\ndata: [DONE]\n\n"));},
        );
        return ([("content-type", "text/event-stream")], body).into_response();
    }
    if chat {
        Json(json!({"choices":[{"finish_reason":"stop","message":{"content":"ok"}}],"usage":{"prompt_tokens":2,"completion_tokens":1}})).into_response()
    } else {
        Json(b).into_response()
    }
}
struct Fixture {
    _dir: tempfile::TempDir,
    st: Shared,
    m: Arc<Mock>,
    up: JoinHandle<()>,
    l: Listener,
    url: String,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.up.abort();
        if let Some(h) = self.l.accept.take() {
            h.abort()
        }
        self.l.connections.cancel()
    }
}
async fn port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}
impl Fixture {
    async fn new() -> Self {
        let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", tcp.local_addr().unwrap());
        let m = Arc::new(Mock::default());
        let router = Router::new()
            .route("/token", get(exchange))
            .route("/models", get(models))
            .route("/responses", post(generation))
            .route("/chat/completions", post(generation))
            .with_state(m.clone());
        let up = tokio::spawn(async move { axum::serve(tcp, router).await.unwrap() });
        let dir = tempdir().unwrap();
        let mut st = Shared::new(
            dir.path(),
            "local".into(),
            Some(Account::mock(format!("{base}/token"))),
        )
        .unwrap();
        st.base = base;
        let mut l = Listener::new();
        let p = port().await;
        l.change(&st, p, || Ok(())).await.unwrap();
        Self {
            _dir: dir,
            st,
            m,
            up,
            l,
            url: format!("http://127.0.0.1:{p}"),
        }
    }
    async fn post(&self, path: &str, b: V) -> reqwest::Response {
        self.st
            .client
            .post(format!("{}{path}", self.url))
            .bearer_auth("local")
            .json(&b)
            .send()
            .await
            .unwrap()
    }
}
#[tokio::test]
async fn refresh_once_normalize_models() {
    let f = Fixture::new().await;
    for _ in 0..2 {
        let r =
            f.st.client
                .get(format!("{}/v1/models", f.url))
                .bearer_auth("local")
                .send()
                .await
                .unwrap()
                .json::<V>()
                .await
                .unwrap();
        assert_eq!(r["data"][0]["owned_by"], "copilot")
    }
    assert_eq!(f.m.exchanges.load(Ordering::SeqCst), 2);
}
#[tokio::test]
async fn auth_missing_login_unknown_route() {
    let f = Fixture::new().await;
    *f.st.account.write().unwrap() = None;
    for (path, key, status) in [
        ("/v1/models", "wrong", 401),
        ("/v1/models", "local", 503),
        ("/unknown", "local", 404),
    ] {
        assert_eq!(
            f.st.client
                .get(format!("{}{path}", f.url))
                .bearer_auth(key)
                .send()
                .await
                .unwrap()
                .status(),
            status
        )
    }
    assert_eq!(f.m.exchanges.load(Ordering::SeqCst), 0);
}
#[tokio::test]
async fn chat_only_catalog_cache() {
    let f = Fixture::new().await;
    let _ =
        f.st.client
            .get(format!("{}/v1/models", f.url))
            .bearer_auth("local")
            .send()
            .await
            .unwrap();
    for _ in 0..2 {
        let r = f
            .post("/v1/responses", json!({"model":"chat","input":"hi"}))
            .await
            .json::<V>()
            .await
            .unwrap();
        assert_eq!(r["output"][0]["content"][0]["text"], "ok");
        assert_eq!(r["usage"]["total_tokens"], 3)
    }
    assert_eq!(f.m.models.load(Ordering::SeqCst), 2);
}
#[tokio::test]
async fn fallback_only_protocol_error_and_redact_logs() {
    let f = Fixture::new().await;
    let r = f
        .post("/v1/responses", json!({"model":"fallback","input":"hi"}))
        .await;
    assert_eq!(r.status(), 200);
    let r = f
        .post(
            "/v1/responses?private=secret",
            json!({"model":"reject","input":"private"}),
        )
        .await;
    assert_eq!(r.status(), 400);
    let id = r.headers()["x-request-id"].to_str().unwrap();
    let logs = f.st.db.report(&json!({"op":"logs","errors":true})).unwrap();
    assert_eq!(logs["rows"][0]["id"], id);
    assert_eq!(
        logs["rows"][0]["reason"],
        "upstream_http_400 · context_length_exceeded"
    );
    assert!(!logs.to_string().contains("private"));
    assert_eq!(f.m.chats.load(Ordering::SeqCst), 1);
}
#[tokio::test]
async fn native_metadata_and_store() {
    let f = Fixture::new().await;
    let b = f
        .post(
            "/v1/responses",
            json!({"model":"native","client_metadata":{"x":1},"tools":[{"type":"web_search"}]}),
        )
        .await
        .json::<V>()
        .await
        .unwrap();
    assert_eq!(b["client_metadata"]["x"], 1);
    assert_eq!(b["store"], false);
    assert_eq!(b["tools"][0]["type"], "web_search");
}
async fn live(path: &str, model: &str, adapt: bool) {
    let f = Fixture::new().await;
    let _ =
        f.st.client
            .get(format!("{}/v1/models", f.url))
            .bearer_auth("local")
            .send()
            .await
            .unwrap();
    let mut body = f
        .post(path, json!({"model":model,"stream":true,"input":"hi"}))
        .await
        .bytes_stream();
    let mut bytes = Vec::new();
    tokio::time::timeout(Duration::from_secs(3), async {
        while !String::from_utf8_lossy(&bytes).contains(if adapt {
            "response.output_text.delta"
        } else {
            "\"content\":\"A\""
        }) {
            bytes.extend_from_slice(&body.next().await.unwrap().unwrap())
        }
    })
    .await
    .unwrap();
    f.m.release_stream.notify_one();
    while let Some(b) = body.next().await {
        bytes.extend_from_slice(&b.unwrap())
    }
    assert!(String::from_utf8_lossy(&bytes).contains(if adapt {
        "response.completed"
    } else {
        "[DONE]"
    }));
    assert_eq!(
        f.st.db.report(&json!({"period":"total"})).unwrap()["rows"][0]["tokens"],
        4
    );
}
#[tokio::test]
async fn live_chat() {
    live("/v1/chat/completions", "native", false).await
}
#[tokio::test]
async fn live_responses() {
    live("/v1/responses", "native", false).await
}
#[tokio::test]
async fn live_adapted() {
    live("/v1/responses", "chat", true).await
}
#[tokio::test]
async fn bind_and_persist_failure_rollback() {
    let mut f = Fixture::new().await;
    let old = f.l.port;
    let busy = TcpListener::bind("127.0.0.1:0").await.unwrap();
    assert!(
        f.l.change(&f.st, busy.local_addr().unwrap().port(), || Ok(()))
            .await
            .is_err()
    );
    assert!(
        f.l.change(&f.st, port().await, || anyhow::bail!("disk full"))
            .await
            .is_err()
    );
    assert_eq!(f.l.port, old);
    assert_eq!(
        f.st.client
            .get(format!("{}/v1/models", f.url))
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    f.l.stop().await;
    assert!(
        tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, old.unwrap()))
            .await
            .is_err()
    );
}
#[tokio::test]
async fn bad_json_input_type() {
    let f = Fixture::new().await;
    for (body, ct, expected) in [
        ("{}", "text/plain", 415),
        ("[", "application/json", 400),
        ("{}", "application/json", 400),
    ] {
        assert_eq!(
            f.st.client
                .post(format!("{}/v1/responses", f.url))
                .bearer_auth("local")
                .header("content-type", ct)
                .body(body)
                .send()
                .await
                .unwrap()
                .status(),
            expected
        )
    }
    assert_eq!(f.m.exchanges.load(Ordering::SeqCst), 0);
}
#[tokio::test]
async fn stopping_interrupts_live_stream() {
    let mut f = Fixture::new().await;
    let mut body = f
        .post(
            "/v1/chat/completions",
            json!({"model":"native","stream":true}),
        )
        .await
        .bytes_stream();
    body.next().await.unwrap().unwrap();
    f.l.stop().await;
    let next = tokio::time::timeout(Duration::from_secs(2), body.next())
        .await
        .unwrap();
    assert!(next.is_none_or(|v| v.is_err()));
}
#[tokio::test]
async fn desktop_lifecycle_reuses_key_and_persists_port() {
    let d = tempdir().unwrap();
    let p = port().await;
    Settings::default()
        .changed("port", &json!(p))
        .unwrap()
        .save(&d.path().join("settings.json"))
        .unwrap();
    let (tx, rx) = unbounded_channel();
    let (events, inbox) = std::sync::mpsc::channel();
    let work = tokio::spawn(run(
        d.path().into(),
        json!({"key":"previous-key"}),
        rx,
        events,
    ));
    async fn next(inbox: &std::sync::mpsc::Receiver<V>, kind: &str) -> V {
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if let Ok(v) = inbox.try_recv()
                    && v["event"] == kind
                {
                    return v;
                }
                tokio::time::sleep(Duration::from_millis(2)).await
            }
        })
        .await
        .unwrap()
    }
    assert_eq!(next(&inbox, "state").await["running"], true);
    tx.send(json!({"op":"copy"})).unwrap();
    assert_eq!(next(&inbox, "key").await["key"], "previous-key");
    next(&inbox, "state").await;
    tx.send(json!({"op":"stop"})).unwrap();
    assert_eq!(next(&inbox, "state").await["running"], false);
    let new = port().await;
    tx.send(json!({"op":"port","port":new})).unwrap();
    assert_eq!(next(&inbox, "state").await["running"], false);
    let saved: V =
        serde_json::from_slice(&std::fs::read(d.path().join("settings.json")).unwrap()).unwrap();
    assert_eq!(saved["port"], new);
    tx.send(json!({"op":"start"})).unwrap();
    assert_eq!(next(&inbox, "state").await["running"], true);
    for (field, value) in [
        ("start_proxy", json!(false)),
        ("timeout_seconds", json!(30)),
        ("usage_period", json!("month")),
        ("errors_only", json!(false)),
    ] {
        tx.send(json!({"op":"setting","field":field,"value":value}))
            .unwrap();
        let state = next(&inbox, "state").await;
        assert_eq!(state["settings"][field], value);
        assert_eq!(state["running"], true);
    }
    drop(tx);
    work.await.unwrap().unwrap();
    assert!(
        tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, new))
            .await
            .is_err()
    );
    let (tx, rx) = unbounded_channel();
    let (events, inbox) = std::sync::mpsc::channel();
    let work = tokio::spawn(run(
        d.path().into(),
        json!({"key":"previous-key"}),
        rx,
        events,
    ));
    let state = next(&inbox, "state").await;
    assert_eq!(state["running"], false);
    assert_eq!(state["settings"]["timeout_seconds"], 30);
    assert_eq!(state["settings"]["usage_period"], "month");
    assert_eq!(state["settings"]["errors_only"], false);
    drop(tx);
    work.await.unwrap().unwrap();
}
