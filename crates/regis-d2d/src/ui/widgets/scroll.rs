use super::painter::{Painter, intersection};
use crate::Rect;
use crate::ui::{HitTarget, ScrollArea, ScrollTarget, UiState};

#[derive(Clone, Copy)]
pub(super) struct Scrollbar {
    viewport: Rect,
    offset: f32,
    content: f32,
    target: ScrollTarget,
}

pub fn thumb(viewport: Rect, offset: f32, content: f32) -> Rect {
    let height = (viewport.height * viewport.height / content)
        .max(18.0)
        .min(viewport.height);
    let travel = viewport.height - height;
    Rect::new(
        viewport.right() - 8.0,
        viewport.y + travel * offset / (content - viewport.height),
        6.0,
        height,
    )
}

pub fn drag_offset(start: f32, delta: f32, travel: f32, max_offset: f32) -> f32 {
    (start + delta * max_offset / travel).clamp(0.0, max_offset)
}

impl UiState {
    pub(crate) fn scroll_offset(&mut self, area: ScrollArea) -> &mut f32 {
        match area {
            ScrollArea::Tree => &mut self.tree_scroll,
            ScrollArea::Bookmarks => &mut self.bookmarks_scroll,
            ScrollArea::Values => &mut self.values_scroll,
            ScrollArea::Inspector => &mut self.inspector_scroll,
            ScrollArea::Dock => &mut self.dock_scroll,
            ScrollArea::Approvals => &mut self.approvals_scroll,
            ScrollArea::Mcp => &mut self.mcp_scroll,
            ScrollArea::Overlay => &mut self.overlay_scroll,
            ScrollArea::Tabs => &mut self.tab_scroll,
            ScrollArea::AppList => &mut self.app_filter.apps_scroll,
            ScrollArea::AppResults => &mut self.app_filter.results_scroll,
            ScrollArea::SearchResults => &mut self.search_scroll,
        }
    }
}

impl Painter<'_, '_> {
    pub fn scroll(&mut self, rect: Rect, area: ScrollArea, offset: f32, content: f32) -> f32 {
        let viewport = intersection(rect, self.clip);
        let max_offset = (content - viewport.height).max(0.0);
        let offset = offset.clamp(0.0, max_offset);
        let target = ScrollTarget {
            area,
            max_offset,
            horizontal: false,
        };
        self.hit(rect, HitTarget::Scroll(target));
        if max_offset > 0.0 && viewport.height > 18.0 {
            self.scrollbars.push(Scrollbar {
                viewport,
                offset,
                content,
                target,
            });
        }
        offset
    }

    pub fn horizontal_scroll(
        &mut self,
        rect: Rect,
        area: ScrollArea,
        offset: f32,
        content: f32,
    ) -> f32 {
        let max_offset = (content - intersection(rect, self.clip).width).max(0.0);
        self.hit(
            rect,
            HitTarget::Scroll(ScrollTarget {
                area,
                max_offset,
                horizontal: true,
            }),
        );
        offset.clamp(0.0, max_offset)
    }

    pub fn paint_scrollbars(&mut self) {
        for bar in std::mem::take(&mut self.scrollbars) {
            let rect = thumb(bar.viewport, bar.offset, bar.content);
            let target = HitTarget::ScrollThumb {
                target: bar.target,
                travel: bar.viewport.height - rect.height,
            };
            let color = self.interaction_color(
                &target,
                self.palette.field_b,
                self.palette.tx3,
                self.palette.ac,
            );
            self.ctx.fill_rounded_rect(rect, 3.0, color);
            self.hit(Rect::new(rect.x - 3.0, rect.y, 11.0, rect.height), target);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn thumb_and_drag_share_the_same_range() {
        let viewport = Rect::new(10.0, 20.0, 300.0, 180.0);
        let first = thumb(viewport, 0.0, 1800.0);
        let last = thumb(viewport, 1620.0, 1800.0);
        assert_eq!(first.y, viewport.y);
        assert_eq!(last.bottom(), viewport.bottom());
        let travel = viewport.height - first.height;
        assert_eq!(drag_offset(0.0, travel, travel, 1620.0), 1620.0);
        assert_eq!(drag_offset(1620.0, -travel, travel, 1620.0), 0.0);
    }
}
