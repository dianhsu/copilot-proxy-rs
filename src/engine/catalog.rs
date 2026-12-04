use super::adapter::s;
use serde_json::{Value as V, json};
use std::collections::HashSet;
pub fn supports(m: &V, e: &str) -> bool {
    m["supported_endpoints"]
        .as_array()
        .is_some_and(|a| a.iter().any(|v| v == e))
}
fn rates(p: &V) -> String {
    let Some(batch) = p["batch_size"].as_u64().filter(|n| *n > 0) else {
        return String::new();
    };
    let mut tiers = vec![];
    for t in ["default", "long_context"] {
        if t == "long_context" && p[t] == p["default"] {
            continue;
        }
        let mut prices = vec![];
        for (k, label) in [
            ("input_price", "输入"),
            ("cache_read_price", "缓存读取"),
            ("cache_write_price", "缓存写入"),
            ("output_price", "输出"),
        ] {
            if let Some(n) = p[t][k].as_f64().filter(|x| *x >= 0.) {
                let n = format!("{:.12}", n * 10000. / batch as f64);
                prices.push(format!(
                    "{label} ${}",
                    n.trim_end_matches('0').trim_end_matches('.')
                ))
            }
        }
        if !prices.is_empty() {
            let label = if t == "default" {
                "默认".into()
            } else if let Some(n) = p["default"]["max_prompt_tokens"].as_u64() {
                format!("输入超过 {n} tokens")
            } else {
                "长上下文".into()
            };
            tiers.push(format!("{label} {}", prices.join("、")))
        }
    }
    if tiers.is_empty() {
        String::new()
    } else {
        format!("每百万 tokens（美元）{}", tiers.join("；"))
    }
}
pub fn catalog(data: &[V]) -> V {
    const INSTR: &str = "You are a coding assistant. Inspect relevant code, preserve existing behavior, and verify your changes.";
    let mut models = vec![];
    let mut seen = HashSet::new();
    for m in data {
        let id = s(&m["id"]);
        let caps = &m["capabilities"];
        let sup = &caps["supports"];
        if id.trim().is_empty()
            || seen.contains(id)
            || sup["tool_calls"] != true
            || !matches!(s(&m["policy"]["state"]), "" | "enabled")
            || !(supports(m, "/responses") || supports(m, "/chat/completions"))
        {
            continue;
        }
        let limit = |k: &str| caps["limits"][k].as_u64().filter(|n| *n > 0);
        let (total, input, output) = (
            limit("max_context_window_tokens"),
            limit("max_prompt_tokens"),
            limit("max_output_tokens"),
        );
        let ctx = total
            .zip(output)
            .map(|(t, o)| t.saturating_sub(o))
            .into_iter()
            .chain(input)
            .min();
        let Some(ctx) = ctx.filter(|n| *n > 0) else {
            continue;
        };
        seen.insert(id);
        let mut levels = vec![];
        for l in sup["reasoning_effort"]
            .as_array()
            .into_iter()
            .flatten()
            .map(s)
        {
            if matches!(
                l,
                "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max" | "ultra"
            ) && !levels.contains(&l)
            {
                levels.push(l)
            }
        }
        let vision = sup["vision"] == true;
        let mut desc = vec![
            s(&m["vendor"]).trim().to_owned(),
            if vision {
                "支持工具调用和图像输入"
            } else {
                "支持工具调用"
            }
            .into(),
        ];
        if !levels.is_empty() {
            desc.push(format!("推理档位 {}", levels.join("/")))
        }
        if let Some(p) = m["model_picker_price_category"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
        {
            desc.push(format!("价格档位 {}", p.trim()))
        }
        desc.push(rates(&m["billing"]["token_prices"]));
        desc.retain(|s| !s.is_empty());
        models.push(json!({"slug":id,"display_name":m["name"].as_str().unwrap_or(id),"description":desc.join(" · "),"priority":models.len()+1,"visibility":"list","supported_in_api":true,"context_window":ctx,"max_context_window":ctx,"max_context_window_tokens":total,"max_prompt_tokens":input,"max_output_tokens":output,"effective_context_window_percent":95,"default_reasoning_level":if levels.contains(&"medium"){Some("medium")}else{levels.first().copied()},"supported_reasoning_levels":levels.iter().map(|l|json!({"effort":l,"description":l})).collect::<Vec<_>>(),"supports_reasoning_summary_parameter":false,"supports_reasoning_summaries":false,"default_reasoning_summary":"none","support_verbosity":false,"default_verbosity":null,"supports_parallel_tool_calls":sup["parallel_tool_calls"]==true,"input_modalities":if vision{json!(["text","image"])}else{json!(["text"])},"shell_type":"unified_exec","apply_patch_tool_type":null,"truncation_policy":{"mode":"tokens","limit":ctx.min(10000)},"experimental_supported_tools":[],"supports_search_tool":false,"prefer_websockets":false,"availability_nux":null,"upgrade":null,"base_instructions":INSTR,"model_messages":{"instructions_template":INSTR}}));
    }
    json!({"models":models})
}
