//! NextMD 主程序入口。
//!
//! M0 W2 IME 验证：打开 IME 沙盒窗口，验证 fcitx5 中文输入链路
//! （组词上屏 / 候选框定位 / Backspace 删拼音），为 W3 跨块光标原型铺路。
//! W1 的 hello world 由 git 历史（d438c12）保存。

mod ime_sandbox;

use gpui::{
    App, Application, Bounds, Focusable, KeyBinding, TitlebarOptions, WindowBounds, WindowOptions,
    prelude::*, px, size,
};
use ime_sandbox::{
    Backspace, Copy, Cut, Delete, End, Home, ImeEvent, ImeSandbox, Left, Paste, Quit, Right,
    SelectAll, SelectLeft, SelectRight, TextInput,
};

fn main() {
    Application::new().run(|cx: &mut App| {
        cx.bind_keys([
            KeyBinding::new("backspace", Backspace, None),
            KeyBinding::new("delete", Delete, None),
            KeyBinding::new("left", Left, None),
            KeyBinding::new("right", Right, None),
            KeyBinding::new("shift-left", SelectLeft, None),
            KeyBinding::new("shift-right", SelectRight, None),
            KeyBinding::new("ctrl-a", SelectAll, None),
            KeyBinding::new("ctrl-v", Paste, None),
            KeyBinding::new("ctrl-c", Copy, None),
            KeyBinding::new("ctrl-x", Cut, None),
            KeyBinding::new("home", Home, None),
            KeyBinding::new("end", End, None),
            KeyBinding::new("ctrl-q", Quit, None),
        ]);

        let bounds = Bounds::centered(None, size(px(880.), px(560.)), cx);
        let window = cx
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(TitlebarOptions {
                        title: Some("NextMD · IME 沙盒".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                |_, cx| {
                    let input = cx.new(TextInput::new);
                    cx.new(|_| ImeSandbox::new(input))
                },
            )
            .unwrap();

        let root = window.update(cx, |_, _, cx| cx.entity()).unwrap();

        // 按键日志：观察全部 keystroke。组词期间按键被 fcitx5 拦截、
        // 应用侧日志"安静"，这本身就是路径诊断信息。
        let log_root = root.clone();
        cx.observe_keystrokes(move |ev, _, cx| {
            log_root.update(cx, |root, cx| {
                root.log_keystroke(&ev.keystroke, cx);
                cx.notify();
            });
        })
        .detach();

        // IME 事件日志：TextInput 的 InputHandler 调用 → 根视图日志面板
        let input = window.update(cx, |sandbox, _, _| sandbox.input().clone()).unwrap();
        let ime_root = root.clone();
        cx.subscribe(&input, move |_, event: &ImeEvent, cx| {
            ime_root.update(cx, |root, cx| {
                root.push_log(event.0.clone(), cx);
                cx.notify();
            });
        })
        .detach();

        window
            .update(cx, |sandbox, window, cx| {
                window.focus(&sandbox.focus_handle(cx));
            })
            .unwrap();
        cx.activate(true);
        cx.on_action(|_: &Quit, cx| cx.quit());
    });
}
