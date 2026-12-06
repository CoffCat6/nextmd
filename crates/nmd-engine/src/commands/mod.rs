//! 编辑命令（M1 W6-8：键盘命令状态机）。
//!
//! 命令 = 文档原语调用 + 逆操作入撤销栈 + 选区更新。所有移动命令
//! 按 `extend`（shift 按住）决定是否延伸选区。
//!
//! 跨块语义即 Markdown 语义：Enter 插入换行（列表/引用/代码块续行并
//! 自动补标记），块首 Backspace 删 `\n` 使相邻块自然合并——块结构由
//! 解析器自愈，命令层不感知块边界，只感知行与块类型。

mod editing;
mod formatting;
mod table;

pub use editing::{
    backspace, delete_forward, delete_range, enter, indent, indent_with, insert_smart_text,
    insert_text, insert_text_as, move_down, move_end, move_home, move_left, move_right, move_up,
    move_word_left, move_word_right, outdent, outdent_with, paste, replace_range, replace_range_as,
    select_all, selection_text, smart_backspace,
};
pub use formatting::{
    LinePrefixMode, duplicate_lines, insert_code_block, insert_link, insert_math_block,
    move_lines_down, move_lines_up, toggle_line_prefix, wrap_or_insert_pair, wrap_selection,
};
pub use table::{
    TableAlignment, parse_table_cell_spans, sanitize_table_cell_text, table_backspace,
    table_block_range, table_cell_caret_offset, table_cell_col_at, table_cell_editable_bounds,
    table_cell_editable_span, table_clear_cell, table_current_alignment, table_cursor_summary,
    table_delete_current_col, table_delete_current_row, table_delete_forward, table_delete_table,
    table_duplicate_row, table_enter, table_format, table_insert_col_left, table_insert_col_right,
    table_insert_grid, table_insert_row_above, table_insert_row_below, table_move_col_left,
    table_move_col_right, table_move_end, table_move_home, table_move_left, table_move_right,
    table_move_row_down, table_move_row_up, table_move_vertical_row, table_move_word_left,
    table_move_word_right, table_next_cell, table_paste, table_prev_cell, table_select_all,
    table_set_alignment, table_toggle_alignment,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::History;
    use crate::selection::Selection;
    use nmd_core::Document;

    fn t(ms: u64) -> std::time::Instant {
        std::time::Instant::now() + std::time::Duration::from_millis(ms)
    }

    #[test]
    fn typing_over_selection_replaces_it() {
        let mut doc = Document::from_markdown("甲乙丙");
        let mut hist = History::new();
        let mut sel = Selection {
            anchor: 0,
            head: 6, // "甲乙"
        };
        insert_text(&mut doc, &mut sel, &mut hist, "X", t(0));
        assert_eq!(doc.to_markdown(), "X丙");
        assert_eq!(sel, Selection::collapsed(1));
    }

    #[test]
    fn backspace_and_delete_forward_on_selection() {
        let mut doc = Document::from_markdown("甲乙丙");
        let mut hist = History::new();
        let mut sel = Selection { anchor: 0, head: 6 };
        delete_forward(&mut doc, &mut sel, &mut hist, t(0));
        assert_eq!(doc.to_markdown(), "丙");
        assert_eq!(sel, Selection::collapsed(0));
        // 撤销恢复
        hist.undo(&mut doc);
        assert_eq!(doc.to_markdown(), "甲乙丙");
    }

    #[test]
    fn selection_movement_extend_and_collapse() {
        let doc = Document::from_markdown("甲乙\n丙丁");
        let mut sel = Selection::collapsed(0);
        move_right(&doc, &mut sel, true);
        move_right(&doc, &mut sel, true);
        assert_eq!(sel.range(), 0..6);
        // 不按 shift：塌缩
        move_right(&doc, &mut sel, false);
        assert_eq!(sel, Selection::collapsed(7)); // 行尾 → 下一行行首
        // shift 反向：head 越过 anchor
        move_left(&doc, &mut sel, true);
        move_left(&doc, &mut sel, true);
        move_left(&doc, &mut sel, true);
        assert_eq!(sel.range(), 0..7);
        assert!(sel.is_reversed());
        select_all(&doc, &mut sel);
        assert_eq!(sel.range(), 0..doc.len_bytes());
    }

    #[test]
    fn word_movement() {
        let doc = Document::from_markdown("hello 世界x foo");
        // hello=0..5 ' '=5 世界=6..12 x=12..13 ' '=13 foo=14..17
        // UAX-29：拉丁词按词分界，汉字逐字分界
        let mut sel = Selection::collapsed(17);
        move_word_left(&doc, &mut sel, false);
        assert_eq!(sel.head, 14); // foo 首（跳过空格）
        move_word_left(&doc, &mut sel, false);
        assert_eq!(sel.head, 12); // x 首
        move_word_left(&doc, &mut sel, false);
        assert_eq!(sel.head, 9); // 界 首
        move_word_left(&doc, &mut sel, false);
        assert_eq!(sel.head, 6); // 世 首（跳过空格）
        move_word_right(&doc, &mut sel, false);
        assert_eq!(sel.head, 9);
        move_word_right(&doc, &mut sel, false);
        assert_eq!(sel.head, 12);
        move_word_right(&doc, &mut sel, false);
        assert_eq!(sel.head, 13); // x 尾
        move_word_right(&doc, &mut sel, false);
        assert_eq!(sel.head, 17); // 跳过空格到 foo 尾（文档末）
    }

    #[test]
    fn enter_continues_bullet_list() {
        let mut doc = Document::from_markdown("- 甲");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(5); // "- 甲" = 1+1+3
        enter(&mut doc, &mut sel, &mut hist, t(0));
        assert_eq!(doc.to_markdown(), "- 甲\n- ");
        assert_eq!(doc.block_count(), 2);
    }

    #[test]
    fn enter_on_empty_item_exits_list() {
        let mut doc = Document::from_markdown("- 甲\n- ");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(doc.len_bytes());
        enter(&mut doc, &mut sel, &mut hist, t(0));
        assert_eq!(doc.to_markdown(), "- 甲\n");
        assert_eq!(doc.block_count(), 1);
    }

    #[test]
    fn enter_continues_ordered_list_with_increment() {
        let mut doc = Document::from_markdown("1. 首项");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(doc.len_bytes());
        enter(&mut doc, &mut sel, &mut hist, t(0));
        assert_eq!(doc.to_markdown(), "1. 首项\n2. ");
    }

    #[test]
    fn enter_continues_task_as_unchecked() {
        let mut doc = Document::from_markdown("- [x] 已办");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(doc.len_bytes());
        enter(&mut doc, &mut sel, &mut hist, t(0));
        assert_eq!(doc.to_markdown(), "- [x] 已办\n- [ ] ");
    }

    #[test]
    fn enter_continues_quote_and_exits_on_empty_line() {
        let mut doc = Document::from_markdown("> 引言");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(doc.len_bytes());
        enter(&mut doc, &mut sel, &mut hist, t(0));
        assert_eq!(doc.to_markdown(), "> 引言\n> ");
        assert_eq!(doc.block_count(), 1);

        // 再按 Enter（行内容只有 ">"）→ 退出引用
        enter(&mut doc, &mut sel, &mut hist, t(100));
        assert_eq!(doc.to_markdown(), "> 引言\n");
        assert_eq!(doc.block_count(), 1);
    }

    #[test]
    fn enter_on_heading_returns_to_paragraph_body() {
        let mut doc = Document::from_markdown("## 标题");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(doc.len_bytes());
        enter(&mut doc, &mut sel, &mut hist, t(0));
        // 单换行：标题结束，光标落在段落体行首
        assert_eq!(doc.to_markdown(), "## 标题\n");
        insert_text(&mut doc, &mut sel, &mut hist, "正文", t(100));
        assert_eq!(doc.to_markdown(), "## 标题\n正文");
        assert_eq!(
            doc.blocks()
                .iter()
                .map(|b| b.kind.clone())
                .collect::<Vec<_>>(),
            vec![
                nmd_core::BlockKind::Heading { level: 2 },
                nmd_core::BlockKind::Paragraph
            ]
        );
    }

    #[test]
    fn wrap_selection_toggles_bold() {
        let mut doc = Document::from_markdown("甲乙丙");
        let mut hist = History::new();
        let mut sel = Selection { anchor: 0, head: 6 };
        wrap_selection(&mut doc, &mut sel, &mut hist, "**", "**", t(0));
        assert_eq!(doc.to_markdown(), "**甲乙**丙");
        assert_eq!(sel.range(), 2..8); // 包裹后的内容仍被选中
        // 再按一次 → 取消（间隔超过 800ms 成组窗 → 独立事务）
        wrap_selection(&mut doc, &mut sel, &mut hist, "**", "**", t(1000));
        assert_eq!(doc.to_markdown(), "甲乙丙");
        assert_eq!(sel.range(), 0..6);
        hist.undo(&mut doc);
        assert_eq!(doc.to_markdown(), "**甲乙**丙");
    }

    #[test]
    fn wrap_selection_noop_on_collapsed() {
        let mut doc = Document::from_markdown("甲乙");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(3);
        wrap_selection(&mut doc, &mut sel, &mut hist, "**", "**", t(0));
        assert_eq!(doc.to_markdown(), "甲乙");
    }

    #[test]
    fn paste_replaces_selection() {
        let mut doc = Document::from_markdown("甲乙\n丙丁");
        let mut hist = History::new();
        let mut sel = Selection { anchor: 0, head: 6 };
        paste(&mut doc, &mut sel, &mut hist, "XY", t(0));
        assert_eq!(doc.to_markdown(), "XY\n丙丁");
        // 粘贴含换行文本 → 结构由解析器派生
        paste(&mut doc, &mut sel, &mut hist, "\n\n新段", t(100));
        assert_eq!(doc.to_markdown(), "XY\n\n新段\n丙丁");
        doc.check_invariants();
    }

    #[test]
    fn enter_continues_nested_list_and_unindents() {
        let mut doc = Document::from_markdown("  - 子项");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(doc.len_bytes());
        enter(&mut doc, &mut sel, &mut hist, t(0));
        assert_eq!(doc.to_markdown(), "  - 子项\n  - ");

        // 在空子项按 Enter：反缩进 2 空格变为根项
        enter(&mut doc, &mut sel, &mut hist, t(100));
        assert_eq!(doc.to_markdown(), "  - 子项\n- ");

        // 再在空根项按 Enter：退出列表
        enter(&mut doc, &mut sel, &mut hist, t(200));
        assert_eq!(doc.to_markdown(), "  - 子项\n");
    }

    #[test]
    fn indent_and_outdent_list() {
        let mut doc = Document::from_markdown("- 项 1\n- 项 2");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(0);
        indent(&mut doc, &mut sel, &mut hist, t(0));
        assert_eq!(doc.to_markdown(), "  - 项 1\n- 项 2");
        assert_eq!(sel.head, 2);

        outdent(&mut doc, &mut sel, &mut hist, t(100));
        assert_eq!(doc.to_markdown(), "- 项 1\n- 项 2");
        assert_eq!(sel.head, 0);
    }

    #[test]
    fn table_tab_and_enter_navigation_and_mutations() {
        let mut doc = Document::from_markdown("| A | B |\n| --- | --- |\n| 1 | 2 |");
        let mut hist = History::new();
        // 光标置于表头第 1 格
        let mut sel = Selection::collapsed(2);
        assert!(table_next_cell(&mut doc, &mut sel, &mut hist, t(0)));
        assert_eq!(doc.text_slice(sel.range()), "B");

        // 再按 Tab 跳过分隔行到数据行第 1 格
        assert!(table_next_cell(&mut doc, &mut sel, &mut hist, t(100)));
        assert_eq!(doc.text_slice(sel.range()), "1");

        // Shift+Tab 退回表头第 2 格
        assert!(table_prev_cell(&mut doc, &mut sel));
        assert_eq!(doc.text_slice(sel.range()), "B");

        // 跳到末尾格并再次 Tab 自动增行
        assert!(table_next_cell(&mut doc, &mut sel, &mut hist, t(200)));
        assert!(table_next_cell(&mut doc, &mut sel, &mut hist, t(300)));
        assert_eq!(doc.text_slice(sel.range()), "2");
        assert!(table_next_cell(&mut doc, &mut sel, &mut hist, t(400)));
        assert_eq!(
            doc.to_markdown(),
            "| A | B |\n| --- | --- |\n| 1 | 2 |\n|   |   |"
        );

        // 在末尾空行按 Enter 退出表格
        enter(&mut doc, &mut sel, &mut hist, t(500));
        assert_eq!(doc.to_markdown(), "| A | B |\n| --- | --- |\n| 1 | 2 |\n\n");
        doc.check_invariants();
    }

    #[test]
    fn table_insert_and_delete_row_and_col() {
        let mut doc = Document::from_markdown("| A | B |\n| --- | --- |\n| 1 | 2 |");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(doc.line_start(2) + 2); // 第 1 列 "1"

        assert!(table_insert_col_right(&mut doc, &mut sel, &mut hist, t(0)));
        assert_eq!(
            doc.to_markdown(),
            "| A |   | B |\n| --- | --- | --- |\n| 1 |   | 2 |"
        );

        // 撤销原子恢复整列
        hist.undo(&mut doc);
        assert_eq!(doc.to_markdown(), "| A | B |\n| --- | --- |\n| 1 | 2 |");

        // 插入行并删除该行
        sel = Selection::collapsed(doc.line_start(2) + 2);
        assert!(table_insert_row_below(
            &mut doc,
            &mut sel,
            &mut hist,
            t(100)
        ));
        assert_eq!(
            doc.to_markdown(),
            "| A | B |\n| --- | --- |\n| 1 | 2 |\n|   |   |"
        );
        assert!(table_delete_current_row(
            &mut doc,
            &mut sel,
            &mut hist,
            t(200)
        ));
        assert_eq!(doc.to_markdown(), "| A | B |\n| --- | --- |\n| 1 | 2 |");

        // 删除第 1 列
        sel = Selection::collapsed(doc.line_start(2) + 2);
        assert!(table_delete_current_col(
            &mut doc,
            &mut sel,
            &mut hist,
            t(300)
        ));
        assert_eq!(doc.to_markdown(), "| B |\n| --- |\n| 2 |");
        doc.check_invariants();
    }

    #[test]
    fn table_alignment_updates_delimiter_row() {
        let mut doc = Document::from_markdown("| A | B |\n| --- | --- |\n| 1 | 2 |");
        let mut sel = Selection::collapsed(doc.line_start(2) + 6); // 第二列
        let mut hist = History::new();
        assert!(table_set_alignment(
            &mut doc,
            &mut sel,
            &mut hist,
            TableAlignment::Center,
            t(0)
        ));
        assert!(doc.text_slice(0..doc.len_bytes()).contains("| :---: |"));
        assert!(table_set_alignment(
            &mut doc,
            &mut sel,
            &mut hist,
            TableAlignment::Right,
            t(100)
        ));
        assert!(doc.text_slice(0..doc.len_bytes()).contains("| ---: |"));
        assert!(table_set_alignment(
            &mut doc,
            &mut sel,
            &mut hist,
            TableAlignment::Left,
            t(200)
        ));
        assert!(doc.text_slice(0..doc.len_bytes()).contains("| :--- |"));
    }

    #[test]
    fn indent_with_four_spaces_roundtrip() {
        let mut doc = Document::from_markdown("hello");
        let mut sel = Selection::collapsed(2);
        let mut hist = History::new();
        indent_with(&mut doc, &mut sel, &mut hist, 4, t(0));
        assert_eq!(doc.to_markdown(), "    hello");
        assert_eq!(sel.head, 6);
        outdent_with(&mut doc, &mut sel, &mut hist, 4, t(100));
        assert_eq!(doc.to_markdown(), "hello");
        assert_eq!(sel.head, 2);
    }

    #[test]
    fn wrap_or_insert_pair_handles_collapsed_and_toggle() {
        let mut doc = Document::from_markdown("hello");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(5);
        wrap_or_insert_pair(&mut doc, &mut sel, &mut hist, "`", "`", t(0));
        assert_eq!(doc.to_markdown(), "hello``");
        assert_eq!(sel.head, 6);

        // 再按一次空对自动剥离
        wrap_or_insert_pair(&mut doc, &mut sel, &mut hist, "`", "`", t(1000));
        assert_eq!(doc.to_markdown(), "hello");
        assert_eq!(sel.head, 5);
    }

    #[test]
    fn insert_link_adapts_to_selection_and_url() {
        let mut doc = Document::from_markdown("Rust https://rust-lang.org");
        let mut hist = History::new();
        let mut sel = Selection { anchor: 0, head: 4 };
        insert_link(&mut doc, &mut sel, &mut hist, t(0));
        assert_eq!(doc.to_markdown(), "[Rust](url) https://rust-lang.org");
        assert_eq!(doc.text_slice(sel.range()), "url");

        let mut doc2 = Document::from_markdown("https://example.com");
        let mut sel2 = Selection {
            anchor: 0,
            head: 19,
        };
        insert_link(&mut doc2, &mut sel2, &mut hist, t(1000));
        assert_eq!(doc2.to_markdown(), "[](https://example.com)");
        assert_eq!(sel2.head, 1);
    }

    #[test]
    fn toggle_line_prefix_formats_and_strips_atomically() {
        let mut doc = Document::from_markdown("第一行\n第二行");
        let mut hist = History::new();
        let mut sel = Selection {
            anchor: 0,
            head: doc.len_bytes(),
        };

        toggle_line_prefix(&mut doc, &mut sel, &mut hist, LinePrefixMode::Ordered, t(0));
        assert_eq!(doc.to_markdown(), "1. 第一行\n2. 第二行");

        toggle_line_prefix(&mut doc, &mut sel, &mut hist, LinePrefixMode::Task, t(1000));
        assert_eq!(doc.to_markdown(), "- [ ] 第一行\n- [ ] 第二行");

        toggle_line_prefix(&mut doc, &mut sel, &mut hist, LinePrefixMode::Task, t(2000));
        assert_eq!(doc.to_markdown(), "第一行\n第二行");

        toggle_line_prefix(
            &mut doc,
            &mut sel,
            &mut hist,
            LinePrefixMode::Quote,
            t(3000),
        );
        assert_eq!(doc.to_markdown(), "> 第一行\n> 第二行");
    }

    #[test]
    fn move_lines_and_duplicate_preserve_relative_caret() {
        let mut doc = Document::from_markdown("alpha\nbeta\ngamma");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(8); // "be|ta"

        assert!(move_lines_up(&mut doc, &mut sel, &mut hist, t(0)));
        assert_eq!(doc.to_markdown(), "beta\nalpha\ngamma");
        assert_eq!(sel.head, 2);

        assert!(move_lines_down(&mut doc, &mut sel, &mut hist, t(1000)));
        assert_eq!(doc.to_markdown(), "alpha\nbeta\ngamma");
        assert_eq!(sel.head, 8);

        duplicate_lines(&mut doc, &mut sel, &mut hist, t(2000));
        assert_eq!(doc.to_markdown(), "alpha\nbeta\nbeta\ngamma");
        assert_eq!(doc.line_of(sel.head), 2);
    }

    #[test]
    fn smart_pair_inserts_skips_wraps_and_deletes_pairs() {
        let mut doc = Document::from_markdown("");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(0);

        // 自动补全中文括号并将光标置于中间
        insert_smart_text(&mut doc, &mut sel, &mut hist, "「", t(0));
        assert_eq!(doc.to_markdown(), "「」");
        assert_eq!(sel.head, "「".len());

        // 空配对内 Backspace 一并删除左右括号
        smart_backspace(&mut doc, &mut sel, &mut hist, t(100));
        assert_eq!(doc.to_markdown(), "");
        assert_eq!(sel.head, 0);

        // 英文括号输入内容后按右括号跳过
        insert_smart_text(&mut doc, &mut sel, &mut hist, "(", t(200));
        insert_smart_text(&mut doc, &mut sel, &mut hist, "x", t(300));
        insert_smart_text(&mut doc, &mut sel, &mut hist, ")", t(400));
        assert_eq!(doc.to_markdown(), "(x)");
        assert_eq!(sel.head, 3);

        // 单词内单引号不自动补全（如 don't）
        insert_smart_text(&mut doc, &mut sel, &mut hist, " don", t(500));
        insert_smart_text(&mut doc, &mut sel, &mut hist, "'", t(600));
        insert_smart_text(&mut doc, &mut sel, &mut hist, "t", t(700));
        assert_eq!(doc.to_markdown(), "(x) don't");

        // 选中文本按 `$` 或 `*` 直接包裹
        sel = Selection { anchor: 1, head: 2 }; // 选中 x
        insert_smart_text(&mut doc, &mut sel, &mut hist, "$", t(800));
        assert_eq!(doc.to_markdown(), "($x$) don't");
    }

    #[test]
    fn table_format_and_insert_grid() {
        let mut doc = Document::from_markdown("| A | 名称 |\n| :--- | ---: |\n| 1234 | 甲 |");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(2);
        assert!(table_format(&mut doc, &mut sel, &mut hist, t(0)));
        assert_eq!(
            doc.to_markdown(),
            "| A    | 名称 |\n| :--- | ---: |\n| 1234 | 甲   |"
        );

        let mut doc2 = Document::from_markdown("");
        let mut sel2 = Selection::collapsed(0);
        table_insert_grid(&mut doc2, &mut sel2, &mut hist, 2, 3, t(100));
        assert_eq!(
            doc2.to_markdown(),
            "| 列 1 | 列 2 | 列 3 |\n| --- | --- | --- |\n|    |    |    |"
        );
        assert_eq!(sel2.head, 2);
    }

    #[test]
    fn table_insert_above_left_move_duplicate_clear_and_delete() {
        let mut doc = Document::from_markdown("| A | B |\n| :--- | ---: |\n| 1 | 2 |\n| 3 | 4 |");
        let mut hist = History::new();
        // 第二行第 1 列 ("3")
        let row3_col0 = doc.line_start(3) + 2;
        let mut sel = Selection::collapsed(row3_col0);

        // 上方插入行
        assert!(table_insert_row_above(&mut doc, &mut sel, &mut hist, t(0)));
        assert_eq!(
            doc.to_markdown(),
            "| A | B |\n| :--- | ---: |\n| 1 | 2 |\n|   |   |\n| 3 | 4 |"
        );
        assert_eq!(doc.line_of(sel.head), 3);

        // 撤销恢复
        hist.undo(&mut doc);
        assert_eq!(
            doc.to_markdown(),
            "| A | B |\n| :--- | ---: |\n| 1 | 2 |\n| 3 | 4 |"
        );

        // 在第 2 列左侧插入列
        sel = Selection::collapsed(doc.line_start(2) + 6); // "2"
        assert!(table_insert_col_left(&mut doc, &mut sel, &mut hist, t(100)));
        assert_eq!(
            doc.to_markdown(),
            "| A |   | B |\n| :--- | --- | ---: |\n| 1 |   | 2 |\n| 3 |   | 4 |"
        );

        // 左移新增列到第 0 列
        assert!(table_move_col_left(&mut doc, &mut sel, &mut hist, t(200)));
        assert_eq!(
            doc.to_markdown(),
            "|   | A | B |\n| --- | :--- | ---: |\n|   | 1 | 2 |\n|   | 3 | 4 |"
        );
        // 右移回来
        assert!(table_move_col_right(&mut doc, &mut sel, &mut hist, t(250)));
        assert_eq!(
            doc.to_markdown(),
            "| A |   | B |\n| :--- | --- | ---: |\n| 1 |   | 2 |\n| 3 |   | 4 |"
        );
        // 删掉新增列
        assert!(table_delete_current_col(
            &mut doc,
            &mut sel,
            &mut hist,
            t(300)
        ));
        assert_eq!(
            doc.to_markdown(),
            "| A | B |\n| :--- | ---: |\n| 1 | 2 |\n| 3 | 4 |"
        );

        // 数据行上移与下移（不可跨分隔行进表头）
        sel = Selection::collapsed(doc.line_start(3) + 2); // "3"
        assert!(table_move_row_up(&mut doc, &mut sel, &mut hist, t(400)));
        assert_eq!(
            doc.to_markdown(),
            "| A | B |\n| :--- | ---: |\n| 3 | 4 |\n| 1 | 2 |"
        );
        // 已经在首条数据行：不能再上移跨过分隔行
        assert!(!move_lines_up(&mut doc, &mut sel, &mut hist, t(450)));

        // 下移回原位
        assert!(table_move_row_down(&mut doc, &mut sel, &mut hist, t(500)));
        assert_eq!(
            doc.to_markdown(),
            "| A | B |\n| :--- | ---: |\n| 1 | 2 |\n| 3 | 4 |"
        );

        // 复制当前行
        assert!(table_duplicate_row(&mut doc, &mut sel, &mut hist, t(600)));
        assert_eq!(
            doc.to_markdown(),
            "| A | B |\n| :--- | ---: |\n| 1 | 2 |\n| 3 | 4 |\n| 3 | 4 |"
        );

        // 清空单元格
        assert!(table_clear_cell(&mut doc, &mut sel, &mut hist, t(700)));
        assert_eq!(
            doc.to_markdown(),
            "| A | B |\n| :--- | ---: |\n| 1 | 2 |\n| 3 | 4 |\n|  | 4 |"
        );

        // 切换对齐状态（含恢复默认）
        assert_eq!(
            table_current_alignment(&doc, doc.line_start(2) + 2),
            Some(TableAlignment::Left)
        );
        sel = Selection::collapsed(doc.line_start(2) + 2);
        assert!(table_toggle_alignment(
            &mut doc,
            &mut sel,
            &mut hist,
            TableAlignment::Left,
            t(800)
        ));
        assert_eq!(
            table_current_alignment(&doc, sel.head),
            Some(TableAlignment::None)
        );

        // 删除整张表格
        assert!(table_delete_table(&mut doc, &mut sel, &mut hist, t(900)));
        assert_eq!(doc.to_markdown(), "");
        doc.check_invariants();
    }

    #[test]
    fn table_navigation_pipe_protection_select_all_and_tsv_paste() {
        let mut doc = Document::from_markdown(
            "| 姓名 | 个人简介很长的一段文字 |\n| --- | --- |\n| 张三 | 简短 |",
        );
        let mut hist = History::new();

        // 竖向移动严格保持逻辑列（不因第一行第二列更长而漂移列）
        let row0_col1 = doc.to_markdown().find("个人简介").unwrap();
        let mut sel = Selection::collapsed(row0_col1); // 第 0 行第 2 列
        assert_eq!(table_cursor_summary(&doc, sel.head), Some((1, 2, 2, 2)));
        assert!(table_move_vertical_row(&doc, &mut sel, 1, false));
        assert_eq!(table_cursor_summary(&doc, sel.head), Some((2, 2, 2, 2)));
        assert_eq!(doc.line_of(sel.head), 2);
        assert_eq!(
            table_cell_col_at(
                &doc.text_slice(doc.line_start(2)..doc.line_end(2)),
                sel.head - doc.line_start(2)
            ),
            Some(1)
        );

        // Home / End 停留在当前单元格内部
        assert!(table_move_home(&doc, &mut sel, false));
        let (cs, ce) = table_cell_editable_bounds(&doc, sel.head).unwrap();
        assert_eq!(sel.head, cs);
        assert!(table_move_end(&doc, &mut sel, false));
        assert_eq!(sel.head, ce);

        // 在单元格开头 Backspace 不会删坏 '|' 边框
        sel = Selection::collapsed(cs);
        assert!(table_backspace(&mut doc, &mut sel, &mut hist, t(0)));
        assert_eq!(
            doc.to_markdown(),
            "| 姓名 | 个人简介很长的一段文字 |\n| --- | --- |\n| 张三 | 简短 |"
        );

        // 渐进式全选：单元格 -> 整表 -> false（整篇文档）
        sel = Selection::collapsed(cs + 1);
        assert!(table_select_all(&doc, &mut sel));
        assert_eq!(sel.range(), cs..ce);
        assert!(table_select_all(&doc, &mut sel));
        assert_eq!(sel.range(), 0..doc.len_bytes());
        assert!(!table_select_all(&doc, &mut sel));

        // 单格多行含 `|` 粘贴自动清洗
        sel = Selection::collapsed(cs);
        assert!(table_paste(
            &mut doc,
            &mut sel,
            &mut hist,
            "第一行\n含|竖线",
            t(100)
        ));
        assert!(doc.to_markdown().contains("第一行 含\\|竖线"));

        // TSV 多行多列粘贴自动扩充列数与行数
        let mut doc_grid = Document::from_markdown("| C1 | C2 |\n| --- | --- |\n| a | b |");
        let mut sel_grid = Selection::collapsed(doc_grid.line_start(2) + 2); // 第 2 行第 0 列
        assert!(table_paste(
            &mut doc_grid,
            &mut sel_grid,
            &mut hist,
            "x1\tx2\tx3\ny1\ty2\ty3\n",
            t(200)
        ));
        assert_eq!(
            doc_grid.to_markdown(),
            "| C1 | C2 |   |\n| --- | --- | --- |\n| x1 | x2 | x3 |\n| y1 | y2 | y3 |"
        );
        doc_grid.check_invariants();
    }

    #[test]
    fn math_block_insert_and_enter_auto_close() {
        let mut doc = Document::from_markdown("正文");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(doc.len_bytes());
        insert_math_block(&mut doc, &mut sel, &mut hist, t(0));
        assert_eq!(doc.to_markdown(), "正文\n$$\n\n$$");
        assert_eq!(sel.head, "正文\n$$\n".len());
        doc.check_invariants();

        // 在独立 `$$` 行按 Enter 自动补全闭合围栏并将光标停在公式行
        let mut doc2 = Document::from_markdown("$$");
        let mut hist2 = History::new();
        let mut sel2 = Selection::collapsed(2);
        enter(&mut doc2, &mut sel2, &mut hist2, t(10));
        assert_eq!(doc2.to_markdown(), "$$\n\n$$");
        assert_eq!(sel2.head, 3);
        // 在已闭合数学块内继续按 Enter 只换行，不重复插 `$$`
        enter(&mut doc2, &mut sel2, &mut hist2, t(20));
        assert_eq!(doc2.to_markdown(), "$$\n\n\n$$");
        doc2.check_invariants();
    }
}
