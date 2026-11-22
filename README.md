# NextMD

> 本地优先、GPU 加速、中文友好的所见即所得 Markdown 编辑器 —— 基于 Rust + GPUI。

🚧 **项目状态：M2（v0.5 可日用）完成**——块级 WYSIWYG 编辑器 + 工作区 + 双栏预览 + 多格式导出 + 设置面板，可日常使用。
详细的目标、架构与排期见 [docs/项目计划书.md](docs/项目计划书.md)。

---

## 为什么做 NextMD

用 Markdown 写作时常见三种体验：纯文本编辑器「看不见排版」、双栏预览「视觉分裂」、Web 系编辑器「吃内存且被格式锁定」。NextMD 想要的是：

- **快** —— GPUI 直接走 GPU 渲染，输入一帧上屏，大文档不卡顿
- **所见即所得** —— 块级混合渲染：光标所在块显示 Markdown 源码，其余块直接呈现排版结果（Typora 模式）
- **数据即纯文本** —— `.md` 文件是唯一数据源，没有私有格式，随时可迁移
- **中文是一等公民** —— 中文 IME、中文字体、中英混排从第一天起就是验收项，不是补丁

## 当前功能（M2 · v0.5 可日用）

| 类别 | 能力 |
|---|---|
| 编辑 | 块级 WYSIWYG（Typora 模式：光标所在块显示源码 + 语法辅助色，其余块渲染排版结果） |
| 行内样式 | 粗体/斜体/删除线/行内代码/链接（pulldown-cmark），Ctrl+B/I 选区包裹（toggle） |
| 块类型 | 段落、标题 H1–H6、无序/有序/任务列表（圆点/编号/勾选框）、引用、围栏代码块、GFM 表格（网格渲染）、分割线、本地图片（等比缩放） |
| 编辑行为 | 列表/引用自动续项与退出、跨块光标（期望列记忆）、词级移动、选区/拖拽、剪贴板 |
| 查找替换 | Ctrl+F 搜索栏（匹配高亮、计数、↑↓ 导航、单次/全部替换），Enter 下一个、Esc 关闭 |
| 撤销 | 事务化撤销/重做（同类型 800ms 成组），Ctrl+Z/Y |
| 文件 | 打开/保存/新建（Ctrl+O/S/N）、另存为、**800ms 防抖自动保存**（原子写盘）、**崩溃恢复快照** |
| 工作区 | **文件夹树**（Ctrl+Shift+O 选目录，递归收集 .md）、**多标签**（快照式切换，Ctrl+W 关闭） |
| 双栏预览 | Ctrl+E 切换：左编辑态全源码 + 右渲染态全文（表格/图片/高亮全管线），点击预览跳转源行 |
| 大纲面板 | 标题层级缩进列表，点击跳转到对应标题块 |
| 导出 | **HTML**（自适应亮暗 CSS 模板，Ctrl+Shift+E）、**PDF**（typst 排版引擎，中文排版，Ctrl+Shift+P） |
| 外观 | 亮暗主题跟随系统（Catppuccin Mocha/Latte）+ 设置面板手动覆盖；字体/字号可配置 |
| 其他 | 最近文件面板、状态栏字数统计、代码块语法高亮（syntect，Rust/Python/JSON 等）、IME（fcitx5，Wayland/X11 双路径） |

## 快捷键

| 快捷键 | 功能 |
|---|---|
| Ctrl+S / O / N | 保存（无路径走另存为）/ 打开 / 新建 |
| Ctrl+Shift+O | 打开工作区文件夹 |
| Ctrl+W | 关闭当前标签 |
| Ctrl+Z / Y | 撤销 / 重做 |
| Ctrl+B / I | 选区加粗 / 斜体（toggle） |
| Ctrl+F | 查找替换 |
| Ctrl+E | 切换双栏预览模式 |
| Ctrl+A / C / X / V | 全选 / 复制 / 剪切 / 粘贴 |
| ↑ ↓ ← → | 行级移动（跨块）、跨行回绕 |
| Ctrl+← / → | 词级移动（配合 Shift 选区） |
| Home / End | 行首 / 行尾 |
| Enter | 按块类型分段；列表/引用自动续项，空项退出 |
| Ctrl+Shift+E | 导出 HTML |
| Ctrl+Shift+P | 导出 PDF |
| Ctrl+Q | 退出 |

## 技术栈

| 层 | 选型 |
|---|---|
| UI 框架 | [GPUI](https://gpui.rs)（Zed 同款 GPU 渲染框架，Linux 端 blade/Vulkan / Wayland） |
| 文档模型 | `ropey` 全文 Rope + 自研块级映射（块切分 + `pulldown-cmark` 行内解析） |
| 语法高亮 | `syntect`（纯 Rust fancy-regex 后端，base16-ocean 主题） |
| 导出 | HTML（自研模板）· PDF（`typst` 0.15 排版引擎，中文排版） |
| 字体 | 正文字体可配（默认 Noto Sans CJK SC）、等宽（Maple Mono NF CN） |

## 仓库结构

```
nextmd/
├── crates/
│   ├── nmd-core/      # 文档模型：Rope 全文 + 块映射 + 块级/行内 Markdown 解析
│   ├── nmd-engine/    # 编辑引擎：全局坐标光标、键盘命令状态机、事务/撤销栈、查找替换（无 UI）
│   ├── nmd-ui/        # GPUI 组件：块编辑器视图、行级渲染器、大纲/预览面板、设置面板、输入组件、主题
│   ├── nmd-ai/        # AI provider（M3 接入，暂为占位）
│   ├── nmd-export/    # DOCX 导出（M3 接入，暂为占位）
│   └── nmd-app/       # 主程序：入口、键位、持久化（原子写盘/恢复/设置/最近文件）、HTML/PDF 导出、工作区、IME 沙盒
├── assets/            # 演示图片等资源
└── docs/              # 设计文档
```

依赖原则：`nmd-core` / `nmd-engine` 是纯逻辑 crate，不依赖 GPUI，可 headless 测试（78+ 单测）；GPUI 的使用被隔离在 `nmd-ui` / `nmd-app`；文件持久化与导出在 app 层。

## 路线图

| 里程碑 | 内容 | 状态 |
|---|---|---|
| M0 | 技术验证：GPUI 窗口、IME 原型、跨块光标原型 | ✅ 完成 |
| M1 | MVP：块级 WYSIWYG + 文件读写 + 主题 + 撤销 | ✅ 完成 |
| M2 | v0.5 可日用：工作区 / 双栏预览 / 高亮 / 表格图片 / HTML & PDF 导出 / 设置面板 | ✅ 完成 |
| M3 | v1.0：AI 辅助写作 / DOCX 导出 / 打包发布 | 🚧 进行中 |

## 开发环境

- 平台：Linux 优先（Wayland 为主路径，X11 兜底），后续扩展 macOS / Windows
- Rust：建议 1.85+（edition 2024）
- GPU：需要 Vulkan 支持（Mesa 或闭源驱动均可）；无 GPU 环境可用 wgpu 软件渲染兜底
- 字体：Noto Sans CJK SC（`sudo dnf install google-noto-sans-cjk-fonts`，**静态版而非 VF**）

```bash
cargo run --release -p nmd-app       # 块编辑器（日常使用请用 release）
cargo run -p nmd-app                 # debug 构建同功能
NMD_VIEW=ime cargo run -p nmd-app    # IME 沙盒（M0 W2 遗产，IME 诊断工具）
```

> IME 相关视图需 fcitx5 在运行。Wayland 路径走 zwp_text_input_v3；如遇问题可用
> `WAYLAND_DISPLAY= cargo run -p nmd-app` 回退 X11/XIM（经 XWayland）对比排查。

## 文档

- [项目计划书](docs/项目计划书.md) —— 需求、架构、技术方案、里程碑、风险
- [现状分析与重构路线](docs/现状分析与重构路线.md) —— 全量代码分析、实测性能数据、问题清单与 Phase 0~6 实施路线（高性能低占用改造主线）

## 许可证

MIT OR Apache-2.0（双许可，与 Rust 生态惯例一致）。
