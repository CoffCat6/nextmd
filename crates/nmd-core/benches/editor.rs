//! 性能基准：直接用 cargo bench（无黑盒 GUI 依赖）。
//!
//! 覆盖 Phase 1 的三个 gate 中可在 headless 下测量的部分：
//! * 打开 1MB 文档（`from_markdown` 全量解析）
//! * 键入单字符（增量重解析）
//! * 状态栏每帧一次 `char_count`
//!
//! 键入帧总耗时与滚动帧率依赖 GPU 渲染，需 F12 overlay 在真实窗口实测，
//! 不在本基准范围内。

use criterion::{BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use nmd_core::Document;

/// 生成接近真实写作的样本：标题/段落/列表/代码/表格混排。
fn sample_markdown(target_bytes: usize) -> String {
    let mut out = String::with_capacity(target_bytes + 4096);
    let mut i = 0usize;
    while out.len() < target_bytes {
        out.push_str(&format!("## 第 {i} 节\n\n"));
        out.push_str("这是正文段落，包含**粗体**、*斜体*与 `行内代码`，用于模拟中文写作。\n\n");
        out.push_str("- 列表项一\n- 列表项二\n  - 嵌套项\n\n");
        out.push_str("```rust\nfn demo() { println!(\"hello\"); }\n```\n\n");
        out.push_str("| 列一 | 列二 |\n|---|---|\n| 甲 | 乙 |\n\n");
        i += 1;
    }
    out
}

fn bench_open(c: &mut Criterion) {
    let mut group = c.benchmark_group("open");
    for size in [256 * 1024, 1024 * 1024] {
        let text = sample_markdown(size);
        group.throughput(Throughput::Bytes(text.len() as u64));
        group.bench_with_input(BenchmarkId::from_parameter(size), &text, |b, text| {
            b.iter(|| Document::from_markdown(text));
        });
    }
    group.finish();
}

fn bench_typing(c: &mut Criterion) {
    let mut group = c.benchmark_group("typing");
    let text = sample_markdown(1024 * 1024);
    group.bench_function("single_char_insert", |b| {
        let mut doc = Document::from_markdown(&text);
        let mut offset = doc.len_bytes() / 2;
        b.iter(|| {
            doc.insert(offset, "字");
            offset += "字".len();
            if offset >= doc.len_bytes() {
                offset = doc.len_bytes() / 2;
            }
        });
    });
    group.bench_function("single_char_delete", |b| {
        let mut doc = Document::from_markdown(&text);
        b.iter(|| {
            let mid = doc.len_bytes() / 2;
            doc.insert(mid, "x");
            doc.delete(mid..mid + 1);
        });
    });
    group.finish();
}

fn bench_render_inputs(c: &mut Criterion) {
    let mut group = c.benchmark_group("render_inputs");
    let text = sample_markdown(1024 * 1024);
    let doc = Document::from_markdown(&text);
    group.bench_function("char_count", |b| b.iter(|| doc.char_count()));
    group.bench_function("blocks_walk", |b| {
        b.iter(|| {
            let mut n = 0usize;
            for block in doc.blocks() {
                n += block.end - block.start;
            }
            n
        });
    });
    group.finish();
}

criterion_group!(benches, bench_open, bench_typing, bench_render_inputs);
criterion_main!(benches);
