#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]
#![recursion_limit = "256"]
mod autostart;
mod codex_config;
mod engine;
mod service;
mod settings;
#[cfg(any(target_os = "macos", target_os = "windows"))]
mod tray;
#[cfg(windows)]
mod tray_window;
mod ui_icons;
mod usage_chart;
#[cfg(windows)]
mod windows_shortcut;
#[cfg(windows)]
mod windows_update;
use gpui::{prelude::*, *};
use serde_json::{Value, json};
use service::Service;
use std::time::Duration;
use ui_icons::{Hint, Icon};
const BG: u32 = 0xf2f5f8;
const INK: u32 = 0x203144;
const ACCENT: u32 = 0x12675f;
const NAV: [(&str, &str); 4] = [
    ("overview", "连接"),
    ("stats", "用量统计"),
    ("logs", "请求日志"),
    ("settings", "设置"),
];
#[derive(Default)]
struct CodexCard {
    id: u64,
    busy: bool,
    models: Vec<String>,
    selected: String,
    message: String,
    undo: bool,
}
struct Panel {
    svc: Option<Service>,
    state: Value,
    message: String,
    setup: CodexCard,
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
    models_expanded: bool,
    editing: Option<&'static str>,
    draft: String,
    focus: FocusHandle,
    autostart: bool,
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    tray: Option<tray::Tray>,
}
const PERIODS: [(&str, &str); 4] = [
    ("day", "日"),
    ("hour", "小时"),
    ("month", "月"),
    ("total", "总计"),
];
const LOG_MODES: [(&str, &str); 2] = [("all", "全部请求"), ("errors", "仅错误")];
const SWITCH: [(&str, &str); 2] = [("on", "开"), ("off", "关")];
const INLINE_MODEL_LIMIT: usize = 3;

#[derive(Clone, Copy)]
enum Choice {
    Autostart,
    StartProxy,
    CodexModel,
    DefaultPeriod,
    DefaultLogs,
    Period,
    Logs,
    Model,
}
impl Choice {
    fn id(self) -> &'static str {
        match self {
            Self::Autostart => "autostart",
            Self::StartProxy => "start_proxy",
            Self::DefaultPeriod => "usage_period",
            Self::DefaultLogs => "errors_only",
            Self::CodexModel => "codex_model",
            Self::Period => "period",
            Self::Logs => "filter",
            Self::Model => "model",
        }
    }
}
impl Panel {
    fn new(autostart_launch: bool, w: &mut Window, cx: &mut Context<Self>) -> Self {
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
            if autostart_launch {
                cx.hide();
            }
        } else if autostart_launch {
            cx.activate(true);
            w.activate_window();
        }
        #[cfg(windows)]
        if tray.is_some() {
            w.on_window_should_close(cx, |w, _| !tray_window::hide(w));
            if autostart_launch {
                tray_window::hide(w);
            }
        } else if autostart_launch {
            tray_window::restore(w);
            cx.activate(true);
            w.activate_window();
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        let _ = autostart_launch;
        let focus = cx.focus_handle();
        if !autostart_launch {
            focus.focus(w);
        }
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
            setup: CodexCard::default(),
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
            models_expanded: false,
            editing: None,
            draft: String::new(),
            focus,
            autostart: autostart::is_enabled(),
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
    fn open_update(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.installer_path.as_deref() else {
            return;
        };
        #[cfg(windows)]
        match windows_update::launch(path.as_ref()) {
            Ok(()) => {
                // Stop accepting requests, join the worker and release service.lock before exiting.
                drop(self.svc.take());
                cx.quit();
            }
            Err(e) => self.update_message = format!("无法启动安装程序：{e}。当前代理继续运行。"),
        }
        #[cfg(not(windows))]
        cx.open_with_system(path.as_ref());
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
                    self.open_update(cx);
                }
                Some("codex_setup") if v["id"].as_u64() == Some(self.setup.id) => {
                    let r = &v["result"];
                    self.setup.busy = false;
                    if let Some(undo) = r["undo"].as_bool() {
                        self.setup.undo = undo;
                    }
                    if let Some(ms) = r["models"].as_array() {
                        self.setup.models = ms
                            .iter()
                            .filter_map(|v| v.as_str().map(str::to_owned))
                            .collect();
                        self.setup.selected = self
                            .setup
                            .models
                            .iter()
                            .find(|m| Some(m.as_str()) == r["current"].as_str())
                            .or(self.setup.models.first())
                            .cloned()
                            .unwrap_or_default();
                        let old = r["provider"]
                            .as_str()
                            .filter(|s| !s.is_empty())
                            .unwrap_or("默认");
                        self.setup.message = format!(
                            "{} · 端口 {}。确认后默认提供方由 {} 设为 copilot_proxy；代理退出后将无法连接。",
                            text(r, "path"),
                            r["port"],
                            old
                        );
                    } else {
                        self.setup.models.clear();
                        self.setup.message = text(r, "message");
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
            id if NAV.iter().any(|(key, _)| *key == id) => {
                self.tab = NAV.iter().position(|(key, _)| *key == id).unwrap();
                if self.tab == 3 {
                    self.autostart = autostart::is_enabled();
                }
                self.editing = None;
                self.models_expanded = false;
                self.load()
            }
            "toggle" => self.send(json!({"op":if self.running(){"stop"}else{"start"}})),
            "codex_prepare" | "codex_apply" | "codex_restore" if !self.setup.busy => {
                if id == "codex_prepare" {
                    self.setup.id += 1;
                    self.setup.models.clear();
                }
                self.setup.busy = true;
                self.setup.message = if id == "codex_prepare" {
                    "正在读取模型目录…"
                } else {
                    "正在处理配置…"
                }
                .into();
                self.send(json!({"op":id,"id":self.setup.id,"model":self.setup.selected}));
            }
            "check_update" if !self.checking_update && self.svc.is_some() => {
                self.checking_update = true;
                self.update_tag = None;
                self.installer_path = None;
                self.update_message = "正在检查更新…".into();
                self.send(json!({"op":"check_update"}));
            }
            "download_update" if !self.checking_update && self.svc.is_some() => {
                if let Some(tag) = self.update_tag.take() {
                    self.checking_update = true;
                    self.update_message = "正在下载安装包并校验…".into();
                    self.send(json!({"op":"download_update","tag":tag}));
                }
            }
            "install_update" => self.open_update(cx),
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
            "port" | "timeout_seconds" => {
                self.draft.clear();
                self.editing = Some(if id == "port" {
                    "port"
                } else {
                    "timeout_seconds"
                });
                self.focus.focus(w)
            }
            "apply" => self.save_number(),
            "cancel" => self.editing = None,
            "refresh" => self.load(),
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
        icon: Icon,
        hint: impl Into<SharedString>,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let hint = hint.into();
        div()
            .id(id)
            .size(px(32.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .rounded_md()
            .text_color(rgb(ACCENT))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(0xe4eeed)))
            .child(
                svg()
                    .path(icon.path())
                    .size(px(18.))
                    .text_color(rgb(ACCENT)),
            )
            .tooltip(move |_, cx| cx.new(|_| Hint(hint.clone())).into())
            .on_click(cx.listener(move |s, _, w, cx| s.action(id, w, cx)))
    }
    fn select(&mut self, group: Choice, value: &str) {
        match group {
            Choice::Autostart => {
                let enabled = value == "on";
                match autostart::set_enabled(enabled) {
                    Ok(()) => {
                        self.autostart = enabled;
                        self.message = if enabled {
                            "已开启开机启动"
                        } else {
                            "已关闭开机启动"
                        }
                        .into();
                    }
                    Err(e) => {
                        self.autostart = autostart::is_enabled();
                        self.message = format!("开机启动设置失败：{e}");
                    }
                }
                return;
            }
            Choice::CodexModel => {
                self.setup.selected = value.to_owned();
                return;
            }
            Choice::StartProxy | Choice::DefaultPeriod | Choice::DefaultLogs => {
                let value = match group {
                    Choice::StartProxy => json!(value == "on"),
                    Choice::DefaultLogs => json!(value == "errors"),
                    _ => json!(value),
                };
                self.send(json!({"op":"setting", "field":group.id(), "value":value}));
                return;
            }
            Choice::Period => {
                let Some(index) = PERIODS.iter().position(|(id, _)| *id == value) else {
                    return;
                };
                self.period = index;
                self.page = 0;
            }
            Choice::Logs => {
                self.errors = value == "errors";
                self.cursors = vec![0];
            }
            Choice::Model => {
                self.model = value.to_owned();
                self.page = 0;
            }
        }
        self.load();
    }
    fn choices(
        &self,
        group: Choice,
        title: &'static str,
        options: &[(&str, &str)],
        current: &str,
        cx: &Context<Self>,
    ) -> Div {
        let mut choices = row()
            .items_center()
            .gap_1()
            .child(div().mr_1().text_sm().child(title));
        for (i, &(value, label)) in options.iter().enumerate() {
            let selected = current == value;
            let value = value.to_owned();
            choices = choices.child(
                div()
                    .id((group.id(), i))
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .text_sm()
                    .when(selected, |d| d.bg(rgb(ACCENT)).text_color(rgb(0xffffff)))
                    .when(!selected, |d| {
                        d.cursor_pointer().hover(|d| d.bg(rgb(0xe4eeed)))
                    })
                    .child(label.to_owned())
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if !selected {
                            s.select(group, &value);
                        }
                        if matches!(group, Choice::Model) {
                            s.models_expanded = false;
                        }
                        cx.notify();
                    })),
            );
        }
        choices
    }
    fn model_choices(&self, cx: &Context<Self>) -> Div {
        let models = self.usage["models"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|m| !m.is_empty());
        let options: Vec<_> = std::iter::once(("", "全部"))
            .chain(models.map(|m| (m, m)))
            .collect();
        if options.len() <= INLINE_MODEL_LIMIT + 1 {
            return self.choices(Choice::Model, "模型", &options, &self.model, cx);
        }
        let name = if self.model.is_empty() {
            "全部"
        } else {
            &self.model
        };
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap_1()
            .child(
                div()
                    .id("model-list-toggle")
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .bg(rgb(BG))
                    .text_sm()
                    .cursor_pointer()
                    .child(format!(
                        "模型：{name} {}",
                        if self.models_expanded { "▴" } else { "▾" }
                    ))
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.models_expanded = !s.models_expanded;
                        cx.notify();
                    })),
            )
            .when(self.models_expanded, |d| {
                d.child(
                    div()
                        .id("model-list")
                        .max_h(px(144.))
                        .overflow_y_scroll()
                        .child(self.choices(Choice::Model, "选择模型", &options, &self.model, cx)),
                )
            })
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
                                    Icon::Stop
                                } else {
                                    Icon::Play
                                },
                                if self.running() {
                                    "停止服务"
                                } else {
                                    "启动服务"
                                },
                                cx,
                            ))
                            .when(self.running(), |r| {
                                r.child(self.button("url", Icon::Link, "复制 Base URL", cx))
                            })
                            .child(self.button("copy", Icon::Key, "复制 API Key", cx)),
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
                                    Icon::LogOut
                                } else if self.state["busy"] == true {
                                    Icon::Clock
                                } else {
                                    Icon::LogIn
                                },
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
                                r.child(code.clone()).child(self.button(
                                    "device",
                                    Icon::Copy,
                                    "复制设备码并打开 GitHub",
                                    cx,
                                ))
                            }),
                    )
                    .when(!notice.is_empty(), |r| r.child(notice)),
            )
            .child(
                card()
                    .child(heading("Codex 配置"))
                    .when(!connected || !self.running(), |r| {
                        r.child("请先启动代理并连接 GitHub")
                    })
                    .when(connected && self.running() && !self.setup.busy, |r| {
                        r.child(
                            row()
                                .items_center()
                                .child("配置本机 Codex")
                                .child(self.button(
                                    "codex_prepare",
                                    Icon::Edit,
                                    "选择模型并预览配置",
                                    cx,
                                )),
                        )
                    })
                    .when(
                        connected
                            && self.running()
                            && !self.setup.models.is_empty()
                            && !self.setup.busy,
                        |r| {
                            let options: Vec<_> = self
                                .setup
                                .models
                                .iter()
                                .map(|m| (m.as_str(), m.as_str()))
                                .collect();
                            r.child(
                                div()
                                    .id("codex-models")
                                    .max_h(px(144.))
                                    .overflow_y_scroll()
                                    .child(self.choices(
                                        Choice::CodexModel,
                                        "模型",
                                        &options,
                                        &self.setup.selected,
                                        cx,
                                    )),
                            )
                        },
                    )
                    .when(!self.setup.message.is_empty(), |r| {
                        r.child(div().text_sm().child(self.setup.message.clone()))
                    })
                    .when(
                        connected
                            && self.running()
                            && !self.setup.models.is_empty()
                            && !self.setup.busy,
                        |r| {
                            r.child(row().items_center().child("确认写入").child(self.button(
                                "codex_apply",
                                Icon::Check,
                                "将所选模型和本地代理写入 Codex 配置",
                                cx,
                            )))
                        },
                    )
                    .when(self.setup.undo && !self.setup.busy, |r| {
                        r.child(
                            row()
                                .items_center()
                                .child("撤销上次配置")
                                .child(self.button(
                                    "codex_restore",
                                    Icon::Prev,
                                    "恢复写入前的配置",
                                    cx,
                                )),
                        )
                    }),
            )
    }
    fn settings_page(&self, cx: &Context<Self>) -> Div {
        let cfg = &self.state["settings"];
        let numeric = |field: &'static str, title: &'static str, unit: &str| {
            let val = cfg[field]
                .as_u64()
                .map(|n| n.to_string())
                .unwrap_or_else(|| "—".into());
            row()
                .items_center()
                .child(div().child(format!("{title}：{val}{unit}")))
                .when(self.editing == Some(field), |r| {
                    r.child(format!("新值：{}▏", self.draft))
                        .child(self.button("apply", Icon::Check, "保存", cx))
                        .child(self.button("cancel", Icon::Close, "取消", cx))
                })
                .when(self.editing != Some(field), |r| {
                    r.child(self.button(field, Icon::Edit, format!("修改{title}"), cx))
                })
        };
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
                                r.child(self.button("check_update", Icon::Refresh, "检查更新", cx))
                            })
                            .when(self.update_tag.is_some(), |r| {
                                r.child(self.button(
                                    "download_update",
                                    Icon::Download,
                                    if cfg!(windows) {
                                        "立即更新（安装时退出代理）"
                                    } else {
                                        "立即更新"
                                    },
                                    cx,
                                ))
                            })
                            .when(self.installer_path.is_some(), |r| {
                                r.child(self.button(
                                    "install_update",
                                    Icon::Package,
                                    "重新打开安装包",
                                    cx,
                                ))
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
                    .child(self.choices(
                        Choice::Autostart,
                        "开机自动启动",
                        &SWITCH,
                        if self.autostart { "on" } else { "off" },
                        cx,
                    ))
                    .child(self.choices(
                        Choice::StartProxy,
                        "打开应用时启动代理",
                        &SWITCH,
                        if cfg["start_proxy"].as_bool().unwrap_or(true) {
                            "on"
                        } else {
                            "off"
                        },
                        cx,
                    )),
            )
            .child(
                card()
                    .child(heading("默认显示方式"))
                    .child(self.choices(
                        Choice::DefaultPeriod,
                        "用量统计周期",
                        &PERIODS,
                        cfg["usage_period"].as_str().unwrap_or("day"),
                        cx,
                    ))
                    .child(self.choices(
                        Choice::DefaultLogs,
                        "请求日志",
                        &LOG_MODES,
                        if cfg["errors_only"].as_bool().unwrap_or(true) {
                            "errors"
                        } else {
                            "all"
                        },
                        cx,
                    )),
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
        let filters = if stats {
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(self.choices(Choice::Period, "周期", &PERIODS, PERIODS[self.period].0, cx))
                .child(self.model_choices(cx))
        } else {
            self.choices(
                Choice::Logs,
                "显示",
                &LOG_MODES,
                if self.errors { "errors" } else { "all" },
                cx,
            )
        };
        view = view.child(filters).child(
            row()
                .child(self.button("refresh", Icon::Refresh, "刷新", cx))
                .when(
                    if stats {
                        self.page > 0
                    } else {
                        self.cursors.len() > 1
                    },
                    |r| r.child(self.button("prev", Icon::Prev, "上一页", cx)),
                )
                .when(data["more"] == true, |r| {
                    r.child(self.button("next", Icon::Next, "下一页", cx))
                }),
        );
        let trend = stats && PERIODS[self.period].0 != "total";
        if trend {
            return view.child(usage_chart::view(
                data["rows"]
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or_default(),
                PERIODS[self.period].0,
                self.page == 0,
                data["more"] == true,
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
                        token_count(r, "input"),
                        token_count(r, "output"),
                        token_count(r, "tokens"),
                        r["missing"]
                    )
                } else {
                    format!(
                        "开始：{}（本地时间）\n{} {}  ·  HTTP {}  ·  {} ms  ·  {}\n{}  {}  ·  {}",
                        request_time(r["started"].as_i64()),
                        text(r, "method"),
                        text(r, "path"),
                        r["status"],
                        r["duration"],
                        text(r, "model"),
                        text(r, "upstream"),
                        if r["reason"] == "client_disconnected" {
                            "客户端已断开".into()
                        } else {
                            text(r, "reason")
                        },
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
            view.child("暂无记录")
        }
    }
}
fn request_time(started_ms: Option<i64>) -> String {
    started_ms
        .and_then(chrono::DateTime::from_timestamp_millis)
        .map(|utc| {
            utc.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M:%S%.3f")
                .to_string()
        })
        .unwrap_or_else(|| "—".into())
}
fn text(v: &Value, k: &str) -> String {
    v[k].as_str().unwrap_or("").into()
}
fn token_count(v: &Value, k: &str) -> String {
    usage_chart::compact_tokens(v[k].as_u64().unwrap_or_default())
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
    let arg = std::env::args_os().nth(1);
    #[cfg(windows)]
    if arg.as_deref() == Some(std::ffi::OsStr::new("--create-desktop-shortcut")) {
        windows_shortcut::create_from_installer();
        return;
    }
    if arg.as_deref() == Some(std::ffi::OsStr::new(codex_config::TOKEN_ARG)) {
        match service::codex_key() {
            Ok(key) => {
                println!("{key}");
                return;
            }
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1)
            }
        }
    }
    let autostart_launch = std::env::args_os()
        .skip(1)
        .any(|arg| arg == std::ffi::OsStr::new(autostart::AUTOSTART_ARG));
    Application::new()
        .with_assets(ui_icons::Icons)
        .run(move |cx| {
            cx.on_window_closed(|cx| cx.quit()).detach();
            let bounds = Bounds::centered(None, size(px(820.), px(690.)), cx);
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(TitlebarOptions {
                        title: Some("Copilot 本地代理".into()),
                        ..Default::default()
                    }),
                    show: !(autostart_launch
                        && cfg!(any(target_os = "macos", target_os = "windows"))),
                    ..Default::default()
                },
                |w, cx| cx.new(|cx| Panel::new(autostart_launch, w, cx)),
            )
            .expect("无法打开 GPUI 窗口");
            if !autostart_launch {
                cx.activate(true);
            }
        })
}

#[cfg(test)]
mod request_log_tests {
    #[test]
    fn displays_local_request_start_to_milliseconds() {
        let local = chrono::DateTime::parse_from_rfc3339("2026-12-09T01:02:03.456Z")
            .unwrap()
            .with_timezone(&chrono::Local);
        assert_eq!(
            super::request_time(Some(local.timestamp_millis())),
            format!("{}.456", local.format("%Y-%m-%d %H:%M:%S"))
        );
        assert_eq!(super::request_time(None), "—");
        assert_eq!(super::request_time(Some(i64::MAX)), "—");
    }
}
