//! 工作区文件操作、多标签管理、未保存关闭确认与会话持久化恢复。

use super::*;

impl BlockPrototype {
    pub(super) fn new_workspace_file(
        &mut self,
        _: &MouseDownEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(dir) = self.workspace_dir.clone() {
            self.new_workspace_file_in(&dir, cx);
        } else {
            cx.emit(EditorEvent::NewRequested);
        }
    }

    pub(super) fn new_workspace_file_in(&mut self, dir: &Path, cx: &mut Context<Self>) {
        let mut idx = 0;
        let file_path = loop {
            let name = if idx == 0 {
                "未命名.md".to_string()
            } else {
                format!("未命名-{idx}.md")
            };
            let p = dir.join(&name);
            if !p.exists() {
                break p;
            }
            idx += 1;
        };
        if let Err(err) = std::fs::write(&file_path, "# 未命名\n\n") {
            self.set_note(Some(format!("新建文件失败：{err}")), cx);
            return;
        }
        self.expanded_folders.insert(dir.to_path_buf());
        self.refresh_workspace();
        self.new_tab_with(Some(&file_path), "# 未命名\n\n", cx);
    }

    pub(super) fn new_workspace_folder_in(&mut self, dir: &Path, cx: &mut Context<Self>) {
        let mut idx = 0;
        let folder_path = loop {
            let name = if idx == 0 {
                "新建文件夹".to_string()
            } else {
                format!("新建文件夹-{idx}")
            };
            let p = dir.join(&name);
            if !p.exists() {
                break p;
            }
            idx += 1;
        };
        if let Err(err) = std::fs::create_dir_all(&folder_path) {
            self.set_note(Some(format!("新建文件夹失败：{err}")), cx);
            return;
        }
        // 放入占位笔记，使空目录也在侧栏文件树立即可见并可直接编辑
        let note_path = folder_path.join("未命名.md");
        let _ = std::fs::write(&note_path, "# 未命名\n\n");
        self.expanded_folders.insert(dir.to_path_buf());
        self.expanded_folders.insert(folder_path);
        self.refresh_workspace();
        self.new_tab_with(Some(&note_path), "# 未命名\n\n", cx);
    }

    pub(super) fn begin_rename(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let initial = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.renaming_path = Some(path);
        self.rename_input.update(cx, |input, cx| {
            input.set_content(initial, cx);
            input.focus(window);
        });
        cx.notify();
    }

    pub(super) fn cancel_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.renaming_path = None;
        window.focus(&self.focus.clone());
        cx.notify();
    }

    pub(super) fn confirm_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(old_path) = self.renaming_path.take() else {
            return;
        };
        let new_name = self.rename_input.read(cx).content().trim().to_string();
        // 平台化校验（跨平台适配 D5）：Windows 保留名/非法字符等在统一入口拦截
        if let Err(reason) = nmd_platform::validate_filename(&new_name) {
            self.set_note(Some(format!("重命名失败：{reason}")), cx);
            window.focus(&self.focus.clone());
            return;
        }
        if new_name.contains('\\') {
            window.focus(&self.focus.clone());
            cx.notify();
            return;
        }
        let Some(parent) = old_path.parent() else {
            return;
        };
        let mut target = parent.join(&new_name);
        if target.extension().is_none() {
            target.set_extension("md");
        }
        if target == old_path {
            window.focus(&self.focus.clone());
            cx.notify();
            return;
        }
        if target.exists() {
            self.set_note(Some("目标文件名已存在".into()), cx);
            window.focus(&self.focus.clone());
            return;
        }
        if let Err(err) = std::fs::rename(&old_path, &target) {
            self.set_note(Some(format!("重命名失败：{err}")), cx);
            window.focus(&self.focus.clone());
            return;
        }
        if self.path.as_deref() == Some(old_path.as_path()) {
            self.path = Some(target.clone());
        }
        for tab in &mut self.tabs {
            if tab.path.as_deref() == Some(old_path.as_path()) {
                tab.path = Some(target.clone());
            }
        }
        self.refresh_workspace();
        window.focus(&self.focus.clone());
        cx.notify();
    }

    pub(super) fn duplicate_workspace_file(&mut self, path: &Path, cx: &mut Context<Self>) {
        let Some(parent) = path.parent() else {
            return;
        };
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "笔记".to_string());
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().into_owned())
            .unwrap_or_else(|| "md".to_string());
        let mut idx = 1usize;
        let dest = loop {
            let candidate = if idx == 1 {
                parent.join(format!("{stem}-副本.{ext}"))
            } else {
                parent.join(format!("{stem}-副本-{idx}.{ext}"))
            };
            if !candidate.exists() {
                break candidate;
            }
            idx += 1;
        };
        match std::fs::copy(path, &dest) {
            Ok(_) => {
                self.refresh_workspace();
                cx.emit(EditorEvent::OpenPath(dest));
            }
            Err(err) => self.set_note(Some(format!("创建副本失败：{err}")), cx),
        }
    }

    /// 请求删除工作区文件：先弹确认，用户确认后才真正删除。
    pub(super) fn begin_delete_workspace_file(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.dismiss_overlays();
        self.pending_close = Some(PendingClose::DeleteFile(path));
        cx.notify();
    }

    /// 删除确认弹窗的「删除」按钮：执行物理删除。
    pub(super) fn confirm_pending_delete(&mut self, cx: &mut Context<Self>) {
        let Some(PendingClose::DeleteFile(path)) = self.pending_close.take() else {
            return;
        };
        self.delete_workspace_file(&path, cx);
    }

    pub(super) fn delete_workspace_file(&mut self, path: &Path, cx: &mut Context<Self>) {
        if let Err(err) = std::fs::remove_file(path) {
            self.set_note(Some(format!("删除文件失败：{err}")), cx);
            return;
        }
        if let Some(tab_idx) = self
            .tabs
            .iter()
            .position(|t| t.path.as_deref() == Some(path))
        {
            // 文件已物理删除：直接清掉脏标记避免抢救写回已删文件
            if tab_idx == self.active_tab {
                self.dirty = false;
            } else {
                self.tabs[tab_idx].dirty = false;
            }
            // 且不入「可恢复栈」——文件已不存在，恢复没有意义
            self.force_close_tab_with(tab_idx, false, cx);
        } else if self.path.as_deref() == Some(path) {
            self.dirty = false;
            self.set_document(None, "", cx);
        }
        self.refresh_workspace();
        cx.notify();
    }

    pub(super) fn refresh_workspace(&mut self) {
        if let Some(dir) = self.workspace_dir.clone() {
            let mut files = Vec::new();
            scan_markdown_files(&dir, &mut files);
            files.sort();
            self.workspace_files = files;
            // 索引与工作区列表对齐：移除已不在工作区的缓存条目
            self.sync_workspace_index();
        }
    }

    pub(super) fn refresh_workspace_button(
        &mut self,
        _: &MouseDownEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.refresh_workspace();
        cx.notify();
    }

    /// pub 接口：app 层启动时注入设置。
    /// 打开工作区：注入目录与文件列表。
    pub fn set_workspace(&mut self, dir: PathBuf, files: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.expanded_folders.insert(dir.clone());
        self.workspace_dir = Some(dir);
        self.workspace_files = files;
        self.workspace.show_tree = true;
        self.sidebar_open = true;
        self.sidebar_tab = SidebarTab::Files;
        cx.notify();
    }

    pub fn workspace_dir(&self) -> Option<&Path> {
        self.workspace_dir.as_deref()
    }

    /// 当前文档的标签快照（含独立撤销栈与滚动位置）。
    pub(super) fn current_snapshot(&self) -> TabSnapshot {
        TabSnapshot {
            path: self.path.clone(),
            content: self.doc.to_markdown(),
            cursor: self.sel.head.min(self.doc.len_bytes()),
            dirty: self.dirty,
            history: self.history.clone(),
            scroll_y: f32::from(self.scroll_handle.offset().y),
            disk_mtime: self.disk_mtime,
        }
    }

    /// 新建或切换标签：若路径已在标签中则直接切换聚焦；若当前为空白未修改文档则就地替换；否则新建标签。
    pub fn new_tab_with(&mut self, path: Option<&Path>, content: &str, cx: &mut Context<Self>) {
        // 换行归一（跨平台适配 §3.2）：内存统一 LF，快照与正文保持一致
        let content = &nmd_core::normalize_to_lf(content);
        // 1. 如果该路径已在某个已有标签中打开，直接切换过去，避免重复创建相同标签
        if let Some(target_path) = path
            && let Some(slot) = self
                .tabs
                .iter()
                .position(|t| t.path.as_deref() == Some(target_path))
        {
            self.switch_tab(slot, cx);
            return;
        }

        // 2. 如果当前仅有一个未命名且无任何修改的初始空白标签，直接就地载入该文档
        let is_empty_initial =
            self.tabs.len() <= 1 && self.path.is_none() && !self.dirty && self.doc.is_empty();
        if is_empty_initial {
            self.set_document(path, content, cx);
            let snap = TabSnapshot {
                path: path.map(PathBuf::from),
                content: content.to_string(),
                cursor: 0,
                dirty: false,
                history: History::new(),
                scroll_y: 0.0,
                disk_mtime: self.disk_mtime,
            };
            if self.tabs.is_empty() {
                self.tabs.push(snap);
            } else {
                self.tabs[0] = snap;
            }
            self.active_tab = 0;
            self.scroll_handle.set_offset(point(px(0.), px(0.)));
            cx.notify();
            return;
        }

        // 正常新建标签：快照当前标签并切换
        let snapshot = self.current_snapshot();
        let len = self.tabs.len();
        if len > 0 {
            let slot = self.active_tab.min(len - 1);
            self.tabs[slot] = snapshot;
        } else {
            self.tabs.push(snapshot);
        }
        self.set_document(path, content, cx);
        self.tabs.push(TabSnapshot {
            path: path.map(PathBuf::from),
            content: content.to_string(),
            cursor: 0,
            dirty: false,
            history: History::new(),
            scroll_y: 0.0,
            disk_mtime: self.disk_mtime,
        });
        self.active_tab = self.tabs.len() - 1;
        self.scroll_handle.set_offset(point(px(0.), px(0.)));
        cx.notify();
    }

    /// 切换标签：快照当前 → 恢复目标（保留脏标记、撤销栈与滚动位置）。
    pub fn switch_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        self.dismiss_overlays();
        if index >= self.tabs.len() || index == self.active_tab {
            return;
        }
        // 快照当前（仅当 active_tab 有效时）
        if self.active_tab < self.tabs.len() {
            self.tabs[self.active_tab] = self.current_snapshot();
        }
        // 恢复目标
        let target = self.tabs[index].clone();
        self.set_document(target.path.as_deref(), &target.content, cx);
        self.disk_mtime = target
            .disk_mtime
            .or_else(|| Self::read_disk_mtime(target.path.as_deref()));
        self.history = target.history;
        self.sel = Selection::collapsed(target.cursor.min(self.doc.len_bytes()));
        self.dirty = target.dirty;
        self.active_tab = index;
        self.sync_col();
        self.scroll_caret = false;
        self.scroll_handle
            .set_offset(point(px(0.), px(target.scroll_y)));
        cx.notify();
    }

    /// 请求关闭标签：若有未保存修改则弹出确认对话框，否则直接关闭。
    pub fn close_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        self.dismiss_overlays();
        if index >= self.tabs.len() {
            return;
        }
        let dirty = if index == self.active_tab {
            self.dirty
        } else {
            self.tabs[index].dirty
        };
        if dirty {
            self.pending_close = Some(PendingClose::Tab(index));
            cx.notify();
            return;
        }
        self.force_close_tab(index, cx);
    }

    /// 无确认直接移除标签（非脏标签关闭、确认保存/放弃或物理删除文件时调用）。
    pub fn force_close_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        self.force_close_tab_with(index, true, cx);
    }

    /// `record_reopen = false` 用于「恢复刚关闭的标签」自身以及批量关闭，
    /// 避免把恢复动作再次压栈造成来回抖动。
    fn force_close_tab_with(&mut self, index: usize, record_reopen: bool, cx: &mut Context<Self>) {
        self.dismiss_overlays();
        if index >= self.tabs.len() {
            return;
        }
        // 关闭前把快照压入「可恢复栈」，供 Ctrl+Shift+T 还原
        if record_reopen {
            let snapshot = if index == self.active_tab {
                self.current_snapshot()
            } else {
                self.tabs[index].clone()
            };
            // 恢复已删除文件没有意义：只在目标文件仍存在或无路径（未命名）时入栈
            let keep = snapshot.path.as_ref().map(|p| p.is_file()).unwrap_or(true);
            if keep && !snapshot.content.trim().is_empty() {
                self.closed_tabs.push(ClosedTab {
                    path: snapshot.path,
                    content: snapshot.content,
                    cursor: snapshot.cursor,
                    scroll_y: snapshot.scroll_y,
                    dirty: snapshot.dirty,
                });
                const REOPEN_CAP: usize = 20;
                if self.closed_tabs.len() > REOPEN_CAP {
                    self.closed_tabs.remove(0);
                }
            }
        }
        let is_active = index == self.active_tab;
        self.tabs.remove(index);

        if self.tabs.is_empty() {
            self.set_document(None, "", cx);
            self.active_tab = 0;
            self.dirty = false;
            self.scroll_handle.set_offset(point(px(0.), px(0.)));
        } else if is_active {
            // 被关闭的是当前正在编辑的标签，直接恢复相邻标签，避免对已关闭标签的反向快照
            let next = if index >= self.tabs.len() {
                self.tabs.len() - 1
            } else {
                index
            };
            let target = self.tabs[next].clone();
            self.set_document(target.path.as_deref(), &target.content, cx);
            self.disk_mtime = target
                .disk_mtime
                .or_else(|| Self::read_disk_mtime(target.path.as_deref()));
            self.history = target.history;
            self.sel = Selection::collapsed(target.cursor.min(self.doc.len_bytes()));
            self.dirty = target.dirty;
            self.active_tab = next;
            self.sync_col();
            self.scroll_caret = false;
            self.scroll_handle
                .set_offset(point(px(0.), px(target.scroll_y)));
        } else {
            // 被关闭的是后台非活动标签
            if index < self.active_tab {
                self.active_tab = self.active_tab.saturating_sub(1);
            }
        }
        cx.notify();
    }

    /// 恢复最近关闭的标签（`Ctrl+Shift+T`，最多回退 20 步）。
    ///
    /// 恢复顺序为「后关先开」；文件已被删除时跳过该条并继续尝试下一条。
    pub fn reopen_closed_tab(&mut self, cx: &mut Context<Self>) {
        self.dismiss_overlays();
        while let Some(closed) = self.closed_tabs.pop() {
            // 路径已不存在（被外部删除）：跳过，继续找上一条
            if let Some(path) = &closed.path
                && !path.is_file()
            {
                continue;
            }
            // 该文件已在某个标签中打开：只切过去，不再新建重复标签
            if let Some(path) = &closed.path
                && let Some(slot) = self
                    .tabs
                    .iter()
                    .position(|t| t.path.as_deref() == Some(path.as_path()))
            {
                self.switch_tab(slot, cx);
                self.jump_to_offset(closed.cursor, cx);
                return;
            }
            self.new_tab_with(closed.path.as_deref(), &closed.content, cx);
            self.dirty = closed.dirty;
            self.jump_to_offset(closed.cursor, cx);
            self.scroll_handle
                .set_offset(point(px(0.), px(closed.scroll_y)));
            self.set_note(Some("已恢复关闭的标签".into()), cx);
            return;
        }
        self.set_note(Some("没有可恢复的标签".into()), cx);
    }

    /// 标签拖拽重排：把 `from` 处的标签移动到 `to`（保持当前活动标签跟随）。
    ///
    /// 只交换相邻标签即可满足「拖动逐格换位」的手感，避免跨多格插入时
    /// 索引与活动标签的复杂映射。
    pub fn swap_tabs(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        if from >= self.tabs.len() || to >= self.tabs.len() || from == to {
            return;
        }
        // 活动标签若参与交换，先落一次快照，保证正文/光标不丢
        if self.active_tab < self.tabs.len() {
            self.tabs[self.active_tab] = self.current_snapshot();
        }
        self.tabs.swap(from, to);
        if self.active_tab == from {
            self.active_tab = to;
        } else if self.active_tab == to {
            self.active_tab = from;
        }
        cx.notify();
    }

    /// 批量关闭除指定标签之外的其余未修改标签。
    pub fn close_other_tabs(&mut self, keep_idx: usize, cx: &mut Context<Self>) {
        let mut skipped_dirty = 0usize;
        for i in (0..self.tabs.len()).rev() {
            if i == keep_idx {
                continue;
            }
            let dirty = if i == self.active_tab {
                self.dirty
            } else {
                self.tabs[i].dirty
            };
            if dirty {
                skipped_dirty += 1;
            } else {
                self.force_close_tab_with(i, false, cx);
            }
        }
        if skipped_dirty > 0 {
            self.set_note(Some(format!("已保留 {skipped_dirty} 个未保存标签页")), cx);
        }
    }

    /// 批量关闭指定标签右侧的所有未修改标签。
    pub fn close_tabs_to_right(&mut self, idx: usize, cx: &mut Context<Self>) {
        let mut skipped_dirty = 0usize;
        for i in ((idx + 1)..self.tabs.len()).rev() {
            let dirty = if i == self.active_tab {
                self.dirty
            } else {
                self.tabs[i].dirty
            };
            if dirty {
                skipped_dirty += 1;
            } else {
                self.force_close_tab_with(i, false, cx);
            }
        }
        if skipped_dirty > 0 {
            self.set_note(
                Some(format!("右侧有 {skipped_dirty} 个未保存标签页未关闭")),
                cx,
            );
        }
    }

    /// 窗口关闭拦截入口：若无未保存内容返回 `true` 放行，否则弹窗确认并返回 `false`。
    pub fn request_window_close(&mut self, cx: &mut Context<Self>) -> bool {
        if self.allow_window_close {
            return true;
        }
        let any_dirty = self.dirty
            || self
                .tabs
                .iter()
                .enumerate()
                .any(|(i, tab)| i != self.active_tab && tab.dirty);
        if !any_dirty {
            return true;
        }
        self.pending_close = Some(PendingClose::Window);
        cx.notify();
        false
    }

    pub(super) fn confirm_pending_close_save(&mut self, cx: &mut Context<Self>) {
        let Some(pending) = self.pending_close.take() else {
            return;
        };
        match pending {
            PendingClose::Tab(idx) => {
                if idx >= self.tabs.len() {
                    return;
                }
                let is_active = idx == self.active_tab;
                let (path, content) = if is_active {
                    (self.path.clone(), self.doc.to_markdown())
                } else {
                    (self.tabs[idx].path.clone(), self.tabs[idx].content.clone())
                };
                if let Some(path) = path {
                    cx.emit(EditorEvent::SaveSnapshot {
                        path: Some(path),
                        content,
                    });
                    self.force_close_tab(idx, cx);
                } else {
                    if !is_active {
                        self.switch_tab(idx, cx);
                    }
                    cx.emit(EditorEvent::SaveAsRequested);
                }
            }
            PendingClose::Window => {
                self.process_pending_window_save(cx);
                cx.notify();
                return;
            }
            PendingClose::DeleteFile(_) => {
                // 删除确认弹窗使用独立的确认按钮，不会走到这里
            }
        }
        cx.notify();
    }

    pub(super) fn confirm_pending_close_discard(&mut self, cx: &mut Context<Self>) {
        let Some(pending) = self.pending_close.take() else {
            return;
        };
        match pending {
            PendingClose::Tab(idx) => {
                self.force_close_tab(idx, cx);
            }
            PendingClose::Window => {
                self.allow_window_close = true;
                self.dirty = false;
                for tab in &mut self.tabs {
                    tab.dirty = false;
                }
                cx.emit(EditorEvent::CloseWindow);
            }
            PendingClose::DeleteFile(_) => {
                // 删除确认弹窗使用独立的确认按钮，不会走到这里
            }
        }
        cx.notify();
    }

    pub(super) fn cancel_pending_close(&mut self, cx: &mut Context<Self>) {
        self.pending_close = None;
        self.pending_window_close_after_save = false;
        cx.notify();
    }

    pub(super) fn process_pending_window_save(&mut self, cx: &mut Context<Self>) {
        let mut to_save: Vec<(PathBuf, String)> = Vec::new();
        let mut first_untitled: Option<usize> = None;
        for (i, tab) in self.tabs.iter().enumerate() {
            let (dirty, path, content) = if i == self.active_tab {
                (self.dirty, self.path.clone(), self.doc.to_markdown())
            } else {
                (tab.dirty, tab.path.clone(), tab.content.clone())
            };
            if dirty {
                if let Some(p) = path {
                    to_save.push((p, content));
                } else if first_untitled.is_none() {
                    first_untitled = Some(i);
                }
            }
        }
        if self.tabs.is_empty() && self.dirty {
            if let Some(p) = self.path.clone() {
                to_save.push((p, self.doc.to_markdown()));
            } else {
                first_untitled = Some(0);
            }
        }
        if let Some(idx) = first_untitled {
            self.pending_window_close_after_save = true;
            if !self.tabs.is_empty() && idx != self.active_tab {
                self.switch_tab(idx, cx);
            }
            cx.emit(EditorEvent::SaveAsRequested);
            return;
        }
        self.pending_window_close_after_save = false;
        self.allow_window_close = true;
        self.dirty = false;
        for tab in &mut self.tabs {
            tab.dirty = false;
        }
        cx.emit(EditorEvent::SaveAndCloseWindow(to_save));
    }

    /// 另存为弹窗完成回调（继续多标签关闭流程或用户取消时中止）。
    pub fn on_save_as_finished(&mut self, saved: bool, cx: &mut Context<Self>) {
        if !self.pending_window_close_after_save {
            return;
        }
        if !saved {
            self.pending_window_close_after_save = false;
            cx.notify();
            return;
        }
        self.process_pending_window_save(cx);
        cx.notify();
    }

    pub(super) fn copy_relative_path(&mut self, path: &Path, cx: &mut Context<Self>) {
        let rel = relative_display_path(path, self.workspace_dir.as_deref());
        cx.write_to_clipboard(ClipboardItem::new_string(rel.clone()));
        self.set_note(Some(format!("已复制相对路径：{rel}")), cx);
    }

    pub fn tabs(&self) -> &[TabSnapshot] {
        &self.tabs
    }

    pub fn active_tab(&self) -> usize {
        self.active_tab
    }

    pub fn workspace_files(&self) -> &[PathBuf] {
        &self.workspace_files
    }

    pub fn recents(&self) -> &[PathBuf] {
        &self.recents
    }

    pub fn workspace_dir_path(&self) -> Option<&Path> {
        self.workspace_dir.as_deref()
    }

    /// 导出当前编辑器完整会话快照（多标签 + 工作区 + 侧栏与预览开关状态）。
    ///
    /// 标签正文只在该标签会被存成草稿时才填充（见 [`session_draft_text`]），其余留空。
    /// app 层每 1.5 秒轮询一次本函数，这里不再整篇序列化当前文档、克隆撤销栈
    /// 与其余标签的全文——长文档长会话下那是一笔周期性的主线程开销。
    pub fn export_session(&self) -> UiSessionSnapshot {
        let mut tabs: Vec<UiSessionTab> = Vec::with_capacity(self.tabs.len().max(1));
        let current = |text: String| UiSessionTab {
            path: self.path.clone(),
            content: text,
            cursor: self.sel.head.min(self.doc.len_bytes()),
            scroll_y: f32::from(self.scroll_handle.offset().y),
            dirty: self.dirty,
        };
        if self.tabs.is_empty() {
            tabs.push(current(session_draft_text(
                self.dirty,
                self.path.as_deref(),
                !self.doc.is_empty(),
                || self.doc.to_markdown(),
            )));
        } else {
            for (i, tab) in self.tabs.iter().enumerate() {
                if i == self.active_tab {
                    tabs.push(current(session_draft_text(
                        self.dirty,
                        self.path.as_deref(),
                        !self.doc.is_empty(),
                        || self.doc.to_markdown(),
                    )));
                } else {
                    tabs.push(UiSessionTab {
                        path: tab.path.clone(),
                        content: session_draft_text(
                            tab.dirty,
                            tab.path.as_deref(),
                            !tab.content.is_empty(),
                            || tab.content.clone(),
                        ),
                        cursor: tab.cursor,
                        scroll_y: tab.scroll_y,
                        dirty: tab.dirty,
                    });
                }
            }
        }
        UiSessionSnapshot {
            tabs,
            active_tab: self.active_tab,
            workspace_dir: self.workspace_dir.clone(),
            sidebar_open: self.sidebar_open,
            sidebar_tab: self.sidebar_tab,
            preview_mode: self.preview_mode,
            source_mode: self.source_mode,
            expanded_folders: self.expanded_folders.iter().cloned().collect(),
            collapsed_headings: self.collapsed_outline_headings.iter().copied().collect(),
        }
    }

    /// 从持久化会话快照恢复多标签、工作区文件夹与面板状态。
    pub fn restore_session(
        &mut self,
        session: UiSessionSnapshot,
        workspace_files: Vec<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        self.sidebar_open = session.sidebar_open;
        self.sidebar_tab = session.sidebar_tab;
        self.preview_mode = session.preview_mode;
        self.source_mode = session.source_mode;
        let collapsed = session.collapsed_headings;
        self.expanded_folders.clear();
        for dir in session.expanded_folders {
            if dir.is_dir() {
                self.expanded_folders.insert(dir);
            }
        }
        if let Some(ws_dir) = session.workspace_dir
            && ws_dir.is_dir()
        {
            self.expanded_folders.insert(ws_dir.clone());
            self.workspace_dir = Some(ws_dir);
            self.workspace_files = workspace_files;
            self.workspace.show_tree = true;
        }
        if !session.tabs.is_empty() {
            self.tabs = session
                .tabs
                .into_iter()
                .map(|t| {
                    let mtime = Self::read_disk_mtime(t.path.as_deref());
                    TabSnapshot {
                        path: t.path,
                        content: t.content,
                        cursor: t.cursor,
                        dirty: t.dirty,
                        history: History::new(),
                        scroll_y: t.scroll_y,
                        disk_mtime: mtime,
                    }
                })
                .collect();
            let slot = session.active_tab.min(self.tabs.len() - 1);
            let target = self.tabs[slot].clone();
            self.set_document(target.path.as_deref(), &target.content, cx);
            self.disk_mtime = target
                .disk_mtime
                .or_else(|| Self::read_disk_mtime(target.path.as_deref()));
            self.sel = Selection::collapsed(target.cursor.min(self.doc.len_bytes()));
            self.dirty = target.dirty;
            self.active_tab = slot;
            self.tabs[slot].dirty = target.dirty;
            self.tabs[slot].cursor = self.sel.head;
            self.tabs[slot].scroll_y = target.scroll_y;
            self.sync_col();
            self.scroll_caret = false;
            self.scroll_handle
                .set_offset(point(px(0.), px(target.scroll_y)));
        }
        if !collapsed.is_empty() {
            self.collapsed_outline_headings = collapsed.into_iter().collect();
            self.fold_version += 1;
        }
        cx.notify();
    }
}

pub(super) fn relative_display_path(path: &Path, workspace_dir: Option<&Path>) -> String {
    if let Some(ws) = workspace_dir
        && let Ok(rel) = path.strip_prefix(ws)
    {
        let s = rel.to_string_lossy().replace('\\', "/");
        return if s.is_empty() { ".".to_string() } else { s };
    }
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().replace('\\', "/"))
}

/// 会话快照里某个标签的正文：只有会被存成草稿的标签才需要——有未保存修改，或者是
/// 非空的未命名文档（与 app 层 `build_session_state` 丢弃草稿的条件互为反面）。
/// 其余标签返回空串，不调用 `text`，省掉整篇复制。
pub(super) fn session_draft_text(
    dirty: bool,
    path: Option<&Path>,
    non_empty: bool,
    text: impl FnOnce() -> String,
) -> String {
    if dirty || (path.is_none() && non_empty) {
        text()
    } else {
        String::new()
    }
}

#[cfg(test)]
mod session_tests {
    use super::session_draft_text;
    use std::{cell::Cell, path::Path};

    #[test]
    fn draft_text_is_only_taken_for_tabs_that_keep_a_draft() {
        let calls = Cell::new(0);
        let text = || {
            calls.set(calls.get() + 1);
            "正文".to_string()
        };
        let named = Some(Path::new("/w/a.md"));
        // 已保存的命名文档（空或非空都一样）：不取正文
        assert_eq!(session_draft_text(false, named, true, text), "");
        assert_eq!(session_draft_text(false, named, false, text), "");
        assert_eq!(calls.get(), 0);
        // 有未保存修改的命名文档：取正文
        assert_eq!(session_draft_text(true, named, false, text), "正文");
        // 非空的未命名文档：取正文；空白的未命名文档不取
        assert_eq!(session_draft_text(false, None, true, text), "正文");
        assert_eq!(session_draft_text(false, None, false, text), "");
        assert_eq!(calls.get(), 2);
    }
}
