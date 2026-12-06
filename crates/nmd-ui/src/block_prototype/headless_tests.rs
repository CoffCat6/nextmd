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

/// 一份用于测试的历史条目。
fn history_entry(id: &str, source: SnapshotSource, preview: &str) -> HistoryEntry {
    HistoryEntry {
        id: id.to_string(),
        saved_at: std::time::UNIX_EPOCH,
        source,
        bytes: preview.len(),
        preview: preview.to_string(),
        when: "2026-12-06 14:30".to_string(),
        digest: id.to_string(),
    }
}

/// 打开侧栏「历史」页，并顶替 app 层处理本地历史请求：对「列出」「读取」请求像
/// app 层那样把结果送回编辑器，「留底 / 删除 / 清空 / 另存为」请求记进日志。
/// 返回日志与保持订阅所需的句柄。
fn pose_history(
    view: &gpui::Entity<BlockPrototype>,
    cx: &mut VisualTestContext,
    path: Option<&Path>,
    content: &str,
    entries: Vec<HistoryEntry>,
) -> (gpui::Entity<Vec<String>>, gpui::Subscription) {
    cx.update(|_, cx| {
        view.update(cx, |this, cx| {
            this.set_document(path, content, cx);
            this.sidebar_open = true;
        })
    });
    cx.run_until_parked();
    let log = cx.update(|_, cx| cx.new(|_| Vec::<String>::new()));
    let subscription = cx.update(|_, cx| {
        let log = log.clone();
        cx.subscribe(view, move |view, event: &EditorEvent, cx| match event {
            EditorEvent::HistoryList { path } => {
                let entries = entries.clone();
                view.update(cx, |this, cx| this.set_history_entries(path, entries, cx));
            }
            EditorEvent::HistoryRead { id, .. } => {
                let (id, text) = (id.clone(), format!("历史全文 {id}"));
                view.update(cx, |this, cx| this.show_history_version(&id, text, cx));
            }
            EditorEvent::HistoryKeep {
                content, source, ..
            } => log.update(cx, |log, _| log.push(format!("keep {source:?} {content}"))),
            EditorEvent::HistoryDelete { id, .. } => {
                log.update(cx, |log, _| log.push(format!("delete {id}")))
            }
            EditorEvent::HistoryClear { .. } => log.update(cx, |log, _| log.push("clear".into())),
            EditorEvent::HistorySaveAs { content } => {
                log.update(cx, |log, _| log.push(format!("save-as {content}")))
            }
            _ => {}
        })
    });
    cx.update(|_, cx| view.update(cx, |this, cx| this.open_history_tab(cx)));
    cx.run_until_parked();
    draw(cx);
    (log, subscription)
}

#[gpui::test]
fn history_tab_lists_entries_and_restores_a_version(cx: &mut TestAppContext) {
    let ws = TempWorkspace::new("history");
    let doc = ws.file("a.md", "");
    let (view, cx) = cx.add_window_view(|_, cx| BlockPrototype::new(cx));
    cx.run_until_parked();
    let entries = vec![
        history_entry("e2", SnapshotSource::Autosave, "新一些的正文\n第二行"),
        history_entry("e1", SnapshotSource::Save, "旧一些的正文"),
    ];
    let (_log, _subscription) = pose_history(&view, cx, Some(&doc), "当前正文\n", entries);

    let bounds = |cx: &mut VisualTestContext, name: &'static str| {
        cx.debug_bounds(name)
            .unwrap_or_else(|| panic!("界面里没有找到元素 `{name}`"))
    };
    // 列表：两份历史上下排开，第一行是预览正文的第一行
    let first = bounds(cx, "history-entry-0");
    let second = bounds(cx, "history-entry-1");
    assert!(
        f32::from(first.origin.y) < f32::from(second.origin.y),
        "历史应按最新在前排列：{first:?} 应在 {second:?} 上方"
    );
    assert!(
        f32::from(first.bottom_right().x) <= f32::from(second.bottom_right().x) + SLACK
            && f32::from(first.origin.x) >= f32::from(second.origin.x) - SLACK,
        "历史条目应左右对齐：{first:?} 与 {second:?}"
    );
    assert_eq!(
        view.read_with(cx, |this, _| this.history_entries.len()),
        2,
        "应收到 app 层送回的列表"
    );
    // 还没选任何一份：没有预览与操作按钮
    assert!(cx.debug_bounds("history-preview").is_none());
    assert!(cx.debug_bounds("history-restore").is_none());

    // 点最新的一份：app 层读出全文后侧栏显示预览与操作按钮
    cx.simulate_click(first.center(), Default::default());
    cx.run_until_parked();
    draw(cx);
    let preview = bounds(cx, "history-preview");
    let restore = bounds(cx, "history-restore");
    let save_as = bounds(cx, "history-save-as");
    let delete = bounds(cx, "history-delete");
    // 预览插到列表上方之后，条目的位置要重新量
    let first = bounds(cx, "history-entry-0");
    // 三个按钮从左到右排开、互不重叠，并且没有超出侧栏
    assert!(
        left_of(restore, save_as),
        "「恢复此版本」{restore:?} 压到了「另存为」{save_as:?}"
    );
    assert!(
        left_of(save_as, delete),
        "「另存为」{save_as:?} 压到了「删除」{delete:?}"
    );
    assert!(
        f32::from(delete.bottom_right().x) <= f32::from(first.bottom_right().x) + SLACK,
        "「删除」{delete:?} 超出了侧栏宽度"
    );
    for (name, button) in [
        ("恢复此版本", restore),
        ("另存为", save_as),
        ("删除", delete),
    ] {
        assert!(
            f32::from(button.size.height) >= 16.0 && f32::from(button.size.width) >= 28.0,
            "「{name}」{button:?} 装不下自己的文字"
        );
    }
    // 预览在列表上方：选中的条目仍可见
    assert!(
        f32::from(preview.bottom_right().y) <= f32::from(first.origin.y) + SLACK,
        "预览 {preview:?} 应在列表（{first:?}）上方"
    );

    // 点「恢复此版本」：正文整体换成这一版，且是一条可撤销的编辑
    cx.simulate_click(restore.center(), Default::default());
    cx.run_until_parked();
    draw(cx);
    let (content, dirty, can_undo) = view.read_with(cx, |this, _| {
        (this.doc.to_markdown(), this.dirty, this.history.can_undo())
    });
    assert_eq!(content, "历史全文 e2");
    assert!(dirty, "恢复历史版本后文档应是未保存状态");
    assert!(can_undo);
    cx.update(|window, cx| view.update(cx, |this, cx| this.undo(&Undo, window, cx)));
    assert_eq!(
        view.read_with(cx, |this, _| this.doc.to_markdown()),
        "当前正文\n",
        "撤销应回到恢复之前的内容"
    );

    // 点「另存为」「删除」：请求交给 app 层
    cx.simulate_click(save_as.center(), Default::default());
    cx.simulate_click(delete.center(), Default::default());
    cx.run_until_parked();
    let log = _log.read_with(cx, |log, _| log.clone());
    assert_eq!(
        log,
        vec![
            "keep Restore 当前正文\n".to_string(),
            "save-as 历史全文 e2".to_string(),
            "delete e2".to_string(),
        ]
    );
}

#[gpui::test]
fn history_tab_asks_before_deleting_and_follows_the_new_list(cx: &mut TestAppContext) {
    let ws = TempWorkspace::new("history-clear");
    let doc = ws.file("a.md", "");
    let (view, cx) = cx.add_window_view(|_, cx| BlockPrototype::new(cx));
    cx.run_until_parked();
    let entries = vec![
        history_entry("e2", SnapshotSource::Replace, "替换前的正文"),
        history_entry("e1", SnapshotSource::Reload, "载入前的正文"),
    ];
    let (log, _subscription) = pose_history(&view, cx, Some(&doc), "当前正文\n", entries);
    let entry = cx.debug_bounds("history-entry-0").unwrap();
    cx.simulate_click(entry.center(), Default::default());
    cx.run_until_parked();

    // app 层删掉这一份之后送回新列表：预览随之收起，列表只剩一份
    cx.update(|_, cx| {
        view.update(cx, |this, cx| {
            this.set_history_entries(
                &doc,
                vec![history_entry("e1", SnapshotSource::Reload, "载入前的正文")],
                cx,
            )
        })
    });
    cx.run_until_parked();
    // 被删的那份正是预览里的：预览收起，列表只剩一份
    let (entries, preview) = view.read_with(cx, |this, _| {
        (
            this.history_entries
                .iter()
                .map(|entry| entry.id.clone())
                .collect::<Vec<_>>(),
            this.history_preview.is_none(),
        )
    });
    assert_eq!(entries, vec!["e1".to_string()]);
    assert!(preview, "被删除的版本不应继续预览");

    // 「清空」只是发请求，真正删除由 app 层完成
    let clear = cx.debug_bounds("history-clear").unwrap();
    cx.simulate_click(clear.center(), Default::default());
    cx.run_until_parked();
    assert_eq!(
        log.read_with(cx, |log, _| log.clone()),
        vec!["clear".to_string()]
    );
    assert_eq!(
        view.read_with(cx, |this, _| this.history_entries.len()),
        1,
        "编辑器自己不动磁盘，列表要等 app 层送回"
    );
}

#[gpui::test]
fn history_tab_explains_when_there_is_nothing_to_show(cx: &mut TestAppContext) {
    let ws = TempWorkspace::new("history-empty");
    let doc = ws.file("a.md", "");
    let (view, cx) = cx.add_window_view(|_, cx| BlockPrototype::new(cx));
    cx.run_until_parked();
    // 未命名文档：没有可留底的东西，「清空」不响应
    let (log, _subscription) = pose_history(&view, cx, None, "草稿\n", Vec::new());
    assert!(cx.debug_bounds("history-untitled").is_some());
    assert!(cx.debug_bounds("history-entry-0").is_none());
    let clear = cx.debug_bounds("history-clear").unwrap();
    cx.simulate_click(clear.center(), Default::default());
    cx.run_until_parked();
    assert!(
        log.read_with(cx, |log, _| log.is_empty()),
        "未命名文档不应发出清空请求"
    );

    // 已保存但还没有历史
    let (_log, _keep) = pose_history(&view, cx, Some(&doc), "正文\n", Vec::new());
    assert!(cx.debug_bounds("history-empty").is_some());
    assert!(cx.debug_bounds("history-tab").is_some());
}

/// 载入文档并把光标放到末尾（目录块不在光标所在块里才会渲染成目录）。
fn load_with_caret_at_end(
    view: &gpui::Entity<BlockPrototype>,
    cx: &mut VisualTestContext,
    text: &str,
) {
    cx.update(|_, cx| {
        view.update(cx, |this, cx| {
            this.set_document(None, text, cx);
            this.sel = Selection::collapsed(text.len());
            this.sidebar_open = false;
            this.sync_col();
        })
    });
    cx.run_until_parked();
    draw(cx);
}

#[gpui::test]
fn toc_block_lists_headings_and_jumps_on_click(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(|_, cx| BlockPrototype::new(cx));
    cx.run_until_parked();
    let text = "[TOC]\n\n# 第一节\n\n正文\n\n## 小节\n\n# 第二节\n";
    load_with_caret_at_end(&view, cx, text);

    // 目录块占「标题数」行：三个标题就是三行，每行一个点击命中区
    let (toc_height, pitch, boxes, outlines) = view.read_with(cx, |this, _| {
        let pitch = this.settings.base_font_size * this.settings.line_height.max(1.0) + LINE_GAP;
        (
            this.line_heights[0],
            pitch,
            this.hit_test.borrow().toc_boxes.clone(),
            this.outline.clone(),
        )
    });
    assert_eq!(outlines.len(), 3);
    assert_eq!(boxes.len(), 3, "每个标题一行、一个命中区");
    let (top, bottom) = (6.0, 10.0);
    assert!(
        (toc_height - (3.0 * pitch + top + bottom)).abs() < 0.6,
        "目录行高 {toc_height} 应为三行 {pitch} 加上下边距"
    );
    for (row, (bounds, target)) in boxes.iter().enumerate() {
        assert_eq!(
            *target,
            text.find(["# 第一节", "## 小节", "# 第二节"][row]).unwrap(),
            "第 {row} 行应指向对应的标题"
        );
        assert!(
            (f32::from(bounds.size.height) - pitch).abs() < 0.6,
            "第 {row} 行命中区高度 {:?} 应为一行 {pitch}",
            bounds.size.height
        );
        if row > 0 {
            assert!(
                f32::from(bounds.origin.y) >= f32::from(boxes[row - 1].0.bottom_right().y) - SLACK,
                "目录各行应自上而下排列"
            );
        }
    }

    // 点第二行：光标跳到「## 小节」
    cx.simulate_click(boxes[1].0.center(), Default::default());
    cx.run_until_parked();
    let line = view.read_with(cx, |this, _| this.doc.line_of(this.sel.head));
    assert_eq!(
        line,
        this_line_of(text, "## 小节"),
        "点击目录行应跳到对应标题"
    );

    // 没有标题的文档：目录块只有一行提示，没有命中区
    load_with_caret_at_end(&view, cx, "[TOC]\n\n正文\n");
    let (toc_height, boxes) = view.read_with(cx, |this, _| {
        (
            this.line_heights[0],
            this.hit_test.borrow().toc_boxes.clone(),
        )
    });
    assert!(boxes.is_empty());
    assert!(
        (toc_height - (pitch + top + bottom)).abs() < 0.6,
        "没有标题时目录只占一行：{toc_height}"
    );
}

/// `needle` 所在行的行号（从 0 数）。
fn this_line_of(text: &str, needle: &str) -> usize {
    text[..text.find(needle).unwrap()].matches('\n').count()
}

#[gpui::test]
fn toc_block_shows_its_marker_when_the_caret_is_inside(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(|_, cx| BlockPrototype::new(cx));
    cx.run_until_parked();
    let text = "[TOC]\n\n# 第一节\n\n# 第二节\n";
    // 光标停在目录块里：显示源码 `[TOC]`，只占一行
    cx.update(|_, cx| {
        view.update(cx, |this, cx| {
            this.set_document(None, text, cx);
            this.sidebar_open = false;
        })
    });
    cx.run_until_parked();
    draw(cx);
    let (toc_height, pitch, boxes) = view.read_with(cx, |this, _| {
        (
            this.line_heights[0],
            this.settings.base_font_size * this.settings.line_height.max(1.0) + LINE_GAP,
            this.hit_test.borrow().toc_boxes.clone(),
        )
    });
    assert!(boxes.is_empty(), "源码态的目录块没有跳转命中区");
    assert!(
        (toc_height - (pitch + 16.0)).abs() < 0.6,
        "光标在目录块里时只占一行：{toc_height}（行距 {pitch}）"
    );
    // 按方向键下移出目录块：重新渲染成目录
    cx.update(|window, cx| view.update(cx, |this, cx| this.down(&Down, window, cx)));
    cx.run_until_parked();
    draw(cx);
    let boxes = view.read_with(cx, |this, _| this.hit_test.borrow().toc_boxes.clone());
    assert_eq!(boxes.len(), 2);
}

#[gpui::test]
fn code_block_line_numbers_shift_the_text_and_wrap_by_default(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(|_, cx| BlockPrototype::new(cx));
    cx.run_until_parked();
    // 一行很长的代码：默认自动换行，不会长出编辑区
    let long = "x".repeat(400);
    let text = format!("```rust\nlet a = 1;\n{long}\n```\n\n末尾\n");
    let measure = |cx: &mut VisualTestContext| {
        view.read_with(cx, |this, _| {
            let ht = this.hit_test.borrow();
            let at = |line: usize| &ht.entries[line - ht.entries_base];
            // 正文段落（末尾一行）的起点就是版心左边界
            let base = f32::from(at(5).origin.x);
            let code = at(1);
            // 第二行是那行超长代码：折行靠它看
            let long_line = at(2);
            (
                f32::from(code.origin.x) - base,
                long_line
                    .wrapped
                    .as_ref()
                    .map(|w| w.wrap_boundaries().len()),
            )
        })
    };
    let set = |cx: &mut VisualTestContext, line_numbers: bool, wrap: bool| {
        cx.update(|_, cx| {
            view.update(cx, |this, cx| {
                this.set_document(None, &text, cx);
                this.settings.show_line_numbers = line_numbers;
                this.settings.code_wrap = wrap;
                this.settings_gen += 1;
                this.sel = Selection::collapsed(text.len());
            })
        });
        cx.run_until_parked();
        draw(cx);
    };

    // 不显示行号：代码从 16px 内缩开始；默认自动换行
    set(cx, false, true);
    let (plain_x, wraps) = measure(cx);
    assert!(
        (plain_x - 16.0).abs() < 0.6,
        "代码内容起点 {plain_x} 应为 16px 内缩"
    );
    assert!(
        wraps.is_some_and(|n| n >= 1),
        "默认自动换行：长代码行应折行（wrap_boundaries={wraps:?}）"
    );

    // 显示行号：代码内容再让出槽位
    set(cx, true, true);
    let (gutter_x, _) = measure(cx);
    let gutter = code_gutter_width(text.lines().count());
    assert!(
        (gutter_x - (16.0 + gutter)).abs() < 0.6,
        "显示行号后代码起点 {gutter_x} 应再让出 {gutter}px 槽位"
    );
    let numbers = view.read_with(cx, |this, _| this.painted_code_lines());
    assert_eq!(numbers, 2, "围栏不编号，两行代码各一个行号");

    // 关闭自动换行：长行不折行
    set(cx, true, false);
    assert_eq!(measure(cx).1, Some(0), "关闭自动换行后长行应不折行");
}

#[gpui::test]
fn image_handle_drag_rewrites_the_size_annotation(cx: &mut TestAppContext) {
    let ws = TempWorkspace::new("resize");
    // 一张 200x100 的小图
    let img = ws.0.join("pic.png");
    image::RgbaImage::from_pixel(200, 100, image::Rgba([10, 120, 200, 255]))
        .save(&img)
        .unwrap();
    // 图片后面跟一段正文：光标落在正文里，图片块才会渲染成图片（否则显示源码）
    let md = "![图](pic.png)\n\n正文\n";
    let doc = ws.file("a.md", md);
    let (view, cx) = cx.add_window_view(|_, cx| BlockPrototype::new(cx));
    cx.run_until_parked();
    cx.update(|_, cx| {
        view.update(cx, |this, cx| {
            this.set_document(Some(&doc), md, cx);
            this.sel = Selection::collapsed(md.len());
            this.sync_col();
        })
    });
    cx.run_until_parked();
    draw(cx);
    // 图片解码是异步的：等它进缓存
    let handle = (0..50).find_map(|_| {
        cx.run_until_parked();
        draw(cx);
        let boxes = view.read_with(cx, |this, _| this.hit_test.borrow().image_boxes.clone());
        boxes
            .first()
            .map(|hit| (image_handle_bounds(hit.bounds).center(), hit.bounds))
    });
    let (center, bounds) = handle.expect("图片应在几帧内解码完成");
    assert!(
        (f32::from(bounds.size.width) - 200.0).abs() < 1.0,
        "原始尺寸 200x100 应原样显示：{bounds:?}"
    );

    // 按住右下角的缩放柄往右下拖 60px：宽度加 60，高度按比例跟着变
    cx.simulate_mouse_down(center, MouseButton::Left, Default::default());
    cx.simulate_mouse_move(
        center + gpui::Point::new(px(60.), px(0.)),
        MouseButton::Left,
        Default::default(),
    );
    cx.simulate_mouse_up(
        center + gpui::Point::new(px(60.), px(0.)),
        MouseButton::Left,
        Default::default(),
    );
    cx.run_until_parked();
    draw(cx);
    let text = view.read_with(cx, |this, _| this.doc.to_markdown());
    assert_eq!(
        text, "![图](pic.png =260x130)\n\n正文\n",
        "拖 60px 应写回宽度 260（高按比例）"
    );

    // 一次拖拽是一条可撤销的编辑
    cx.update(|window, cx| view.update(cx, |this, cx| this.undo(&Undo, window, cx)));
    assert_eq!(view.read_with(cx, |this, _| this.doc.to_markdown()), md);
}

#[gpui::test]
fn svg_images_decode_into_a_renderable_bitmap(cx: &mut TestAppContext) {
    let ws = TempWorkspace::new("svg");
    let svg = ws.0.join("pic.svg");
    std::fs::write(
        &svg,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="60"><rect width="120" height="60" fill="#2288cc"/></svg>"##,
    )
    .unwrap();
    let md = "![图](pic.svg)\n\n正文\n";
    let doc = ws.file("a.md", md);
    let (view, cx) = cx.add_window_view(|_, cx| BlockPrototype::new(cx));
    cx.run_until_parked();
    cx.update(|_, cx| {
        view.update(cx, |this, cx| {
            this.set_document(Some(&doc), md, cx);
            this.sel = Selection::collapsed(md.len());
            this.sync_col();
        })
    });
    cx.run_until_parked();
    draw(cx);
    // SVG 也走异步解码：等它进缓存后应能画出带缩放柄的图片块
    let bounds = (0..50)
        .find_map(|_| {
            cx.run_until_parked();
            draw(cx);
            view.read_with(cx, |this, _| {
                this.hit_test
                    .borrow()
                    .image_boxes
                    .first()
                    .map(|hit| hit.bounds)
            })
        })
        .expect("SVG 图片应能解码并绘制");
    // 120x60 的矢量图按原始像素尺寸显示（2 倍光栅化后仍按 CSS 像素铺开）
    assert!(
        (f32::from(bounds.size.width) - 120.0).abs() < 2.0
            && (f32::from(bounds.size.height) - 60.0).abs() < 2.0,
        "SVG 应按声明尺寸显示：{bounds:?}"
    );
    // 解码失败的文件仍然显示占位文字，不会 panic
    let bad = ws.0.join("bad.svg");
    std::fs::write(&bad, "not svg at all").unwrap();
    let bad_md = "![坏图](bad.svg)\n\n正文\n";
    cx.update(|_, cx| {
        view.update(cx, |this, cx| {
            this.set_document(Some(&doc), bad_md, cx);
            this.sel = Selection::collapsed(bad_md.len());
            this.sync_col();
        })
    });
    cx.run_until_parked();
    draw(cx);
    for _ in 0..5 {
        cx.run_until_parked();
        draw(cx);
    }
    assert!(
        view.read_with(cx, |this, _| this.hit_test.borrow().image_boxes.is_empty()),
        "解析失败的 SVG 不应产生图片命中区"
    );
}

#[gpui::test]
fn mermaid_block_becomes_a_diagram_and_falls_back_on_errors(cx: &mut TestAppContext) {
    let md = "```mermaid\nflowchart TD\n  A[开始] --> B[结束]\n```\n\n正文\n";
    let (view, cx) = cx.add_window_view(|_, cx| BlockPrototype::new(cx));
    cx.run_until_parked();
    let load = |cx: &mut VisualTestContext, text: &str| {
        cx.update(|_, cx| {
            view.update(cx, |this, cx| {
                this.set_document(None, text, cx);
                this.sel = Selection::collapsed(text.len());
                this.sync_col();
            })
        });
        cx.run_until_parked();
        draw(cx);
    };
    load(cx, md);
    // 图在后台渲染：等缓存里出现结果
    let size = (0..200)
        .find_map(|_| {
            pass(cx, std::time::Duration::from_millis(20));
            view.read_with(cx, |this, _| {
                let cache = this.diagram_cache.borrow();
                cache
                    .values()
                    .find_map(|outcome| outcome.as_ref().ok().map(|(_, w, h)| (*w, *h)))
            })
        })
        .unwrap_or_else(|| {
            let (cache_len, loading, requests) = view.read_with(cx, |this, _| {
                (
                    this.diagram_cache.borrow().len(),
                    this.diagram_loading.borrow().len(),
                    this.diagram_cache
                        .borrow()
                        .keys()
                        .cloned()
                        .collect::<Vec<_>>(),
                )
            });
            panic!(
                "Mermaid 图应在后台渲染完成：cache={cache_len} loading={loading} keys={requests:?}"
            );
        });
    assert!(size.0 > 100 && size.1 > 50, "图尺寸异常：{size:?}");
    // 代码块的第一行高度按图算（明显高于一行代码），其余行零高
    let heights = view.read_with(cx, |this, _| this.line_heights.clone());
    assert!(
        heights[0] > 50.0,
        "图的块首行应占图的高度，实际 {}",
        heights[0]
    );
    assert!(
        heights[1..4].iter().all(|h| *h == 0.0),
        "其余行应不占高：{:?}",
        &heights[..4]
    );

    // 语法错误：显示错误说明，不 panic
    let broken = "```mermaid\nflowchart TD\n  A[开始 --> B{未闭合\n```\n\n正文\n";
    load(cx, broken);
    let err = (0..200)
        .find_map(|_| {
            pass(cx, std::time::Duration::from_millis(20));
            view.read_with(cx, |this, _| {
                this.diagram_cache
                    .borrow()
                    .values()
                    .find_map(|outcome| outcome.as_ref().err().cloned())
            })
        })
        .expect("语法错误应记录在缓存里");
    assert!(err.contains("Mermaid"), "错误说明应可读：{err}");

    // 光标进入该块：回到源码，不再画图
    load(cx, md);
    cx.update(|_, cx| {
        view.update(cx, |this, cx| {
            this.sel = Selection::collapsed(0);
            this.sync_col();
            this.mark_dirty(cx);
        })
    });
    cx.run_until_parked();
    draw(cx);
    let heights = view.read_with(cx, |this, _| this.line_heights.clone());
    // 源码态：围栏行与两行代码各占一行（渲染态时后三行是零高）
    assert!(
        heights[0] < 80.0 && heights[1] > 0.0 && heights[2] > 0.0,
        "光标在块内时应显示源码：{:?}",
        &heights[..4]
    );
}

#[test]
fn temp_workspace_files_exist_under_the_workspace_dir() {
    let ws = TempWorkspace::new("smoke");
    let path = ws.file("x.md", "内容\n");
    assert!(path.is_file());
    assert!(path.starts_with(&ws.0));
}
