//! 工作区跨文件替换（搜索抽屉里的「替换」栏）。
//!
//! 流程分三步，中间必须经过用户确认——一次操作会改写多个文件：
//!
//! 1. **生成方案**（[`BlockPrototype::plan_workspace_replace`]）：后台对工作区里的每个文件
//!    算出新内容，只保留有替换的文件，显示「将在 N 个文件中替换 M 处」；
//! 2. **确认执行**（[`BlockPrototype::confirm_workspace_replace`]）：当前文档走可撤销的
//!    编辑命令（随自动保存落盘），其余文件通过 [`EditorEvent::ReplaceInFiles`] 交给
//!    app 层写回磁盘；
//! 3. **写回之后**（[`BlockPrototype::workspace_replace_written`]）：已在其他标签里打开的
//!    文件同步内存里的副本，刷新索引并重新搜索。
//!
//! 匹配与替换文本的规则复用 `nmd_engine`，与文档内的查找替换完全一致。

use super::*;

impl BlockPrototype {
    /// 显示或收起搜索抽屉里的替换栏；收起时放弃尚未确认的方案。
    pub(super) fn toggle_workspace_replace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.workspace_replace_open = !self.workspace_replace_open;
        self.workspace_replace_plan = None;
        self.workspace_replace_note = None;
        let focus = if self.workspace_replace_open {
            &self.workspace_replace_input
        } else {
            &self.workspace_search_input
        };
        focus.read(cx).focus(window);
        cx.notify();
    }

    /// 替换栏当前的查找词与替换词：查找词为空或正则无效时返回 `None`。
    pub(super) fn workspace_replace_terms(&self, cx: &App) -> Option<(String, String)> {
        let query = self.workspace_search_input.read(cx).content();
        let query = query.trim().to_string();
        if query.is_empty() || !nmd_engine::is_valid_regex(&query) {
            return None;
        }
        Some((query, self.workspace_replace_input.read(cx).content()))
    }

    /// 「全部替换」：后台算出每个文件的新内容，等用户确认后再执行。
    pub(super) fn plan_workspace_replace(&mut self, cx: &mut Context<Self>) {
        let Some((query, replacement)) = self.workspace_replace_terms(cx) else {
            return;
        };
        let opts = self.workspace_search_options();
        let files = self.workspace_files.clone();
        // 当前文档用内存里的最新文本（可能有未保存的修改）
        let current_path = self.path.clone();
        let current_text = self.doc.to_markdown();
        let (bg_query, bg_replacement) = (query.clone(), replacement.clone());
        let index = std::sync::Arc::clone(&self.workspace_index);
        cx.spawn(async move |view, cx| {
            let plan = cx
                .background_executor()
                .spawn(async move {
                    let mut sources = Vec::new();
                    for path in files {
                        let text = if current_path.as_deref() == Some(path.as_path()) {
                            Some(current_text.clone())
                        } else {
                            // 其余文件走会话内索引（按修改时间与大小判断是否需要重读）
                            std::sync::Mutex::lock(&index).ok().and_then(|mut index| {
                                index.get_or_load(&path).map(|entry| entry.text.clone())
                            })
                        };
                        if let Some(text) = text {
                            sources.push((path, text));
                        }
                    }
                    plan_replace(
                        sources
                            .iter()
                            .map(|(path, text)| (path.as_path(), text.as_str())),
                        &bg_query,
                        &bg_replacement,
                        &opts,
                    )
                })
                .await;
            let _ = view.update(cx, |this, cx| {
                this.workspace_replace_plan = (!plan.is_empty()).then_some(WorkspaceReplacePlan {
                    query,
                    replacement,
                    files: plan,
                });
                this.workspace_replace_note = None;
                cx.notify();
            });
        })
        .detach();
    }

    /// 放弃尚未确认的替换方案。
    pub(super) fn cancel_workspace_replace(&mut self, cx: &mut Context<Self>) {
        self.workspace_replace_plan = None;
        cx.notify();
    }

    /// 确认执行：当前文档走编辑命令（可撤销，随自动保存落盘），其余文件交给 app 层写回。
    pub(super) fn confirm_workspace_replace(&mut self, cx: &mut Context<Self>) {
        let Some(plan) = self.workspace_replace_plan.take() else {
            return;
        };
        let opts = self.workspace_search_options();
        let now = self.now();
        let mut writes = Vec::new();
        self.workspace_replace_local = (0, 0);
        for file in plan.files {
            if self.path.as_deref() == Some(file.path.as_path()) {
                // 内容就要被成批改写：先留一份底
                if file.count > 0
                    && let Some(path) = self.path.clone()
                {
                    cx.emit(EditorEvent::HistoryKeep {
                        path,
                        content: self.doc.to_markdown(),
                        source: SnapshotSource::Replace,
                    });
                }
                // 方案生成后文档可能又有编辑：对当前文本重新替换，次数以实际为准
                self.commit_mark();
                let count = nmd_engine::replace_all_with_search(
                    &mut self.doc,
                    &mut self.sel,
                    &mut self.history,
                    &plan.query,
                    &plan.replacement,
                    opts.clone(),
                    now,
                );
                if count > 0 {
                    self.workspace_replace_local = (1, count);
                }
            } else {
                writes.push(file);
            }
        }
        if self.workspace_replace_local.0 > 0 {
            self.mark_dirty(cx);
            self.schedule_autosave(cx);
            self.clamp_sel();
            self.sync_col();
        }
        self.workspace_replace_note = None;
        cx.emit(EditorEvent::SearchQuerySubmitted(plan.query.clone()));
        if writes.is_empty() {
            self.workspace_replace_written(&plan.query, &plan.replacement, Vec::new(), cx);
        } else {
            cx.emit(EditorEvent::ReplaceInFiles {
                query: plan.query,
                replacement: plan.replacement,
                files: writes,
            });
        }
        cx.notify();
    }

    /// app 层写回之后调用：同步其他标签里的副本、刷新索引与搜索结果，并给出结果提示。
    /// `results` 是每个写回文件的结果；当前文档里的替换在确认时已经完成。
    pub fn workspace_replace_written(
        &mut self,
        query: &str,
        replacement: &str,
        results: Vec<(ReplaceFilePlan, Result<(), String>)>,
        cx: &mut Context<Self>,
    ) {
        let opts = self.workspace_search_options();
        let mut done = std::mem::take(&mut self.workspace_replace_local);
        let mut failures = Vec::new();
        for (file, outcome) in results {
            let path = file.path;
            match outcome {
                Ok(()) => {
                    done = (done.0 + 1, done.1 + file.count);
                    let mtime = Self::read_disk_mtime(Some(&path));
                    sync_open_tabs(
                        &mut self.tabs,
                        self.active_tab,
                        &path,
                        query,
                        replacement,
                        &opts,
                        mtime,
                    );
                    if let Ok(mut index) = self.workspace_index.lock() {
                        index.invalidate(&path);
                    }
                }
                Err(err) => failures.push(format!(
                    "{}：{err}",
                    tabs_workspace::relative_display_path(&path, self.workspace_dir.as_deref())
                )),
            }
        }
        self.workspace_replace_note = Some(if done.0 == 0 {
            "没有可替换的内容".to_string()
        } else {
            let mut note = format!("已在 {} 个文件中替换 {} 处", done.0, done.1);
            if !failures.is_empty() {
                note.push_str(&format!(
                    "；{} 个文件写入失败：{}",
                    failures.len(),
                    failures.join("、")
                ));
            }
            note
        });
        // 文件内容变了：搜索结果与索引按新内容刷新
        self.sync_workspace_index();
        self.trigger_workspace_search(cx);
        cx.notify();
    }
}

/// 为一组文件算出替换方案：只保留有替换的文件，顺序与输入一致。
pub(super) fn plan_replace<'a>(
    files: impl IntoIterator<Item = (&'a Path, &'a str)>,
    query: &str,
    replacement: &str,
    opts: &nmd_engine::SearchOptions,
) -> Vec<ReplaceFilePlan> {
    files
        .into_iter()
        .filter_map(|(path, text)| {
            nmd_engine::replace_all_in_text(text, query, replacement, opts).map(
                |(new_text, count)| ReplaceFilePlan {
                    path: path.to_path_buf(),
                    text: new_text,
                    count,
                    before: text.len(),
                },
            )
        })
        .collect()
}

/// 磁盘上的文件被替换后，同步已在其他标签里打开的副本：对内存里的内容做同样的替换
/// （未保存的修改得以保留），并记下磁盘的新修改时间，免得切换过去时被当成外部修改。
/// 当前标签的快照是过期的（切换时才由当前文档重新生成），跳过。
fn sync_open_tabs(
    tabs: &mut [TabSnapshot],
    active: usize,
    path: &Path,
    query: &str,
    replacement: &str,
    opts: &nmd_engine::SearchOptions,
    mtime: Option<std::time::SystemTime>,
) {
    for (index, tab) in tabs.iter_mut().enumerate() {
        if index == active || tab.path.as_deref() != Some(path) {
            continue;
        }
        if let Some((text, _)) =
            nmd_engine::replace_all_in_text(&tab.content, query, replacement, opts)
        {
            tab.content = text;
        }
        tab.disk_mtime = mtime;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nmd_engine::History;

    fn opts() -> nmd_engine::SearchOptions {
        nmd_engine::SearchOptions::default()
    }

    #[test]
    fn plan_keeps_only_files_with_replacements() {
        let plan = plan_replace(
            [
                (Path::new("/w/a.md"), "甲 甲\n"),
                (Path::new("/w/b.md"), "没有命中\n"),
                (Path::new("/w/c.md"), "甲乙\n"),
            ],
            "甲",
            "丙",
            &opts(),
        );
        assert_eq!(
            plan.iter()
                .map(|f| (f.path.clone(), f.count))
                .collect::<Vec<_>>(),
            [(PathBuf::from("/w/a.md"), 2), (PathBuf::from("/w/c.md"), 1),]
        );
        assert_eq!(plan[0].text, "丙 丙\n");
        assert_eq!(plan[1].text, "丙乙\n");
    }

    #[test]
    fn open_tabs_take_the_same_replacements() {
        let snapshot = |path: &str, content: &str| TabSnapshot {
            path: Some(PathBuf::from(path)),
            content: content.to_string(),
            cursor: 0,
            dirty: false,
            history: History::new(),
            scroll_y: 0.0,
            disk_mtime: None,
        };
        let mut tabs = vec![
            snapshot("/w/a.md", "甲 甲\n"),
            snapshot("/w/b.md", "未保存的修改 甲\n"),
            snapshot("/w/c.md", "无关\n"),
        ];
        let mtime = std::time::SystemTime::UNIX_EPOCH;
        sync_open_tabs(
            &mut tabs,
            0,
            Path::new("/w/b.md"),
            "甲",
            "丙",
            &opts(),
            Some(mtime),
        );
        // 当前标签（0）的快照不动；b 的副本被替换并记下新的修改时间；c 不受影响
        assert_eq!(tabs[0].content, "甲 甲\n");
        assert_eq!(tabs[0].disk_mtime, None);
        assert_eq!(tabs[1].content, "未保存的修改 丙\n");
        assert_eq!(tabs[1].disk_mtime, Some(mtime));
        assert_eq!(tabs[2].content, "无关\n");
        assert_eq!(tabs[2].disk_mtime, None);
    }
}
