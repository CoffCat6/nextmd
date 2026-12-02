# Changelog

本项目遵循 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/) 与
[语义化版本](https://semver.org/lang/zh-CN/)。

## [0.8.0] - 2026-11-30

首个公开版本。块级所见即所得 Markdown 编辑器，Linux / macOS / Windows 三平台构建。

### 编辑体验

- **块级 WYSIWYG**：光标所在块显示 Markdown 源码，其余块直接呈现排版结果（Typora 模式）。
- **软换行与滚动跟随**：含专注模式与打字机滚动；列表/引用自动续项，空项按级反缩进。
- **跨块光标与选区**：词级移动、拖拽、双击选词、跨块合并与拆分。
- **撤销与安全**：事务化撤销/重做（800ms 成组，1000 事务 / 64 MiB 预算）、原子写盘、
  800ms 防抖自动保存、崩溃快照比对恢复、外部修改提示、关闭未保存确认、大文件后台异步读取。
- **查找替换**：`Ctrl+F`，支持大小写敏感、全词、正则，匹配高亮、计数、上下导航、单次/全部替换。

### 块与行内

- 段落、ATX & Setext 标题 H1–H6、嵌套无序/有序/任务列表（勾选框可点击）、引用与
  Callout 提示块（NOTE/TIP/IMPORTANT/WARNING/CAUTION）、围栏代码块（语法高亮 + 一键复制）。
- 块级数学公式（`$$...$$`，Typst 光栅化；`$$` 行按 `Enter` 自动补全闭合围栏）、
  行内数学（`$...$`）、带列对齐与转义 `\|` 的 GFM 表格（行列移动/复制/全表编辑）。
- **新增**：原生 HTML 块（CommonMark type 1–7）、链接定义 `[ref]:`、脚注定义 `[^note]:`。
- 行内样式：粗体/斜体/删除线/行内代码/高亮 `==...==`/链接/裸 URL/脚注/Wiki 双链。
- 本地图片：异步解码 + 粘贴/拖放/**文件选择嵌入**（自动复制进文档同级 `assets/`）。

### 工作区与预览

- 文件夹树（过滤/重命名/创建副本）、多标签与会话恢复、快速切换（`Ctrl+K`）、
  大纲面板（支持折叠）、字数与阅读时长统计。
- `Ctrl+P` 双栏实时预览：滚动比例双向同步、点击跳转。

### 导出

- **HTML**：亮暗自适应 CSS、TOC 目录、代码高亮、Callout 样式、自定义 CSS、图片 Base64 内嵌。
- **PDF**：内置 `typst` 排版、字体缓存、公式转换。
- **DOCX**：`docx-rs` 全结构导出、Typst 高清公式图片、Callout 提示框、图片嵌入。

导出器共用同一套 Callout 识别状态机，HTML 与 DOCX 表现一致；公式按当前主题前景色渲染。

### AI 写作

- OpenAI 兼容 SSE 流式接口：续写（`Ctrl+J`）、选区润色（`Ctrl+Shift+J`）、自定义指令。
- Ghost Text 实时灰显预览，`Tab` 采纳（单次可撤销事务）、`Esc` 放弃并取消请求。
- 密钥独立保存至 `$XDG_DATA_HOME/nextmd/secret`（`0600`，目录 `0700`）。

### 外观

- 13 套内置浅/深色主题（Tokyo Night、Catppuccin、Dracula、Nord、One Dark/Light、
  Gruvbox、Rosé Pine、Solarized、Crisp Paper 等），支持跟随系统或独立指定。
- 文本、表格与数学公式按主题色动态渲染；独立设置窗口（字体/字号/行高/版心宽/AI 参数）。
- 顶栏菜单与二级子菜单、上下文菜单（在文件管理器中定位、复制相对路径）。

### 跨平台

- Linux（Vulkan/Wayland 主路径，X11 兜底）、macOS（Universal 双架构）、Windows（D3D11）。
- 读取时 CRLF/CR 归一为 LF，写盘按磁盘现状还原，三平台往返不改变换行符。
- 快捷键统一用 `secondary-`（macOS→⌘ / 其他→Ctrl），默认字体按平台选择。
- 单实例锁（OS 级文件锁）、文件监听（快速通道 + 轮询兜底）。

### 已知限制

- 产物**未做代码签名**：macOS 需右键「打开」，Windows 会触发 SmartScreen 提示。
- 嵌套列表/引用尚未聚合为容器块渲染，按行内缩进近似；与 Typora 的嵌套容器表现有差距。
- PDF 导出代码块为纯文本（无语法高亮）。
- 仅 Linux 做过本地运行验证；macOS/Windows 仅通过 CI 编译与单元测试，实机冒烟待补。

[0.8.0]: https://github.com/CoffCat6/nextmd/releases/tag/v0.8.0
