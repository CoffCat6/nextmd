//! 键入与滚动的逐帧耗时自动测量（开发用，默认不启用）。
//!
//! ```text
//! NMD_PERF_PROBE=报告.txt nextmd 文档.md
//! ```
//!
//! 文档打开后先等窗口真正开始绘制（被完全遮挡或最小化的窗口不会重绘，帧序号不前进），
//! 再自动模拟连续键入和一段匀速滚动，逐帧记录 `render`（派生缓存同步，含行高表重建）/
//! `request_layout` / `prepaint` / `paint` 四段耗时，把分位数写入报告文件后退出。
//! 用于在没有键盘注入工具的环境里复测「键入帧 < 2ms」「滚动 60fps」两项指标。
//! 测量会修改文档内容，请始终对副本运行。

use std::{path::PathBuf, time::Duration};

use gpui::{App, AsyncApp, EntityInputHandler, WindowHandle};
use nmd_ui::block_prototype::BlockPrototype;

/// 启用测量的环境变量，值为报告文件的写入路径。
const ENV: &str = "NMD_PERF_PROBE";
/// 模拟键入的次数。每 4 次插入一个换行，其余为汉字。
const TYPE_STROKES: usize = 200;
/// 模拟滚动的帧数，每帧下滚 90px。
const SCROLL_FRAMES: usize = 180;
/// 两次键入之间的间隔：足够让上一次键入触发的帧画完。
const TYPE_INTERVAL: Duration = Duration::from_millis(40);
/// 滚动帧间隔（约 60fps）。
const SCROLL_INTERVAL: Duration = Duration::from_millis(16);
/// 等窗口开始绘制的最长时间。
const WAIT_DRAWING: Duration = Duration::from_secs(600);
/// 等待绘制时请求重绘的间隔。
const WAIT_POLL: Duration = Duration::from_millis(200);
/// 判定「窗口在绘制」所需的帧数：帧号比开始等待时前进这么多才算数。
const DRAWING_FRAMES: u64 = 3;
/// 窗口开始绘制后再留出的稳定时间（异步图片、公式、语法集预热）。
const SETTLE: Duration = Duration::from_secs(1);

/// 环境变量指定的报告路径；未设置或为空时测量不启用。
pub(crate) fn report_path() -> Option<PathBuf> {
    std::env::var_os(ENV)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// 编辑区一帧的序号与四段耗时（微秒）：`render`、`request_layout`、`prepaint`、`paint`。
#[derive(Clone, Copy)]
struct Frame {
    index: u64,
    parts: [f64; 4],
}

#[derive(Default)]
struct Samples {
    frames: Vec<Frame>,
}

impl Samples {
    /// 单帧总耗时（微秒）。
    fn totals(&self) -> Vec<f64> {
        self.frames
            .iter()
            .map(|frame| frame.parts.iter().sum())
            .collect()
    }

    fn max_of_part(&self, part: usize) -> f64 {
        self.frames
            .iter()
            .map(|frame| frame.parts[part])
            .fold(0.0, f64::max)
    }

    /// 某一段在各帧上的耗时（微秒）。
    fn part(&self, part: usize) -> Vec<f64> {
        self.frames.iter().map(|frame| frame.parts[part]).collect()
    }

    /// 观察到的不重复帧数。远小于采样数说明窗口没有按预期重绘，测量结果不可用。
    fn distinct_frames(&self) -> usize {
        let mut distinct = 1;
        for pair in self.frames.windows(2) {
            if pair[0].index != pair[1].index {
                distinct += 1;
            }
        }
        distinct
    }
}

/// 分位数（`p` 取 0–1）。样本为空时返回 0。
fn percentile(mut values: Vec<f64>, p: f64) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let index = ((values.len() - 1) as f64 * p).round() as usize;
    values[index.min(values.len() - 1)]
}

fn summarize(name: &str, samples: &Samples) -> String {
    let totals = samples.totals();
    let ms = |micros: f64| micros / 1000.0;
    let (max_render, max_layout, max_prepaint, max_paint) = (
        ms(samples.max_of_part(0)),
        ms(samples.max_of_part(1)),
        ms(samples.max_of_part(2)),
        ms(samples.max_of_part(3)),
    );
    let part = |index: usize, p: f64| ms(percentile(samples.part(index), p));
    format!(
        "{name}：{} 次采样（{} 个不同的帧），单帧 p50 {:.3} ms，p95 {:.3} ms，最大 {:.3} ms\n\
         \x20 分段 p50 render {:.3} / layout {:.3} / prepaint {:.3} / paint {:.3} ms；\
         分段最大 render {max_render:.3} / layout {max_layout:.3} / prepaint {max_prepaint:.3} \
         / paint {max_paint:.3} ms\n",
        totals.len(),
        samples.distinct_frames(),
        ms(percentile(totals.clone(), 0.5)),
        ms(percentile(totals.clone(), 0.95)),
        ms(percentile(totals, 1.0)),
        part(0, 0.5),
        part(1, 0.5),
        part(2, 0.5),
        part(3, 0.5),
    )
}

/// 读取最近一帧的耗时并记录。
fn record(root: &gpui::Entity<BlockPrototype>, cx: &mut AsyncApp, samples: &mut Samples) {
    let _ = cx.update(|cx| {
        let (index, render, layout, prepaint, paint) = root.read(cx).perf_frame();
        samples.frames.push(Frame {
            index,
            parts: [render, layout, prepaint, paint],
        });
    });
}

/// 当前帧序号。
fn frame_index(root: &gpui::Entity<BlockPrototype>, cx: &mut AsyncApp) -> u64 {
    cx.update(|cx| root.read(cx).perf_frame().0).unwrap_or(0)
}

/// 反复请求重绘并观察帧序号是否前进；前进说明窗口在绘制。超时返回 `false`。
async fn wait_until_drawing(
    root: &gpui::Entity<BlockPrototype>,
    window: &WindowHandle<BlockPrototype>,
    cx: &mut AsyncApp,
) -> bool {
    let start = frame_index(root, cx);
    let mut waited = Duration::ZERO;
    loop {
        let _ = cx
            .update(|cx| window.update(cx, |view, window, _| view.request_editor_repaint(window)));
        cx.background_executor().timer(WAIT_POLL).await;
        waited += WAIT_POLL;
        if frame_index(root, cx) >= start + DRAWING_FRAMES {
            cx.background_executor().timer(SETTLE).await;
            return true;
        }
        if waited >= WAIT_DRAWING {
            return false;
        }
    }
}

/// 启动自动测量：等窗口开始绘制后依次模拟键入与滚动，写完报告退出。
pub(crate) fn run(window: WindowHandle<BlockPrototype>, report: PathBuf, cx: &mut App) {
    let root = window
        .update(cx, |_, _, cx| cx.entity())
        .expect("测量启动时主窗口必然存在");
    eprintln!(
        "{ENV}：等窗口开始绘制后自动测量（最多 {} 秒），报告写入 {}",
        WAIT_DRAWING.as_secs(),
        report.display()
    );
    cx.spawn(async move |cx: &mut AsyncApp| {
        let text = if wait_until_drawing(&root, &window, cx).await {
            let mut typing = Samples::default();
            for i in 0..TYPE_STROKES {
                let text = if i % 4 == 3 { "\n" } else { "测" };
                let _ = cx.update(|cx| {
                    window.update(cx, |view, window, cx| {
                        EntityInputHandler::replace_text_in_range(view, None, text, window, cx)
                    })
                });
                cx.background_executor().timer(TYPE_INTERVAL).await;
                record(&root, cx, &mut typing);
            }

            let mut scrolling = Samples::default();
            for i in 0..SCROLL_FRAMES {
                let offset = i as f32 * 90.0;
                let _ = cx.update(|cx| {
                    window.update(cx, |view, _, cx| view.scroll_editor_to(offset, cx))
                });
                cx.background_executor().timer(SCROLL_INTERVAL).await;
                record(&root, cx, &mut scrolling);
            }

            format!(
                "NextMD 帧耗时自动测量\n{}{}",
                summarize("键入", &typing),
                summarize("滚动", &scrolling),
            )
        } else {
            format!(
                "NextMD 帧耗时自动测量\n\
                 未测量：{} 秒内窗口没有重绘（被完全遮挡或最小化），帧序号没有前进。\n",
                WAIT_DRAWING.as_secs()
            )
        };
        eprint!("{text}");
        let _ = cx
            .background_executor()
            .spawn(async move { std::fs::write(&report, text) })
            .await;
        let _ = cx.update(|cx| cx.quit());
    })
    .detach();
}
