use crate::theme::*;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

impl Point {
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Size {
    pub width: f32,
    pub height: f32,
}

impl Size {
    pub const fn new(width: f32, height: f32) -> Self {
        Self { width, height }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Insets {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl Insets {
    pub const fn new(left: f32, top: f32, right: f32, bottom: f32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }
    pub const fn uniform(value: f32) -> Self {
        Self::new(value, value, value, value)
    }
}

impl From<f32> for Insets {
    fn from(value: f32) -> Self {
        Self::uniform(value)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }
    pub const fn from_size(size: Size) -> Self {
        Self::new(0.0, 0.0, size.width, size.height)
    }
    pub const fn right(self) -> f32 {
        self.x + self.width
    }
    pub const fn bottom(self) -> f32 {
        self.y + self.height
    }
    pub const fn size(self) -> Size {
        Size::new(self.width, self.height)
    }
    pub fn center(self) -> Point {
        Point::new(self.x + self.width / 2.0, self.y + self.height / 2.0)
    }

    /// Half-open edges keep neighboring hit regions disjoint.
    pub fn contains(self, point: Point) -> bool {
        point.x >= self.x && point.x < self.right() && point.y >= self.y && point.y < self.bottom()
    }

    pub fn inset(self, insets: impl Into<Insets>) -> Self {
        let i = insets.into();
        Self::new(
            self.x + i.left,
            self.y + i.top,
            (self.width - i.left - i.right).max(0.0),
            (self.height - i.top - i.bottom).max(0.0),
        )
    }

    /// Returns (requested strip, remainder), including for bottom/right splits.
    pub fn split_top(self, height: f32) -> (Self, Self) {
        let h = height.clamp(0.0, self.height);
        (
            Self::new(self.x, self.y, self.width, h),
            Self::new(self.x, self.y + h, self.width, self.height - h),
        )
    }
    pub fn split_bottom(self, height: f32) -> (Self, Self) {
        let h = height.clamp(0.0, self.height);
        (
            Self::new(self.x, self.bottom() - h, self.width, h),
            Self::new(self.x, self.y, self.width, self.height - h),
        )
    }
    pub fn split_left(self, width: f32) -> (Self, Self) {
        let w = width.clamp(0.0, self.width);
        (
            Self::new(self.x, self.y, w, self.height),
            Self::new(self.x + w, self.y, self.width - w, self.height),
        )
    }
    pub fn split_right(self, width: f32) -> (Self, Self) {
        let w = width.clamp(0.0, self.width);
        (
            Self::new(self.right() - w, self.y, w, self.height),
            Self::new(self.x, self.y, self.width - w, self.height),
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WorkspaceOptions {
    pub left_open: bool,
    pub left_width: f32,
    pub right_open: bool,
    pub right_width: f32,
    pub clipboard_banner_open: bool,
    pub dock_open: bool,
    pub dock_height: f32,
}

impl Default for WorkspaceOptions {
    fn default() -> Self {
        Self {
            left_open: true,
            left_width: LEFT_DEFAULT_W,
            right_open: true,
            right_width: RIGHT_DEFAULT_W,
            clipboard_banner_open: false,
            dock_open: false,
            dock_height: DOCK_DEFAULT_H,
        }
    }
}

pub const NARROW_WIDTH: f32 = 1200.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WorkspaceLayout {
    pub bounds: Rect,
    pub right_is_drawer: bool,
    pub right_drawer_backdrop: Rect,
    pub topbar: Rect,
    pub clipboard_banner: Rect,
    pub workspace: Rect,
    pub statusbar: Rect,
    pub left: Rect,
    pub left_splitter: Rect,
    pub left_splitter_hit: Rect,
    pub center: Rect,
    pub right_splitter: Rect,
    pub right_splitter_hit: Rect,
    pub right: Rect,
    pub tabbar: Rect,
    pub pathbar: Rect,
    pub meta: Rect,
    pub table: Rect,
    pub table_header: Rect,
    pub table_body: Rect,
    pub dock: Rect,
    pub dock_splitter_hit: Rect,
    pub dock_header: Rect,
    pub dock_body: Rect,
    pub sidebar_header: Rect,
    pub sidebar_body: Rect,
    pub right_mode_bar: Rect,
    pub inspector_header: Rect,
    pub inspector_body: Rect,
}

impl WorkspaceLayout {
    pub fn new(size: Size, options: WorkspaceOptions) -> Self {
        let bounds = Rect::from_size(size);
        let (topbar, rest) = bounds.split_top(TOPBAR_H);
        let (pathbar, rest) = rest.split_top(PATHBAR_H);
        let (statusbar, rest) = rest.split_bottom(STATUSBAR_H);
        let (clipboard_banner, workspace) = rest.split_top(if options.clipboard_banner_open {
            CLIPBOARD_BANNER_H
        } else {
            0.0
        });
        let left_w = if options.left_open {
            options.left_width.clamp(LEFT_MIN_W, LEFT_MAX_W)
        } else {
            0.0
        };
        let right_is_drawer = size.width < NARROW_WIDTH;
        let right_w = if options.right_open && !right_is_drawer {
            options.right_width.clamp(RIGHT_MIN_W, RIGHT_MAX_W)
        } else {
            0.0
        };
        let left_gap = if options.left_open { SPLITTER_W } else { 0.0 };
        let right_gap = if right_w > 0.0 { SPLITTER_W } else { 0.0 };
        let pane_budget = (workspace.width - CENTER_MIN_W - left_gap - right_gap).max(0.0);
        // Preserve center content; shrink side panes proportionally in narrow windows.
        let scale = if left_w + right_w > pane_budget {
            pane_budget / (left_w + right_w)
        } else {
            1.0
        };
        let (left, rest) = workspace.split_left(left_w * scale);
        let left_splitter = Rect::new(left.right(), left.y, left_gap, left.height);
        let (right, rest) = rest.split_right(right_w * scale);
        let (right_splitter, center) = rest.split_right(right_gap);
        let hit_rect = |line: Rect| {
            if line.width == 0.0 {
                line
            } else {
                let pad = (SPLITTER_HIT_W - line.width) * 0.5;
                Rect::new(line.x - pad, line.y, SPLITTER_HIT_W, line.height)
            }
        };
        let tabbar = Rect::new(88.0, 8.0, (topbar.width - 650.0).max(0.0), TABBAR_H);
        let (meta, rest) = center.split_top(META_H);
        let dock_h = if options.dock_open {
            options
                .dock_height
                .max(DOCK_MIN_H)
                .min(size.height / 2.0)
                .min((rest.height - 216.0).max(DOCK_HEAD_H))
        } else {
            DOCK_HEAD_H
        };
        let (dock, table) = rest.split_bottom(dock_h);
        let right_drawer_backdrop = if right_is_drawer && options.right_open {
            Rect::new(
                workspace.x,
                workspace.y,
                workspace.width,
                (dock.y - workspace.y).max(0.0),
            )
        } else {
            Rect::default()
        };
        let right = if right_is_drawer && options.right_open {
            right_drawer_backdrop
                .split_right(options.right_width.clamp(RIGHT_MIN_W, RIGHT_MAX_W))
                .0
        } else {
            right
        };
        let dock_splitter_hit = if options.dock_open && dock.width > 0.0 {
            let pad = (SPLITTER_HIT_W - SPLITTER_W) * 0.5;
            Rect::new(dock.x, dock.y - pad, dock.width, SPLITTER_HIT_W)
        } else {
            Rect::new(dock.x, dock.y, 0.0, 0.0)
        };
        let (dock_header, dock_body) = dock.split_top(DOCK_HEAD_H);
        let (table_header, table_body) = table.split_top(TABLE_HEAD_H);
        let (sidebar_header, sidebar_body) = left.split_top(TABBAR_H);
        let (inspector_header, rest) = right.split_top(82.0);
        let (right_mode_bar, inspector_body) = rest.split_top(38.0);
        Self {
            bounds,
            right_is_drawer,
            right_drawer_backdrop,
            topbar,
            clipboard_banner,
            workspace,
            statusbar,
            left,
            left_splitter,
            left_splitter_hit: hit_rect(left_splitter),
            center,
            right_splitter,
            right_splitter_hit: hit_rect(right_splitter),
            right,
            tabbar,
            pathbar,
            meta,
            table,
            table_header,
            table_body,
            dock,
            dock_splitter_hit,
            dock_header,
            dock_body,
            sidebar_header,
            sidebar_body,
            right_mode_bar,
            inspector_header,
            inspector_body,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct HitRegion<T> {
    pub rect: Rect,
    pub target: T,
}

#[derive(Clone, Debug)]
pub struct HitMap<T> {
    regions: Vec<HitRegion<T>>,
}

impl<T> Default for HitMap<T> {
    fn default() -> Self {
        Self {
            regions: Vec::new(),
        }
    }
}

impl<T> HitMap<T> {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn clear(&mut self) {
        self.regions.clear();
    }
    pub fn register(&mut self, rect: Rect, target: T) {
        self.regions.push(HitRegion { rect, target });
    }
    pub fn hit_test(&self, point: Point) -> Option<&T> {
        self.regions
            .iter()
            .rev()
            .find(|region| region.rect.contains(point))
            .map(|region| &region.target)
    }
    pub fn regions(&self) -> &[HitRegion<T>] {
        &self.regions
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_and_insets() {
        let rect = Rect::new(10.0, 20.0, 100.0, 80.0);
        assert_eq!(
            rect.inset(Insets::new(1.0, 2.0, 3.0, 4.0)),
            Rect::new(11.0, 22.0, 96.0, 74.0)
        );
        assert_eq!(
            rect.split_top(30.0),
            (
                Rect::new(10.0, 20.0, 100.0, 30.0),
                Rect::new(10.0, 50.0, 100.0, 50.0)
            )
        );
        assert_eq!(
            rect.split_bottom(30.0),
            (
                Rect::new(10.0, 70.0, 100.0, 30.0),
                Rect::new(10.0, 20.0, 100.0, 50.0)
            )
        );
        assert_eq!(
            rect.split_left(30.0),
            (
                Rect::new(10.0, 20.0, 30.0, 80.0),
                Rect::new(40.0, 20.0, 70.0, 80.0)
            )
        );
        assert_eq!(
            rect.split_right(30.0),
            (
                Rect::new(80.0, 20.0, 30.0, 80.0),
                Rect::new(10.0, 20.0, 70.0, 80.0)
            )
        );
        assert_eq!(rect.split_top(1000.0).1.height, 0.0);
    }

    #[test]
    fn workspace_matches_frontend_hierarchy() {
        let l = WorkspaceLayout::new(
            Size::new(1440.0, 900.0),
            WorkspaceOptions {
                clipboard_banner_open: true,
                dock_open: true,
                ..WorkspaceOptions::default()
            },
        );
        assert_eq!(l.topbar, Rect::new(0.0, 0.0, 1440.0, 40.0));
        assert_eq!(l.clipboard_banner, Rect::new(0.0, 88.0, 1440.0, 36.0));
        assert_eq!(l.statusbar, Rect::new(0.0, 872.0, 1440.0, 28.0));
        assert_eq!(l.left, Rect::new(0.0, 124.0, 260.0, 748.0));
        assert_eq!(l.center, Rect::new(260.0, 124.0, 859.0, 748.0));
        assert_eq!(l.right, Rect::new(1120.0, 124.0, 320.0, 748.0));
        assert_eq!(l.tabbar.height, 32.0);
        assert_eq!(l.pathbar, Rect::new(0.0, 40.0, 1440.0, 48.0));
        assert_eq!(l.dock, Rect::new(260.0, 667.0, 859.0, 205.0));
        assert_eq!(l.table.bottom(), l.dock.y);
        assert_eq!(l.left_splitter_hit.width, SPLITTER_HIT_W);
        assert_eq!(
            l.left_splitter_hit.x,
            l.left_splitter.x - (SPLITTER_HIT_W - SPLITTER_W) * 0.5
        );
        assert_eq!(l.right_splitter_hit.width, SPLITTER_HIT_W);
        assert_eq!(l.dock_splitter_hit.height, SPLITTER_HIT_W);
        assert_eq!(
            l.dock_splitter_hit.y,
            l.dock.y - (SPLITTER_HIT_W - SPLITTER_W) * 0.5
        );
    }

    #[test]
    fn collapsed_and_constrained_layouts_stay_inside_window() {
        for size in [
            Size::new(1440.0, 900.0),
            Size::new(480.0, 300.0),
            Size::new(0.0, 0.0),
        ] {
            for mask in 0..16 {
                let l = WorkspaceLayout::new(
                    size,
                    WorkspaceOptions {
                        left_open: mask & 1 != 0,
                        right_open: mask & 2 != 0,
                        clipboard_banner_open: mask & 4 != 0,
                        dock_open: mask & 8 != 0,
                        ..WorkspaceOptions::default()
                    },
                );
                for rect in [
                    l.topbar,
                    l.statusbar,
                    l.left,
                    l.right,
                    l.center,
                    l.table,
                    l.dock,
                ] {
                    assert!(rect.width >= 0.0 && rect.height >= 0.0);
                    assert!(rect.right() <= size.width && rect.bottom() <= size.height);
                }
                assert_eq!(l.table.bottom(), l.dock.y);
                assert_eq!(
                    l.left.width
                        + l.center.width
                        + l.right_splitter.width
                        + if l.right_is_drawer {
                            0.0
                        } else {
                            l.right.width
                        },
                    size.width
                );
            }
        }
    }

    #[test]
    fn hit_map_uses_reverse_paint_order_and_half_open_edges() {
        let mut hits = HitMap::new();
        hits.register(Rect::new(0.0, 0.0, 50.0, 50.0), "base");
        hits.register(Rect::new(10.0, 10.0, 20.0, 20.0), "overlay");
        assert_eq!(hits.hit_test(Point::new(15.0, 15.0)), Some(&"overlay"));
        assert_eq!(hits.hit_test(Point::new(30.0, 30.0)), Some(&"base"));
        assert_eq!(hits.hit_test(Point::new(50.0, 0.0)), None);
        hits.clear();
        assert_eq!(hits.hit_test(Point::new(15.0, 15.0)), None);
    }
}
