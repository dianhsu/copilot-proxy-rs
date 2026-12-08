use super::{
    Shared,
    adapter::{self, Names, s},
    auth::Account,
    catalog,
    store::Trace,
    stream::{Convert, Frames},
};
use axum::{
    Json,
    body::{Body, Bytes, to_bytes},
    extract::{Request, State},
    response::{IntoResponse, Response},
};
use futures_util::StreamExt;
use reqwest::{Client, Method, RequestBuilder};
use serde_json::{Value as V, json};
use std::{
    io,
    time::{Duration, Instant},
};
const LIMIT: usize = 32 << 20;
type ErrInfo = (u16, String);
fn err(n: u16, msg: &str) -> ErrInfo {
    (n, msg.into())
}
fn net(e: reqwest::Error) -> ErrInfo {
    if e.is_timeout() {
        err(504, "request_timeout")
    } else {
        err(502, "upstream_response_failed")
    }
}
fn build(client: &Client, method: Method, url: String, t: &str) -> RequestBuilder {
    client
        .request(method, url)
        .bearer_auth(t)
        .header("Content-Type", "application/json")
        .header("X-GitHub-Api-Version", "2026-08-01")
        .header("User-Agent", "GitHubCopilotChat/0.26.7")
        .header("Editor-Version", "vscode/1.104.1")
        .header("Editor-Plugin-Version", "copilot-chat/0.26.7")
        .header("Copilot-Integration-Id", "vscode-chat")
}
async fn remember(a: &Account, data: &[V]) {
    *a.catalog.lock().await = Some((
        Instant::now(),
        data.iter()
            .filter(|m| {
                catalog::supports(m, "/chat/completions") && !catalog::supports(m, "/responses")
            })
            .map(|m| s(&m["id"]).to_owned())
            .collect(),
    ))
}
async fn needs_chat(st: &Shared, a: &Account, t: &str, m: &str) -> bool {
    if let Some((at, models)) = &*a.catalog.lock().await
        && at.elapsed() < Duration::from_secs(300)
    {
        return models.contains(m);
    }
    if let Ok(r) = build(&st.client, Method::GET, format!("{}/models", st.base), t)
        .timeout(Duration::from_secs(5))
        .send()
        .await
        && r.status().is_success()
        && let Ok(v) = r.json::<V>().await
        && let Some(data) = v["data"].as_array()
    {
        remember(a, data).await;
        return a
            .catalog
            .lock()
            .await
            .as_ref()
            .is_some_and(|(_, ms)| ms.contains(m));
    }
    false
}
fn known_code(v: &V) -> Option<&str> {
    [s(&v["code"]), s(&v["type"])].into_iter().find(|c| {
        matches!(
            *c,
            "invalid_request_error"
                | "context_length_exceeded"
                | "model_not_found"
                | "model_not_supported"
                | "unsupported_api_for_model"
                | "insufficient_quota"
                | "rate_limit_exceeded"
                | "invalid_api_key"
                | "content_filter"
                | "server_error"
                | "billing_hard_limit_reached"
                | "permission_denied"
                | "unauthorized"
                | "forbidden"
                | "invalid_value"
                | "unsupported_parameter"
        )
    })
}
fn upstream_error(t: &mut Trace, b: &[u8]) {
    let code = serde_json::from_slice::<V>(b)
        .ok()
        .and_then(|v| known_code(&v["error"]).map(str::to_owned));
    t.reason = Some(format!(
        "upstream_http_{}{}",
        t.status,
        code.map(|s| format!(" · {s}")).unwrap_or_default()
    ))
}
fn observe(t: &mut Trace, f: &str, terminal: &mut bool, failed: &mut bool) {
    if f == "[DONE]" {
        *terminal = true
    } else if let Ok(v) = serde_json::from_str::<V>(f) {
        *failed |= !v["error"].is_null() || matches!(s(&v["type"]), "error" | "response.failed");
        *terminal |= matches!(
            s(&v["type"]),
            "response.completed" | "response.incomplete" | "response.failed"
        ) || v["choices"]
            .as_array()
            .is_some_and(|a| a.iter().any(|c| c["finish_reason"].is_string()));
        t.usage(&v);
        t.usage(&v["response"])
    }
}
fn relay(up: reqwest::Response, mut t: Trace, adapt: Option<Convert>) -> Response {
    let status = up.status();
    // A downstream disconnect must not hide an error already received from upstream.
    if !status.is_success() {
        t.reason = Some(format!("upstream_http_{}", status.as_u16()));
    }
    let headers = up.headers().clone();
    let is_sse = headers
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|s| s.contains("text/event-stream"));
    let mut src = up.bytes_stream();
    let stream = async_stream::stream! {
        let mut capture = Some(Vec::new());
        let mut frames = Frames::default();
        let mut terminal = false;
        let mut failed = false;
        let mut interrupted = false;
        let mut conv = adapt;
        if let Some(c) = &mut conv { yield Ok::<Bytes, io::Error>(c.start().into()); }
        'read: while let Some(chunk) = src.next().await {
            let Ok(bytes) = chunk else { interrupted = true; break };
            if is_sse {
                match frames.feed(&bytes) {
                    Ok(events) => for frame in events {
                        if let Some(c) = &mut conv {
                            if frame == "[DONE]" { break 'read; }
                            match serde_json::from_str::<V>(&frame).ok().and_then(|v| c.push(v).ok()) {
                                Some(out) if !out.is_empty() => yield Ok(out.into()),
                                Some(_) => (),
                                None => { interrupted = true; break 'read }
                            }
                        } else {
                            observe(&mut t, &frame, &mut terminal, &mut failed);
                            if failed { t.reason = Some("upstream_stream_failed".into()); }
                        }
                    },
                    Err(_) => { interrupted = true; break }
                }
            } else if let Some(buf) = &mut capture {
                let cap = if status.is_success() { LIMIT } else { 32768 };
                if buf.len() + bytes.len() <= cap { buf.extend_from_slice(&bytes) } else { capture = None; }
            }
            if conv.is_none() { yield Ok(bytes); }
        }
        if let Some(mut c) = conv {
            let last = (!interrupted).then(|| c.end().ok()).flatten();
            t.reason = last.is_none().then(|| "upstream_stream_failed".into());
            let out = last.unwrap_or_else(|| c.fail());
            t.usage(&c.response);
            yield Ok(out.into());
        } else if interrupted || failed {
            t.reason = Some("upstream_stream_failed".into());
            if interrupted { yield Err(io::Error::other("upstream interrupted")); }
        } else if !status.is_success() {
            upstream_error(&mut t, capture.as_deref().unwrap_or_default());
        } else {
            if let Some(v) = capture.and_then(|b| serde_json::from_slice::<V>(&b).ok()) { t.usage(&v); }
            t.reason = (is_sse && !terminal).then(|| "upstream_stream_incomplete".into());
        }
        drop(t); // Persist the completed trace; Drop also covers client disconnects.
    };
    let mut r = Response::new(Body::from_stream(stream));
    *r.status_mut() = status;
    for k in ["content-type", "retry-after"] {
        if let Some(v) = headers.get(k) {
            r.headers_mut().insert(k, v.clone());
        }
    }
    r
}
async fn forward(
    st: Shared,
    req: Request,
    trace: &mut Option<Trace>,
    path: &str,
) -> Result<Response, ErrInfo> {
    let t = trace.as_mut().unwrap();
    let post = matches!(path, "/v1/responses" | "/v1/chat/completions");
    if path == "(unknown)" {
        return Err(err(404, "unknown_route"));
    }
    let method = req.method().clone();
    if method != if post { Method::POST } else { Method::GET } {
        return Err(err(405, "method_not_allowed"));
    }
    if req
        .headers()
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        != Some(&format!("Bearer {}", st.key))
    {
        return Err(err(401, "invalid_api_key"));
    }
    let account = st
        .account
        .read()
        .unwrap()
        .clone()
        .ok_or_else(|| err(503, "github_login_required"))?;
    let mut body = V::Null;
    if post {
        if !req
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.split(';').next())
            .is_some_and(|s| s.trim().eq_ignore_ascii_case("application/json"))
        {
            return Err(err(415, "json_required"));
        }
        let bytes = to_bytes(req.into_body(), LIMIT)
            .await
            .map_err(|_| err(413, "request_too_large"))?;
        body = serde_json::from_slice(&bytes).map_err(|_| err(400, "invalid_json"))?;
        let m = s(&body["model"]);
        if m.trim().is_empty() {
            return Err(err(400, "model_required"));
        }
        t.model = Some(
            if m.len() <= 128
                && m.as_bytes()[0].is_ascii_alphanumeric()
                && m.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_.:-".contains(&c))
            {
                m
            } else {
                "(invalid)"
            }
            .into(),
        );
        if path == "/v1/responses" && body["store"].is_null() {
            body["store"] = json!(false)
        }
        if path == "/v1/chat/completions"
            && body["stream"] == true
            && (body.get("stream_options").is_none() || body["stream_options"].is_object())
            && body["stream_options"].get("include_usage").is_none()
        {
            body["stream_options"]["include_usage"] = json!(true)
        }
    }
    let mut token = account
        .credential(&st.client, None)
        .await
        .map_err(|_| err(502, "copilot_credential_failed"))?;
    let mut ep = if post { &path[3..] } else { "/models" };
    let mut adapt =
        ep == "/responses" && needs_chat(&st, &account, &token, s(&body["model"])).await;
    loop {
        let (payload, names) = if adapt {
            ep = "/chat/completions";
            adapter::to_chat(&body).map_err(|e| (400, e.to_string()))?
        } else {
            (body.clone(), Names::new())
        };
        let dispatch = |tok: &str| {
            let b = build(&st.client, method.clone(), format!("{}{ep}", st.base), tok).timeout(
                Duration::from_secs(st.timeout.load(super::Ordering::Relaxed)),
            );
            if post { b.json(&payload) } else { b }
        };
        t.upstream = Some(ep.into());
        t.attempts += 1;
        let mut up = dispatch(&token).send().await.map_err(net)?;
        if up.status() == 401 {
            drop(up);
            token = account
                .credential(&st.client, Some(&token))
                .await
                .map_err(|_| err(502, "copilot_credential_failed"))?;
            t.attempts += 1;
            up = dispatch(&token).send().await.map_err(net)?
        }
        t.status = up.status().as_u16();
        if ep == "/responses" && matches!(t.status, 400 | 404 | 422) {
            let headers = up.headers().clone();
            let status = up.status();
            let bytes = up.bytes().await.map_err(net)?;
            let v = serde_json::from_slice::<V>(&bytes).unwrap_or_default();
            let e = &v["error"];
            let msg = s(&e["message"]).to_lowercase();
            if e["code"] == "unsupported_api_for_model"
                || (msg.contains("chat/completions")
                    && (msg.contains("unsupported") || msg.contains("not support")))
            {
                adapt = true;
                continue;
            }
            upstream_error(t, &bytes);
            let mut r = (status, bytes).into_response();
            for k in ["content-type", "retry-after"] {
                if let Some(v) = headers.get(k) {
                    r.headers_mut().insert(k, v.clone());
                }
            }
            return Ok(r);
        }
        if up.status().is_success() && ep == "/models" {
            let v = up
                .json::<V>()
                .await
                .map_err(|_| err(502, "invalid_model_catalog"))?;
            let ms = v["data"]
                .as_array()
                .ok_or_else(|| err(502, "invalid_model_catalog"))?;
            remember(&account, ms).await;
            t.reason = None;
            return Ok(Json(if path=="/codex/models"{catalog::catalog(ms)}else{json!({"object":"list","data":ms.iter().map(|m|json!({"id":m["id"],"object":"model","created":0,"owned_by":"copilot"})).collect::<Vec<_>>()})}).into_response());
        }
        let convert = if adapt && up.status().is_success() {
            if body["stream"] != true {
                let v = up
                    .json::<V>()
                    .await
                    .map_err(|_| err(502, "invalid_chat_completion"))?;
                let result = adapter::from_chat(&body, &v, &names)
                    .map_err(|_| err(502, "invalid_chat_completion"))?;
                t.usage(&result);
                t.reason = None;
                return Ok(Json(result).into_response());
            }
            if !up
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.contains("text/event-stream"))
            {
                return Err(err(502, "invalid_upstream_stream"));
            }
            Some(Convert::new(&body, names))
        } else {
            None
        };
        return Ok(relay(up, trace.take().unwrap(), convert));
    }
}
pub async fn handle(State(st): State<Shared>, req: Request) -> Response {
    let path = match req.uri().path() {
        p @ ("/v1/responses" | "/v1/chat/completions" | "/codex/models" | "/v1/models") => {
            p.to_owned()
        }
        _ => "(unknown)".into(),
    };
    let mut t = Some(Trace::new(st.db.clone(), req.method().as_str(), &path));
    let id = t.as_ref().unwrap().id.clone();
    let result = tokio::time::timeout(
        Duration::from_secs(st.timeout.load(super::Ordering::Relaxed)),
        forward(st, req, &mut t, &path),
    )
    .await
    .unwrap_or_else(|_| Err(err(504, "request_timeout")));
    let mut resp = match result {
        Ok(r) => r,
        Err((code, msg)) => {
            let t = t.as_mut().unwrap();
            t.status = code;
            t.reason = Some(
                if code == 400 && !matches!(msg.as_str(), "model_required" | "invalid_json") {
                    "unsupported_chat_input".into()
                } else {
                    msg.clone()
                },
            );
            (
                axum::http::StatusCode::from_u16(code).unwrap(),
                Json(json!({"error":{"type":"proxy_error","message":msg}})),
            )
                .into_response()
        }
    };
    resp.headers_mut()
        .insert("x-request-id", id.parse().unwrap());
    resp.headers_mut()
        .insert("cache-control", "no-store".parse().unwrap());
    resp
}
