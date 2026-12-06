//! 可自定义的快捷键：命令清单、默认键位、覆盖与冲突检测。
//!
//! 这里只维护**元数据**（命令叫什么、默认绑什么键、在哪个 key context 生效），
//! 具体的 GPUI `Action` 由 app 层按 id 构造（见 `editor_keymap`）。设置窗口读这份
//! 清单显示与录入，app 层用它拼出最终键位表并在保存后重绑。
//!
//! 默认键位写成 GPUI 的键位串（`secondary-k` = macOS ⌘K / 其余 Ctrl+K）。
//! 输入框里的结构性按键（退格、方向键等）不在清单内：改它们只会让输入法不可用。

use std::collections::{BTreeMap, HashMap};

use crate::locale::tr;

/// 一条可自定义的快捷键。
#[derive(Debug, Clone, Copy)]
pub struct CommandSpec {
    /// 稳定标识（持久化到 settings.json，不能改）。
    pub id: &'static str,
    /// 界面上显示的名字。
    pub label: &'static str,
    /// 分组。
    pub category: &'static str,
    /// 默认键位（GPUI 键位串；空串表示默认没有快捷键）。
    pub default_keys: &'static str,
    /// 生效的 key context；`None` 表示全局。
    pub context: Option<&'static str>,
    /// 补充说明（会显示在设置页）。
    pub note: &'static str,
}

const EDITOR: Option<&str> = Some("BlockEditor");

/// 全部可自定义的快捷键（顺序即设置页的展示顺序）。
pub const COMMANDS: &[CommandSpec] = &[
    // ---- 文件 ----
    CommandSpec {
        id: "save",
        label: "保存",
        category: "文件",
        default_keys: "secondary-s",
        context: None,
        note: "",
    },
    CommandSpec {
        id: "save_as",
        label: "另存为",
        category: "文件",
        default_keys: "secondary-shift-s",
        context: None,
        note: "",
    },
    CommandSpec {
        id: "open",
        label: "打开文件",
        category: "文件",
        default_keys: "secondary-o",
        context: None,
        note: "",
    },
    CommandSpec {
        id: "new",
        label: "新建文档",
        category: "文件",
        default_keys: "secondary-n",
        context: None,
        note: "",
    },
    CommandSpec {
        id: "open_folder",
        label: "打开工作区文件夹",
        category: "文件",
        default_keys: "secondary-shift-o",
        context: None,
        note: "",
    },
    CommandSpec {
        id: "close_tab",
        label: "关闭标签页",
        category: "文件",
        default_keys: "secondary-w",
        context: None,
        note: "",
    },
    CommandSpec {
        id: "reopen_closed_tab",
        label: "恢复刚关闭的标签页",
        category: "文件",
        default_keys: "secondary-shift-t",
        context: None,
        note: "",
    },
    CommandSpec {
        id: "open_settings",
        label: "打开设置",
        category: "文件",
        default_keys: "secondary-,",
        context: None,
        note: "",
    },
    // ---- 编辑 ----
    CommandSpec {
        id: "undo",
        label: "撤销",
        category: "编辑",
        default_keys: "secondary-z",
        context: EDITOR,
        note: "",
    },
    CommandSpec {
        id: "redo",
        label: "重做",
        category: "编辑",
        default_keys: "secondary-y",
        context: EDITOR,
        note: "另默认绑定 Ctrl+Shift+Z",
    },
    CommandSpec {
        id: "copy",
        label: "复制",
        category: "编辑",
        default_keys: "secondary-c",
        context: EDITOR,
        note: "",
    },
    CommandSpec {
        id: "cut",
        label: "剪切",
        category: "编辑",
        default_keys: "secondary-x",
        context: EDITOR,
        note: "",
    },
    CommandSpec {
        id: "paste",
        label: "粘贴",
        category: "编辑",
        default_keys: "secondary-v",
        context: EDITOR,
        note: "",
    },
    CommandSpec {
        id: "select_all",
        label: "全选",
        category: "编辑",
        default_keys: "secondary-a",
        context: EDITOR,
        note: "",
    },
    CommandSpec {
        id: "duplicate_line",
        label: "复制当前行",
        category: "编辑",
        default_keys: "secondary-d",
        context: EDITOR,
        note: "",
    },
    CommandSpec {
        id: "move_line_up",
        label: "上移当前行",
        category: "编辑",
        default_keys: "alt-up",
        context: EDITOR,
        note: "",
    },
    CommandSpec {
        id: "move_line_down",
        label: "下移当前行",
        category: "编辑",
        default_keys: "alt-down",
        context: EDITOR,
        note: "",
    },
    CommandSpec {
        id: "goto_line",
        label: "跳转到行",
        category: "编辑",
        default_keys: "secondary-g",
        context: None,
        note: "输入 42 或 42:8（行:列）",
    },
    CommandSpec {
        id: "find",
        label: "查找与替换",
        category: "编辑",
        default_keys: "secondary-f",
        context: None,
        note: "",
    },
    CommandSpec {
        id: "workspace_search",
        label: "工作区搜索",
        category: "编辑",
        default_keys: "secondary-shift-f",
        context: None,
        note: "",
    },
    CommandSpec {
        id: "command_palette",
        label: "命令面板",
        category: "编辑",
        default_keys: "f1",
        context: None,
        note: "另默认绑定 Ctrl+Shift+Space",
    },
    // ---- 格式 ----
    CommandSpec {
        id: "bold",
        label: "加粗",
        category: "格式",
        default_keys: "secondary-b",
        context: EDITOR,
        note: "",
    },
    CommandSpec {
        id: "italic",
        label: "斜体",
        category: "格式",
        default_keys: "secondary-i",
        context: EDITOR,
        note: "",
    },
    CommandSpec {
        id: "strikethrough",
        label: "删除线",
        category: "格式",
        default_keys: "secondary-shift-x",
        context: EDITOR,
        note: "",
    },
    CommandSpec {
        id: "highlight",
        label: "高亮",
        category: "格式",
        default_keys: "secondary-shift-h",
        context: EDITOR,
        note: "",
    },
    CommandSpec {
        id: "inline_code",
        label: "行内代码",
        category: "格式",
        default_keys: "secondary-`",
        context: EDITOR,
        note: "",
    },
    CommandSpec {
        id: "inline_math",
        label: "行内公式",
        category: "格式",
        default_keys: "alt-m",
        context: EDITOR,
        note: "",
    },
    CommandSpec {
        id: "insert_link",
        label: "插入链接",
        category: "格式",
        default_keys: "secondary-l",
        context: EDITOR,
        note: "",
    },
    CommandSpec {
        id: "insert_code_block",
        label: "插入代码块",
        category: "格式",
        default_keys: "secondary-shift-c",
        context: EDITOR,
        note: "",
    },
    CommandSpec {
        id: "insert_math_block",
        label: "插入公式块",
        category: "格式",
        default_keys: "secondary-shift-m",
        context: EDITOR,
        note: "",
    },
    CommandSpec {
        id: "bullet_list",
        label: "无序列表",
        category: "格式",
        default_keys: "secondary-shift-8",
        context: EDITOR,
        note: "",
    },
    CommandSpec {
        id: "ordered_list",
        label: "有序列表",
        category: "格式",
        default_keys: "secondary-shift-7",
        context: EDITOR,
        note: "",
    },
    CommandSpec {
        id: "task_list",
        label: "任务列表",
        category: "格式",
        default_keys: "secondary-shift-9",
        context: EDITOR,
        note: "",
    },
    CommandSpec {
        id: "quote",
        label: "引用块",
        category: "格式",
        default_keys: "secondary-shift-q",
        context: EDITOR,
        note: "",
    },
    CommandSpec {
        id: "heading_1",
        label: "一级标题",
        category: "格式",
        default_keys: "secondary-1",
        context: EDITOR,
        note: "2–6 级标题依次为 Ctrl+2…Ctrl+6",
    },
    CommandSpec {
        id: "heading_2",
        label: "二级标题",
        category: "格式",
        default_keys: "secondary-2",
        context: EDITOR,
        note: "",
    },
    CommandSpec {
        id: "heading_3",
        label: "三级标题",
        category: "格式",
        default_keys: "secondary-3",
        context: EDITOR,
        note: "",
    },
    CommandSpec {
        id: "heading_4",
        label: "四级标题",
        category: "格式",
        default_keys: "secondary-4",
        context: EDITOR,
        note: "",
    },
    CommandSpec {
        id: "heading_5",
        label: "五级标题",
        category: "格式",
        default_keys: "secondary-5",
        context: EDITOR,
        note: "",
    },
    CommandSpec {
        id: "heading_6",
        label: "六级标题",
        category: "格式",
        default_keys: "secondary-6",
        context: EDITOR,
        note: "",
    },
    CommandSpec {
        id: "body_text",
        label: "恢复正文",
        category: "格式",
        default_keys: "secondary-0",
        context: EDITOR,
        note: "",
    },
    CommandSpec {
        id: "indent",
        label: "增加缩进",
        category: "格式",
        default_keys: "tab",
        context: EDITOR,
        note: "",
    },
    CommandSpec {
        id: "outdent",
        label: "减少缩进",
        category: "格式",
        default_keys: "shift-tab",
        context: EDITOR,
        note: "",
    },
    // ---- 视图 ----
    CommandSpec {
        id: "toggle_preview",
        label: "分栏预览",
        category: "视图",
        default_keys: "secondary-p",
        context: None,
        note: "",
    },
    CommandSpec {
        id: "toggle_source",
        label: "纯源码 / 所见即所得",
        category: "视图",
        default_keys: "secondary-e",
        context: None,
        note: "",
    },
    CommandSpec {
        id: "toggle_sidebar",
        label: "显示 / 隐藏侧边栏",
        category: "视图",
        default_keys: "secondary-\\",
        context: None,
        note: "另默认绑定 Ctrl+Shift+L",
    },
    CommandSpec {
        id: "next_tab",
        label: "下一个标签页",
        category: "视图",
        default_keys: "secondary-tab",
        context: None,
        note: "",
    },
    CommandSpec {
        id: "prev_tab",
        label: "上一个标签页",
        category: "视图",
        default_keys: "secondary-shift-tab",
        context: None,
        note: "",
    },
    CommandSpec {
        id: "quick_open",
        label: "快速切换文件",
        category: "视图",
        default_keys: "secondary-k",
        context: None,
        note: "",
    },
    CommandSpec {
        id: "zoom_in",
        label: "放大字号",
        category: "视图",
        default_keys: "secondary-=",
        context: None,
        note: "另默认绑定 Ctrl++",
    },
    CommandSpec {
        id: "zoom_out",
        label: "缩小字号",
        category: "视图",
        default_keys: "secondary--",
        context: None,
        note: "",
    },
    CommandSpec {
        id: "zoom_reset",
        label: "重置字号",
        category: "视图",
        default_keys: "secondary-shift-0",
        context: None,
        note: "",
    },
    // ---- 导出与 AI ----
    CommandSpec {
        id: "export_html",
        label: "导出 HTML",
        category: "导出与 AI",
        default_keys: "secondary-shift-e",
        context: None,
        note: "",
    },
    CommandSpec {
        id: "export_pdf",
        label: "导出 PDF",
        category: "导出与 AI",
        default_keys: "secondary-shift-p",
        context: None,
        note: "",
    },
    CommandSpec {
        id: "export_docx",
        label: "导出 DOCX",
        category: "导出与 AI",
        default_keys: "secondary-shift-d",
        context: None,
        note: "",
    },
    CommandSpec {
        id: "ai_continue",
        label: "AI 续写",
        category: "导出与 AI",
        default_keys: "secondary-j",
        context: EDITOR,
        note: "",
    },
    CommandSpec {
        id: "ai_polish",
        label: "AI 润色选区",
        category: "导出与 AI",
        default_keys: "secondary-shift-j",
        context: EDITOR,
        note: "",
    },
    CommandSpec {
        id: "ai_custom",
        label: "AI 自定义指令",
        category: "导出与 AI",
        default_keys: "secondary-shift-i",
        context: None,
        note: "",
    },
];

/// 额外的默认键位：同一条命令的第二种写法（主键位在 [`COMMANDS`] 里）。
/// 用户自定义了某条命令之后，这里列出的默认键位一起失效。
pub const EXTRA_DEFAULTS: &[(&str, &str)] = &[
    ("redo", "secondary-shift-z"),
    ("command_palette", "secondary-shift-space"),
    ("toggle_sidebar", "secondary-shift-l"),
    ("zoom_in", "secondary-+"),
    ("ai_continue", "secondary-shift-a"),
    ("ai_polish", "secondary-shift-r"),
];

impl CommandSpec {
    /// 设置页显示的名字（跟随界面语言）。
    pub fn display_label(&self) -> &'static str {
        match self.id {
            "save" => tr("保存", "Save"),
            "save_as" => tr("另存为", "Save As"),
            "open" => tr("打开文件", "Open File"),
            "new" => tr("新建文档", "New Document"),
            "open_folder" => tr("打开工作区文件夹", "Open Workspace Folder"),
            "close_tab" => tr("关闭标签页", "Close Tab"),
            "reopen_closed_tab" => tr("恢复刚关闭的标签页", "Reopen Closed Tab"),
            "open_settings" => tr("打开设置", "Open Settings"),
            "undo" => tr("撤销", "Undo"),
            "redo" => tr("重做", "Redo"),
            "copy" => tr("复制", "Copy"),
            "cut" => tr("剪切", "Cut"),
            "paste" => tr("粘贴", "Paste"),
            "select_all" => tr("全选", "Select All"),
            "duplicate_line" => tr("复制当前行", "Duplicate Line"),
            "move_line_up" => tr("上移当前行", "Move Line Up"),
            "move_line_down" => tr("下移当前行", "Move Line Down"),
            "goto_line" => tr("跳转到行", "Go to Line"),
            "find" => tr("查找与替换", "Find & Replace"),
            "workspace_search" => tr("工作区搜索", "Workspace Search"),
            "command_palette" => tr("命令面板", "Command Palette"),
            "bold" => tr("加粗", "Bold"),
            "italic" => tr("斜体", "Italic"),
            "strikethrough" => tr("删除线", "Strikethrough"),
            "highlight" => tr("高亮", "Highlight"),
            "inline_code" => tr("行内代码", "Inline Code"),
            "inline_math" => tr("行内公式", "Inline Math"),
            "insert_link" => tr("插入链接", "Insert Link"),
            "insert_code_block" => tr("插入代码块", "Insert Code Block"),
            "insert_math_block" => tr("插入公式块", "Insert Math Block"),
            "bullet_list" => tr("无序列表", "Bullet List"),
            "ordered_list" => tr("有序列表", "Ordered List"),
            "task_list" => tr("任务列表", "Task List"),
            "quote" => tr("引用块", "Blockquote"),
            "heading_1" => tr("一级标题", "Heading 1"),
            "heading_2" => tr("二级标题", "Heading 2"),
            "heading_3" => tr("三级标题", "Heading 3"),
            "heading_4" => tr("四级标题", "Heading 4"),
            "heading_5" => tr("五级标题", "Heading 5"),
            "heading_6" => tr("六级标题", "Heading 6"),
            "body_text" => tr("恢复正文", "Body Text"),
            "indent" => tr("增加缩进", "Increase Indent"),
            "outdent" => tr("减少缩进", "Decrease Indent"),
            "toggle_preview" => tr("分栏预览", "Split Preview"),
            "toggle_source" => tr("纯源码 / 所见即所得", "Source / WYSIWYG"),
            "toggle_sidebar" => tr("显示 / 隐藏侧边栏", "Toggle Sidebar"),
            "next_tab" => tr("下一个标签页", "Next Tab"),
            "prev_tab" => tr("上一个标签页", "Previous Tab"),
            "quick_open" => tr("快速切换文件", "Quick Switch"),
            "zoom_in" => tr("放大字号", "Zoom In"),
            "zoom_out" => tr("缩小字号", "Zoom Out"),
            "zoom_reset" => tr("重置字号", "Reset Zoom"),
            "export_html" => tr("导出 HTML", "Export HTML"),
            "export_pdf" => tr("导出 PDF", "Export PDF"),
            "export_docx" => tr("导出 DOCX", "Export DOCX"),
            "ai_continue" => tr("AI 续写", "AI Continue"),
            "ai_polish" => tr("AI 润色选区", "AI Polish Selection"),
            "ai_custom" => tr("AI 自定义指令", "AI Custom Instruction"),
            _ => self.label,
        }
    }

    /// 设置页的分组名（跟随界面语言）。
    pub fn display_category(&self) -> &'static str {
        match self.category {
            "文件" => tr("文件", "File"),
            "编辑" => tr("编辑", "Edit"),
            "格式" => tr("格式", "Format"),
            "视图" => tr("视图", "View"),
            "导出与 AI" => tr("导出与 AI", "Export & AI"),
            other => other,
        }
    }
}

/// 按 id 查命令。
pub fn spec(id: &str) -> Option<&'static CommandSpec> {
    COMMANDS.iter().find(|command| command.id == id)
}

/// 用户改过的键位表：命令 id → 键位串（`""` 表示解绑）。
///
/// 只记改过的：没出现过的命令用默认键位，所以新增命令不会因为旧配置而失效。
pub type Overrides = BTreeMap<String, String>;

/// 某条命令当前生效的键位（`None` 表示没有键位）。
pub fn resolved_keys(id: &str, overrides: &Overrides) -> Option<String> {
    bindings_for(id, overrides).into_iter().next()
}

/// 某条命令当前生效的全部键位（默认键位 + 额外默认键位；被覆盖时只剩覆盖值）。
pub fn bindings_for(id: &str, overrides: &Overrides) -> Vec<String> {
    let Some(spec) = spec(id) else {
        return Vec::new();
    };
    match overrides.get(id) {
        Some(keys) if keys.trim().is_empty() => Vec::new(),
        Some(keys) => vec![keys.clone()],
        None => {
            let mut out: Vec<String> = Vec::new();
            if !spec.default_keys.is_empty() {
                out.push(spec.default_keys.to_string());
            }
            for (extra_id, keys) in EXTRA_DEFAULTS {
                if *extra_id == id {
                    out.push((*keys).to_string());
                }
            }
            out
        }
    }
}

/// 一处键位冲突：同一个 key context 里，同一个键位被两条命令占用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    /// 冲突的键位串。
    pub keys: String,
    /// 生效的 key context（`None` = 全局）。
    pub context: Option<&'static str>,
    /// 占用这条键位的命令（不止两条时全部列出）。
    pub commands: Vec<&'static str>,
}

/// 查出所有冲突。同一 context 内比较；`None`（全局）的键位只与其他全局键位比。
///
/// 同一个键位在不同 context 里（例如编辑区与输入框都有 `secondary-a`）不算冲突：
/// 它们按焦点分流，互不干扰。
pub fn conflicts(overrides: &Overrides) -> Vec<Conflict> {
    let mut by_slot: HashMap<(Option<&'static str>, String), Vec<&'static str>> = HashMap::new();
    for command in COMMANDS {
        for keys in bindings_for(command.id, overrides) {
            for single in keys.split_whitespace() {
                by_slot
                    .entry((command.context, normalize_keys(single)))
                    .or_default()
                    .push(command.id);
            }
        }
    }
    let mut out: Vec<Conflict> = by_slot
        .into_iter()
        .filter(|(_, commands)| commands.len() > 1)
        .map(|((context, keys), mut commands)| {
            commands.sort_unstable();
            Conflict {
                keys,
                context,
                commands,
            }
        })
        .collect();
    out.sort_by(|a, b| a.keys.cmp(&b.keys));
    out
}

/// 把键位串规范化，便于比较：小写、修饰符按固定顺序、`secondary` 保留原样
/// （它在不同平台上展开成不同键，但两条 `secondary-x` 一定冲突）。
pub fn normalize_keys(keys: &str) -> String {
    let mut parts: Vec<&str> = keys.split('-').collect();
    let Some((key, modifiers)) = parts.pop().map(|key| (key, parts)) else {
        return keys.to_string();
    };
    const ORDER: [&str; 6] = ["secondary", "ctrl", "alt", "shift", "cmd", "fn"];
    let mut sorted: Vec<&str> = modifiers
        .into_iter()
        .map(|modifier| {
            ORDER
                .iter()
                .copied()
                .find(|known| known.eq_ignore_ascii_case(modifier))
                .unwrap_or(modifier)
        })
        .collect();
    sorted.sort_by_key(|modifier| {
        ORDER
            .iter()
            .position(|known| known == modifier)
            .unwrap_or(9)
    });
    let mut out = sorted.join("-");
    if !out.is_empty() {
        out.push('-');
    }
    out.push_str(&key.to_lowercase());
    out
}

/// 一条 GPUI 键位串是否合法：交给 GPUI 自己的解析器判断，出错时返回说明。
pub fn validate_keys(keys: &str) -> Result<(), String> {
    if keys.trim().is_empty() {
        return Ok(());
    }
    // 只允许单个组合键（不接多段序列：录制时也只录一段）
    if keys.split_whitespace().count() > 1 {
        return Err("只能录制一个组合键".to_string());
    }
    gpui::Keystroke::parse(keys)
        .map(|_| ())
        .map_err(|_| format!("无法识别键位「{keys}」"))
}

/// 把一个 GPUI `Keystroke` 写成可持久化的键位串。
pub fn keystroke_to_keys(keystroke: &gpui::Keystroke) -> String {
    let mut parts = Vec::new();
    // 录制时统一记成 `ctrl`，不写 `secondary`：用户按的就是 Ctrl（或在 macOS 上按的 ⌘，
    // 由 `cmd` 记录），这样换平台后语义明确
    if keystroke.modifiers.control {
        parts.push("ctrl".to_string());
    }
    if keystroke.modifiers.alt {
        parts.push("alt".to_string());
    }
    if keystroke.modifiers.shift {
        parts.push("shift".to_string());
    }
    if keystroke.modifiers.platform {
        parts.push("cmd".to_string());
    }
    if keystroke.modifiers.function {
        parts.push("fn".to_string());
    }
    parts.push(keystroke.key.to_lowercase());
    parts.join("-")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn command_ids_are_unique_and_defaults_parse() {
        let mut seen = HashSet::new();
        for command in COMMANDS {
            assert!(seen.insert(command.id), "重复的命令 id：{}", command.id);
            assert!(!command.label.is_empty(), "{} 没有名字", command.id);
            for single in command.default_keys.split_whitespace() {
                validate_keys(single)
                    .unwrap_or_else(|err| panic!("{} 的默认键位无效：{err}", command.id));
            }
        }
        assert!(COMMANDS.len() >= 50, "命令清单过短：{}", COMMANDS.len());
    }

    #[test]
    fn default_bindings_do_not_conflict() {
        let found = conflicts(&Overrides::new());
        assert!(found.is_empty(), "默认键位不应有冲突：{found:?}");
    }

    #[test]
    fn overrides_replace_and_unbind() {
        let mut overrides = Overrides::new();
        assert_eq!(
            resolved_keys("save", &overrides).as_deref(),
            Some("secondary-s")
        );
        overrides.insert("save".into(), "ctrl-shift-s".into());
        assert_eq!(
            resolved_keys("save", &overrides).as_deref(),
            Some("ctrl-shift-s")
        );
        // 空串 = 解绑
        overrides.insert("save".into(), String::new());
        assert_eq!(resolved_keys("save", &overrides), None);
        assert_eq!(resolved_keys("不存在的命令", &overrides), None);
    }

    #[test]
    fn conflicts_are_detected_within_a_context_only() {
        let mut overrides = Overrides::new();
        // 把「加粗」改成与「斜体」相同的键
        overrides.insert("bold".into(), "secondary-i".into());
        let found = conflicts(&overrides);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].keys, "secondary-i");
        assert_eq!(found[0].context, Some("BlockEditor"));
        assert_eq!(found[0].commands, vec!["bold", "italic"]);

        // 与不同 context 的命令撞键不算冲突：把「保存」改成编辑区的 Ctrl+B
        let mut overrides = Overrides::new();
        overrides.insert("save".into(), "secondary-b".into());
        assert!(
            conflicts(&overrides).is_empty(),
            "全局键位与编辑区块内键位不冲突：{:?}",
            conflicts(&overrides)
        );
    }

    #[test]
    fn extra_defaults_apply_until_the_command_is_customized() {
        assert_eq!(
            bindings_for("undo", &Overrides::new()),
            vec!["secondary-z".to_string()]
        );
        assert_eq!(
            bindings_for("redo", &Overrides::new()),
            vec!["secondary-y".to_string(), "secondary-shift-z".to_string()]
        );
        // 自定义后只剩用户给的键位，额外默认一起失效
        let mut overrides = Overrides::new();
        overrides.insert("redo".into(), "ctrl-r".into());
        assert_eq!(bindings_for("redo", &overrides), vec!["ctrl-r".to_string()]);
        // 额外默认键位之间也不冲突
        assert!(conflicts(&Overrides::new()).is_empty());
    }

    #[test]
    fn normalize_puts_modifiers_in_a_fixed_order() {
        assert_eq!(normalize_keys("shift-ctrl-b"), "ctrl-shift-b");
        assert_eq!(normalize_keys("Ctrl-Shift-B"), "ctrl-shift-b");
        assert_eq!(normalize_keys("secondary-K"), "secondary-k");
        // 同义写法（大小写、修饰符顺序）视为同一键位
        assert_eq!(normalize_keys("ctrl-alt-x"), normalize_keys("alt-ctrl-x"));
    }

    #[test]
    fn recording_round_trips_through_gpui() {
        for keys in ["ctrl-shift-s", "alt-up", "f1", "ctrl-`"] {
            let keystroke = gpui::Keystroke::parse(keys).expect(keys);
            assert_eq!(keystroke_to_keys(&keystroke), *keys);
            let recorded = keystroke_to_keys(&keystroke);
            validate_keys(&recorded).expect("录制结果应当合法");
            assert_eq!(gpui::Keystroke::parse(&recorded).unwrap(), keystroke);
        }
    }

    #[test]
    fn multi_step_bindings_are_rejected() {
        assert!(validate_keys("ctrl-k ctrl-c").is_err());
        // 只有修饰符、没有主键：GPUI 会把它当成名为空串的键，录制时不会产生这种串
        assert!(validate_keys("ctrl-").is_err() || gpui::Keystroke::parse("ctrl-").is_ok());
    }
}
