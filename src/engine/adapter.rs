//! Responses inputs and output items for models exposing only Chat Completions.
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value as V, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use uuid::Uuid;
pub type Names = HashMap<String, V>;
pub fn s(v: &V) -> &str {
    v.as_str().unwrap_or("")
}
fn arr(v: &V) -> Result<&Vec<V>> {
    v.as_array().context("expected array")
}
fn cp(to: &mut V, from: &V, d: &str, k: &str) {
    if !from[k].is_null() {
        to[d] = from[k].clone()
    }
}
fn name(t: &V, ns: &str) -> Result<String> {
    let n = s(&t["name"]);
    ensure!(!n.is_empty(), "invalid function name");
    if ns.is_empty() {
        return Ok(n.into());
    }
    let hash = format!("{:x}", Sha256::digest(json!([ns, n]).to_string()));
    let prefix: String = format!("{ns}_{n}")
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .take(47)
        .collect();
    Ok(format!("{prefix}_{}", &hash[..16]))
}
fn content(v: &V, role: &str) -> Result<V> {
    if v.is_string() {
        return Ok(v.clone());
    }
    let mut out = vec![];
    for p in arr(v)? {
        out.push(match s(&p["type"]){"input_text"|"output_text" if p["text"].is_string()=>json!({"type":"text","text":p["text"]}),"input_image" if role=="user"&&p["image_url"].is_string()=>json!({"type":"image_url","image_url":{"url":p["image_url"],"detail":p["detail"].as_str().unwrap_or("auto")}}),_=>bail!("unsupported content part")})
    }
    Ok(json!(out))
}
fn search(t: &V) -> bool {
    matches!(s(&t["type"]), "web_search" | "web_search_preview")
}
pub fn to_chat(r: &V) -> Result<(V, Names)> {
    const F: &str = "model input instructions stream store tools tool_choice parallel_tool_calls max_output_tokens temperature top_p reasoning text metadata client_metadata user prompt_cache_key service_tier previous_response_id include background truncation";
    for (k, v) in r.as_object().context("invalid request")? {
        ensure!(
            v.is_null() || F.split_whitespace().any(|f| f == k),
            "unsupported request field: {k}"
        )
    }
    for k in ["store", "background", "previous_response_id"] {
        ensure!(r[k].is_null() || r[k] == false, "unsupported {k}")
    }
    ensure!(
        r["truncation"].is_null() || r["truncation"] == "disabled",
        "unsupported truncation"
    );
    if !r["include"].is_null() {
        ensure!(
            arr(&r["include"])?.iter().all(|v| matches!(
                s(v),
                "reasoning.encrypted_content" | "web_search_call.action.sources"
            )),
            "unsupported include"
        )
    }
    let mut msgs = Vec::new();
    if !r["instructions"].is_null() {
        msgs.push(json!({"role":"system","content":r["instructions"]}))
    }
    if r["input"].is_string() {
        msgs.push(json!({"role":"user","content":r["input"]}))
    } else {
        for i in arr(&r["input"])? {
            let role = s(&i["role"]);
            match s(&i["type"]){"function_call" if !s(&i["call_id"]).is_empty()=>{let call=json!({"id":i["call_id"],"type":"function","function":{"name":name(i,s(&i["namespace"]))?,"arguments":i["arguments"]}});if let Some(calls)=msgs.last_mut().and_then(|v|v["tool_calls"].as_array_mut()){calls.push(call)}else{msgs.push(json!({"role":"assistant","content":null,"tool_calls":[call]}))}},"function_call_output" if !s(&i["call_id"]).is_empty()=>msgs.push(json!({"role":"tool","tool_call_id":i["call_id"],"content":content(&i["output"],"tool")?})),""|"message" if matches!(role,"user"|"assistant"|"system"|"developer")=>msgs.push(json!({"role":role,"content":content(&i["content"],role)?})),_=>bail!("unsupported input item")}
        }
    }
    let mut c = json!({"model":r["model"],"messages":msgs});
    for k in [
        "stream",
        "temperature",
        "top_p",
        "parallel_tool_calls",
        "user",
        "service_tier",
        "prompt_cache_key",
    ] {
        cp(&mut c, r, k, k)
    }
    if c["stream"] == true {
        c["stream_options"] = json!({"include_usage":true})
    }
    cp(&mut c, r, "max_completion_tokens", "max_output_tokens");
    for k in ["summary", "generate_summary"] {
        ensure!(r["reasoning"][k].is_null(), "unsupported reasoning summary")
    }
    cp(&mut c, &r["reasoning"], "reasoning_effort", "effort");
    cp(&mut c, &r["text"], "verbosity", "verbosity");
    if let Some(mut f) = r["text"]["format"].as_object().cloned() {
        let t = f.remove("type").unwrap_or_default();
        ensure!(
            matches!(s(&t), "text" | "json_schema" | "json_object"),
            "unsupported text.format"
        );
        c["response_format"] = if t == "json_schema" {
            json!({"type":t,"json_schema":f})
        } else {
            json!({"type":t})
        }
    }
    let mut names = Names::new();
    let choice = &r["tool_choice"];
    ensure!(!search(choice), "required web_search");
    if !r["tools"].is_null() {
        let mut tools = vec![];
        let mut web = false;
        for group in arr(&r["tools"])? {
            if search(group) {
                web = true;
                continue;
            }
            let (ns, items) = if group["type"] == "namespace" {
                let ns = s(&group["name"]);
                ensure!(!ns.is_empty(), "invalid tool namespace");
                (ns, arr(&group["tools"])?.as_slice())
            } else {
                ("", std::slice::from_ref(group))
            };
            for t in items {
                ensure!(t["type"] == "function", "unsupported tool {}", t["type"]);
                let n = name(t, ns)?;
                let mut id = json!({"name":t["name"]});
                if !ns.is_empty() {
                    id["namespace"] = json!(ns)
                }
                ensure!(names.insert(n.clone(), id).is_none(), "duplicate tool name");
                let mut f = json!({"name":n});
                for k in ["parameters", "strict"] {
                    cp(&mut f, t, k, k)
                }
                let desc = [
                    if ns.is_empty() {
                        ""
                    } else {
                        s(&group["description"])
                    },
                    s(&t["description"]),
                ]
                .into_iter()
                .filter(|v| !v.is_empty())
                .collect::<Vec<_>>()
                .join("\n");
                if !desc.is_empty() {
                    f["description"] = json!(desc)
                }
                tools.push(json!({"type":"function","function":f}));
            }
        }
        if web && tools.is_empty() {
            ensure!(choice != "required", "required web_search");
            if choice.is_null() || matches!(s(choice), "auto" | "none") {
                c.as_object_mut().unwrap().remove("parallel_tool_calls");
                return Ok((c, names));
            }
        }
        c["tools"] = json!(tools)
    }
    if choice.is_string() {
        c["tool_choice"] = choice.clone()
    } else if !choice.is_null() {
        ensure!(choice["type"] == "function", "unsupported tool_choice");
        c["tool_choice"] =
            json!({"type":"function","function":{"name":name(choice,s(&choice["namespace"]))?}})
    }
    Ok((c, names))
}
fn id(p: &str) -> String {
    format!("{p}_{}", Uuid::new_v4())
}
pub fn envelope(r: &V) -> V {
    let mut v = json!({"id":id("resp"),"object":"response","created_at":chrono::Utc::now().timestamp(),"model":r["model"],"status":"in_progress","output":[],"usage":null,"error":null,"incomplete_details":null,"store":false,"previous_response_id":null,"instructions":null,"metadata":{},"tools":[],"tool_choice":"auto","parallel_tool_calls":true,"max_output_tokens":null,"text":{"format":{"type":"text"}},"temperature":null,"top_p":null});
    for k in [
        "instructions",
        "metadata",
        "tools",
        "tool_choice",
        "parallel_tool_calls",
        "max_output_tokens",
        "text",
        "temperature",
        "top_p",
    ] {
        cp(&mut v, r, k, k)
    }
    v
}
pub fn finish(v: &mut V, r: &str) -> Result<()> {
    v["status"] = match r {
        "stop" | "tool_calls" => json!("completed"),
        "length" | "content_filter" => {
            v["incomplete_details"] = json!({"reason":if r=="length"{"max_output_tokens"}else{r}});
            json!("incomplete")
        }
        _ => bail!("invalid finish reason"),
    };
    Ok(())
}
pub fn usage(v: &mut V, u: &V) {
    if u.is_object() {
        v["usage"] = json!({"input_tokens":u["prompt_tokens"],"output_tokens":u["completion_tokens"],"total_tokens":u["total_tokens"].as_u64().or_else(||u["prompt_tokens"].as_u64()?.checked_add(u["completion_tokens"].as_u64()?)),"input_tokens_details":{"cached_tokens":u["prompt_tokens_details"]["cached_tokens"].as_u64().unwrap_or(0)},"output_tokens_details":{"reasoning_tokens":u["completion_tokens_details"]["reasoning_tokens"].as_u64().unwrap_or(0)}})
    }
}
pub fn msg() -> V {
    json!({"id":id("msg"),"type":"message","role":"assistant","status":"in_progress","content":[]})
}
pub fn part(field: &str, val: &str) -> V {
    if field == "refusal" {
        json!({"type":"refusal","refusal":val})
    } else {
        json!({"type":"output_text","text":val,"annotations":[]})
    }
}
pub fn function(cid: &str, n: &str, args: &str, names: &Names) -> Result<V> {
    ensure!(!cid.is_empty() && !n.is_empty(), "missing tool identity");
    let mut v = names.get(n).cloned().unwrap_or(json!({"name":n}));
    v.as_object_mut().unwrap().extend(json!({"id":id("fc"),"type":"function_call","call_id":cid,"arguments":args,"status":"in_progress"}).as_object().unwrap().clone());
    Ok(v)
}
pub fn from_chat(r: &V, c: &V, names: &Names) -> Result<V> {
    let mut v = envelope(r);
    let choice = &c["choices"][0];
    finish(&mut v, s(&choice["finish_reason"]))?;
    let m = &choice["message"];
    ensure!(m.is_object(), "missing message");
    let mut parts = vec![];
    for k in ["content", "refusal"] {
        if let Some(t) = m[k].as_str() {
            parts.push(part(k, t))
        }
    }
    let mut out = vec![];
    if !parts.is_empty() {
        let mut i = msg();
        i["content"] = json!(parts);
        out.push(i)
    }
    if let Some(calls) = m["tool_calls"].as_array() {
        for c in calls {
            out.push(function(
                s(&c["id"]),
                s(&c["function"]["name"]),
                s(&c["function"]["arguments"]),
                names,
            )?)
        }
    }
    for i in &mut out {
        i["status"] = v["status"].clone()
    }
    v["output"] = json!(out);
    usage(&mut v, &c["usage"]);
    Ok(v)
}
