use super::adapter::*;
use anyhow::{Result, ensure};
use serde_json::{Value as V, json};
use std::collections::BTreeMap;
/// Incremental SSE framing, including CRLF split between network reads.
#[derive(Default)]
pub struct Frames {
    line: Vec<u8>,
    data: Vec<u8>,
    cr: bool,
}
impl Frames {
    pub fn feed(&mut self, bytes: &[u8]) -> Result<Vec<String>> {
        let mut out = vec![];
        for &b in bytes {
            if self.cr && b == b'\n' {
                self.cr = false;
                continue;
            }
            self.cr = b == b'\r';
            if matches!(b, b'\n' | b'\r') {
                if self.line.is_empty() {
                    if !self.data.is_empty() {
                        self.data.pop();
                        out.push(String::from_utf8(std::mem::take(&mut self.data))?)
                    }
                } else if let Some(d) = self.line.strip_prefix(b"data:") {
                    self.data
                        .extend_from_slice(d.strip_prefix(b" ").unwrap_or(d));
                    self.data.push(b'\n')
                }
                self.line.clear()
            } else {
                self.line.push(b)
            }
            ensure!(
                self.line.len() + self.data.len() <= 32 << 20,
                "oversized SSE event"
            )
        }
        Ok(out)
    }
}
#[derive(Default)]
struct Call {
    id: String,
    name: String,
    args: String,
    index: Option<usize>,
}
pub struct Convert {
    pub response: V,
    names: Names,
    seq: usize,
    reason: String,
    msg: Option<usize>,
    calls: BTreeMap<u64, Call>,
}
impl Convert {
    pub fn new(req: &V, names: Names) -> Self {
        Self {
            response: envelope(req),
            names,
            seq: 0,
            reason: String::new(),
            msg: None,
            calls: BTreeMap::new(),
        }
    }
    fn event(&mut self, k: &str, mut fields: V) -> String {
        fields["type"] = json!(k);
        fields["sequence_number"] = json!(self.seq);
        self.seq += 1;
        format!("event: {k}\ndata: {fields}\n\n")
    }
    pub fn start(&mut self) -> String {
        let mut out = self.event("response.created", json!({"response":self.response}));
        out += &self.event("response.in_progress", json!({"response":self.response}));
        out
    }
    fn add(&mut self, item: V, out: &mut String) -> usize {
        let list = self.response["output"].as_array_mut().unwrap();
        let i = list.len();
        list.push(item.clone());
        *out += &self.event(
            "response.output_item.added",
            json!({"item":item,"output_index":i}),
        );
        i
    }
    pub fn push(&mut self, c: V) -> Result<String> {
        ensure!(c["error"].is_null(), "upstream error");
        let mut out = String::new();
        usage(&mut self.response, &c["usage"]);
        let choice = &c["choices"][0];
        if let Some(r) = choice["finish_reason"].as_str() {
            self.reason = r.into()
        }
        let d = &choice["delta"];
        for (k, field, kind) in [
            ("content", "text", "output_text"),
            ("refusal", "refusal", "refusal"),
        ] {
            let value = s(&d[k]);
            if value.is_empty() {
                continue;
            }
            let i = match self.msg {
                Some(i) => i,
                None => {
                    let i = self.add(msg(), &mut out);
                    self.msg = Some(i);
                    i
                }
            };
            let id = self.response["output"][i]["id"].clone();
            let parts = self.response["output"][i]["content"]
                .as_array_mut()
                .unwrap();
            let j = if let Some(j) = parts.iter().position(|v| v["type"] == kind) {
                j
            } else {
                let j = parts.len();
                let p = part(k, "");
                parts.push(p.clone());
                out += &self.event(
                    "response.content_part.added",
                    json!({"item_id":id,"output_index":i,"content_index":j,"part":p}),
                );
                j
            };
            let t = &mut self.response["output"][i]["content"][j][field];
            if let V::String(buf) = t {
                buf.push_str(value)
            }
            out+=&self.event(&format!("response.{kind}.delta"),json!({"item_id":id,"output_index":i,"content_index":j,"delta":value,"logprobs":[]}));
        }
        if let Some(fragments) = d["tool_calls"].as_array() {
            for f in fragments {
                let idx = f["index"].as_u64().unwrap_or(0);
                let mut c = self.calls.remove(&idx).unwrap_or_default();
                c.id += s(&f["id"]);
                c.name += s(&f["function"]["name"]);
                let delta = s(&f["function"]["arguments"]);
                c.args += delta;
                if c.index.is_none() && !c.id.is_empty() && !c.name.is_empty() && !c.args.is_empty()
                {
                    c.index = Some(self.add(function(&c.id, &c.name, "", &self.names)?, &mut out))
                }
                if let Some(i) = c.index {
                    let item = &mut self.response["output"][i];
                    let sent = s(&item["arguments"]).len();
                    if sent < c.args.len() {
                        let id = item["id"].clone();
                        item["arguments"] = json!(c.args);
                        out += &self.event(
                            "response.function_call_arguments.delta",
                            json!({"item_id":id,"output_index":i,"delta":&c.args[sent..]}),
                        )
                    }
                }
                self.calls.insert(idx, c);
            }
        }
        Ok(out)
    }
    pub fn end(&mut self) -> Result<String> {
        let mut out = String::new();
        for c in std::mem::take(&mut self.calls).into_values() {
            if c.index.is_none() {
                self.add(function(&c.id, &c.name, &c.args, &self.names)?, &mut out);
            }
        }
        finish(&mut self.response, &self.reason)?;
        for i in 0..self.response["output"].as_array().unwrap().len() {
            let mut item = self.response["output"][i].clone();
            let id = &item["id"];
            if let Some(parts) = item["content"].as_array() {
                for (j, p) in parts.iter().enumerate() {
                    let key = if p["type"] == "refusal" {
                        "refusal"
                    } else {
                        "text"
                    };
                    out+=&self.event(&format!("response.{}.done",s(&p["type"])),json!({"output_index":i,"item_id":id,"content_index":j,key:p[key],"logprobs":[]}));
                    out += &self.event(
                        "response.content_part.done",
                        json!({"output_index":i,"item_id":id,"content_index":j,"part":p}),
                    );
                }
            } else {
                out+=&self.event("response.function_call_arguments.done",json!({"output_index":i,"item_id":id,"name":item["name"],"arguments":item["arguments"]}));
            }
            item["status"] = self.response["status"].clone();
            self.response["output"][i] = item.clone();
            out += &self.event(
                "response.output_item.done",
                json!({"output_index":i,"item":item}),
            );
        }
        out += &self.event(
            &format!("response.{}", s(&self.response["status"])),
            json!({"response":self.response}),
        );
        Ok(out)
    }
    pub fn fail(&mut self) -> String {
        self.response["status"] = json!("failed");
        self.response["error"] = json!({"code":"server_error","message":"Chat completion stream interrupted or invalid"});
        self.event("response.failed", json!({"response":self.response}))
    }
}
