use tray_icon::{
    Icon, TrayIcon, TrayIconBuilder,
    menu::{Menu, MenuEvent, MenuItem},
};
pub struct Tray {
    icon: TrayIcon,
    service: MenuItem,
}
impl Tray {
    pub fn new() -> Option<Self> {
        let show = MenuItem::with_id("show", "打开主窗口", true, None);
        let service = MenuItem::with_id("toggle", "启动服务", true, None);
        let quit = MenuItem::with_id("quit", "退出代理", true, None);
        let menu = Menu::with_items(&[&show, &service, &quit]).ok()?;
        #[cfg(target_os = "windows")]
        let tray_icon = {
            use windows_sys::Win32::UI::{
                HiDpi::{GetDpiForSystem, GetDpiForWindow, GetSystemMetricsForDpi},
                WindowsAndMessaging::{FindWindowW, SM_CXSMICON, SM_CYSMICON},
            };
            // Select a matching ICO frame instead of letting the shell enlarge a 16px icon.
            let (width, height) = unsafe {
                let taskbar = FindWindowW(windows_sys::w!("Shell_TrayWnd"), std::ptr::null());
                let dpi = GetDpiForWindow(taskbar);
                let dpi = if dpi == 0 { GetDpiForSystem() } else { dpi };
                (
                    GetSystemMetricsForDpi(SM_CXSMICON, dpi),
                    GetSystemMetricsForDpi(SM_CYSMICON, dpi),
                )
            };
            let size = if width > 0 && height > 0 {
                (width as u32, height as u32)
            } else {
                (16, 16)
            };
            Icon::from_resource(1, Some(size)).ok()?
        };
        #[cfg(target_os = "macos")]
        let tray_icon = {
            let mut rgba = Vec::new();
            for y in 0..18 {
                for x in 0..18 {
                    let ink = (3..15).contains(&x)
                        && ((3..6).contains(&y) || (12..15).contains(&y))
                        || (3..6).contains(&x) && (5..13).contains(&y);
                    rgba.extend_from_slice(&[80, 112, 150, if ink { 255 } else { 0 }]);
                }
            }
            Icon::from_rgba(rgba, 18, 18).ok()?
        };
        let icon = TrayIconBuilder::new()
            .with_tooltip("Copilot 本地代理")
            .with_icon(tray_icon)
            .with_icon_as_template(true)
            .with_menu_on_left_click(!cfg!(windows))
            .with_menu(Box::new(menu))
            .build()
            .ok()?;
        Some(Self { icon, service })
    }
    pub fn state(&self, running: bool, port: u64) {
        self.service.set_text(if running {
            "停止服务"
        } else {
            "启动服务"
        });
        let _ = self.icon.set_tooltip(Some(if running {
            format!("运行中 · 127.0.0.1:{port}")
        } else {
            "服务未运行".into()
        }));
    }
    pub fn event(&self) -> Option<String> {
        if let Ok(e) = MenuEvent::receiver().try_recv() {
            return Some(e.id.0);
        }
        #[cfg(windows)]
        while let Ok(e) = tray_icon::TrayIconEvent::receiver().try_recv() {
            if matches!(e, tray_icon::TrayIconEvent::Click { ref id, button: tray_icon::MouseButton::Left, button_state: tray_icon::MouseButtonState::Up, .. } if id == self.icon.id())
            {
                return Some("show".into());
            }
        }
        None
    }
}
