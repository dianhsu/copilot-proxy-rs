#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]
#![recursion_limit = "256"]
mod engine;
mod service;
mod settings;
#[cfg(any(target_os = "macos", target_os = "windows"))]
mod tray;
#[cfg(windows)]
mod tray_window;
mod usage_chart;
use gpui::{prelude::*, *};
use serde_json::{Value, json};
use service::Service;
use std::time::Duration;
const BG: u32 = 0xf2f5f8;
const INK: u32 = 0x203144;
const ACCENT: u32 = 0x12675f;
const NAV: [(&str, &str); 4] = [
    ("overview", "连接"),
    ("stats", "用量统计"),
    ("logs", "请求日志"),
    ("settings", "设置"),
];
struct Panel {
    svc: Option<Service>,
    state: Value,
    message: String,
    checking_update: bool,
    update_message: String,
    update_tag: Option<String>,
    installer_path: Option<String>,
    tab: usize,
    logs: Value,
    usage: Value,
    errors: bool,
    cursors: Vec<i64>,
    period: usize,
    page: usize,
    model: String,
    editing: Option<&'static str>,
    draft: String,
    focus: FocusHandle,
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    tray: Option<tray::Tray>,
}
const PERIODS: [(&str, &str); 4] = [
    ("day", "日"),
    ("hour", "小时"),
    ("month", "月"),
    ("total", "总计"),
];
impl Panel {
    fn new(w: &mut Window, cx: &mut Context<Self>) -> Self {
        let (svc, message) = match Service::start() {
            Ok(s) => (Some(s), "正在启动代理…".into()),
            Err(e) => (None, e.to_string()),
        };
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        let tray = svc.as_ref().and_then(|_| tray::Tray::new());
        #[cfg(target_os = "macos")]
        if tray.is_some() {
            w.on_window_should_close(cx, |_, cx| {
                cx.hide();
                false
            });
        }
        #[cfg(windows)]
        if tray.is_some() {
            w.on_window_should_close(cx, |w, _| !tray_window::hide(w));
        }
        let focus = cx.focus_handle();
        focus.focus(w);
        w.spawn(cx, {
            let this = cx.weak_entity();
            async move |cx| {
                loop {
                    Timer::after(Duration::from_millis(150)).await;
                    if cx
                        .update(|w, cx| this.update(cx, |s, wcx| s.poll(w, wcx)))
                        .ok()
                        .and_then(Result::ok)
                        .is_none()
                    {
                        break;
                    }
                }
            }
        })
        .detach();
        Self {
            svc,
            state: Value::Null,
            message,
            checking_update: false,
            update_message: String::new(),
            update_tag: None,
            installer_path: None,
            tab: 0,
            logs: Value::Null,
            usage: Value::Null,
            errors: true,
            cursors: vec![0],
            period: 0,
            page: 0,
            model: String::new(),
            editing: None,
            draft: String::new(),
            focus,
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            tray,
        }
    }
    fn send(&mut self, c: Value) {
        if let Some(s) = &mut self.svc
            && s.send(c).is_err()
        {
            self.message = "后台不可用，请重启应用".into();
        }
    }
    fn load(&mut self) {
        match self.tab {1=>self.send(json!({"op":"usage","period":PERIODS[self.period].0,"model":self.model,"page":self.page})),2=>self.send(json!({"op":"logs","errors":self.errors,"before":self.cursors.last()})),_=>()}
    }
    fn running(&self) -> bool {
        self.state["running"] == true
    }
    fn url(&self) -> String {
        format!(
            "http://127.0.0.1:{}/v1",
            self.state["port"].as_u64().unwrap_or(4141)
        )
    }
    fn poll(&mut self, _w: &mut Window, cx: &mut Context<Self>) {
        while let Some(v) = self.svc.as_ref().and_then(|s| s.events.try_recv().ok()) {
            match v["event"].as_str() {
                Some("state") => {
                    self.message = text(&v, "message");
                    let cfg = &v["settings"];
                    if self.state["settings"]["usage_period"] != cfg["usage_period"] {
                        self.period = PERIODS
                            .iter()
                            .position(|(id, _)| cfg["usage_period"] == *id)
                            .unwrap_or(0);
                        self.page = 0;
                        if self.tab == 1 {
                            self.load()
                        }
                    }
                    if self.state["settings"]["errors_only"] != cfg["errors_only"] {
                        self.errors = cfg["errors_only"].as_bool().unwrap_or(true);
                        self.cursors = vec![0];
                        if self.tab == 2 {
                            self.load()
                        }
                    }
                    self.state = v;
                    #[cfg(any(target_os = "macos", target_os = "windows"))]
                    if let Some(t) = &self.tray {
                        t.state(self.running(), self.state["port"].as_u64().unwrap_or(0))
                    }
                }
                Some("update_result") => {
                    self.checking_update = false;
                    self.update_message = text(&v, "message");
                    self.update_tag = v["tag"].as_str().map(str::to_owned);
                    self.installer_path = v["installer"].as_str().map(str::to_owned);
                    if let Some(path) = &self.installer_path {
                        cx.open_with_system(path.as_ref());
                    }
                }
                Some("key") => {
                    if let Some(k) = v["key"].as_str() {
                        cx.write_to_clipboard(ClipboardItem::new_string(k.to_owned()));
                        self.message = "已复制本地 API Key".into()
                    }
                }
                Some("browser") => cx.open_url("https://github.com/login/device"),
                Some("save") => self.svc.as_mut().unwrap().save(&v["session"]),
                Some("usage") => self.usage = v,
                Some("logs") => self.logs = v,
                Some("exit") => {
                    self.state = Value::Null;
                    self.svc = None;
                    self.checking_update = false;
                    self.update_tag = None;
                    self.message = v["message"]
                        .as_str()
                        .unwrap_or("后台已退出，请重启应用。")
                        .into();
                }
                _ => (),
            };
            cx.notify();
        }
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        while let Some(action) = self.tray.as_ref().and_then(|t| t.event()) {
            match action.as_str() {
                "toggle" => self.action("toggle", _w, cx),
                "show" => {
                    #[cfg(windows)]
                    tray_window::restore(_w);
                    cx.activate(true);
                    _w.activate_window()
                }
                "quit" => cx.quit(),
                _ => (),
            }
        }
    }
    fn save_number(&mut self) {
        let Some(field) = self.editing else { return };
        let (max, hint) = if field == "port" {
            (65535, "请输入 1 至 65535 的端口号")
        } else {
            (3600, "请输入 1 至 3600 秒")
        };
        match self.draft.parse::<u64>() {
            Ok(n) if (1..=max).contains(&n) => {
                self.send(json!({"op":"setting","field":field,"value":n}));
                self.editing = None
            }
            _ => self.message = hint.into(),
        }
    }
    fn action(&mut self, id: &str, w: &mut Window, cx: &mut Context<Self>) {
        match id {
            id if NAV.iter().any(|(key,_)| *key==id) => { self.tab=NAV.iter().position(|(key,_)|*key==id).unwrap();self.editing=None;self.load() }
            "toggle" => self.send(json!({"op":if self.running(){"stop"}else{"start"}})),
            "check_update" if !self.checking_update && self.svc.is_some() => {
                self.checking_update=true;
                self.update_tag=None;
                self.installer_path=None;
                self.update_message="正在检查更新…".into();
                self.send(json!({"op":"check_update"}));
            }
            "download_update" if !self.checking_update && self.svc.is_some() => {
                if let Some(tag) = self.update_tag.take() {
                    self.checking_update=true;
                    self.update_message="正在下载安装包并校验…".into();
                    self.send(json!({"op":"download_update","tag":tag}));
                }
            }
            "install_update" => {if let Some(path)=&self.installer_path { cx.open_with_system(path.as_ref()); }}
            "copy" => self.send(json!({"op":"copy"})),
            "url" => {
                cx.write_to_clipboard(ClipboardItem::new_string(self.url()));
                self.message = "已复制 Base URL".into()
            }
            "account" => {
                if self.state["busy"] != true {
                    self.send(json!({"op":if self.state["connected"]==true{"logout"}else{"login"}}))
                }
            }
            "device" => {
                cx.write_to_clipboard(ClipboardItem::new_string(text(&self.state, "code")));
                cx.open_url("https://github.com/login/device")
            }
            "port"|"timeout_seconds"=>{self.draft.clear();self.editing=Some(if id=="port"{"port"}else{"timeout_seconds"});self.focus.focus(w)}
            "apply"=>self.save_number(), "cancel"=>self.editing=None,
            "start_proxy"|"errors_only"=>self.send(json!({"op":"setting","field":id,"value":!self.state["settings"][id].as_bool().unwrap_or(true)})),
            "usage_period"=>{let i=PERIODS.iter().position(|(key,_)|self.state["settings"][id]==*key).unwrap_or(0);self.send(json!({"op":"setting","field":id,"value":PERIODS[(i+1)%PERIODS.len()].0}));}
            "refresh" => self.load(),
            "filter" => {
                self.errors = !self.errors;
                self.cursors = vec![0];
                self.load()
            }
            "period" => {
                self.period = (self.period + 1) % PERIODS.len();
                self.page = 0;
                self.load()
            }
            "model" => {
                if let Some(ms) = self.usage["models"].as_array() {
                    let next = ms
                        .iter()
                        .position(|v| v.as_str() == Some(&self.model))
                        .map_or(0, |i| i + 1);
                    self.model = ms.get(next).and_then(Value::as_str).unwrap_or("").into();
                    self.page = 0;
                    self.load()
                }
            }
            "next" => {
                if self.tab == 1 && self.usage["more"] == true {
                    self.page += 1
                } else if self.tab == 2
                    && self.logs["more"] == true
                    && let Some(n) = self.logs["rows"]
                        .as_array()
                        .and_then(|a| a.last())
                        .and_then(|v| v["seq"].as_i64())
                {
                    self.cursors.push(n)
                }
                self.load()
            }
            "prev" => {
                if self.tab == 1 {
                    self.page = self.page.saturating_sub(1)
                } else if self.cursors.len() > 1 {
                    self.cursors.pop();
                }
                self.load()
            }
            _ => (),
        };
        cx.notify()
    }
    fn button(
        &self,
        id: &'static str,
        label: impl Into<SharedString>,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        div()
            .id(id)
            .px_3()
            .py_2()
            .rounded_md()
            .bg(rgb(0xe4eeed))
            .text_color(rgb(ACCENT))
            .text_sm()
            .cursor_pointer()
            .hover(|s| s.bg(rgb(0xcce1df)))
            .child(label.into())
            .on_click(cx.listener(move |s, _, w, cx| s.action(id, w, cx)))
    }
    fn sidebar(&self, cx: &Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .w(px(150.))
            .h_full()
            .bg(rgb(0xffffff))
            .border_r_1()
            .border_color(rgb(0xdce5e8))
            .px_3()
            .py_6()
            .gap_1()
            .child(div().px_3().pb_4().text_lg().child("Copilot 代理"))
            .children(NAV.into_iter().enumerate().map(|(index, (id, label))| {
                div()
                    .id(id)
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .text_sm()
                    .cursor_pointer()
                    .when(self.tab == index, |d| {
                        d.bg(rgb(0xe4eeed)).text_color(rgb(ACCENT))
                    })
                    .when(self.tab != index, |d| d.hover(|d| d.bg(rgb(BG))))
                    .child(label)
                    .on_click(cx.listener(move |panel, _, w, cx| panel.action(id, w, cx)))
            }))
    }
    fn overview(&self, cx: &Context<Self>) -> Div {
        let connected = self.state["connected"] == true;
        let code = text(&self.state, "code");
        let notice = self
            .svc
            .as_ref()
            .map(|s| s.notice.clone())
            .unwrap_or_default();
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                card()
                    .child(heading("代理服务"))
                    .child(status_line(
                        "service-pulse",
                        self.running(),
                        if self.running() { 0x15906e } else { 0x86939d },
                        if self.running() {
                            format!("运行中  ·  {}", self.url())
                        } else {
                            "未监听".into()
                        },
                    ))
                    .child(
                        row()
                            .child(self.button(
                                "toggle",
                                if self.running() {
                                    "停止服务"
                                } else {
                                    "启动服务"
                                },
                                cx,
                            ))
                            .when(self.running(), |r| {
                                r.child(self.button("url", "复制 Base URL", cx))
                            })
                            .child(self.button("copy", "复制 API Key", cx)),
                    ),
            )
            .child(
                card()
                    .child(heading("GitHub 账号"))
                    .child(status_line(
                        "auth-pulse",
                        self.state["busy"] == true,
                        if connected {
                            0x15906e
                        } else if self.state["busy"] == true {
                            0xb47c24
                        } else {
                            0x86939d
                        },
                        if connected {
                            "Copilot 已连接"
                        } else if !code.is_empty() {
                            "请使用设备码完成授权"
                        } else if self.state["busy"] == true {
                            "正在连接 GitHub…"
                        } else {
                            "未连接 Copilot"
                        },
                    ))
                    .child(
                        row()
                            .child(self.button(
                                "account",
                                if connected {
                                    "退出登录"
                                } else if self.state["busy"] == true {
                                    "等待授权…"
                                } else {
                                    "连接 GitHub"
                                },
                                cx,
                            ))
                            .when(!code.is_empty(), |r| {
                                r.child(self.button(
                                    "device",
                                    format!("复制设备码并打开 GitHub：{code}"),
                                    cx,
                                ))
                            }),
                    )
                    .when(!notice.is_empty(), |r| r.child(notice)),
            )
    }
    fn settings_page(&self, cx: &Context<Self>) -> Div {
        let cfg = &self.state["settings"];
        let numeric = |field: &'static str, title: &'static str, unit: &str| {
            let val = cfg[field]
                .as_u64()
                .map(|n| n.to_string())
                .unwrap_or_else(|| "—".into());
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(div().child(format!("{title}：{val}{unit}")))
                .child(if self.editing == Some(field) {
                    row()
                        .items_center()
                        .child(format!("新值：{}▏", self.draft))
                        .child(self.button("apply", "保存", cx))
                        .child(self.button("cancel", "取消", cx))
                } else {
                    row().child(self.button(field, "修改", cx))
                })
        };
        let period = PERIODS
            .iter()
            .find(|(k, _)| cfg["usage_period"] == *k)
            .map(|p| p.1)
            .unwrap_or("日");
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                card()
                    .child(heading("软件更新"))
                    .child(concat!("当前版本：v", env!("CARGO_PKG_VERSION")))
                    .child(
                        row()
                            .items_center()
                            .when(!self.checking_update && self.svc.is_some(), |r| {
                                r.child(self.button("check_update", "检查更新", cx))
                            })
                            .when(self.update_tag.is_some(), |r| {
                                r.child(self.button("download_update", "立即更新", cx))
                            })
                            .when(self.installer_path.is_some(), |r| {
                                r.child(self.button("install_update", "重新打开安装包", cx))
                            }),
                    )
                    .when(!self.update_message.is_empty(), |r| {
                        r.child(div().text_sm().child(self.update_message.clone()))
                    }),
            )
            .child(
                card()
                    .child(heading("代理设置"))
                    .child(numeric("port", "默认监听端口", ""))
                    .when(self.state["port_override"] == true, |r| {
                        r.child(div().text_sm().child(format!(
                            "本次启动使用 COPILOT_PROXY_PORT：{}。修改默认端口不会覆盖环境变量。",
                            self.state["port"]
                        )))
                    })
                    .child(numeric("timeout_seconds", "上游请求超时", " 秒"))
                    .child(self.button(
                        "start_proxy",
                        format!(
                            "打开应用时启动代理：{}",
                            if cfg["start_proxy"] == true {
                                "开"
                            } else {
                                "关"
                            }
                        ),
                        cx,
                    )),
            )
            .child(
                card().child(heading("默认显示方式")).child(
                    row()
                        .child(self.button("usage_period", format!("用量统计周期：{period}"), cx))
                        .child(self.button(
                            "errors_only",
                            format!(
                                "请求日志：{}",
                                if cfg["errors_only"] == true {
                                    "仅错误"
                                } else {
                                    "全部请求"
                                }
                            ),
                            cx,
                        )),
                ),
            )
            .child(
                card()
                    .child(heading("本机存储"))
                    .child(format!("数据目录：{}", text(&self.state, "data_dir")))
                    .child(
                        div().text_sm().child(
                            self.svc
                                .as_ref()
                                .map(|svc| {
                                    if svc.notice.is_empty() {
                                        "凭据保存至系统凭据库"
                                    } else {
                                        svc.notice.as_str()
                                    }
                                })
                                .unwrap_or("—")
                                .to_owned(),
                        ),
                    ),
            )
    }
    fn report(&self, cx: &Context<Self>) -> Div {
        let stats = self.tab == 1;
        let data = if stats { &self.usage } else { &self.logs };
        let mut view = card();
        let controls = if stats {
            row()
                .child(self.button("period", format!("周期：{}", PERIODS[self.period].1), cx))
                .child(self.button(
                    "model",
                    format!(
                        "模型：{}",
                        if self.model.is_empty() {
                            "全部"
                        } else {
                            &self.model
                        }
                    ),
                    cx,
                ))
        } else {
            row().child(self.button(
                "filter",
                if self.errors {
                    "仅错误"
                } else {
                    "全部请求"
                },
                cx,
            ))
        };
        view = view.child(
            controls
                .child(self.button("refresh", "刷新", cx))
                .child(self.button("prev", "上一页", cx))
                .child(self.button("next", "下一页", cx)),
        );
        let trend = stats && PERIODS[self.period].0 != "total";
        if trend {
            view = view.child(usage_chart::view(
                data["rows"]
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or_default(),
            ));
        }
        if let Some(rows) = data["rows"].as_array()
            && !rows.is_empty()
        {
            for r in rows {
                let line = if stats {
                    format!(
                        "{}  ·  {} 次请求 / {} 失败  ·  输入 {} / 输出 {} / 总量 {}  ·  缺总量 {}",
                        r["period"]
                            .as_str()
                            .filter(|s| !s.is_empty())
                            .unwrap_or("总计"),
                        r["requests"],
                        r["failed"],
                        num(r, "input"),
                        num(r, "output"),
                        num(r, "tokens"),
                        r["missing"]
                    )
                } else {
                    format!(
                        "{} {}  ·  HTTP {}  ·  {} ms  ·  {}\n{}  {}  ·  {}",
                        text(r, "method"),
                        text(r, "path"),
                        r["status"],
                        r["duration"],
                        text(r, "model"),
                        text(r, "upstream"),
                        text(r, "reason"),
                        text(r, "id")
                    )
                };
                view = view.child(
                    div()
                        .py_2()
                        .border_b_1()
                        .border_color(rgb(BG))
                        .text_sm()
                        .child(line),
                )
            }
            view
        } else {
            if trend {
                view
            } else {
                view.child("暂无记录")
            }
        }
    }
}
fn text(v: &Value, k: &str) -> String {
    v[k].as_str().unwrap_or("").into()
}
fn num(v: &Value, k: &str) -> String {
    v[k].as_u64().unwrap_or_default().to_string()
}
// Keep the indicator footprint and label stable while only the halo breathes.
fn status_line(id: &'static str, active: bool, color: u32, label: impl Into<SharedString>) -> Div {
    let marker = div()
        .relative()
        .size(px(16.))
        .flex_shrink_0()
        .when(active, |d| {
            d.child(
                div().absolute().rounded_full().with_animation(
                    id,
                    Animation::new(Duration::from_millis(1900))
                        .repeat()
                        .with_easing(bounce(ease_in_out)),
                    move |halo, t| {
                        let radius = 4. + 4. * t;
                        halo.left(px(8. - radius))
                            .top(px(8. - radius))
                            .size(px(2. * radius))
                            .bg(Hsla::from(rgb(color)).opacity(0.28 - 0.18 * t))
                    },
                ),
            )
        })
        .child(
            div()
                .absolute()
                .left(px(4.5))
                .top(px(4.5))
                .size(px(7.))
                .rounded_full()
                .bg(rgb(color)),
        );
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(marker)
        .child(label.into())
}
fn row() -> Div {
    div().flex().flex_wrap().gap_2()
}
fn card() -> Div {
    div()
        .flex()
        .flex_col()
        .gap_3()
        .bg(rgb(0xffffff))
        .rounded_lg()
        .p_4()
}
fn heading(t: &'static str) -> Div {
    div().text_color(rgb(ACCENT)).text_lg().child(t)
}
impl Render for Panel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("viewport")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|s, e: &KeyDownEvent, _, cx| {
                if s.editing.is_none() {
                    return;
                }
                match e.keystroke.key.as_str() {
                    "enter" => s.save_number(),
                    "escape" => s.editing = None,
                    "backspace" => {
                        s.draft.pop();
                    }
                    d if d.len() == 1 && d.as_bytes()[0].is_ascii_digit() && s.draft.len() < 5 => {
                        s.draft.push_str(d)
                    }
                    _ => (),
                }
                cx.notify()
            }))
            .size_full()
            .flex()
            .overflow_hidden()
            .bg(rgb(BG))
            .text_color(rgb(INK))
            .child(self.sidebar(cx))
            .child(
                div()
                    .id(("page-content", self.tab))
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_y_scroll()
                    .p_5()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_4()
                            .child(div().text_2xl().child(NAV[self.tab].1))
                            .when(!self.message.is_empty(), |r| {
                                r.child(div().text_sm().child(self.message.clone()))
                            })
                            .when(self.svc.is_some(), |r| {
                                r.child(if self.tab == 0 {
                                    self.overview(cx)
                                } else if self.tab == 3 {
                                    self.settings_page(cx)
                                } else {
                                    self.report(cx)
                                })
                            }),
                    ),
            )
    }
}
fn main() {
    Application::new().run(|cx| {
        cx.on_window_closed(|cx| cx.quit()).detach();
        let bounds = Bounds::centered(None, size(px(820.), px(690.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("Copilot 本地代理".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            |w, cx| cx.new(|cx| Panel::new(w, cx)),
        )
        .expect("无法打开 GPUI 窗口");
        cx.activate(true);
    })
}
