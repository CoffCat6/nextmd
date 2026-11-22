# NextMD

> 本地优先、GPU 加速、中文友好的所见即所得 Markdown 编辑器 —— 基于 Rust + GPUI。

🚧 **项目状态：M1（MVP 功能开发）接近完成**，块编辑器已可日常试用（见下方"当前功能"）。
详细的目标、架构与排期见 [docs/项目计划书.md](docs/项目计划书.md)。

---

## 为什么做 NextMD

用 Markdown 写作时常见三种体验：纯文本编辑器「看不见排版」、双栏预览「视觉分裂」、Web 系编辑器「吃内存且被格式锁定」。NextMD 想要的是：

- **快** —— GPUI 直接走 GPU 渲染，输入一帧上屏，大文档不卡顿
- **所见即所得** —— 块级混合渲染：光标所在块显示 Markdown 源码，其余块直接呈现排版结果（Typora 模式）
- **数据即纯文本** —— `.md` 文件是唯一数据源，没有私有格式，随时可迁移
- **中文是一等公民** —— 中文 IME、中文字体、中英混排从第一天起就是验收项，不是补丁

## 目标特性

| 阶段 | 特性 |
|---|---|
| **P0 · MVP** | 块级 WYSIWYG（标题/列表/引用/代码块/行内样式）、文件打开保存、撤销重做、亮暗主题、自动保存与崩溃恢复、中文 IME 可用 |
| **P1 · 可日用** | 工作区（文件夹树/多标签/查找替换）、双栏预览、代码高亮、表格与图片、导出 HTML / PDF |
| **P2 · v1.0** | AI 辅助写作（续写/润色，OpenAI 兼容 API 与本地 Ollama）、导出 DOCX、主题定制、安装包分发 |

完整的非功能指标（启动 < 300ms、输入延迟 < 16ms、1MB 文档无卡顿等）见计划书第 2.2 节。

## 技术栈

| 层 | 选型 |
|---|---|
| UI 框架 | [GPUI](https://gpui.rs)（Zed 同款 GPU 渲染框架，Linux 端 wgpu / Wayland）+ [gpui-component](https://github.com/longbridge/gpui-component) |
| 文档模型 | `ropey` + 自研块级 Markdown 模型（块切分 + `pulldown-cmark` 行内解析） |
| 语法高亮 | `tree-sitter` |
| 导出 | HTML（自研模板）· PDF（`typst` 库嵌入）· DOCX（`docx-rs`） |
| AI | OpenAI 兼容 API 流式接入（`reqwest` + `eventsource-stream`） |

## 当前功能（M1）

| 类别 | 能力 |
|---|---|
| 编辑 | 块级 WYSIWYG（Typora 模式：光标所在块显示源码 + 语法辅助色，其余块渲染排版结果） |
| 行内样式 | 粗体/斜体/删除线/行内代码/链接（pulldown-cmark），Ctrl+B/I 选区包裹（带 toggle） |
| 块类型 | 段落、标题 H1–H6、无序/有序/任务列表（圆点/编号/勾选框）、引用、围栏代码块、分割线 |
| 编辑行为 | 列表/引用自动续项与退出、跨块光标（期望列记忆）、词级移动、选区/拖拽、剪贴板 |
| 撤销 | 事务化撤销/重做（同类型 800ms 成组），Ctrl+Z/Y |
| 文件 | 打开/保存/新建（Ctrl+O/S/N）、另存为、**800ms 防抖自动保存**（原子写盘）、**崩溃恢复快照** |
| 外观 | 亮暗主题跟随系统（Catppuccin Mocha/Latte）、中文一等公民（Noto Sans CJK SC + Maple Mono NF CN） |
| 其他 | 最近文件面板、IME（fcitx5，Wayland text-input-v3 / X11 XIM 双路径验证过） |

## 仓库结构

```
nextmd/
├── crates/
│   ├── nmd-core/      # 文档模型：Rope 全文 + 块映射 + 块级/行内 Markdown 解析
│   ├── nmd-engine/    # 编辑引擎：全局坐标光标、键盘命令状态机、事务/撤销栈（无 UI）
│   ├── nmd-ui/        # GPUI 组件：块编辑器视图、行级渲染器、主题
│   ├── nmd-ai/        # AI provider（M3 接入，暂为占位）
│   ├── nmd-export/    # HTML / PDF / DOCX 导出（M2 接入，暂为占位）
│   └── nmd-app/       # 主程序：入口、键位绑定、文件持久化、IME 沙盒
└── docs/              # 设计文档
```

依赖原则：`nmd-core` / `nmd-engine` 是纯逻辑 crate，不依赖 GPUI，可 headless 测试（55+ 单测）；GPUI 的使用被隔离在 `nmd-ui` / `nmd-app`；文件持久化在 app 层。

## 路线图

| 里程碑 | 内容 | 状态 |
|---|---|---|
| M0 | 技术验证：GPUI 窗口、IME 原型、跨块光标原型（gate 验收） | 🚧 进行中 |
| M1 | MVP：块级 WYSIWYG + 文件读写 + 主题 | 未开始 |
| M2 | v0.5 可日用：工作区 / 高亮 / 表格 / HTML & PDF 导出 | 未开始 |
| M3 | v1.0：AI 辅助写作 / DOCX / 打包发布 | 未开始 |

> 个人业余节奏开发（约 10–15 小时/周），每个里程碑末尾有明确验收 gate。

## 开发环境

- 平台：Linux 优先（Wayland 为主路径，X11 兜底），后续扩展 macOS / Windows
- Rust：建议 1.85+（edition 2024）
- GPU：需要 Vulkan 支持（Mesa 或闭源驱动均可）；无 GPU 环境可用 wgpu 软件渲染兜底

```bash
cargo run -p nmd-app                 # 默认：块编辑器（M1，类型化块渲染 + 撤销重做）
NMD_VIEW=ime cargo run -p nmd-app    # IME 沙盒（M0 W2 遗产，IME 诊断工具）
```

> IME 相关视图需 fcitx5 在运行。Wayland 路径走 zwp_text_input_v3；如遇问题可用
> `WAYLAND_DISPLAY= cargo run -p nmd-app` 回退 X11/XIM（经 XWayland）对比排查。

## 文档

- [项目计划书](docs/项目计划书.md) —— 需求、架构、技术方案、里程碑、风险

## 许可证

MIT OR Apache-2.0（双许可，与 Rust 生态惯例一致）。
