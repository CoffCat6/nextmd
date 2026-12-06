//! 菜单文案的英文对照表。
//!
//! 菜单项在调用处写中文（与代码其余部分一致），渲染时经 [`menu_en`] 换成当前语言
//! 的文案。这样只有一个翻译入口，新增菜单项忘了写英文时也只是回落到中文，
//! 不会出现空白。
//!
//! 对照表用 `match` 而不是哈希表：编译器能核对重复项，也不必在运行时建立索引。

use crate::locale::{Language, language};

/// 菜单中文 → 英文。未收录的文案原样返回。
pub(super) fn menu_en(zh: &str) -> &str {
    if language() == Language::Chinese {
        return zh;
    }
    match zh {
        // ---- 菜单栏 ----
        "文件" => "File",
        "编辑" => "Edit",
        "格式" => "Format",
        "查看" => "View",
        // ---- 文件 ----
        "新建文档" => "New Document",
        "打开文档" => "Open Document",
        "打开文件…" => "Open File…",
        "打开文件夹…" => "Open Folder…",
        "打开最近" => "Open Recent",
        "快速切换文件…" => "Quick Switch…",
        "保存" => "Save",
        "另存为…" => "Save As…",
        "关闭标签页" => "Close Tab",
        "关闭当前标签" => "Close Current Tab",
        "关闭其他标签" => "Close Other Tabs",
        "关闭右侧标签" => "Close Tabs to the Right",
        "导出" => "Export",
        "偏好设置…" => "Preferences…",
        "清空最近文件记录" => "Clear Recent Files",
        "（暂无最近打开的文件）" => "(No recent files)",
        // ---- 导出 ----
        "导出设置与定制…" => "Export Options…",
        "HTML 网页 (.html)" => "HTML Page (.html)",
        "PDF 文档 (.pdf)" => "PDF Document (.pdf)",
        "Word 文档 (.docx)" => "Word Document (.docx)",
        // ---- 编辑 ----
        "撤销" => "Undo",
        "重做" => "Redo",
        "剪切" => "Cut",
        "复制" => "Copy",
        "粘贴" => "Paste",
        "全选" => "Select All",
        "查找与替换…" => "Find & Replace…",
        "复制当前行" => "Duplicate Line",
        "删除当前行" => "Delete Line",
        "上移当前行" => "Move Line Up",
        "下移当前行" => "Move Line Down",
        "增加缩进" => "Increase Indent",
        "减少缩进" => "Decrease Indent",
        // ---- 格式 ----
        "标题级别" => "Heading Level",
        "一级标题" => "Heading 1",
        "二级标题" => "Heading 2",
        "三级标题" => "Heading 3",
        "四级标题" => "Heading 4",
        "五级标题" => "Heading 5",
        "六级标题" => "Heading 6",
        "正文段落" => "Body Text",
        "加粗" => "Bold",
        "斜体" => "Italic",
        "行内代码" => "Inline Code",
        "删除线" => "Strikethrough",
        "高亮文本" => "Highlight",
        "无序列表" => "Bullet List",
        "有序列表" => "Ordered List",
        "任务列表" => "Task List",
        "引用块" => "Blockquote",
        "插入元素" => "Insert",
        "超链接" => "Hyperlink",
        "本地图片…" => "Local Image…",
        "行内公式 ($...$)" => "Inline Math ($...$)",
        "围栏代码块" => "Code Block",
        "数学公式块" => "Math Block",
        "水平分割线" => "Horizontal Rule",
        // ---- 表格 ----
        "表格工具" => "Table Tools",
        "插入 {}×{} 表格" => "Insert {}×{} Table",
        "光标置于表格内可编辑行列与对齐" => {
            "Place the cursor in a table to edit rows, columns and alignment"
        }
        "上方插入行" => "Insert Row Above",
        "下方插入行" => "Insert Row Below",
        "左侧插入列" => "Insert Column Left",
        "右侧插入列" => "Insert Column Right",
        "左移当前列" => "Move Column Left",
        "右移当前列" => "Move Column Right",
        "清空单元格" => "Clear Cell",
        "删除当前列" => "Delete Column",
        "对齐" => "Alignment",
        "左" => "Left",
        "中" => "Center",
        "右" => "Right",
        "默认" => "Default",
        "对齐整理源码" => "Format Table Source",
        "复制整张表格" => "Copy Whole Table",
        "删除整张表格" => "Delete Whole Table",
        // ---- 视图 ----
        "切换侧边栏" => "Toggle Sidebar",
        "文件夹目录视图" => "File Tree",
        "文档大纲视图" => "Outline",
        "实时编辑 / 分栏预览" => "Live Edit / Split Preview",
        "纯源码 / 所见即所得视图" => "Source / WYSIWYG View",
        "已切换纯源码视图" => "Switched to source view",
        "已切换所见即所得视图" => "Switched to WYSIWYG view",
        "开关代码块自动换行" => "Toggle Code Block Wrapping",
        "切换外观主题（系统/亮/暗）" => "Switch Appearance (System / Light / Dark)",
        "外观主题：{label}" => "Appearance: {label}",
        "性能监控看板" => "Performance Overlay",
        // ---- 上下文菜单 ----
        "复制 LaTeX 源码" => "Copy LaTeX Source",
        "已复制 LaTeX 公式源码" => "LaTeX source copied",
        "切换代码块语言…" => "Change Code Block Language…",
        "放大预览图片" => "Preview Image",
        "AI 写作" => "AI Writing",
        "AI 续写" => "AI Continue",
        "AI 润色" => "AI Polish",
        "AI 自定义指令…" => "AI Custom Instruction…",
        "AI 总结全文要点" => "AI Summarize Document",
        "转为 LaTeX 公式" => "Convert to LaTeX",
        "转为 Markdown 表格" => "Convert to Markdown Table",
        "将选中内容转换为规范的 Markdown LaTeX 公式（$...$ 或 $$...$$）。" => {
            "Convert the selection into clean Markdown LaTeX ($...$ or $$...$$)."
        }
        "将选中内容整理成结构清晰的 GFM Markdown 表格。" => {
            "Turn the selection into a tidy GFM Markdown table."
        }
        "翻译为英文" => "Translate to English",
        "精简总结选区" => "Summarize Selection",
        // ---- 侧边栏 ----
        "创建副本" => "Duplicate",
        "重命名…" => "Rename…",
        "删除文件…" => "Delete File…",
        "复制相对路径" => "Copy Relative Path",
        "在文件管理器中显示" => "Reveal in File Manager",
        "在此新建笔记" => "New Note Here",
        "新建子文件夹" => "New Subfolder",
        "刷新目录树" => "Refresh Tree",
        _ => zh,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::locale::{Language, set_language};

    #[test]
    fn translations_are_used_only_in_english() {
        let _guard = crate::locale::test_lock();
        set_language(Language::Chinese);
        assert_eq!(menu_en("保存"), "保存");
        set_language(Language::English);
        assert_eq!(menu_en("保存"), "Save");
        assert_eq!(menu_en("文档大纲视图"), "Outline");
        // 未收录的文案原样返回，不会变成空白
        assert_eq!(menu_en("一条还没翻译的菜单"), "一条还没翻译的菜单");
        set_language(Language::Chinese);
    }
}
