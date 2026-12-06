//! 无窗口的界面测试（开发用）。
//!
//! 用 GPUI 的测试支持在内存里创建编辑器视图、走完真实的布局与绘制、模拟按键与点击。
//! 不出窗口、不需要显示器，所以不会打扰正在使用这台机器的人。
//! 断言依据是元素的调试标记（`debug_selector`）量出的几何，而不是像素。
//!
//! 目前覆盖工作区「跨文件替换」抽屉：栏与按钮落在侧栏内、互不重叠，
//! 点「确认」后当前文档被替换、其余文件交给 app 层写回。

use std::path::{Path, PathBuf};

use super::*;
use gpui::{AppContext, Bounds, Pixels, TestAppContext, VisualTestContext};

/// 测试用的工作区目录，离开作用域时整目录删除。
struct TempWorkspace(PathBuf);

impl TempWorkspace {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("nmd-headless-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn file(&self, name: &str, content: &str) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, content).unwrap();
        path
    }
}

impl Drop for TempWorkspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// 重画一帧，让视图的最新状态进入布局。
fn draw(cx: &mut VisualTestContext) {
    cx.update(|window, cx| window.draw(cx).clear());
    cx.run_until_parked();
}

/// 像素取整带来的误差容限。
const SLACK: f32 = 0.51;

/// `inner` 完全落在 `outer` 里面。
fn inside(inner: Bounds<Pixels>, outer: Bounds<Pixels>) -> bool {
    inner.origin.x >= outer.origin.x
        && inner.origin.y >= outer.origin.y
        && f32::from(inner.bottom_right().x) <= f32::from(outer.bottom_right().x) + SLACK
        && f32::from(inner.bottom_right().y) <= f32::from(outer.bottom_right().y) + SLACK
}

/// `left` 整体在 `right` 的左边，不重叠。
fn left_of(left: Bounds<Pixels>, right: Bounds<Pixels>) -> bool {
    f32::from(left.bottom_right().x) <= f32::from(right.origin.x) + SLACK
}

/// 把抽屉摆到「有待确认方案」的状态：工作区三个文件，其中两个含查找词。
fn pose_replace_bar(
    view: &gpui::Entity<BlockPrototype>,
    cx: &mut VisualTestContext,
    dir: &Path,
    files: Vec<PathBuf>,
    current: &Path,
    query: &str,
) {
    // 走真实入口：打开侧栏的搜索页，输入查找词，再展开替换栏
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.set_workspace(dir.to_path_buf(), files, cx);
            this.set_document(Some(current), "甲 甲\n", cx);
            this.workspace_search_open_action(&WorkspaceSearchOpen, window, cx);
            this.workspace_search_input
                .update(cx, |input, cx| input.set_content(query.to_owned(), cx));
            this.trigger_workspace_search(cx);
            this.toggle_workspace_replace(window, cx);
            this.workspace_replace_input
                .update(cx, |input, cx| input.set_content("丙", cx));
            this.plan_workspace_replace(cx);
        })
    });
    cx.run_until_parked();
    draw(cx);
}

#[gpui::test]
fn editor_view_draws_headless(cx: &mut TestAppContext) {
    let (_view, cx) = cx.add_window_view(|_, cx| BlockPrototype::new(cx));
    cx.run_until_parked();
    draw(cx);
}

#[gpui::test]
fn workspace_replace_bar_fits_and_confirms(cx: &mut TestAppContext) {
    let ws = TempWorkspace::new("replace");
    let a = ws.file("a.md", "甲 甲\n");
    let b = ws.file("b.md", "没有命中\n");
    let c = ws.file("c.md", "甲\n");
    let (view, cx) = cx.add_window_view(|_, cx| BlockPrototype::new(cx));
    cx.run_until_parked();

    // 记下编辑器交给 app 层写回的文件
    let writes = cx.update(|_, cx| cx.new(|_| Vec::<Vec<ReplaceFilePlan>>::new()));
    let _subscription = cx.update(|_, cx| {
        let writes = writes.clone();
        cx.subscribe(&view, move |_, event: &EditorEvent, cx| {
            if let EditorEvent::ReplaceInFiles { files, .. } = event {
                writes.update(cx, |log, cx| {
                    log.push(files.clone());
                    cx.notify();
                });
            }
        })
    });

    pose_replace_bar(
        &view,
        cx,
        &ws.0,
        vec![a.clone(), b.clone(), c.clone()],
        &a,
        "甲",
    );

    let bounds = |cx: &mut VisualTestContext, name: &'static str| {
        cx.debug_bounds(name)
            .unwrap_or_else(|| panic!("界面里没有找到元素 `{name}`"))
    };
    let bar = bounds(cx, "workspace-replace-bar");
    let row = bounds(cx, "workspace-replace-row");
    let all = bounds(cx, "workspace-replace-all");
    let plan = bounds(cx, "workspace-replace-plan");
    let plan_text = bounds(cx, "workspace-replace-plan-text");
    let cancel = bounds(cx, "workspace-replace-cancel");
    let confirm = bounds(cx, "workspace-replace-confirm");

    // 栏、行、按钮各归其位
    assert!(inside(row, bar), "替换行 {row:?} 超出替换栏 {bar:?}");
    assert!(inside(plan, bar), "确认行 {plan:?} 超出替换栏 {bar:?}");
    assert!(inside(all, row), "「全部替换」{all:?} 超出替换行 {row:?}");
    assert!(
        inside(cancel, plan),
        "「取消」{cancel:?} 超出确认行 {plan:?}"
    );
    assert!(
        inside(confirm, plan),
        "「确认」{confirm:?} 超出确认行 {plan:?}"
    );
    // 同一行里的元素从左到右依次排开，互不重叠
    assert!(
        left_of(plan_text, cancel),
        "影响范围文字 {plan_text:?} 压到了「取消」{cancel:?}"
    );
    assert!(
        left_of(cancel, confirm),
        "「取消」{cancel:?} 压到了「确认」{confirm:?}"
    );
    // 按钮装得下自己的文字：至少一行小字高、两个汉字宽
    for (name, button) in [("全部替换", all), ("取消", cancel), ("确认", confirm)] {
        assert!(
            f32::from(button.size.height) >= 16.0,
            "「{name}」高度 {:?}，装不下一行文字",
            button.size.height
        );
        assert!(
            f32::from(button.size.width) >= 28.0,
            "「{name}」宽度 {:?}，明显窄于两个汉字",
            button.size.width
        );
    }
    // 影响范围的文字与方案一致，且没有折成多行
    let (files, hits): (usize, usize) = view.read_with(cx, |this, _| {
        let plan = this
            .workspace_replace_plan
            .as_ref()
            .expect("应已有待确认的方案");
        (
            plan.files.len(),
            plan.files.iter().map(|file| file.count).sum(),
        )
    });
    assert_eq!((files, hits), (2, 3));
    assert!(
        f32::from(plan_text.size.height) <= 24.0,
        "影响范围文字 {plan_text:?} 折成了多行"
    );

    // 点「确认」：当前文档里的替换立即完成，其余文件交给 app 层
    cx.simulate_click(confirm.center(), Default::default());
    cx.run_until_parked();
    draw(cx);
    let content = view.read_with(cx, |this, _| this.doc.to_markdown());
    assert_eq!(content, "丙 丙\n");
    let pending = view.read_with(cx, |this, _| this.workspace_replace_plan.is_some());
    assert!(!pending, "确认后不应再挂着待确认的方案");
    let log = writes.read_with(cx, |log, _| log.clone());
    assert_eq!(log.len(), 1, "应恰好发起一次写回");
    assert_eq!(log[0].len(), 1, "只有 c.md 需要由 app 层写回");
    assert_eq!(log[0][0].path, c);
    assert_eq!(log[0][0].text, "丙\n");
    assert_eq!(log[0][0].count, 1);
}

#[gpui::test]
fn workspace_replace_makes_no_plan_when_nothing_matches(cx: &mut TestAppContext) {
    let ws = TempWorkspace::new("replace-none");
    let a = ws.file("a.md", "甲\n");
    let c = ws.file("c.md", "乙\n");
    let (view, cx) = cx.add_window_view(|_, cx| BlockPrototype::new(cx));
    cx.run_until_parked();
    pose_replace_bar(&view, cx, &ws.0, vec![a.clone(), c], &a, "不存在");
    // 没有命中：不生成方案，也就没有确认行
    let pending = view.read_with(cx, |this, _| this.workspace_replace_plan.is_some());
    assert!(!pending);
    assert!(
        cx.debug_bounds("workspace-replace-plan").is_none(),
        "没有命中时不应出现确认行"
    );
    assert!(cx.debug_bounds("workspace-replace-all").is_some());
}

/// 把光标放到文档末尾、带着撤销记录地写入 `text`（走引擎命令，等同一次键入）。
fn type_text(this: &mut BlockPrototype, text: &str, cx: &mut Context<BlockPrototype>) {
    let at = this.doc.len_bytes();
    let mut sel = Selection::collapsed(at);
    commands::insert_text(
        &mut this.doc,
        &mut sel,
        &mut this.history,
        text,
        std::time::Instant::now(),
    );
    this.sel = Selection::collapsed(sel.head);
    this.mark_dirty(cx);
    this.schedule_autosave(cx);
}

/// 让测试时钟前进 `step`，并把到点的定时器跑完。
fn pass(cx: &mut VisualTestContext, step: std::time::Duration) {
    cx.background_executor.advance_clock(step);
    cx.run_until_parked();
}

#[test]
fn autosave_wait_is_capped_by_the_time_since_the_first_unsaved_edit() {
    use std::time::Duration;
    let debounce = Duration::from_millis(800);
    // 刚开始编辑：按防抖延迟等
    assert_eq!(autosave_wait(Duration::ZERO, debounce), debounce);
    assert_eq!(
        autosave_wait(Duration::from_millis(4_000), debounce),
        debounce
    );
    // 最长等待只剩 0.3 秒：只等这么久
    assert_eq!(
        autosave_wait(Duration::from_millis(4_700), debounce),
        Duration::from_millis(300)
    );
    // 最长等待已到（或已过）：尽快保存，但留一点间隔把同一帧里的编辑并起来
    assert_eq!(
        autosave_wait(Duration::from_secs(30), debounce),
        Duration::from_millis(50)
    );
    // 设置的延迟比最长等待还长：也只等最长等待
    assert_eq!(
        autosave_wait(Duration::ZERO, Duration::from_secs(60)),
        AUTOSAVE_MAX_WAIT
    );
}

#[gpui::test]
fn autosave_fires_while_typing_never_stops(cx: &mut TestAppContext) {
    use std::time::Duration;
    let (view, cx) = cx.add_window_view(|_, cx| BlockPrototype::new(cx));
    cx.run_until_parked();
    // 记下编辑器发出的自动保存请求
    let due = cx.update(|_, cx| cx.new(|_| 0usize));
    let _subscription = cx.update(|_, cx| {
        let due = due.clone();
        cx.subscribe(&view, move |_, event: &EditorEvent, cx| {
            if let EditorEvent::AutosaveDue = event {
                due.update(cx, |count, _| *count += 1);
            }
        })
    });
    let saves = |cx: &mut VisualTestContext| due.read_with(cx, |count, _| *count);
    let type_key = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| view.update(cx, |this, cx| type_text(this, "a", cx)))
    };
    // 自动保存延迟 1 秒
    cx.update(|_, cx| view.update(cx, |this, _| this.settings.autosave_delay_ms = 1_000));

    // 每 0.4 秒敲一下键、不停手。只看防抖的话 1 秒内总有新编辑，永远等不到；
    // 实际从第一次编辑起最多 5 秒：第 13 下敲在 4.8 秒，距第一次编辑只剩 0.2 秒
    let step = Duration::from_millis(400);
    for _ in 0..13 {
        pass(cx, step);
        type_key(cx);
    }
    assert_eq!(saves(cx), 0, "还没到最长等待，不应提前保存");
    pass(cx, Duration::from_millis(200));
    assert_eq!(saves(cx), 1, "到了最长等待，即使还在输入也该保存一次");

    // 最长等待从这次保存重新算起：接着再敲 10 下（3.6 秒）不会再触发
    for _ in 0..10 {
        pass(cx, step);
        type_key(cx);
    }
    assert_eq!(saves(cx), 1, "不应每敲一下就保存");
    // 停手满 1 秒：按防抖延迟保存
    pass(cx, Duration::from_millis(1_100));
    assert_eq!(saves(cx), 2);

    // 落盘之后重新计：再编辑一次，按正常的防抖延迟来
    cx.update(|_, cx| view.update(cx, |this, cx| this.set_saved(cx)));
    type_key(cx);
    pass(cx, Duration::from_millis(500));
    assert_eq!(saves(cx), 2);
    pass(cx, Duration::from_millis(600));
    assert_eq!(saves(cx), 3);
}

#[gpui::test]
fn saving_with_migrated_images_keeps_undo_and_the_caret(cx: &mut TestAppContext) {
    let ws = TempWorkspace::new("migrate");
    let doc = ws.file("a.md", "");
    let (view, cx) = cx.add_window_view(|_, cx| BlockPrototype::new(cx));
    cx.run_until_parked();
    let tmp_path = "/tmp/nextmd-assets/a.png";
    let new_path = "assets/a.png";
    let migrated = format!("![]({new_path}) 甲");

    // 粘贴一张临时图片（路径指向系统临时目录），光标停在图片后面，再打两个字
    cx.update(|_, cx| {
        view.update(cx, |this, cx| {
            this.set_document(Some(&doc), "", cx);
            let mut sel = Selection::collapsed(0);
            commands::paste(
                &mut this.doc,
                &mut sel,
                &mut this.history,
                &format!("![]({tmp_path})"),
                std::time::Instant::now(),
            );
            this.sel = Selection::collapsed(sel.head);
            this.mark_dirty(cx);
        })
    });
    cx.update(|_, cx| view.update(cx, |this, cx| type_text(this, " 甲", cx)));

    // 保存：图片迁进 assets/，正文里的路径被改写
    let rewrites = Rewrites {
        splices: vec![("![](".len(), tmp_path.len(), new_path.len())],
        pairs: vec![(tmp_path.to_string(), new_path.to_string())],
        stops: vec![')', '"', '\'', '<', '>'],
    };
    cx.update(|_, cx| {
        view.update(cx, |this, cx| {
            assert_eq!(
                rewrites.apply_to(&this.doc.to_markdown()),
                migrated,
                "测试里的改写规则应当能重现迁移结果"
            );
            this.apply_saved_migration(doc.clone(), &migrated, &rewrites, cx);
        })
    });
    cx.run_until_parked();

    // 已保存、路径已登记；光标原本停在图片后面，路径变短后仍然停在图片后面
    let (dirty, path, head, can_undo) = view.read_with(cx, |this, _| {
        (
            this.dirty,
            this.path.clone(),
            this.sel.head,
            this.history.can_undo(),
        )
    });
    assert!(!dirty);
    assert_eq!(path.as_deref(), Some(doc.as_path()));
    assert_eq!(head, migrated.len());
    assert!(can_undo, "保存只是改写了图片路径，不应丢掉撤销历史");

    // 撤销两步：先撤掉打的字，再撤掉图片；恢复出来的都是迁移后的内容
    cx.update(|window, cx| view.update(cx, |this, cx| this.undo(&Undo, window, cx)));
    assert_eq!(
        view.read_with(cx, |this, _| this.doc.to_markdown()),
        format!("![]({new_path})")
    );
    cx.update(|window, cx| view.update(cx, |this, cx| this.undo(&Undo, window, cx)));
    assert_eq!(view.read_with(cx, |this, _| this.doc.to_markdown()), "");
    // 重做两步回到保存后的正文
    for _ in 0..2 {
        cx.update(|window, cx| view.update(cx, |this, cx| this.redo(&Redo, window, cx)));
    }
    assert_eq!(
        view.read_with(cx, |this, _| this.doc.to_markdown()),
        migrated
    );
}

#[gpui::test]
fn saving_clears_undo_when_the_rewrite_does_not_explain_the_new_text(cx: &mut TestAppContext) {
    let ws = TempWorkspace::new("migrate-fallback");
    let doc = ws.file("a.md", "甲\n");
    let (view, cx) = cx.add_window_view(|_, cx| BlockPrototype::new(cx));
    cx.run_until_parked();
    cx.update(|_, cx| {
        view.update(cx, |this, cx| {
            this.set_document(Some(&doc), "甲\n", cx);
            type_text(this, "乙", cx);
            assert!(this.history.can_undo());
            // 改写规则解释不了新旧正文的差别：宁可清空撤销栈，也不带着错位的偏移
            this.apply_saved_migration(doc.clone(), "丙\n", &Rewrites::default(), cx);
            assert!(!this.history.can_undo());
            assert_eq!(this.doc.to_markdown(), "丙\n");
            assert!(!this.dirty);
        })
    });
}

#[test]
fn temp_workspace_files_exist_under_the_workspace_dir() {
    let ws = TempWorkspace::new("smoke");
    let path = ws.file("x.md", "内容\n");
    assert!(path.is_file());
    assert!(path.starts_with(&ws.0));
}
