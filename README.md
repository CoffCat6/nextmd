# NextMD

> 本地优先、GPU 加速、中文友好的所见即所得 Markdown 编辑器 —— 基于 Rust + GPUI。

🚀 **项目状态：v0.10.0（Phase 0–5 完成，Phase 6 发布打磨中）**——块级 WYSIWYG + 视口虚拟化 + 软换行 + 公式/Callout 渲染 + 工作区/快速切换 + 反链与标签索引 + 双栏预览 + HTML/PDF/DOCX 导出 + AI 流式 Ghost Text。
详细的目标、架构与排期见 [docs/项目计划书.md](docs/项目计划书.md) 与 [docs/现状分析与重构路线.md](docs/现状分析与重构路线.md)。

---

## 为什么做 NextMD

用 Markdown 写作时常见三种体验：纯文本编辑器「看不见排版」、双栏预览「视觉分裂」、Web 系编辑器「吃内存且被格式锁定」。NextMD 想要的是：

- **快** —— GPUI 直接走 GPU 渲染，结合视口虚拟化与块级增量缓存，大文档不卡顿
- **所见即所得** —— 块级混合渲染：光标所在块显示 Markdown 源码，其余块直接呈现排版结果（Typora 模式）
- **数据即纯文本** —— `.md` 文件是唯一数据源，没有私有格式，随时可迁移
- **中文是一等公民** —— 中文 IME、中文字体、中英混排从第一天起就是验收项，不是补丁

## 当前功能

| 类别 | 能力 |
|---|---|
| 编辑 | 块级 WYSIWYG（Typora 模式：光标所在块显示源码 + 语法辅助色，其余块渲染排版结果） |
| 定义列表 | `术语` + `: 定义` 的写法在渲染态加粗术语、缩进定义；HTML / PDF / Word 导出同样处理 |
| 行内样式 | 粗体/斜体/删除线/行内代码/高亮（`==...==`）/行内数学（`$...$`）/行内链接/参考式链接（`[文本][ref]`）/裸 URL/脚注（上标编号 + 双向跳转）/Wiki 双链（`[[笔记#小节|别名]]`，渲染态去括号）/文档内锚点（`[文本](#小节)`） |
| 块类型 | 段落、Mermaid 图（` ```mermaid `，六种常用图）、目录块（`[TOC]` / `[目录]`）、ATX & Setext 标题 H1–H6、YAML frontmatter（折叠信息条，导出时剥离）、无序/有序/任务列表（支持缩进层级与勾选框点击）、引用与 Callout 提示块（NOTE/TIP/IMPORTANT/WARNING/CAUTION）、围栏代码块（语法高亮 + 一键复制 + 严格长度匹配闭合）、块级数学公式（`$$...$$` + Typst 光栅化渲染 + `$$+Enter` 自动补全）、GFM 表格（列对齐 + 转义 `\|` + 单元格内行内公式渲染 + 悬浮可折叠动态工具条 + 行列移动/复制/全表编辑）、HTML 块、链接定义 `[ref]:`、脚注定义 `[^note]:`、分割线、本地图片（异步解码 + 粘贴/拖放/选择嵌入 + 拖动缩放 + SVG） |
| 划线与代码 | 代码块自动换行（默认开启，可关）、块内行号（随「显示行号栏」设置）、语法高亮与一键复制 |
| 编辑行为 | 软换行与滚动跟随（含专注模式/打字机滚动）、列表/引用自动续项与缩进退出、跨块光标、词级移动、选区/拖拽、剪贴板图文/TSV 表格粘贴、网页富文本粘贴自动转 Markdown（`wl-paste` / `xclip`）、`Ctrl+Shift+P` 命令面板与 `/`、`[[` 浮层键盘导航 |
| 查找替换 | `Ctrl+F` 搜索栏（大小写/全词/正则切换、匹配高亮、计数、上下导航、单次/全部替换）；`Ctrl+Shift+F` 工作区搜索（同一套语义，会话级索引加速）与跨文件替换（先显示影响范围，确认后执行；当前文档里的替换可撤销） |
| 撤销与安全 | 事务化撤销/重做（按命令类型 800ms 成组，1000 事务 / 64 MiB 上限）、原子写盘、800ms 防抖自动保存（持续输入时最长 5 秒必落盘）、**本地历史**（侧栏「历史」页：保存 / 跨文件替换 / 载入外部修改之前自动留底，可预览、恢复、另存；每份文档保留 50 份、30 天，存于 `$XDG_DATA_HOME/nextmd/history`）、崩溃快照比对恢复、外部修改提示重载、关闭未保存确认、大文件后台异步读取 |
| 工作区 | 文件夹树（过滤/重命名/创建副本）、多标签与会话恢复与拖拽重排、快速切换文件（`Ctrl+K`）、大纲面板、**标签面板（`#tag` 聚合/过滤/跳转）**、**历史面板（本地历史）**、字数与阅读时长统计、行号栏（可选） |
| 双栏预览 | `Ctrl+P` 切换：左编辑区 + 右渲染态全文对照（支持双向滚动比例同步、点击跳转） |
| 导出 | **HTML**（亮暗自适应 CSS + TOC 目录 + 代码高亮 + Callout 样式 + 自定义 CSS + 图片 Base64 内嵌）、**PDF**（内置 `typst` 排版 + 字体缓存 + 公式转换 + 代码高亮 + 标题书签）、**DOCX**（`docx-rs` 全结构导出 + Typst 高清公式图片 + Callout 提示框 + 图片嵌入）。三者均自动剥离 frontmatter |
| AI 写作 | OpenAI 兼容 SSE 流式接口（续写/选区润色/自定义指令），编辑器内以 Ghost Text 实时灰显预览（`Tab` 采纳 / `Esc` 放弃并取消请求）；密钥独立保存至 `$XDG_DATA_HOME/nextmd/secret`（`0600`） |
| 快捷键 | 全部命令可在设置里重新录制（按键即绑定、实时冲突提示、单条解绑、一键恢复默认） |
| 界面语言 | 中文 / English，设置里切换即时生效（菜单与右键菜单跟随） |
| 外观与设置 | 13 套内置浅/深色主题（按主题色动态渲染文本、表格与数学公式，支持跟随系统或独立指定）+ 全面板主题滚动条与拖拽滑块 + 独立设置窗口（字体/字号/行高/版心宽/AI 参数/专注与打字机模式） |
| 菜单与命令 | 顶栏菜单（文件/编辑/格式/插入/视图/帮助）+ 二级子菜单（标题 / 插入 / 表格 / AI）+ 上下文菜单（在文件管理器中定位、复制相对路径）；`Ctrl+Shift+P` 命令面板 |
| 其他 | 最近文件面板、F12 性能耗时浮层、IME 诊断沙盒（`NMD_VIEW=ime`，Wayland / X11 双路径） |

## 快捷键

| 快捷键 | 功能 |
|---|---|
| `Ctrl+S` / `Ctrl+Shift+S` | 保存 / 另存为 |
| `Ctrl+O` / `Ctrl+N` | 打开文件 / 新建文档 |
| `Ctrl+K` | 快速切换文件（工作区 / 已打开标签 / 最近文件） |
| `Ctrl+Shift+O` | 打开工作区文件夹 |
| `Ctrl+W` / `Ctrl+Shift+T` | 关闭标签 / 恢复刚关闭的标签 |
| `Ctrl+Tab` / `Ctrl+Shift+Tab` | 切换上下标签（标签可拖拽重排） |
| `Ctrl+Z` / `Ctrl+Y` / `Ctrl+Shift+Z` | 撤销 / 重做 |
| `Ctrl+B` / `Ctrl+I` / `` `Ctrl+` `` | 选区加粗 / 斜体 / 行内代码（无选区成对插入） |
| `Ctrl+Shift+X` / `Ctrl+Shift+H` | 删除线 / 高亮文本（`==...==`） |
| `Ctrl+L` / `Ctrl+Shift+C` / `Ctrl+Shift+M` | 插入链接 / 围栏代码块 / 数学公式块（`Alt+M` 行内公式） |
| `Ctrl+Shift+8` / `7` / `9` / `Q` | 切换无序列表 / 有序列表 / 任务列表 / 引用块 |
| `Alt+↑` / `Alt+↓` / `Ctrl+D` | 上下移动当前行 / 复制当前行 |
| `Ctrl+1`–`6` / `Ctrl+0` | 切换 H1–H6 标题 / 恢复正文段落 |
| `Tab` / `Shift+Tab` | 增加 / 减少缩进（表格内用于单元格导航，Ghost Text 激活时 `Tab` 采纳） |
| `Ctrl+F` | 打开查找与替换（`Enter` / `Shift+Enter` 上下导航，`Esc` 关闭） |
| `Ctrl+G` | 跳转到指定行（`42` 或 `42:8` 行:列） |
| `Ctrl+=` / `Ctrl+-` / `Ctrl+Shift+0` | 放大 / 缩小 / 重置字号 |
| `Ctrl+P` | 切换双栏实时预览模式 |
| `Ctrl+E` | 切换纯源码 / 所见即所得视图 |
| `Ctrl+\` / `Ctrl+Shift+L` | 切换侧边栏 |
| `Ctrl+,` | 打开设置窗口 |
| `Ctrl+J` / `Ctrl+Shift+J` | AI 续写 / AI 选区润色（`Esc` 取消或放弃） |
| `Ctrl+Shift+E` / `P` / `D` | 导出 HTML / PDF / DOCX |
| `F12` | 开关帧耗时性能监控浮层 |
| `Ctrl+Q` | 退出 |

## 技术栈

| 层 | 选型 |
|---|---|
| UI 框架 | [GPUI](https://gpui.rs)（Zed 同款 GPU 渲染框架，Linux 端 blade/Vulkan / Wayland） |
| 文档模型 | `ropey` 全文 Rope + 增量块映射 + `pulldown-cmark` 行内解析 |
| 语法高亮 | `syntect`（纯 Rust fancy-regex 后端，base16-ocean 主题） |
| 导出与公式 | HTML（自研模板）· PDF & 公式（`typst` 0.15 + `typst-svg` + `resvg`）· DOCX（`docx-rs`） |
| AI 接入 | `reqwest` OpenAI 兼容 SSE 流式请求 + 可取消令牌 |
| 字体 | 正文字体可配（默认 Noto Sans CJK SC）、等宽（Maple Mono NF CN） |

## 仓库结构

```text
nextmd/
├── crates/
│   ├── nmd-core/      # 文档模型：Rope 全文 + 增量块映射 + 块级/行内 Markdown 解析
│   ├── nmd-engine/    # 编辑引擎：全局坐标光标、键盘命令状态机、事务/撤销栈、查找替换（无 UI）
│   ├── nmd-ui/        # GPUI 组件：块编辑器视图、视口虚拟化渲染、面板、菜单、设置窗口、主题
│   ├── nmd-platform/  # 跨平台约定：配置/数据/缓存目录、字体目录、文件名校验、路径 key 归一、在文件管理器中定位
│   ├── nmd-ai/        # AI 写作：OpenAI 兼容 SSE 客户端、续写/润色/自定义指令、取消令牌
│   ├── nmd-export/    # 文档导出与公式渲染：HTML / PDF(typst) / DOCX(docx-rs)
│   └── nmd-app/       # 主程序：入口、键位、原子写盘/恢复/设置/会话持久化、本地历史、工作区、IME 沙盒
├── assets/            # 应用图标、.desktop 文件、演示图片
└── docs/              # 设计文档与重构路线
```

依赖原则：`nmd-core` / `nmd-engine` 是纯逻辑 crate，不依赖 GPUI，可 headless 测试；GPUI 的使用被隔离在 `nmd-ui` / `nmd-app`；全工作区当前包含 422 个测试（含无窗口的界面测试）。

## 路线图

| 里程碑 | 内容 | 状态 |
|---|---|---|
| M0 | 技术验证：GPUI 窗口、IME 原型、跨块光标原型 | ✅ 完成 |
| M1 | MVP：块级 WYSIWYG + 文件读写 + 主题 + 撤销 | ✅ 完成 |
| M2 | v0.5 可日用：工作区 / 双栏预览 / 高亮 / 表格图片 / HTML & PDF 导出 / 设置面板 | ✅ 完成 |
| M3 & 重构主线 | 视口虚拟化、软换行、公式渲染、DOCX 全结构导出、AI 流式 Ghost Text、打包打磨 | ✅ 功能完成（v0.10.0）；剩三平台实机冒烟与签名决策 |

## 开发环境

- 平台：Linux 优先（Wayland 为主路径，X11 兜底），后续扩展 macOS / Windows
- Rust：1.95+（edition 2024；Mermaid 渲染库 `merman` 要求 1.95）
- GPU：需要 Vulkan 支持（Mesa 或闭源驱动均可）；无 GPU 环境可用软件渲染兜底
- 字体：Noto Sans CJK SC（`sudo dnf install google-noto-sans-cjk-fonts`，**静态版而非 VF**）

```bash
cargo app                            # 块编辑器（alias: run --release -p nmd-app）
NMD_VIEW=ime cargo app               # IME 沙盒（M0 W2 遗产，IME 诊断工具）
cargo test-all                       # 全部单元测试（alias: test --release --workspace）
NMD_PERF_PROBE=perf.txt cargo app -- 文档副本.md   # 自动测量键入/滚动帧耗时并退出（会修改文档，务必用副本）
cargo run -p nmd-app                 # debug 构建：仅排查崩溃时用，不要再堆积 target/debug
```

> 构建缓存：日常一律走 release，`target/debug` 可随时 `rm -rf` 重建（不在 git 中）。
> `.cargo/config.toml` 已把 dev/test profile 设为 `debug = 0`、`incremental = false`，
> 需要 gdb 行号时临时 `CARGO_PROFILE_DEV_DEBUG=2 cargo build`。
>
> IME 相关视图需 fcitx5 在运行。Wayland 路径走 `zwp_text_input_v3`；如遇问题可用
> `WAYLAND_DISPLAY= cargo run -p nmd-app` 回退 X11/XIM（经 XWayland）对比排查。

## 文档

- [项目计划书](docs/项目计划书.md) —— 需求、架构、技术方案、里程碑、风险
- [现状分析与重构路线](docs/现状分析与重构路线.md) —— 性能分析、问题清单与 Phase 0–6 实施路线
- [跨平台适配方案](docs/跨平台适配方案.md) —— macOS / Windows 适配的问题清单、分批路线与开发约定

## 许可证

MIT OR Apache-2.0（双许可，与 Rust 生态惯例一致）。
