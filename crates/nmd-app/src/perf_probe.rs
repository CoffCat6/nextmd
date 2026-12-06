//! 键入与滚动的逐帧耗时自动测量（开发用，默认不启用）。
//!
//! ```text
//! NMD_PERF_PROBE=报告.txt nextmd 文档.md
//! ```
//!
//! 文档打开两秒后自动模拟连续键入和一段匀速滚动，逐帧记录
//! `request_layout` / `prepaint` / `paint` 三段耗时，把分位数写入报告文件。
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

/// 环境变量指定的报告路径；未设置或为空时测量不启用。
pub(crate) fn report_path() -> Option<PathBuf> {
    std::env::var_os(ENV)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// 编辑区一帧的序号与三段耗时（微秒）：`request_layout`、`prepaint`、`paint`。
#[derive(Clone, Copy)]
struct Frame {
    index: u64,
    parts: [f64; 3],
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
    format!(
        "{name}：{} 次采样（{} 个不同的帧），单帧 p50 {:.3} ms，p95 {:.3} ms，最大 {:.3} ms；\
         分段最大 layout {:.3} / prepaint {:.3} / paint {:.3} ms\n",
        totals.len(),
        samples.distinct_frames(),
        ms(percentile(totals.clone(), 0.5)),
        ms(percentile(totals.clone(), 0.95)),
        ms(percentile(totals, 1.0)),
        ms(samples.max_of_part(0)),
        ms(samples.max_of_part(1)),
        ms(samples.max_of_part(2)),
    )
}

/// 读取最近一帧的耗时并记录。
fn record(root: &gpui::Entity<BlockPrototype>, cx: &mut AsyncApp, samples: &mut Samples) {
    let _ = cx.update(|cx| {
        let (index, layout, prepaint, paint) = root.read(cx).perf_frame();
        samples.frames.push(Frame {
            index,
            parts: [layout, prepaint, paint],
        });
    });
}

/// 启动自动测量：等待文档稳定后依次模拟键入与滚动，完成后写报告。
pub(crate) fn run(window: WindowHandle<BlockPrototype>, report: PathBuf, cx: &mut App) {
    let root = window
        .update(cx, |_, _, cx| cx.entity())
        .expect("测量启动时主窗口必然存在");
    eprintln!("{ENV}：2 秒后开始自动测量，报告写入 {}", report.display());
    cx.spawn(async move |cx: &mut AsyncApp| {
        // 等待文档打开、首帧与异步加载（图片、公式、语法集预热）稳定
        cx.background_executor().timer(Duration::from_secs(2)).await;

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
            let _ =
                cx.update(|cx| window.update(cx, |view, _, cx| view.scroll_editor_to(offset, cx)));
            cx.background_executor().timer(SCROLL_INTERVAL).await;
            record(&root, cx, &mut scrolling);
        }

        let text = format!(
            "NextMD 帧耗时自动测量\n{}{}",
            summarize("键入", &typing),
            summarize("滚动", &scrolling),
        );
        eprint!("{text}");
        let _ = cx
            .background_executor()
            .spawn(async move { std::fs::write(&report, text) })
            .await;
    })
    .detach();
}
