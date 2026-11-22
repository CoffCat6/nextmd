//! NextMD 主程序入口。
//!
//! M0 验证阶段有两个视图：
//! * 默认 —— W3 块数组原型（nmd-ui::block_prototype），验证跨块光标
//! * `NMD_VIEW=ime` —— W2 IME 沙盒（ime_sandbox），IME 诊断工具
//!
//! 键位绑定按 key_context 区分（"TextInput" = 沙盒输入框，
//! "BlockEditor" = 块原型编辑区），同一按键在不同视图派发到各自 action。

mod ime_sandbox;

use gpui::{
    App, Application, Bounds, Focusable, KeyBinding, TitlebarOptions, WindowBounds, WindowOptions,
    prelude::*, px, size,
};
use ime_sandbox::ImeSandbox;
use nmd_ui::block_prototype::{
    Backspace as BlockBackspace, BlockPrototype, Copy as BlockCopy, Cut as BlockCut,
    DeleteForward as BlockDelete, Down as BlockDown, End as BlockEnd, Enter, Home as BlockHome,
    Left as BlockLeft, Paste as BlockPaste, Redo as BlockRedo, Right as BlockRight,
    SelectAll as BlockSelectAll, SelectDown as BlockSelectDown, SelectEnd as BlockSelectEnd,
    SelectHome as BlockSelectHome, SelectLeft as BlockSelectLeft, SelectRight as BlockSelectRight,
    SelectUp as BlockSelectUp, SelectWordLeft as BlockSelectWordLeft,
    SelectWordRight as BlockSelectWordRight, Undo as BlockUndo, Up as BlockUp,
    WordLeft as BlockWordLeft, WordRight as BlockWordRight,
};

fn main() {
    Application::new().run(|cx: &mut App| {
        cx.bind_keys([
            // IME 沙盒（key context: TextInput）
            KeyBinding::new("backspace", ime_sandbox::Backspace, Some("TextInput")),
            KeyBinding::new("delete", ime_sandbox::Delete, Some("TextInput")),
            KeyBinding::new("left", ime_sandbox::Left, Some("TextInput")),
            KeyBinding::new("right", ime_sandbox::Right, Some("TextInput")),
            KeyBinding::new("shift-left", ime_sandbox::SelectLeft, Some("TextInput")),
            KeyBinding::new("shift-right", ime_sandbox::SelectRight, Some("TextInput")),
            // 块编辑器的选区键位
            KeyBinding::new("shift-left", BlockSelectLeft, Some("BlockEditor")),
            KeyBinding::new("shift-right", BlockSelectRight, Some("BlockEditor")),
            KeyBinding::new("shift-up", BlockSelectUp, Some("BlockEditor")),
            KeyBinding::new("shift-down", BlockSelectDown, Some("BlockEditor")),
            KeyBinding::new("shift-home", BlockSelectHome, Some("BlockEditor")),
            KeyBinding::new("shift-end", BlockSelectEnd, Some("BlockEditor")),
            KeyBinding::new("ctrl-a", ime_sandbox::SelectAll, Some("TextInput")),
            KeyBinding::new("ctrl-v", ime_sandbox::Paste, Some("TextInput")),
            KeyBinding::new("ctrl-c", ime_sandbox::Copy, Some("TextInput")),
            KeyBinding::new("ctrl-x", ime_sandbox::Cut, Some("TextInput")),
            KeyBinding::new("home", ime_sandbox::Home, Some("TextInput")),
            KeyBinding::new("end", ime_sandbox::End, Some("TextInput")),
            // 块数组原型（key context: BlockEditor）
            KeyBinding::new("backspace", BlockBackspace, Some("BlockEditor")),
            KeyBinding::new("enter", Enter, Some("BlockEditor")),
            KeyBinding::new("left", BlockLeft, Some("BlockEditor")),
            KeyBinding::new("right", BlockRight, Some("BlockEditor")),
            KeyBinding::new("up", BlockUp, Some("BlockEditor")),
            KeyBinding::new("down", BlockDown, Some("BlockEditor")),
            KeyBinding::new("home", BlockHome, Some("BlockEditor")),
            KeyBinding::new("end", BlockEnd, Some("BlockEditor")),
            KeyBinding::new("ctrl-z", BlockUndo, Some("BlockEditor")),
            KeyBinding::new("ctrl-y", BlockRedo, Some("BlockEditor")),
            KeyBinding::new("ctrl-shift-z", BlockRedo, Some("BlockEditor")),
            KeyBinding::new("delete", BlockDelete, Some("BlockEditor")),
            KeyBinding::new("ctrl-left", BlockWordLeft, Some("BlockEditor")),
            KeyBinding::new("ctrl-right", BlockWordRight, Some("BlockEditor")),
            KeyBinding::new("ctrl-shift-left", BlockSelectWordLeft, Some("BlockEditor")),
            KeyBinding::new("ctrl-shift-right", BlockSelectWordRight, Some("BlockEditor")),
            KeyBinding::new("ctrl-a", BlockSelectAll, Some("BlockEditor")),
            KeyBinding::new("ctrl-c", BlockCopy, Some("BlockEditor")),
            KeyBinding::new("ctrl-x", BlockCut, Some("BlockEditor")),
            KeyBinding::new("ctrl-v", BlockPaste, Some("BlockEditor")),
            // 通用
            KeyBinding::new("ctrl-q", ime_sandbox::Quit, None),
        ]);

        let ime_mode = std::env::var_os("NMD_VIEW").is_some_and(|v| v == "ime");

        if ime_mode {
            let bounds = Bounds::centered(None, size(px(880.), px(560.)), cx);
            let window = cx
                .open_window(
                    window_options("NextMD · IME 沙盒", bounds),
                    |_, cx| {
                        let input = cx.new(ime_sandbox::TextInput::new);
                        cx.new(|_| ImeSandbox::new(input))
                    },
                )
                .unwrap();

            let root = window.update(cx, |_, _, cx| cx.entity()).unwrap();

            // 按键日志：组词期间按键被 fcitx5 拦截、日志"安静"，是路径诊断信息
            let log_root = root.clone();
            cx.observe_keystrokes(move |ev, _, cx| {
                log_root.update(cx, |root, cx| {
                    root.log_keystroke(&ev.keystroke, cx);
                    cx.notify();
                });
            })
            .detach();

            // IME 事件日志：InputHandler 调用 → 根视图日志面板
            let input = window
                .update(cx, |sandbox, _, _| sandbox.input().clone())
                .unwrap();
            let ime_root = root.clone();
            cx.subscribe(&input, move |_, event: &ime_sandbox::ImeEvent, cx| {
                ime_root.update(cx, |root, cx| {
                    root.push_log(event.0.clone(), cx);
                    cx.notify();
                });
            })
            .detach();

            window
                .update(cx, |root, window, cx| window.focus(&root.focus_handle(cx)))
                .unwrap();
        } else {
            let bounds = Bounds::centered(None, size(px(920.), px(480.)), cx);
            let window = cx
                .open_window(window_options("NextMD · 块数组原型", bounds), |_, cx| {
                    cx.new(BlockPrototype::new)
                })
                .unwrap();
            window
                .update(cx, |root, window, cx| window.focus(&root.focus_handle(cx)))
                .unwrap();
        }

        cx.activate(true);
        cx.on_action(|_: &ime_sandbox::Quit, cx| cx.quit());
    });
}

fn window_options(title: &'static str, bounds: Bounds<gpui::Pixels>) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some(title.into()),
            ..Default::default()
        }),
        ..Default::default()
    }
}
