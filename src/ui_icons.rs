//! Small, embedded stroke icons: no icon-font or external asset dependency.
use gpui::{prelude::*, *};
use std::borrow::Cow;

pub struct Icons;
macro_rules! icons {
    ($($icon:ident => $path:literal),+ $(,)?) => {
        #[derive(Clone, Copy)]
        pub enum Icon { $($icon),+ }
        impl Icon {
            pub fn path(self) -> &'static str { match self { $(Self::$icon => stringify!($icon)),+ } }
        }
        impl AssetSource for Icons {
            fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
                let svg = match path {
                    $(stringify!($icon) => concat!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><path fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" d=""#, $path, r#""/></svg>"#)),+,
                    _ => return Ok(None),
                };
                Ok(Some(Cow::Borrowed(svg.as_bytes())))
            }
            fn list(&self, prefix: &str) -> anyhow::Result<Vec<SharedString>> {
                Ok([$(stringify!($icon)),+].into_iter().filter(|s| s.starts_with(prefix)).map(Into::into).collect())
            }
        }
    }
}
icons! {
    Play => "M7 4l13 8-13 8z",
    Stop => "M5 5h14v14H5z",
    Link => "M10 14l4-4 M8 15l-1 1a3 3 0 0 1-4-4l4-4a3 3 0 0 1 4 0 M13 16a3 3 0 0 0 4 0l4-4a3 3 0 0 0-4-4l-1 1",
    Key => "M13 13a5 5 0 1 0-3-4L3 16v5h5v-3h3v-3z M16 7h.01",
    LogIn => "M14 4h6v16h-6 M3 12h12 M10 7l5 5-5 5",
    LogOut => "M10 4H4v16h6 M9 12h12 M16 7l5 5-5 5",
    Clock => "M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0z M12 7v5l3 2",
    Copy => "M8 8h12v13H8z M16 5V3H4v14h1",
    Edit => "M4 20l5-1L20 8l-4-4L5 15z M13 7l4 4",
    Check => "M4 12l5 5L20 6",
    Close => "M6 6l12 12 M18 6L6 18",
    Refresh => "M20 5v6h-6 M19 10a8 8 0 1 0 0 7",
    Download => "M12 3v12 M7 10l5 5 5-5 M4 16v5h16v-5",
    Package => "M3 7l9-4 9 4v11l-9 4-9-4z M3 7l9 4 9-4 M12 11v11",
    Prev => "M15 5l-7 7 7 7",
    Next => "M9 5l7 7-7 7",
}

pub struct Hint(pub SharedString);
impl Render for Hint {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded_md()
            .shadow_sm()
            .bg(rgb(super::INK))
            .text_color(rgb(0xffffff))
            .text_sm()
            .child(self.0.clone())
    }
}
