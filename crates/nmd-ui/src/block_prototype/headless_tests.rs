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

#[test]
fn temp_workspace_files_exist_under_the_workspace_dir() {
    let ws = TempWorkspace::new("smoke");
    let path = ws.file("x.md", "内容\n");
    assert!(path.is_file());
    assert!(path.starts_with(&ws.0));
}
