//! NextMD 主程序入口。
//!
//! M0 W1 hello world：验证 Wayland 下 GPUI 窗口创建与渲染链路，
//! 为 IME 验证（W2）与跨块光标原型（W3）铺路。

use gpui::{
    App, Application, Bounds, Context, SharedString, Window, WindowBounds, WindowOptions, div,
    prelude::*, px, rgb, size,
};

struct HelloNextMd {
    title: SharedString,
}

impl Render for HelloNextMd {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .size_full()
            .justify_center()
            .items_center()
            .gap_4()
            .bg(rgb(0x1e1e2e))
            .text_color(rgb(0xcdd6f4))
            .child(
                div()
                    .text_3xl()
                    .child(format!("Hello, {}!", &self.title)),
            )
            .child(
                div()
                    .text_color(rgb(0x9399b2))
                    .child(format!(
                        "M0 · W1 —— GPUI on Wayland · nmd-core v{}",
                        nmd_core::VERSION
                    )),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(div().size_8().rounded_md().bg(rgb(0xf38ba8)))
                    .child(div().size_8().rounded_md().bg(rgb(0xa6e3a1)))
                    .child(div().size_8().rounded_md().bg(rgb(0x89b4fa))),
            )
    }
}

fn main() {
    Application::new().run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(560.0), px(360.0)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |_, cx| {
                cx.new(|_| HelloNextMd {
                    title: "NextMD".into(),
                })
            },
        )
        .unwrap();
        cx.activate(true);
    });
}
