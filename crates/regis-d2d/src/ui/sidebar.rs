use super::{
    primitives::{FontStyle, Painter, row_range},
    *,
};
use crate::{IconKind, Rect, Result};
use std::cell::RefCell;

thread_local! {
    static TREE_ROWS: RefCell<TreeRows> = RefCell::new(TreeRows::default());
}

#[derive(Default)]
struct TreeRows {
    structure: Vec<(usize, bool, bool)>,
    labels: Vec<String>,
    filter: String,
    pro_mode: bool,
    rows: Vec<usize>,
}
impl TreeRows {
    fn get(&mut self, state: &UiState) -> &[usize] {
        // No model revision is available here; compare snapshots without allocating.
        let filtered = !state.tree_filter.trim().is_empty();
        let unchanged = self.filter == state.tree_filter
            && self.pro_mode == state.pro_mode
            && self.structure.len() == state.tree_nodes.len()
            && self
                .structure
                .iter()
                .zip(&state.tree_nodes)
                .all(|(key, node)| *key == (node.depth, node.expanded, node.pro_only))
            && (!filtered
                || self
                    .labels
                    .iter()
                    .zip(&state.tree_nodes)
                    .all(|(label, node)| *label == node.label));
        if !unchanged {
            self.rows = state.visible_tree();
            self.structure = state
                .tree_nodes
                .iter()
                .map(|node| (node.depth, node.expanded, node.pro_only))
                .collect();
            self.labels = if filtered {
                state
                    .tree_nodes
                    .iter()
                    .map(|node| node.label.clone())
                    .collect()
            } else {
                Vec::new()
            };
            self.filter.clone_from(&state.tree_filter);
            self.pro_mode = state.pro_mode;
        }
        &self.rows
    }
}
pub(crate) fn tree_empty_message(filter: &str) -> (&'static str, &'static str) {
    if filter.trim().is_empty() {
        ("尚无可显示的键", "请等待加载完成，或刷新当前视图。")
    } else {
        ("没有匹配的键", "试试其他键名，或清除上方筛选。")
    }
}

pub(crate) fn draw(p: &mut Painter<'_, '_>, r: Rect) -> Result<()> {
    p.ctx.fill_rect(r, p.palette.base);
    let (seg_bar, r) = r.split_top(38.0);
    p.segmented_tabs(
        Rect::new(
            seg_bar.x + 8.0,
            seg_bar.y + 6.0,
            (seg_bar.width - 16.0).max(0.0),
            28.0,
        ),
        &["注册表树", "按应用"],
        usize::from(p.state.sidebar_mode == SidebarMode::ByApp),
        false,
        |i| {
            HitTarget::SidebarMode(if i == 0 {
                SidebarMode::RegistryTree
            } else {
                SidebarMode::ByApp
            })
        },
    )?;
    if p.state.sidebar_mode == SidebarMode::ByApp {
        return super::app_filter_view::draw_sidebar(p, r);
    }
    let heading = Rect::new(r.x + 14.0, r.y + 6.0, r.width - 52.0, 30.0);
    p.hit(heading, HitTarget::ToggleBookmarks);
    p.focus_ring(heading, &HitTarget::ToggleBookmarks);
    p.text(
        if p.state.bookmarks_collapsed {
            "▸ 书签"
        } else {
            "▾ 书签"
        },
        heading,
        FontStyle::Semibold(12.0),
        p.palette.tx2,
    )?;
    p.icon_button(
        Rect::new(r.right() - 36.0, r.y + 8.0, 26.0, 26.0),
        IconKind::Plus,
        HitTarget::ToggleBookmark,
        true,
    )?;
    let bookmark_h = if p.state.bookmarks_collapsed {
        0.0
    } else {
        (p.state.bookmarks.len() as f32 * 32.0).min(96.0)
    };
    let bookmarks = Rect::new(r.x + 6.0, r.y + 36.0, r.width - 12.0, bookmark_h);
    let offset = p.scroll(
        bookmarks,
        ScrollArea::Bookmarks,
        p.state.bookmarks_scroll,
        p.state.bookmarks.len() as f32 * 32.0,
    );
    p.clipped(bookmarks, |p| {
        for i in row_range(p.state.bookmarks.len(), offset, bookmarks.height, 32.0) {
            let b = &p.state.bookmarks[i];
            let row = Rect::new(
                bookmarks.x,
                bookmarks.y + i as f32 * 32.0 - offset,
                bookmarks.width,
                32.0,
            );
            let selected = b.path.eq_ignore_ascii_case(p.state.path());
            p.row_background(row, &HitTarget::Bookmark(i), selected, 4.0);
            p.focus_ring(row, &HitTarget::Bookmark(i));
            p.ctx.draw_icon(
                IconKind::StarFilled,
                Rect::new(row.x + 8.0, row.y + 9.0, 14.0, 14.0),
                if selected {
                    p.selected_ink(p.palette.tx2)
                } else {
                    p.palette.tx3
                },
            )?;
            p.text(
                &b.label,
                Rect::new(row.x + 32.0, row.y, row.width - 78.0, 32.0),
                FontStyle::Sans(13.0),
                if selected {
                    p.selected_ink(p.palette.tx)
                } else {
                    p.palette.tx
                },
            )?;
            p.text(
                super::presentation::hive_label(&b.path),
                Rect::new(row.right() - 40.0, row.y, 36.0, 32.0),
                FontStyle::MonoSemibold(10.0),
                if selected {
                    p.selected_ink(p.palette.tx2)
                } else {
                    p.palette.tx3
                },
            )?;
            p.hit(row, HitTarget::Bookmark(i));
        }
        Ok(())
    })?;
    let title_y = bookmarks.bottom() + 6.0;
    p.text(
        "注册表",
        Rect::new(r.x + 14.0, title_y, r.width - 28.0, 30.0),
        FontStyle::Semibold(12.0),
        p.palette.tx2,
    )?;
    p.input(
        Rect::new(r.x + 8.0, title_y + 34.0, r.width - 16.0, 30.0),
        &p.state.tree_filter,
        "筛选键名",
        TextFocus::TreeFilter,
    )?;
    let tree = Rect::new(
        r.x + 6.0,
        title_y + 70.0,
        r.width - 12.0,
        (r.bottom() - title_y - 78.0).max(0.0),
    );
    TREE_ROWS.with_borrow_mut(|cache| {
        let rows = cache.get(p.state);
        let offset = p.scroll(
            tree,
            ScrollArea::Tree,
            p.state.tree_scroll,
            rows.len() as f32 * 30.0,
        );
        p.clipped(tree, |p| {
            if rows.is_empty() {
                let (title, hint) = tree_empty_message(&p.state.tree_filter);
                return super::empty_state::draw(p, tree, IconKind::Folder, title, hint, None);
            }
            for pos in row_range(rows.len(), offset, tree.height, 30.0) {
                let i = rows[pos];
                let n = &p.state.tree_nodes[i];
                let row = Rect::new(
                    tree.x,
                    tree.y + pos as f32 * 30.0 - offset,
                    tree.width,
                    30.0,
                );
                let selected = n.path == p.state.path();
                p.row_background(row, &HitTarget::Tree(i), selected, 4.0);
                p.hit(row, HitTarget::Tree(i));
                p.focus_ring(row, &HitTarget::Tree(i));
                let indent = (n.depth as f32 * 14.0).min((row.width - 130.0).max(0.0));
                let x = row.x + 4.0 + indent;
                let arrow = Rect::new(x, row.y + 9.0, 12.0, 12.0);
                if n.expandable() {
                    p.hit(Rect::new(x, row.y, 16.0, 30.0), HitTarget::ExpandTree(i));
                }
                if n.children_state == LoadState::Loading {
                    p.spinner(arrow);
                } else if n.expandable() {
                    p.ctx.draw_icon(
                        if n.expanded {
                            IconKind::ChevronDown
                        } else {
                            IconKind::ChevronRight
                        },
                        arrow.inset(2.0),
                        p.palette.tx2,
                    )?;
                }
                let link = p.state.tree_links.get(&n.path);
                let color =
                    if selected && p.state.theme_mode == crate::theme::ThemeMode::HighContrast {
                        p.palette.on_ac
                    } else if n.restricted {
                        p.palette.tx3
                    } else if matches!(n.children_state, LoadState::Error(_)) {
                        p.palette.bad
                    } else if selected {
                        p.palette.ac
                    } else {
                        p.palette.tx2
                    };
                let icon = if n.restricted {
                    IconKind::Lock
                } else if link.is_some() {
                    IconKind::SymbolicLink
                } else if n.expanded || selected {
                    IconKind::FolderOpen
                } else {
                    IconKind::Folder
                };
                p.ctx
                    .draw_icon(icon, Rect::new(x + 18.0, row.y + 7.5, 15.0, 15.0), color)?;
                let suffix = if let Some(target) = link {
                    format!("→ {target}")
                } else if n.child_count > 0 {
                    n.child_count.to_string()
                } else {
                    String::new()
                };
                let suffix_w = p.width(&suffix, FontStyle::Mono(11.0))?.min(92.0);
                p.text(
                    &n.label,
                    Rect::new(
                        x + 39.0,
                        row.y,
                        (row.right() - x - 47.0 - suffix_w).max(0.0),
                        30.0,
                    ),
                    if n.depth == 0 {
                        FontStyle::Semibold(13.0)
                    } else {
                        FontStyle::Sans(13.0)
                    },
                    if selected {
                        p.selected_ink(p.palette.tx)
                    } else if n.restricted {
                        p.palette.tx3
                    } else {
                        p.palette.tx
                    },
                )?;
                p.text(
                    &suffix,
                    Rect::new(row.right() - suffix_w - 6.0, row.y, suffix_w, 30.0),
                    FontStyle::Mono(11.0),
                    if selected {
                        p.selected_ink(p.palette.tx3)
                    } else {
                        p.palette.tx3
                    },
                )?;
            }
            Ok(())
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round1b_tree_cache_tracks_in_place_changes() {
        let mut s = UiState {
            tree_nodes: vec![
                TreeNode::new("HKCU", 0, 2),
                TreeNode::new("HKCU\\Alpha", 1, 0),
                TreeNode::new("HKCU\\隐藏", 1, 0),
            ],
            ..UiState::default()
        };
        let mut cache = TreeRows::default();
        assert_eq!(cache.get(&s), s.visible_tree());
        s.tree_nodes[0].expanded = true;
        assert_eq!(cache.get(&s), [0, 1, 2]);
        s.tree_nodes[2].pro_only = true;
        assert_eq!(cache.get(&s), [0, 1]);
        s.pro_mode = true;
        s.tree_filter = "隐藏".into();
        assert_eq!(cache.get(&s), [0, 2]);
        s.tree_nodes[2].label = "Beta".into();
        assert_eq!(cache.get(&s), s.visible_tree());
        s.tree_filter.clear();
        s.tree_nodes.swap(1, 2);
        assert_eq!(cache.get(&s), s.visible_tree());
    }

    #[test]
    fn round1b_large_tree_reuses_row_storage() {
        let mut s = UiState {
            tree_nodes: (0..50_000)
                .map(|i| TreeNode::new(format!("Key{i:05}"), 0, 0))
                .collect(),
            ..UiState::default()
        };
        let mut cache = TreeRows::default();
        let ptr = cache.get(&s).as_ptr();
        let start = std::time::Instant::now();
        for i in 0..100 {
            s.tree_scroll = i as f32 * 3000.0;
            let rows = cache.get(&s);
            assert_eq!(rows.as_ptr(), ptr);
            assert_eq!(rows.len(), 50_000);
            assert!(row_range(rows.len(), s.tree_scroll, 600.0, 30.0).len() <= 21);
        }
        eprintln!("50k tree: 100 warm index validations {:?}", start.elapsed());
    }
}
