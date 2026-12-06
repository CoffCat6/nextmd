//! Mermaid 图渲染：解析、布局（`merman`）与光栅化（`resvg`）。
//!
//! 只做「一段源码 → SVG / PNG / BGRA 位图」，不涉及界面与导出格式：
//! 编辑区把结果当图片块画，HTML 导出内嵌 SVG，PDF/DOCX 内嵌 PNG。
//!
//! 两个共同约定：
//! * 关掉 Mermaid 的 HTML 标签（`htmlLabels: false`）——`<foreignObject>` 里的文字
//!   resvg 画不出来，画出来会是一张缺标签的图。
//! * 亮暗两套主题变量把图配成与正文一致的颜色，避免深色主题里图是一块白底。

use std::sync::{Arc, OnceLock};

/// 这是不是 Mermaid 代码块（info 为 `mermaid` 或 `mermaid xxx`）。
pub fn is_mermaid(info: &str) -> bool {
    let info = info.trim();
    info == "mermaid" || info.starts_with("mermaid ")
}

/// 图的初始化参数（字体与亮暗配色）。
///
/// 注意 JSON 里的大括号不能再包一层：`format!` 的 `{{` / `}}` 只是转义，
/// 真正的 JSON 只有一层 `{...}`。多出来的那一层会让 Mermaid 静默忽略配置，
/// 于是 `htmlLabels` 没有生效、标签又回到 resvg 画不出的 `<foreignObject>` 里。
fn init_directive(dark: bool) -> String {
    let vars = if dark {
        r##"{"theme":"dark","themeVariables":{"fontFamily":"Noto Sans CJK SC","primaryColor":"#313244","primaryTextColor":"#cdd6f4","primaryBorderColor":"#89b4fa","lineColor":"#89b4fa","secondaryColor":"#45475a","tertiaryColor":"#1e1e2e"},"htmlLabels":false}"##
    } else {
        r##"{"theme":"base","themeVariables":{"fontFamily":"Noto Sans CJK SC","primaryColor":"#eef2ff","primaryTextColor":"#1f2937","primaryBorderColor":"#6366f1","lineColor":"#6366f1","secondaryColor":"#f8fafc","tertiaryColor":"#ffffff"},"htmlLabels":false}"##
    };
    format!("%%{{init: {vars}}}%%\n")
}

/// Mermaid 源码 → SVG 文本。失败时返回可直接展示的错误说明。
pub fn render_svg(source: &str, dark: bool) -> Result<String, String> {
    if source.trim().is_empty() {
        return Err("Mermaid 图是空的".to_string());
    }
    let prepared = format!("{}{source}", init_directive(dark));
    merman::Renderer::new()
        .render_svg(&prepared)
        .map(|out| out.svg().to_string())
        .map_err(|err| format!("Mermaid 无法渲染：{err}"))
}

/// 系统字体库（光栅化时要靠它找到中文字体），进程内只加载一次。
fn font_db() -> &'static Arc<resvg::usvg::fontdb::Database> {
    static FONTS: OnceLock<Arc<resvg::usvg::fontdb::Database>> = OnceLock::new();
    FONTS.get_or_init(|| {
        let mut db = resvg::usvg::fontdb::Database::default();
        db.load_system_fonts();
        Arc::new(db)
    })
}

/// 光栅化结果：非预乘 RGBA 像素、位图像素尺寸、逻辑尺寸（CSS 像素）。
struct Raster {
    rgba: Vec<u8>,
    pixel_w: u32,
    pixel_h: u32,
    width: f32,
    height: f32,
}

/// SVG → 像素。按 2 倍光栅化保证清晰，长边超过 4000px 时按比例收敛。
fn rasterize(svg: &str) -> Option<Raster> {
    let options = resvg::usvg::Options {
        fontdb: font_db().clone(),
        ..Default::default()
    };
    let tree = resvg::usvg::Tree::from_str(svg, &options).ok()?;
    let size = tree.size();
    let (width, height) = (size.width(), size.height());
    if !(width > 0.0 && height > 0.0) {
        return None;
    }
    let scale = (4000.0 / width.max(height)).clamp(0.25, 2.0);
    let pixel_w = (width * scale).ceil().max(1.0) as u32;
    let pixel_h = (height * scale).ceil().max(1.0) as u32;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(pixel_w, pixel_h)?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    let mut rgba = pixmap.take();
    // tiny_skia 输出预乘 RGBA：先恢复成非预乘
    for pixel in rgba.as_chunks_mut::<4>().0 {
        let a = pixel[3];
        if a > 0 && a < 255 {
            let af = 255.0 / a as f32;
            pixel[0] = (pixel[0] as f32 * af).min(255.0) as u8;
            pixel[1] = (pixel[1] as f32 * af).min(255.0) as u8;
            pixel[2] = (pixel[2] as f32 * af).min(255.0) as u8;
        }
    }
    Some(Raster {
        rgba,
        pixel_w,
        pixel_h,
        width,
        height,
    })
}

/// 一段源码 → 非预乘 RGBA 位图与逻辑尺寸。供编辑区转成 BGRA 交给 GPUI。
pub fn render_rgba(source: &str, dark: bool) -> Result<(Vec<u8>, u32, u32, u32, u32), String> {
    let svg = render_svg(source, dark)?;
    let raster = rasterize(&svg).ok_or_else(|| "Mermaid 图的 SVG 无法光栅化".to_string())?;
    Ok((
        raster.rgba,
        raster.pixel_w,
        raster.pixel_h,
        raster.width.round().max(1.0) as u32,
        raster.height.round().max(1.0) as u32,
    ))
}

/// 一段源码 → PNG 字节与逻辑尺寸（PDF / DOCX 内嵌）。
pub fn render_png(source: &str, dark: bool) -> Result<(Vec<u8>, u32, u32), String> {
    let svg = render_svg(source, dark)?;
    let raster = rasterize(&svg).ok_or_else(|| "Mermaid 图的 SVG 无法光栅化".to_string())?;
    let buffer = image::RgbaImage::from_raw(raster.pixel_w, raster.pixel_h, raster.rgba)
        .ok_or_else(|| "Mermaid 图的像素数据不完整".to_string())?;
    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(buffer)
        .write_to(&mut png, image::ImageFormat::Png)
        .map_err(|err| format!("Mermaid 图的 PNG 编码失败：{err}"))?;
    Ok((
        png.into_inner(),
        raster.width.round().max(1.0) as u32,
        raster.height.round().max(1.0) as u32,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_mermaid_fences_are_diagrams() {
        assert!(is_mermaid("mermaid"));
        assert!(is_mermaid(" mermaid "));
        assert!(is_mermaid("mermaid extra"));
        assert!(!is_mermaid("rust"));
        assert!(!is_mermaid("mermaidx"));
        assert!(!is_mermaid(""));
    }

    #[test]
    fn flowchart_renders_to_svg_without_foreign_objects() {
        let svg = render_svg("flowchart TD\n  A[开始] --> B[结束]\n", false).expect("流程图");
        assert!(svg.contains("<svg"));
        assert!(
            !svg.contains("<foreignObject"),
            "resvg 画不了 foreignObject"
        );
        assert!(svg.contains("开始"), "标签文字应保留");
    }

    #[test]
    fn broken_and_empty_sources_report_readable_errors() {
        let err = render_svg("flowchart TD\n  A[开始 --> B{未闭合", false).unwrap_err();
        assert!(err.starts_with("Mermaid 无法渲染"), "{err}");
        assert_eq!(render_svg("  \n", false).unwrap_err(), "Mermaid 图是空的");
    }

    #[test]
    fn png_and_rgba_keep_the_declared_size() {
        let source = "pie title 占比\n  \"甲\" : 60\n  \"乙\" : 40\n";
        let (png, w, h) = render_png(source, true).expect("PNG");
        assert!(png.starts_with(b"\x89PNG"));
        assert!(w > 100 && h > 50, "尺寸异常：{w}x{h}");
        let (rgba, pixel_w, pixel_h, logical_w, logical_h) =
            render_rgba(source, false).expect("RGBA");
        assert_eq!(rgba.len(), (pixel_w * pixel_h * 4) as usize);
        assert_eq!((logical_w, logical_h), (w, h), "两种输出的逻辑尺寸应一致");
    }

    #[test]
    fn six_common_diagram_types_render() {
        for source in [
            "flowchart LR\n  写作 --> 审阅 --> 发布",
            "sequenceDiagram\n  甲->>乙: 你好\n  乙-->>甲: 你好",
            "gantt\n  title 计划\n  dateFormat YYYY-MM-DD\n  任务 :a1, 2026-12-08, 5d",
            "stateDiagram-v2\n  [*] --> 草稿\n  草稿 --> 发布\n  发布 --> [*]",
            "classDiagram\n  class 编辑器 {\n    +渲染()\n  }",
            "pie title 占比\n  \"甲\" : 1",
        ] {
            let svg = render_svg(source, false)
                .unwrap_or_else(|err| panic!("{source:?} 渲染失败：{err}"));
            assert!(svg.contains("<svg"), "{source:?}");
        }
    }
}
