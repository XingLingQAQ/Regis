use super::{primitives::Painter, *};
use crate::{
    DrawCtx, HitMap, Point, Result, Size, WorkspaceLayout, theme,
    window::{CursorKind, InputEvent, Modifiers, MouseButton, WindowHandler},
};

pub fn render(
    ctx: &mut DrawCtx<'_>,
    size: Size,
    state: &UiState,
    hits: &mut HitMap<HitTarget>,
) -> Result<()> {
    hits.clear();
    ctx.clear(state.palette.base);
    let l = WorkspaceLayout::new(size, state.workspace_options());
    let mut p = Painter::new(ctx, hits, state, l.bounds);
    p.hit(l.bounds, HitTarget::Block);
    p.clipped(l.topbar, |p| titlebar::draw(p, l.topbar))?;
    if state.clipboard_hint.is_some() {
        p.clipped(l.clipboard_banner, |p| {
            clipboard_banner::draw(p, l.clipboard_banner)
        })?;
    }
    if state.left_open {
        p.clipped(l.left, |p| sidebar::draw(p, l.left))?;
    }
    p.clipped(l.pathbar, |p| navbar::draw(p, l.pathbar))?;
    let clay = crate::Rect::new(
        l.center.x,
        l.center.y,
        l.bounds.width - l.center.x,
        l.center.height,
    );
    p.ctx
        .draw_pill(clay, state.palette.card, state.palette.stroke_card, 8.0);
    p.ctx.fill_rect(
        crate::Rect::new(
            clay.x + 8.0,
            clay.y + 1.0,
            clay.width - 8.0,
            clay.height - 1.0,
        ),
        state.palette.card,
    );
    p.ctx.fill_rect(
        crate::Rect::new(
            clay.x + 1.0,
            clay.y + 8.0,
            clay.width - 1.0,
            clay.height - 8.0,
        ),
        state.palette.card,
    );
    p.clipped(l.center, |p| {
        if state.sidebar_mode == SidebarMode::ByApp {
            let main_rect = crate::Rect::new(
                l.center.x,
                l.center.y,
                l.center.width,
                (l.dock.y - l.center.y).max(0.0),
            );
            p.clipped(main_rect, |p| app_filter_view::draw_main(p, main_rect))?;
            bottom_dock::draw(p, l.dock)
        } else if state.search_active {
            let main_rect = crate::Rect::new(
                l.center.x,
                l.center.y,
                l.center.width,
                (l.dock.y - l.center.y).max(0.0),
            );
            p.clipped(main_rect, |p| search_view::draw_inline(p, main_rect))?;
            bottom_dock::draw(p, l.dock)
        } else {
            p.clipped(l.meta, |p| key_header::draw(p, l.meta))?;
            p.clipped(l.table, |p| value_table::draw(p, l.table))?;
            bottom_dock::draw(p, l.dock)
        }
    })?;
    if state.right_open && !l.right_is_drawer {
        p.clipped(l.right, |p| inspector::draw(p, l.right, false))?;
    }
    for (rect, hit, splitter) in [
        (l.left_splitter, l.left_splitter_hit, Splitter::Left),
        (l.right_splitter, l.right_splitter_hit, Splitter::Right),
    ] {
        if rect.width > 0.0 {
            let active = state.hovered == Some(HitTarget::Splitter(splitter))
                || state.motion.pressed == Some(HitTarget::Splitter(splitter));
            if active {
                p.ctx.fill_rect(
                    crate::Rect::new(rect.x - 0.5, rect.y, 2.0, rect.height),
                    state.palette.ac,
                );
            } else {
                p.ctx.fill_rect(rect, state.palette.div);
            }
            p.hit(hit, HitTarget::Splitter(splitter));
        }
    }
    if state.dock_open && l.dock_splitter_hit.width > 0.0 && l.dock_splitter_hit.height > 0.0 {
        let active = state.hovered == Some(HitTarget::Splitter(Splitter::Dock))
            || state.motion.pressed == Some(HitTarget::Splitter(Splitter::Dock));
        if active {
            p.ctx.fill_rect(
                crate::Rect::new(l.dock.x, l.dock.y - 0.5, l.dock.width, 2.0),
                state.palette.ac,
            );
        }
        p.hit(l.dock_splitter_hit, HitTarget::Splitter(Splitter::Dock));
    }
    p.clipped(l.statusbar, |p| status_bar::draw(p, l.statusbar))?;
    p.paint_scrollbars();
    if state.right_open && l.right_is_drawer {
        p.clipped(l.right_drawer_backdrop, |p| {
            p.hit(l.right_drawer_backdrop, HitTarget::DismissRight);
            p.ctx.draw_theme_shadow(
                crate::Rect::new(
                    l.right.x,
                    l.right.y - 16.0,
                    l.right.width + 16.0,
                    l.right.height + 32.0,
                ),
                0.0,
                state.theme_mode.flyout_shadow(),
            );
            // Crisper left-edge elevation shadow + border, strictly inside right_drawer_backdrop
            let edge_alphas: [(f32, f32); 3] = match state.theme_mode {
                theme::ThemeMode::Light => [(10.0, 0.03), (5.0, 0.055), (2.0, 0.09)],
                theme::ThemeMode::Dark => [(12.0, 0.14), (6.0, 0.22), (2.0, 0.34)],
                theme::ThemeMode::HighContrast => [(0.0, 0.0), (0.0, 0.0), (0.0, 0.0)],
            };
            for (w, alpha) in edge_alphas {
                if w > 0.0 && alpha > 0.0 {
                    p.ctx.fill_rect(
                        crate::Rect::new(l.right.x - w, l.right.y, w, l.right.height),
                        theme::Color::from_hex(0x000000).with_alpha(alpha),
                    );
                }
            }
            p.ctx.fill_rect(l.right, state.palette.card);
            p.hit(l.right, HitTarget::ScrollBlock);
            p.clipped(l.right, |p| inspector::draw(p, l.right, true))?;
            p.ctx.draw_vline(
                l.right.x,
                l.right.y,
                l.right.bottom(),
                state.palette.stroke_card,
            );
            Ok(())
        })?;
        p.paint_scrollbars();
    }
    overlays::draw(&mut p, l.bounds)?;
    if state.active_modal.is_some() || state.active_drawer.is_some() || state.context_menu.is_some()
    {
        titlebar::draw_controls(&mut p, size)?;
    }
    tooltip::draw(&mut p, l.bounds)
}

pub(crate) fn apply_splitter_drag(
    state: &mut UiState,
    viewport: Size,
    side: Splitter,
    start: Point,
    start_size: f32,
    position: Point,
) {
    let l = WorkspaceLayout::new(viewport, state.workspace_options());
    match side {
        Splitter::Left => {
            let right_w = if state.right_open && !l.right_is_drawer {
                l.right.width + theme::SPLITTER_W
            } else {
                0.0
            };
            let max_w = (l.workspace.width - theme::CENTER_MIN_W - theme::SPLITTER_W - right_w)
                .clamp(theme::LEFT_MIN_W, theme::LEFT_MAX_W);
            state.left_width = (start_size + position.x - start.x).clamp(theme::LEFT_MIN_W, max_w);
        }
        Splitter::Right => {
            let left_w = if state.left_open {
                l.left.width + theme::SPLITTER_W
            } else {
                0.0
            };
            let max_w = (l.workspace.width - theme::CENTER_MIN_W - theme::SPLITTER_W - left_w)
                .clamp(theme::RIGHT_MIN_W, theme::RIGHT_MAX_W);
            state.right_width =
                (start_size - (position.x - start.x)).clamp(theme::RIGHT_MIN_W, max_w);
        }
        Splitter::Dock => {
            let center_avail = (l.center.height - theme::META_H - 216.0).max(theme::DOCK_HEAD_H);
            let max_h = (viewport.height * 0.5).min(center_avail);
            let min_h = theme::DOCK_MIN_H.min(max_h);
            state.dock_height = (start_size - (position.y - start.y)).clamp(min_h, max_h);
        }
        Splitter::TableCol(0) => {
            let cols = state.table_column_widths(l.table.width);
            let max_w = (l.table.width - cols[1] - theme::TABLE_COL_DATA_MIN - cols[3])
                .clamp(theme::TABLE_COL_NAME_MIN, theme::TABLE_COL_NAME_MAX);
            state.table_col_name_width =
                (start_size + position.x - start.x).clamp(theme::TABLE_COL_NAME_MIN, max_w);
        }
        Splitter::TableCol(1) => {
            let cols = state.table_column_widths(l.table.width);
            let max_w = (l.table.width - cols[0] - theme::TABLE_COL_DATA_MIN - cols[3])
                .clamp(theme::TABLE_COL_TYPE_MIN, theme::TABLE_COL_TYPE_MAX);
            state.table_col_type_width =
                (start_size + position.x - start.x).clamp(theme::TABLE_COL_TYPE_MIN, max_w);
        }
        Splitter::TableCol(_) => {
            let cols = state.table_column_widths(l.table.width);
            let max_w = (l.table.width - cols[0] - cols[1] - theme::TABLE_COL_DATA_MIN)
                .clamp(theme::TABLE_COL_TARGET_MIN, theme::TABLE_COL_TARGET_MAX);
            state.table_col_target_width =
                (start_size - (position.x - start.x)).clamp(theme::TABLE_COL_TARGET_MIN, max_w);
        }
    }
}

#[derive(Clone, Debug)]
enum Drag {
    Scroll {
        target: ScrollTarget,
        travel: f32,
        start: f32,
        offset: f32,
    },
    Text {
        focus: TextFocus,
        rect: crate::Rect,
    },
    Splitter {
        side: Splitter,
        start: Point,
        value: f32,
    },
    Pin {
        id: u64,
        start: Point,
        origin: Point,
    },
}

#[derive(Clone, Debug)]
struct TreeClick {
    path: String,
    rect: crate::Rect,
    arrow: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct LayoutSnapshot {
    active_modal: Option<ActiveModal>,
    active_drawer: Option<ActiveDrawer>,
    context_menu: bool,
    right_open: bool,
    right_mode: RightMode,
    left_open: bool,
    dock_open: bool,
    search_active: bool,
    sidebar_mode: SidebarMode,
    active_tab: usize,
    tabs_len: usize,
    tree_len: usize,
    values_len: usize,
    selected_value: Option<usize>,
    search_len: usize,
    bookmarks_len: usize,
    pinned_len: usize,
    apps_len: usize,
    app_hits_len: usize,
    clipboard_hint: bool,
    info_bar: bool,
    diag_modal_list_len: usize,
    diag_modal_loading: bool,
}

impl LayoutSnapshot {
    fn capture(state: &UiState) -> Self {
        let diag_open = state
            .active_modal
            .and_then(super::diagnostic_views::DiagnosticView::from_modal);
        let diag_modal_list_len = match diag_open {
            Some(super::diagnostic_views::DiagnosticView::Snapshots) => state.snapshots.len(),
            Some(super::diagnostic_views::DiagnosticView::Differences) => state.snapshot_diff.len(),
            Some(super::diagnostic_views::DiagnosticView::Linter) => {
                state.linter_slot.results.len()
            }
            Some(super::diagnostic_views::DiagnosticView::Bloat) => state.bloat_slot.results.len(),
            None => 0,
        };
        let diag_modal_loading =
            diag_open.is_some_and(|view| state.diagnostic_slot(view.kind()).is_busy());
        Self {
            active_modal: state.active_modal,
            active_drawer: state.active_drawer,
            context_menu: state.context_menu.is_some(),
            right_open: state.right_open,
            right_mode: state.right_mode,
            left_open: state.left_open,
            dock_open: state.dock_open,
            search_active: state.search_active,
            sidebar_mode: state.sidebar_mode,
            active_tab: state.active_tab,
            tabs_len: state.tabs.len(),
            tree_len: state.tree_nodes.len(),
            values_len: state.current_values.len(),
            selected_value: state.selected_value,
            search_len: state.search_results.len(),
            bookmarks_len: state.bookmarks.len(),
            pinned_len: state.pinned_cards.len(),
            apps_len: state.app_filter.apps.len(),
            app_hits_len: state.app_filter.hits.len(),
            clipboard_hint: state.clipboard_hint.is_some(),
            info_bar: state.info_bar.is_some(),
            diag_modal_list_len,
            diag_modal_loading,
        }
    }
}

pub struct RegisView {
    pub state: UiState,
    hits: HitMap<HitTarget>,
    commands: Vec<UiCommand>,
    size: Size,
    pressed: Option<HitTarget>,
    tree_click: Option<TreeClick>,
    drag: Option<Drag>,
    text_history: text_input::TextHistory,
    resources: Option<crate::D2dResources>,
    word_click: Option<(Point, std::time::Instant)>,
    last_mouse_pos: Option<Point>,
}

impl RegisView {
    pub fn new(state: UiState) -> Self {
        Self {
            state,
            hits: HitMap::new(),
            commands: Vec::new(),
            size: Size::new(1440.0, 900.0),
            pressed: None,
            tree_click: None,
            drag: None,
            text_history: text_input::TextHistory::default(),
            resources: None,
            word_click: None,
            last_mouse_pos: None,
        }
    }
    pub fn drain_commands(&mut self) -> Vec<UiCommand> {
        std::mem::take(&mut self.commands)
    }
    pub fn hit_map(&self) -> &HitMap<HitTarget> {
        &self.hits
    }
    /// A host-owned menu action must match the pointer press, not just the release.
    pub fn pressed_target(&self) -> Option<&HitTarget> {
        self.pressed.as_ref()
    }
    pub fn size(&self) -> Size {
        self.size
    }
    pub fn update_state(&mut self, update: impl FnOnce(&mut UiState)) {
        self.update_state_if(|state| {
            update(state);
            true
        });
    }

    pub fn update_state_if(&mut self, update: impl FnOnce(&mut UiState) -> bool) -> bool {
        let focus = self.state.text_focus;
        let path = self.state.path().to_owned();
        let tab = self.state.active().id;
        let selected = self.state.selected_value;
        let old_view = self.state.view_32;
        let row_menu = self
            .state
            .context_menu
            .as_ref()
            .and_then(|m| match &m.kind {
                ContextMenuKind::ValueRow { index, .. } => Some((
                    *index,
                    self.state
                        .current_values
                        .get(*index)
                        .map(|v| v.value.clone()),
                )),
                _ => None,
            });
        let approvals = self.state.pending_approvals.clone();
        let reasons = self.state.approval_reasons.clone();
        let layout_before = LayoutSnapshot::capture(&self.state);
        if !update(&mut self.state) {
            return false;
        }
        if let Some((index, previous)) = row_menu
            && (previous.is_none()
                || self.state.current_values.get(index).map(|v| &v.value) != previous.as_ref()
                || self.state.path() != path
                || self.state.active().id != tab
                || self.state.view_32 != old_view
                || self.state.search_active
                || self.state.sidebar_mode == SidebarMode::ByApp)
        {
            self.state.context_menu = None;
            self.state.keyboard_focus = None;
            self.state.new_menu = false;
        }
        let mut approvals_changed = approvals.len() != self.state.pending_approvals.len()
            || approvals
                .iter()
                .zip(&self.state.pending_approvals)
                .any(|(before, after)| before.id != after.id);
        for proposal in &self.state.pending_approvals {
            if !approvals.iter().any(|a| a.same_proposal(proposal))
                || reasons.get(&proposal.id) != self.state.approval_reasons.get(&proposal.id)
            {
                approvals_changed = true;
                self.state.approval_verified.remove(&proposal.id);
                self.state.approval_presented.remove(&proposal.id);
            }
        }
        if approvals_changed {
            // Arrival is a notification (the title bar shows the count), not a
            // request to switch panes or to arm a decision under the user's keys.
            for focus in [&mut self.state.keyboard_focus, &mut self.state.return_focus] {
                if focus.as_ref().is_some_and(Self::is_approval_action) {
                    *focus = None;
                }
            }
        }
        let workspace_changed = layout_before != LayoutSnapshot::capture(&self.state);
        if approvals_changed || workspace_changed {
            self.hits.clear();
            self.state.hovered = None;
            self.state.tooltip.hide();
            if workspace_changed
                && matches!(
                    self.state.keyboard_focus,
                    Some(
                        HitTarget::Tree(_)
                            | HitTarget::ExpandTree(_)
                            | HitTarget::Value(_)
                            | HitTarget::CheckValue(_)
                            | HitTarget::Byte(_)
                    )
                )
            {
                self.state.keyboard_focus = None;
            }
            if !matches!(
                self.pressed,
                Some(
                    HitTarget::Minimize
                        | HitTarget::Maximize
                        | HitTarget::WindowClose
                        | HitTarget::Splitter(_)
                )
            ) {
                self.pressed = None;
                self.state.motion.pressed = None;
            }
            if !matches!(self.drag, Some(Drag::Splitter { .. })) {
                self.drag = None;
            }
            self.state.hovered_byte = None;
        }
        if focus != self.state.text_focus
            || path != self.state.path()
            || tab != self.state.active().id
            || selected != self.state.selected_value
        {
            self.text_history = text_input::TextHistory::default();
            self.select_focused_text();
        } else if let Some(text) = self.state.focused_text() {
            self.state.text_selection = self.state.text_selection.constrained(text);
        }
        true
    }
    fn is_approval_action(target: &HitTarget) -> bool {
        matches!(
            target,
            HitTarget::VerifyApproval(_)
                | HitTarget::Reject(_)
                | HitTarget::Approve(_)
                | HitTarget::RejectAll
                | HitTarget::ApprovalJump(_)
        )
    }

    pub fn activate(&mut self, target: HitTarget) {
        self.state.tooltip.hide();
        if let HitTarget::Context(action) = target
            && self.handle_text_context_action(action)
        {
            return;
        }
        let anchor = self
            .hits
            .regions()
            .iter()
            .find(|h| h.target == target)
            .map(|h| h.rect);
        if Self::is_approval_action(&target) {
            // Hit regions are invalidated on a revision change. Require a
            // freshly painted, reachable control on the foreground MCP page.
            let mcp_visible = match self.state.active_drawer {
                Some(ActiveDrawer::Mcp) => true,
                None => self.state.right_open && self.state.right_mode == RightMode::Mcp,
                _ => false,
            };
            if anchor.is_none()
                || !mcp_visible
                || self.state.mcp_tab != McpTab::Conversation
                || self.state.active_modal.is_some()
                || self.state.context_menu.is_some()
            {
                if self.state.keyboard_focus.as_ref() == Some(&target) {
                    self.state.keyboard_focus = None;
                }
                return;
            }
        }
        let menu = matches!(
            target,
            HitTarget::NewMenu | HitTarget::MoreKey | HitTarget::MoreValue
        );
        let previous_focus = self.state.text_focus;
        self.commands.extend(self.state.activate(target));
        if self.size.width < crate::layout::NARROW_WIDTH
            && matches!(
                self.state.text_focus,
                Some(
                    TextFocus::Address
                        | TextFocus::TreeFilter
                        | TextFocus::ValueFilter
                        | TextFocus::AppSearch
                        | TextFocus::AppResultFilter
                )
            )
        {
            self.state.right_open = false;
        }
        if previous_focus != self.state.text_focus {
            self.text_history = text_input::TextHistory::default();
        }
        if menu
            && let Some(anchor) = anchor
            && let Some(menu) = &mut self.state.context_menu
        {
            menu.position = Point::new(anchor.x, anchor.bottom() + 4.0);
        }
        self.state
            .motion
            .caret
            .reset(self.state.text_focus.is_some(), self.state.motion.frame);
    }

    fn handle_text_context_action(&mut self, action: ContextAction) -> bool {
        let is_text = matches!(
            action,
            ContextAction::TextUndo
                | ContextAction::TextRedo
                | ContextAction::TextCut
                | ContextAction::TextCopy
                | ContextAction::TextPaste
                | ContextAction::TextSelectAll
                | ContextAction::TextClear
        );
        if !is_text {
            return false;
        }
        let Some(menu) = self.state.context_menu.take() else {
            return true;
        };
        let ContextMenuKind::TextInput { focus } = menu.kind else {
            return true;
        };
        if self.state.text_focus != Some(focus) {
            self.state.text_focus = Some(focus);
        }
        let Some(text) = self.state.focused_text().map(str::to_owned) else {
            return true;
        };
        self.state.text_selection = self.state.text_selection.constrained(&text);
        match action {
            ContextAction::TextUndo | ContextAction::TextRedo if self.state.text_editable() => {
                let current = (text, self.state.text_selection.clone());
                if let Some((restored, sel)) =
                    self.text_history
                        .restore(focus, current, action == ContextAction::TextRedo)
                {
                    self.state.set_focused_text(restored);
                    self.state.text_selection = sel;
                }
            }
            ContextAction::TextCut if self.state.text_editable() => {
                let range = self.state.text_selection.range();
                if !range.is_empty() {
                    let selected = text[range].to_owned();
                    self.edit_text(|s, t| s.replace(t, ""));
                    self.commands.push(UiCommand::CopyText(selected));
                }
            }
            ContextAction::TextCopy => {
                let range = self.state.text_selection.range();
                if !range.is_empty() {
                    self.commands
                        .push(UiCommand::CopyText(text[range].to_owned()));
                }
            }
            ContextAction::TextPaste if self.state.text_editable() => {
                self.commands.push(UiCommand::PasteText(focus));
            }
            ContextAction::TextSelectAll => {
                self.state.text_selection.all(&text);
            }
            ContextAction::TextClear if self.state.text_editable() => {
                self.edit_text(|s, t| {
                    s.all(t);
                    s.replace(t, "");
                });
            }
            _ => {}
        }
        self.state.motion.caret.reset(true, self.state.motion.frame);
        true
    }
    pub fn insert_text(&mut self, focus: TextFocus, text: &str) {
        if self.state.text_focus == Some(focus) {
            let searching = self.state.search_state == LoadState::Loading;
            self.edit_text(|selection, value| selection.replace(value, text));
            if searching && focus == TextFocus::Search && self.state.search_state == LoadState::Idle
            {
                self.commands.push(UiCommand::StopSearch);
            }
        }
    }
    fn select_focused_text(&mut self) {
        if let Some(text) = self.state.focused_text() {
            let len = text.len();
            self.state.text_selection.anchor = 0;
            self.state.text_selection.caret = len;
        }
    }
    fn edit_text(&mut self, edit: impl FnOnce(&mut text_input::TextSelection, &mut String)) {
        self.text_history.edit(&mut self.state, edit);
        if matches!(
            self.state.text_focus,
            Some(TextFocus::ReplaceFind | TextFocus::ReplaceWith)
        ) {
            self.commands
                .push(self.state.preview_find_replace_command());
        }
    }
    fn target_at(&self, position: Point) -> Option<HitTarget> {
        use crate::chrome::CaptionButton;
        match CaptionButton::at(position, self.size) {
            Some(CaptionButton::Minimize) => Some(HitTarget::Minimize),
            Some(CaptionButton::Maximize) => Some(HitTarget::Maximize),
            Some(CaptionButton::Close) => Some(HitTarget::WindowClose),
            None => self.hits.hit_test(position).cloned(),
        }
    }

    fn place_text(&mut self, focus: TextFocus, rect: crate::Rect, position: Point, extend: bool) {
        if self.state.text_focus != Some(focus) {
            return;
        }
        let Some(text) = self.state.focused_text() else {
            return;
        };
        let resources = self.resources.as_ref().expect("paint precedes hit testing");
        let scroll = self.state.text_viewport.for_focus(focus);
        let result = resources
            .scrolled_editor_layout(
                text,
                text_input::text_rect(rect, focus),
                text_input::font(focus).style(),
                self.state.text_selection.caret,
                text_input::multiline(focus),
                scroll.get(),
            )
            .and_then(|layout| layout.hit_test(position));
        match result {
            Ok(index) => self.state.text_selection.place(index, extend),
            Err(error) => self.state.push_toast(u64::MAX, error.to_string(), false),
        }
        self.state.motion.caret.reset(true, self.state.motion.frame);
    }
    fn open_context_menu_at(&mut self, position: Point, target: Option<HitTarget>) {
        self.state.new_menu = false;
        let kind = match target {
            Some(HitTarget::Tree(i) | HitTarget::ExpandTree(i)) => self
                .state
                .tree_nodes
                .get(i)
                .map(|node| ContextMenuKind::TreeNode {
                    path: node.path.clone(),
                    index: i,
                }),
            Some(HitTarget::Value(i) | HitTarget::CheckValue(i)) => {
                if i < self.state.current_values.len() {
                    self.activate(HitTarget::Value(i));
                    Some(ContextMenuKind::ValueRow {
                        path: self.state.path().into(),
                        index: i,
                    })
                } else {
                    None
                }
            }
            Some(HitTarget::Scroll(ScrollTarget {
                area: ScrollArea::Values,
                ..
            })) => Some(ContextMenuKind::ValueBlank {
                path: self.state.path().into(),
            }),
            Some(HitTarget::Tab(id) | HitTarget::CloseTab(id)) => self
                .state
                .tabs
                .iter()
                .position(|t| t.id == id)
                .map(|index| ContextMenuKind::Tab { tab_id: id, index }),
            Some(HitTarget::Focus(focus)) => {
                if self.state.text_focus != Some(focus) {
                    self.activate(HitTarget::Focus(focus));
                }
                let (can_undo, can_redo) = {
                    let text = self.state.focused_text().unwrap_or("");
                    (
                        self.text_history.can_undo(focus, text),
                        self.text_history.can_redo(focus, text),
                    )
                };
                self.state.text_can_undo = can_undo;
                self.state.text_can_redo = can_redo;
                Some(ContextMenuKind::TextInput { focus })
            }
            Some(HitTarget::Breadcrumb(_)) => {
                if self.state.text_focus != Some(TextFocus::Address) {
                    self.activate(HitTarget::Focus(TextFocus::Address));
                }
                let (can_undo, can_redo) = {
                    let text = self.state.focused_text().unwrap_or("");
                    (
                        self.text_history.can_undo(TextFocus::Address, text),
                        self.text_history.can_redo(TextFocus::Address, text),
                    )
                };
                self.state.text_can_undo = can_undo;
                self.state.text_can_redo = can_redo;
                Some(ContextMenuKind::TextInput {
                    focus: TextFocus::Address,
                })
            }
            Some(HitTarget::HistoryRow(id) | HitTarget::InspectorHistoryRow(id)) => {
                self.state.history.iter().find(|h| h.id == id).map(|h| {
                    ContextMenuKind::HistoryEntry {
                        target: h.target.clone(),
                        id: h.id,
                        path: h.path.clone(),
                        value_text: h.after.clone().or_else(|| h.before.clone()),
                    }
                })
            }
            Some(HitTarget::DiagnosticRow(i) | HitTarget::ToolJump(i)) => {
                let kind = match self.state.active_modal {
                    Some(ActiveModal::Toolbox(ToolboxTab::Bloat)) => DiagnosticKind::Bloat,
                    _ => DiagnosticKind::Linter,
                };
                self.state.diagnostic_slot(kind).results.get(i).map(|res| {
                    ContextMenuKind::DiagnosticItem {
                        target: res.target.clone(),
                        path: res.path.clone(),
                        value_text: format!("{} · {}", res.title, res.detail),
                    }
                })
            }
            Some(HitTarget::RecordingChangeRow(i)) => {
                let change = match self.state.active_modal {
                    Some(ActiveModal::Recordings) => self
                        .state
                        .recording_selected
                        .and_then(|sel| self.state.recordings.get(sel))
                        .and_then(|rec| rec.changes.get(i)),
                    Some(ActiveModal::SnapshotDiff) => self.state.snapshot_diff.get(i),
                    Some(ActiveModal::Import) => self.state.import_preview.get(i),
                    _ => None,
                };
                change.map(|c| ContextMenuKind::RecordingChange {
                    target: c.target.clone(),
                    path: c.path.clone(),
                    name: c.name.clone(),
                    value_text: c.after.clone().or_else(|| c.before.clone()),
                })
            }
            Some(HitTarget::AppResult(i)) => {
                self.state.app_filter.hits.get(i).cloned().map(|hit| {
                    self.state.app_filter.selected_hit = Some(i);
                    ContextMenuKind::AppHit {
                        index: i,
                        path: hit.path,
                        value_name: hit.value_name,
                        value_text: hit.preview,
                    }
                })
            }
            Some(HitTarget::SearchResult(i)) => {
                self.state.search_results.get(i).cloned().map(|res| {
                    self.state.search_selected = Some(i);
                    let is_key = self.state.search_key_results.contains(&i);
                    ContextMenuKind::SearchHit {
                        index: i,
                        path: res.path,
                        value_name: (!is_key).then_some(res.name),
                        value_text: res.preview,
                    }
                })
            }
            Some(HitTarget::DecodeCardRow(idx)) => self
                .state
                .selected_value
                .and_then(|vi| self.state.current_values.get(vi))
                .and_then(|v| {
                    v.cards
                        .iter()
                        .filter(|c| c.kind != SemanticKind::Environment)
                        .nth(idx)
                })
                .map(|card| ContextMenuKind::InspectorItem {
                    path: card
                        .jump
                        .clone()
                        .unwrap_or_else(|| self.state.path().to_owned()),
                    value_text: Some(card.text.clone()),
                }),
            Some(HitTarget::DecodeJump(path)) => Some(ContextMenuKind::InspectorItem {
                path,
                value_text: self
                    .state
                    .selected_value
                    .and_then(|i| self.state.current_values.get(i))
                    .map(|v| v.preview.clone()),
            }),
            Some(HitTarget::Scroll(ScrollTarget {
                area: ScrollArea::Inspector,
                ..
            })) => Some(ContextMenuKind::InspectorItem {
                path: self.state.path().into(),
                value_text: self
                    .state
                    .selected_value
                    .and_then(|i| self.state.current_values.get(i))
                    .map(|v| v.preview.clone()),
            }),
            _ => None,
        };
        self.state.context_menu = kind.map(|k| ContextMenu::new(position, k));
        if self.state.context_menu.is_some() {
            self.state.motion.menu = crate::anim::PresenceAnim::new(false);
            self.state
                .motion
                .menu
                .set_visible(true, self.state.motion.frame);
        }
    }

    fn mouse_down(&mut self, position: Point, button: MouseButton) {
        let target = self.target_at(position);
        self.tree_click = self
            .hits
            .regions()
            .iter()
            .rev()
            .find(|hit| hit.rect.contains(position))
            .and_then(|hit| match hit.target {
                HitTarget::Tree(i) | HitTarget::ExpandTree(i) => Some(TreeClick {
                    path: self.state.tree_nodes[i].path.clone(),
                    rect: hit.rect,
                    arrow: matches!(hit.target, HitTarget::ExpandTree(_)),
                }),
                _ => None,
            });
        if button == MouseButton::Right {
            self.open_context_menu_at(position, target);
            return;
        }
        if button == MouseButton::Middle {
            if let Some(HitTarget::Tab(id)) = target {
                self.activate(HitTarget::CloseTab(id));
            }
            return;
        }
        self.pressed = target.clone();
        self.state.motion.pressed = target.clone();
        self.state.keyboard_focus = None;
        self.state.suppress_focus_ring = true;
        match target {
            Some(HitTarget::ScrollThumb { target, travel }) => {
                self.drag = Some(Drag::Scroll {
                    target,
                    travel,
                    start: position.y,
                    offset: *self.state.scroll_offset(target.area),
                });
            }
            Some(HitTarget::Splitter(side)) => {
                let l = WorkspaceLayout::new(self.size, self.state.workspace_options());
                let cols = self.state.table_column_widths(l.table.width);
                let value = match side {
                    Splitter::Left => l.left.width,
                    Splitter::Right => l.right.width,
                    Splitter::Dock => l.dock.height,
                    Splitter::TableCol(0) => cols[0],
                    Splitter::TableCol(1) => cols[1],
                    Splitter::TableCol(_) => cols[3],
                };
                self.state.hovered = Some(HitTarget::Splitter(side));
                self.drag = Some(Drag::Splitter {
                    side,
                    start: position,
                    value,
                });
            }
            Some(HitTarget::PinDrag(id)) => {
                let pin = self
                    .state
                    .pinned_cards
                    .iter()
                    .find(|p| p.id == id)
                    .expect("pin hit");
                self.drag = Some(Drag::Pin {
                    id,
                    start: position,
                    origin: pin.position,
                });
            }
            Some(HitTarget::Focus(focus)) => {
                let rect = self
                    .hits
                    .regions()
                    .iter()
                    .rev()
                    .find(|h| h.target == HitTarget::Focus(focus) && h.rect.contains(position))
                    .expect("input hit")
                    .rect;
                let caret = if self.state.text_focus == Some(focus) {
                    self.state.text_selection.caret
                } else {
                    0
                };
                self.activate(HitTarget::Focus(focus));
                self.state.text_selection.caret = caret;
                self.place_text(focus, rect, position, false);
                if self.word_click.take().is_some_and(|(point, time)| {
                    time.elapsed().as_millis()
                        <= u128::from(unsafe {
                            windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime()
                        })
                        && (point.x - position.x).abs() < 4.0
                        && (point.y - position.y).abs() < 4.0
                }) {
                    self.select_focused_text();
                }
                self.drag = Some(Drag::Text { focus, rect });
                self.pressed = None;
            }
            _ => self.state.text_focus = None,
        }
    }
    fn mouse_move(&mut self, position: Point) {
        if let Some(Drag::Splitter { side, start, value }) = self.drag.clone() {
            self.state.hovered = Some(HitTarget::Splitter(side));
            self.state.hovered_byte = None;
            apply_splitter_drag(&mut self.state, self.size, side, start, value, position);
            return;
        }
        self.state.hovered = self.hits.hit_test(position).cloned();
        self.state.hovered_byte = match self.state.hovered {
            Some(HitTarget::Byte(i)) => Some(i),
            _ => None,
        };
        match &self.drag {
            Some(Drag::Scroll {
                target,
                travel,
                start,
                offset,
            }) => {
                *self.state.scroll_offset(target.area) = widgets::scroll::drag_offset(
                    *offset,
                    position.y - start,
                    *travel,
                    target.max_offset,
                );
            }
            Some(Drag::Text { focus, rect }) => self.place_text(*focus, *rect, position, true),
            Some(Drag::Splitter { .. }) => unreachable!("handled above"),
            Some(Drag::Pin { id, start, origin }) => {
                let pin = self
                    .state
                    .pinned_cards
                    .iter_mut()
                    .find(|p| p.id == *id)
                    .expect("dragged pin");
                pin.position = Point::new(
                    (origin.x + position.x - start.x)
                        .clamp(0.0, (self.size.width - 310.0).max(0.0)),
                    (origin.y + position.y - start.y)
                        .clamp(0.0, (self.size.height - 170.0).max(0.0)),
                );
            }
            None => {}
        }
    }
    fn double_click(&mut self, position: Point, button: MouseButton) {
        if button == MouseButton::Left
            && matches!(self.target_at(position), Some(HitTarget::Focus(_)))
        {
            self.mouse_down(position, button);
            let text = self
                .state
                .focused_text()
                .expect("double-click input")
                .to_owned();
            self.state
                .text_selection
                .select_word(&text, self.state.text_selection.caret);
            self.word_click = Some((position, std::time::Instant::now()));
            return;
        }
        if button == MouseButton::Left
            && let Some(HitTarget::SearchResult(i)) = self.target_at(position)
            && i < self.state.search_results.len()
        {
            self.pressed = None;
            self.state.motion.pressed = None;
            let cmd = self.state.search_navigation(i);
            self.state.search_active = false;
            self.state.text_focus = None;
            self.state.keyboard_focus = None;
            self.commands.push(cmd);
            return;
        }
        if button == MouseButton::Left
            && let Some(HitTarget::AppResult(i)) = self.target_at(position)
            && let Some(hit) = self.state.app_filter.hits.get(i).cloned()
        {
            self.pressed = None;
            self.state.motion.pressed = None;
            self.state.sidebar_mode = SidebarMode::RegistryTree;
            self.state.app_filter.selected_hit = Some(i);
            if let Some(name) = hit.value_name {
                self.commands.push(UiCommand::NavigateToValue {
                    path: hit.path,
                    name,
                });
            } else {
                self.commands.push(UiCommand::Navigate(hit.path));
            }
            return;
        }
        if button == MouseButton::Left
            && let Some(click) = self
                .tree_click
                .as_ref()
                .filter(|click| click.rect.contains(position))
        {
            self.pressed = None;
            self.state.motion.pressed = None;
            if !click.arrow
                && let Some(index) = self
                    .state
                    .tree_nodes
                    .iter()
                    .position(|node| node.path == click.path)
            {
                self.state.keyboard_focus = Some(HitTarget::Tree(index));
                self.state.text_focus = None;
                self.activate(HitTarget::ExpandTree(index));
            }
        } else {
            self.mouse_down(position, button);
        }
    }

    #[cfg(test)]
    fn mouse_up(&mut self, position: Point, button: MouseButton) {
        self.mouse_up_with_modifiers(position, button, Modifiers::default());
    }

    fn mouse_up_with_modifiers(
        &mut self,
        position: Point,
        button: MouseButton,
        modifiers: Modifiers,
    ) {
        if button != MouseButton::Left {
            return;
        }
        self.state.motion.pressed = None;
        if self.drag.take().is_some() {
            self.pressed = None;
            return;
        }
        let target = self.target_at(position);
        if target == self.pressed
            && let Some(target) = self.pressed.take()
        {
            self.state.suppress_focus_ring = true;
            if let HitTarget::DockResult(i) = &target
                && self.state.dock_tab == DockTab::Search
                && *i < self.state.search_results.len()
            {
                if modifiers.control {
                    if !self.state.search_checked.remove(i) {
                        self.state.search_checked.insert(*i);
                    }
                    self.state.search_anchor = Some(*i);
                    self.pressed = None;
                    return;
                }
                if modifiers.shift {
                    let anchor = self.state.search_anchor.unwrap_or(*i);
                    let (lo, hi) = if anchor <= *i {
                        (anchor, *i)
                    } else {
                        (*i, anchor)
                    };
                    for idx in lo..=hi {
                        if idx < self.state.search_results.len() {
                            self.state.search_checked.insert(idx);
                        }
                    }
                    self.pressed = None;
                    return;
                }
            }
            if let HitTarget::Value(i) = &target
                && *i < self.state.current_values.len()
            {
                if modifiers.control {
                    if !self.state.checked_values.remove(i) {
                        self.state.checked_values.insert(*i);
                    }
                    self.state.selected_value = Some(*i);
                    self.pressed = None;
                    return;
                }
                if modifiers.shift {
                    let anchor = self.state.selected_value.unwrap_or(*i);
                    let (lo, hi) = if anchor <= *i {
                        (anchor, *i)
                    } else {
                        (*i, anchor)
                    };
                    for idx in lo..=hi {
                        if idx < self.state.current_values.len() {
                            self.state.checked_values.insert(idx);
                        }
                    }
                    self.state.selected_value = Some(*i);
                    self.pressed = None;
                    return;
                }
                self.state.checked_values.clear();
            }
            self.activate(target);
        }
        self.pressed = None;
    }
    fn scroll(&mut self, position: Point, delta: f32, horizontal: bool) {
        let region = self.hits.regions().iter().rev().find(|h| {
            h.rect.contains(position)
                && matches!(
                    h.target,
                    HitTarget::Scroll(_)
                        | HitTarget::ScrollThumb { .. }
                        | HitTarget::ScrollBlock
                        | HitTarget::DismissOverlay
                        | HitTarget::DismissRight
                )
        });
        let Some(region) = region else { return };
        let scroll = match region.target {
            HitTarget::Scroll(scroll) | HitTarget::ScrollThumb { target: scroll, .. } => scroll,
            _ => return,
        };
        if horizontal && !scroll.horizontal {
            return;
        }
        let offset = self.state.scroll_offset(scroll.area);
        *offset =
            (offset.clamp(0.0, scroll.max_offset) - delta * 78.0).clamp(0.0, scroll.max_offset);
        if scroll.area == ScrollArea::Approvals
            && self
                .state
                .keyboard_focus
                .as_ref()
                .is_some_and(Self::is_approval_action)
        {
            self.state.keyboard_focus = None;
        }
        self.state.hovered = None;
        self.state.hovered_byte = None;
    }
    fn scroll_viewport(&self, area: ScrollArea) -> Option<(f32, f32)> {
        self.hits.regions().iter().rev().find_map(|hit| {
            if let HitTarget::Scroll(t) = hit.target
                && t.area == area
            {
                Some((hit.rect.height, t.max_offset))
            } else {
                None
            }
        })
    }

    fn overlay_keys(&mut self, key: u32) -> bool {
        let Some((height, max)) = self.scroll_viewport(ScrollArea::Overlay) else {
            return false;
        };
        let state = &mut self.state;
        if let Some(view) = state
            .active_modal
            .and_then(super::diagnostic_views::DiagnosticView::from_modal)
            && view != super::diagnostic_views::DiagnosticView::Differences
            && view.count(state) > 0
            && state.text_focus.is_none()
            && matches!(key, 0x21 | 0x22 | 0x23 | 0x24 | 0x26 | 0x28)
        {
            let count = view.count(state);
            let current = match state.keyboard_focus {
                Some(HitTarget::ToolJump(i)) => Some(i),
                Some(HitTarget::CompareSnapshot(id)) => {
                    state.snapshots.iter().position(|s| s.id == id)
                }
                _ => None,
            };
            let page = (height / 74.0).floor().max(1.0) as usize;
            let i = match key {
                0x24 => 0,
                0x23 => count - 1,
                0x26 => current.unwrap_or(count).saturating_sub(1),
                0x28 => current.map_or(0, |i| i + 1),
                0x21 => current.unwrap_or(0).saturating_sub(page),
                _ => current.unwrap_or(0).saturating_add(page),
            }
            .min(count - 1);
            state.keyboard_focus = Some(
                if view == super::diagnostic_views::DiagnosticView::Snapshots {
                    HitTarget::CompareSnapshot(state.snapshots[i].id)
                } else {
                    HitTarget::ToolJump(i)
                },
            );
            let y = i as f32 * 74.0;
            state.overlay_scroll = state
                .overlay_scroll
                .min(y)
                .max(y + 64.0 - height)
                .clamp(0.0, max);
            return true;
        }
        let step = (height - 24.0).max(24.0);
        state.overlay_scroll = match key {
            0x21 => state.overlay_scroll.min(max) - step,
            0x22 => state.overlay_scroll + step,
            0x24 if state.text_focus.is_none() => 0.0,
            0x23 if state.text_focus.is_none() => max,
            _ => return false,
        }
        .clamp(0.0, max);
        true
    }

    fn key(&mut self, key: u32, modifiers: Modifiers) {
        let ctrl = modifiers.control && !modifiers.alt && !modifiers.windows;
        let plain = !modifiers.control && !modifiers.alt && !modifiers.windows;
        let right_drawer = self.size.width < crate::layout::NARROW_WIDTH && self.state.right_open;
        let overlay = self.state.active_modal.is_some()
            || self.state.active_drawer.is_some()
            || self.state.context_menu.is_some();
        if right_drawer
            && !overlay
            && matches!(
                self.state.keyboard_focus,
                Some(HitTarget::Tree(_) | HitTarget::ExpandTree(_))
            )
        {
            self.state.keyboard_focus = None;
        }
        if key == 0x1B {
            if self.state.context_menu.take().is_some() {
                self.state.new_menu = false;
                self.state.keyboard_focus = None;
            } else if matches!(self.state.active_modal, Some(ActiveModal::DangerGuard)) {
                self.activate(HitTarget::CloseOverlay);
            } else if let Some(focus) = self.state.text_focus.take() {
                match focus {
                    TextFocus::Inspector(_) => self.activate(HitTarget::ResetEdit),
                    TextFocus::Address => self.state.address_input = self.state.path().into(),
                    TextFocus::Search if self.state.search_active => {
                        self.state.search_active = false;
                    }
                    _ => {}
                }
                self.state.keyboard_focus = None;
            } else if overlay {
                self.activate(HitTarget::CloseOverlay);
            } else if self.state.search_active {
                self.activate(HitTarget::CloseSearch);
            } else if self.state.right_open
                && self.state.right_mode == RightMode::Inspector
                && self
                    .state
                    .inspector_draft
                    .as_ref()
                    .is_some_and(|d| d.dirty && !d.submitting)
            {
                self.activate(HitTarget::ResetEdit);
                self.state.keyboard_focus = None;
            } else if right_drawer {
                self.activate(HitTarget::CloseRight);
            }
            self.drag = None;
            self.pressed = None;
            self.state.motion.pressed = None;
            self.text_history = text_input::TextHistory::default();
            return;
        }
        if self.state.context_menu.is_some() {
            if plain {
                match key {
                    0x26 => {
                        self.state.step_context_menu(false);
                        return;
                    }
                    0x28 => {
                        self.state.step_context_menu(true);
                        return;
                    }
                    13 => {
                        if let Some(menu) = self.state.context_menu.clone()
                            && let Some(sel) = menu.selected
                            && let Some(ContextMenuEntry::Item {
                                action,
                                enabled: true,
                                ..
                            }) = self.state.context_entries(&menu).get(sel).copied()
                        {
                            self.activate(HitTarget::Context(action));
                        }
                        return;
                    }
                    _ => {}
                }
            }
            return;
        }
        let registry_visible =
            self.state.sidebar_mode == SidebarMode::RegistryTree && !self.state.search_active;
        if ctrl && (key == b'K' as u32 || (modifiers.shift && key == b'P' as u32)) {
            if !overlay {
                self.activate(HitTarget::CommandPalette);
            }
            return;
        }
        if ctrl && key == 13 {
            if self.state.active_modal == Some(ActiveModal::Search)
                || (!overlay
                    && self.state.search_active
                    && (self.state.text_focus == Some(TextFocus::Search)
                        || matches!(self.state.keyboard_focus, Some(HitTarget::SearchResult(_)))))
            {
                self.activate(HitTarget::PinSearch);
            } else if !overlay
                && (!self.state.search_active
                    || matches!(self.state.text_focus, Some(TextFocus::Inspector(_))))
                && self.state.sidebar_mode == SidebarMode::RegistryTree
                && self.state.right_open
                && self.state.right_mode == RightMode::Inspector
                && matches!(self.state.text_focus, Some(TextFocus::Inspector(_)) | None)
                && !matches!(self.state.keyboard_focus, Some(HitTarget::Tree(_)))
            {
                self.activate(HitTarget::ApplyEdit);
            }
            return;
        }
        if plain && self.state.active_modal == Some(ActiveModal::Commands) {
            let commands = self.state.palette_commands();
            if matches!(key, 0x26 | 0x28) && !commands.is_empty() {
                self.state.command_selected = if key == 0x26 {
                    self.state.command_selected.saturating_sub(1)
                } else {
                    (self.state.command_selected + 1).min(commands.len() - 1)
                };
                let y =
                    super::command_palette::selected_y(&self.state, self.state.command_selected);
                let visible_h =
                    (super::command_palette::modal_height(&self.state) - 180.0).max(68.0);
                self.state.overlay_scroll = self
                    .state
                    .overlay_scroll
                    .min(y)
                    .max((y + 34.0 - visible_h).max(0.0));
                return;
            }
            if key == 13 && self.state.text_focus == Some(TextFocus::Command) {
                if let Some(&index) = commands.get(self.state.command_selected) {
                    self.activate(HitTarget::RunCommand(index));
                }
                return;
            }
        }
        if plain && self.state.active_modal.is_some() && self.overlay_keys(key) {
            return;
        }
        if !overlay {
            let shortcut = if ctrl {
                match key {
                    0x4C => Some(HitTarget::Focus(TextFocus::Address)),
                    0x46 | 0x45 => Some(HitTarget::Search),
                    0x48 if self.state.text_focus.is_none()
                        || self.state.text_focus == Some(TextFocus::Search) =>
                    {
                        Some(HitTarget::OpenFindReplace)
                    }
                    0x54 => Some(HitTarget::NewTab),
                    0x57 => Some(HitTarget::CloseTab(self.state.active().id)),
                    9 => {
                        let count = self.state.tabs.len();
                        let next = (self.state.active_tab
                            + if modifiers.shift { count - 1 } else { 1 })
                            % count;
                        Some(HitTarget::Tab(self.state.tabs[next].id))
                    }
                    0x44 => Some(HitTarget::ToggleBookmark),
                    0x5A if self.state.text_focus.is_none() => Some(HitTarget::Undo),
                    0x59 if self.state.text_focus.is_none() => Some(HitTarget::Redo),
                    0x43 if self.state.text_focus.is_none() => {
                        match self.state.keyboard_focus {
                            Some(HitTarget::Tree(i) | HitTarget::ExpandTree(i))
                                if registry_visible =>
                            {
                                let Some(node) = self.state.tree_nodes.get(i) else {
                                    return;
                                };
                                if node.path.contains('\\') {
                                    self.commands.push(UiCommand::CopySubkey(node.path.clone()));
                                } else {
                                    self.commands.push(UiCommand::CopyText(node.path.clone()));
                                }
                            }
                            _ if registry_visible => {
                                let names = self.state.selected_copy_value_names();
                                if !names.is_empty() {
                                    self.commands.push(UiCommand::CopyValues {
                                        path: self.state.path().to_owned(),
                                        names,
                                    });
                                } else if self.state.path().contains('\\') {
                                    self.commands
                                        .push(UiCommand::CopySubkey(self.state.path().to_owned()));
                                } else {
                                    self.commands
                                        .push(UiCommand::CopyText(self.state.path().to_owned()));
                                }
                            }
                            _ => return,
                        };
                        return;
                    }
                    0x56 if self.state.text_focus.is_none()
                        && registry_visible
                        && !self.state.read_only_lock
                        && self.state.internal_clipboard.is_some() =>
                    {
                        let target_path = match self.state.keyboard_focus {
                            Some(HitTarget::Tree(i) | HitTarget::ExpandTree(i)) => {
                                let Some(node) = self.state.tree_nodes.get(i) else {
                                    return;
                                };
                                node.path.clone()
                            }
                            _ => self.state.path().to_owned(),
                        };
                        self.commands.push(UiCommand::PasteToKey(target_path));
                        return;
                    }
                    _ => None,
                }
            } else if modifiers.alt && !modifiers.control && !modifiers.windows {
                match key {
                    0x44 => Some(HitTarget::Focus(TextFocus::Address)),
                    0x25 => Some(HitTarget::Back),
                    0x27 => Some(HitTarget::Forward),
                    0x26 => Some(HitTarget::Up),
                    _ => None,
                }
            } else if plain && key == 0x74 {
                Some(HitTarget::Refresh)
            } else if plain
                && key == 0x71
                && registry_visible
                && !right_drawer
                && self.state.text_focus.is_none()
                && matches!(
                    self.state.keyboard_focus,
                    Some(HitTarget::Tree(_) | HitTarget::ExpandTree(_))
                )
            {
                Some(HitTarget::RenameKey)
            } else {
                None
            };
            if let Some(target) = shortcut {
                if self.size.width < crate::layout::NARROW_WIDTH
                    && matches!(
                        target,
                        HitTarget::Tab(_)
                            | HitTarget::NewTab
                            | HitTarget::CloseTab(_)
                            | HitTarget::RenameKey
                    )
                {
                    self.state.right_open = false;
                }
                self.activate(target);
                return;
            }
        }
        if !plain && !(ctrl && self.state.text_focus.is_some()) {
            return;
        }
        if !overlay
            && registry_visible
            && !right_drawer
            && plain
            && self.state.text_focus.is_none()
            && let Some(HitTarget::Tree(index)) = self.state.keyboard_focus
        {
            let rows = self.state.visible_tree();
            let Some(pos) = rows.iter().position(|i| *i == index) else {
                self.state.keyboard_focus = None;
                return;
            };
            let target = match key {
                0x26 => Some(HitTarget::Tree(rows[pos.saturating_sub(1)])),
                0x28 => Some(HitTarget::Tree(rows[(pos + 1).min(rows.len() - 1)])),
                0x27 if !self.state.tree_nodes[index].expanded => {
                    Some(HitTarget::ExpandTree(index))
                }
                0x25 if self.state.tree_nodes[index].expanded => Some(HitTarget::ExpandTree(index)),
                13 => Some(HitTarget::Tree(index)),
                _ => None,
            };
            if let Some(target) = target {
                self.activate(target.clone());
                if let HitTarget::Tree(i) = target {
                    self.state.keyboard_focus = Some(HitTarget::Tree(i));
                    let pos = rows.iter().position(|row| *row == i).expect("visible tree");
                    let height = self.scroll_viewport(ScrollArea::Tree).map_or(30.0, |v| v.0);
                    self.state.tree_scroll = self
                        .state
                        .tree_scroll
                        .min(pos as f32 * 30.0)
                        .max(((pos + 1) as f32 * 30.0 - height).max(0.0));
                }
                return;
            }
        }
        let search_open =
            self.state.search_active || self.state.active_modal == Some(ActiveModal::Search);
        let search_list_focus = self.state.text_focus == Some(TextFocus::Search)
            || (self.state.text_focus.is_none()
                && matches!(
                    self.state.keyboard_focus,
                    Some(HitTarget::SearchResult(_)) | None
                ));
        if plain && search_list_focus && search_open && matches!(key, 0x26 | 0x28) {
            let order = self.state.search_order();
            if !order.is_empty() {
                let pos = self
                    .state
                    .search_selected
                    .and_then(|selected| order.iter().position(|i| *i == selected));
                let next = match pos {
                    Some(i) if key == 0x26 => i.saturating_sub(1),
                    Some(i) => (i + 1).min(order.len() - 1),
                    None => 0,
                };
                self.state.search_selected = Some(order[next]);
                if self.state.text_focus.is_none() {
                    self.state.keyboard_focus = Some(HitTarget::SearchResult(order[next]));
                }
                let groups = if self.state.search_key_results.is_empty()
                    || self.state.search_key_results.contains(&order[next])
                {
                    1
                } else {
                    2
                };
                let y = (next + groups) as f32 * 44.0;
                if self.state.search_active {
                    self.state.search_scroll = self.state.search_scroll.min(y).max(
                        (y + 44.0
                            - self
                                .scroll_viewport(ScrollArea::SearchResults)
                                .map_or(164.0, |v| v.0))
                        .max(0.0),
                    );
                } else {
                    self.state.overlay_scroll = self.state.overlay_scroll.min(y).max(
                        (y + 44.0
                            - self
                                .scroll_viewport(ScrollArea::Overlay)
                                .map_or(204.0, |v| v.0))
                        .max(0.0),
                    );
                }
            }
            return;
        }
        if plain
            && search_list_focus
            && search_open
            && key == 13
            && let Some(selected) = self.state.search_selected
            && selected < self.state.search_results.len()
        {
            if self.state.search_active {
                let cmd = self.state.search_navigation(selected);
                self.state.search_active = false;
                self.state.text_focus = None;
                self.state.keyboard_focus = None;
                self.commands.push(cmd);
            } else {
                self.activate(HitTarget::SearchResult(selected));
            }
            return;
        }
        if key == 13
            && !overlay
            && registry_visible
            && (self.state.right_mode == RightMode::Inspector || !self.state.right_open)
            && self.state.text_focus.is_none()
            && self.state.selected_value.is_some()
            && let Some(d) = &self.state.inspector_draft
        {
            let field = match &d.editor {
                DraftEditor::Text(_) => InspectorField::Text,
                DraftEditor::Bytes(_) => InspectorField::Binary,
                DraftEditor::Number { .. } => InspectorField::Hex,
                DraftEditor::Multi(lines) if !lines.is_empty() => InspectorField::MultiLine(0),
                DraftEditor::Multi(_) => return,
            };
            if self.state.keyboard_focus.is_none()
                || matches!(self.state.keyboard_focus, Some(HitTarget::Value(_)))
            {
                self.state.right_open = true;
                self.state.right_mode = RightMode::Inspector;
                self.state.inspector_pivot = InspectorPivot::Data;
                self.activate(HitTarget::Focus(TextFocus::Inspector(field)));
                return;
            }
        }
        if matches!(key, 13 | 32) && self.state.text_focus.is_none() {
            if let Some(target) = self.state.keyboard_focus.clone() {
                if right_drawer && !overlay && matches!(target, HitTarget::Value(_)) {
                    return;
                }
                self.activate(target);
                return;
            }
            if overlay {
                if key == 13 && self.state.active_modal == Some(ActiveModal::Privilege) {
                    self.activate(HitTarget::ConfirmPrivilege);
                } else {
                    self.activate(HitTarget::CloseOverlay);
                }
                return;
            }
        }
        if plain && key == 9 {
            self.cycle_focus(modifiers.shift);
            return;
        }
        if self.state.text_focus.is_some() {
            if key == 13 && !ctrl {
                self.submit_input(modifiers.shift);
            } else if let Some(command) =
                self.text_history
                    .key(&mut self.state, key, ctrl, modifiers.shift)
            {
                self.commands.push(command);
            }
        } else if !overlay
            && registry_visible
            && !right_drawer
            && matches!(self.state.keyboard_focus, Some(HitTarget::Value(_)) | None)
        {
            match key {
                0x26 | 0x28 => {
                    let rows = self.state.visible_values();
                    if !rows.is_empty() {
                        let pos = self
                            .state
                            .selected_value
                            .and_then(|i| rows.iter().position(|&j| j == i));
                        let next = match pos {
                            Some(i) if key == 0x26 => i.saturating_sub(1),
                            Some(i) => (i + 1).min(rows.len() - 1),
                            None => 0,
                        };
                        self.activate(HitTarget::Value(rows[next]));
                        self.state.keyboard_focus = Some(HitTarget::Value(rows[next]));
                        let l = WorkspaceLayout::new(self.size, self.state.workspace_options());
                        self.state.values_scroll =
                            self.state.values_scroll.min(next as f32 * 32.0).max(
                                ((next + 1) as f32 * 32.0
                                    - self
                                        .scroll_viewport(ScrollArea::Values)
                                        .map_or(l.table_body.height, |v| v.0))
                                .max(0.0),
                            );
                    }
                }
                0x2E => self.activate(HitTarget::DeleteValue),
                _ => {}
            }
        }
    }
    fn submit_input(&mut self, shift: bool) {
        match self.state.text_focus {
            Some(TextFocus::Address) => {
                if !self.state.address_input.trim().is_empty() {
                    self.commands
                        .push(UiCommand::Navigate(self.state.address_input.clone()));
                    self.state.text_focus = None;
                }
            }
            Some(TextFocus::Search) => self.activate(HitTarget::RunSearch),
            Some(TextFocus::AppSearch) => self.activate(HitTarget::AppScanPortable),
            Some(TextFocus::Mcp) if !shift => self.activate(HitTarget::SendMcp),
            Some(TextFocus::NewName | TextFocus::NewValueName) => {
                self.activate(HitTarget::SubmitNew)
            }
            Some(TextFocus::NewValueData)
                if shift && self.state.new_type == regis_core::RegType::MultiSz =>
            {
                self.edit_text(|s, t| s.replace(t, "\n"))
            }
            Some(TextFocus::NewValueData) => self.activate(HitTarget::SubmitNew),
            Some(TextFocus::ConfirmName) => {}
            Some(TextFocus::Inspector(InspectorField::Text | InspectorField::Binary))
            | Some(TextFocus::Mcp) => self.edit_text(|s, t| s.replace(t, "\n")),
            Some(TextFocus::Inspector(_)) => {}
            _ => {}
        }
    }
    fn cycle_focus(&mut self, backwards: bool) {
        let targets = widgets::modal::focus_targets(&self.hits);
        if targets.is_empty() {
            return;
        }
        let current = self
            .state
            .text_focus
            .map(HitTarget::Focus)
            .or(self.state.keyboard_focus.clone());
        let index = current
            .as_ref()
            .and_then(|target| targets.iter().position(|t| t == target));
        let next = match index {
            Some(i) if backwards => (i + targets.len() - 1) % targets.len(),
            Some(i) => (i + 1) % targets.len(),
            None if backwards => targets.len() - 1,
            None => 0,
        };
        if let HitTarget::Focus(focus) = targets[next] {
            if focus == TextFocus::Search
                && !self.state.search_active
                && self.state.active_modal.is_none()
            {
                // Tab only moves focus. Enter/Space explicitly opens the search workspace.
                self.state.text_focus = None;
            } else {
                self.activate(HitTarget::Focus(focus));
            }
        } else {
            self.state.text_focus = None;
        }
        self.state.suppress_focus_ring = false;
        self.state.keyboard_focus = Some(targets[next].clone());
    }
}
#[cfg(test)]
#[path = "tests/widgets.rs"]
mod widget_tests;

impl Default for RegisView {
    fn default() -> Self {
        Self::new(UiState::default())
    }
}
impl WindowHandler for RegisView {
    fn on_event(&mut self, event: InputEvent) -> bool {
        if !matches!(event, InputEvent::MouseMove { .. } | InputEvent::Tick) {
            self.state.tooltip.hide();
        }
        let searching = self.state.search_state == LoadState::Loading;
        match event {
            InputEvent::MouseDown {
                position, button, ..
            } => {
                self.last_mouse_pos = Some(position);
                self.mouse_down(position, button);
            }
            InputEvent::MouseMove { position, .. } => {
                self.last_mouse_pos = Some(position);
                if self.drag.is_none()
                    && self.state.hovered.as_ref() == self.hits.hit_test(position)
                {
                    return false;
                }
                let tip = if self.pressed.is_none() && self.drag.is_none() {
                    self.hits
                        .regions()
                        .iter()
                        .rev()
                        .find(|hit| hit.rect.contains(position))
                        .and_then(|hit| {
                            tooltip::label(&hit.target, &self.state).map(|text| tooltip::Tip {
                                target: hit.target.clone(),
                                anchor: hit.rect,
                                text,
                            })
                        })
                } else {
                    None
                };
                self.state.tooltip.hover(tip);
                self.mouse_move(position);
            }
            InputEvent::MouseUp {
                position,
                button,
                modifiers,
            } => {
                self.last_mouse_pos = Some(position);
                self.mouse_up_with_modifiers(position, button, modifiers);
            }
            InputEvent::DoubleClick {
                position, button, ..
            } => {
                self.last_mouse_pos = Some(position);
                self.double_click(position, button);
            }
            InputEvent::MouseWheel {
                position,
                delta,
                horizontal,
                ..
            } => self.scroll(position, delta, horizontal),
            InputEvent::KeyDown { key, modifiers, .. } => self.key(key, modifiers),
            InputEvent::Char(c) => {
                if !c.is_control() {
                    self.edit_text(|s, t| s.replace(t, &c.to_string()));
                }
            }
            InputEvent::Resize { size, .. } => {
                if size.width < crate::layout::NARROW_WIDTH
                    && self.size.width >= crate::layout::NARROW_WIDTH
                    && !(self.state.active_modal.is_none()
                        && self.state.active_drawer.is_none()
                        && matches!(
                            self.state.text_focus,
                            Some(TextFocus::Inspector(_) | TextFocus::Mcp)
                        ))
                {
                    self.state.right_open = false;
                    self.state.return_focus = None;
                    if self.state.active_modal.is_none()
                        && self.state.active_drawer.is_none()
                        && self.state.context_menu.is_none()
                    {
                        if matches!(
                            self.state.text_focus,
                            Some(TextFocus::Inspector(_) | TextFocus::Mcp)
                        ) {
                            self.state.text_focus = None;
                            self.text_history = text_input::TextHistory::default();
                        }
                        if self.state.text_focus.is_none() {
                            self.state.keyboard_focus = None;
                        }
                    }
                }
                self.size = size;
                self.tree_click = None;
                self.pressed = None;
                self.drag = None;
                self.hits.clear();
            }
            InputEvent::Maximized(maximized) => self.state.maximized = maximized,
            InputEvent::MouseLeave => {
                self.last_mouse_pos = None;
                self.state.hovered = None;
                self.state.hovered_byte = None;
            }
            InputEvent::CancelPointer => {
                self.tree_click = None;
                self.pressed = None;
                self.state.motion.pressed = None;
                self.drag = None;
                self.state.hovered = None;
            }
            InputEvent::Close => return false,
            InputEvent::Tick => return false,
        }
        if searching
            && self.state.search_state == LoadState::Idle
            && !self.commands.contains(&UiCommand::StopSearch)
        {
            self.commands.push(UiCommand::StopSearch);
        }
        true
    }
    fn paint(&mut self, ctx: &mut DrawCtx<'_>, size: Size) {
        self.size = size;
        self.resources = Some(ctx.resources());
        ctx.try_draw(|ctx| render(ctx, size, &self.state, &mut self.hits));
        self.state.tab_scroll = self.state.tab_viewport.get().4;
        if self.drag.is_none()
            && let Some(pos) = self.last_mouse_pos
        {
            self.state.hovered = self.hits.hit_test(pos).cloned();
            self.state.hovered_byte = match self.state.hovered {
                Some(HitTarget::Byte(i)) => Some(i),
                _ => None,
            };
        }
        self.state.tooltip.reconcile(&self.hits);
        for hit in self.hits.regions() {
            if let HitTarget::VerifyApproval(id) = hit.target {
                self.state
                    .approval_presented
                    .entry(id)
                    .or_insert(self.state.motion.frame.elapsed);
            }
        }
    }
    fn on_frame(&mut self, frame: crate::anim::AnimFrame) -> bool {
        let previous_time = self.state.motion.frame.elapsed;
        let was_active = self.state.motion.request() != crate::anim::FrameRequest::IDLE;
        let s = &mut self.state;
        let tooltip_changed = s.tooltip.advance(frame);
        let loading = s.values_state == LoadState::Loading
            || s.app_filter.index_in_progress
            || (s.sidebar_mode == SidebarMode::ByApp
                && (s.app_filter.apps_state == LoadState::Loading
                    || s.app_filter.hits_state == LoadState::Loading))
            || s.any_diagnostic_busy()
            || ((s.search_active || s.active_modal == Some(ActiveModal::Search))
                && s.search_state == LoadState::Loading)
            || (s.left_open
                && s.tree_nodes
                    .iter()
                    .any(|node| node.children_state == LoadState::Loading)
                && s.visible_tree()
                    .iter()
                    .any(|&i| s.tree_nodes[i].children_state == LoadState::Loading));
        let overlay = s.active_modal.is_some() || s.active_drawer.is_some();
        s.motion.advance(
            frame,
            s.hovered.as_ref(),
            s.inspector_pivot,
            overlay,
            loading,
        );
        s.motion.menu.set_visible(s.context_menu.is_some(), frame);
        s.motion.sync_focus(s.text_focus);
        s.motion
            .switches([s.read_only_lock, s.pro_mode, s.mcp_connected]);
        for toast in &s.toasts {
            s.motion
                .toast_started
                .entry(toast.id)
                .or_insert(frame.elapsed);
        }
        let toast_count = s.toasts.len();
        s.toasts.retain(|t| {
            frame.elapsed - s.motion.toast_started[&t.id] < std::time::Duration::from_secs(5)
        });
        s.motion
            .toast_started
            .retain(|id, _| s.toasts.iter().any(|t| t.id == *id));
        s.approval_presented
            .retain(|id, _| s.pending_approvals.iter().any(|a| a.id == *id));
        s.approval_verified
            .retain(|id| s.pending_approvals.iter().any(|a| a.id == *id));
        tooltip_changed
            || toast_count != s.toasts.len()
            || was_active
            || s.motion.request() != crate::anim::FrameRequest::IDLE
            || s.approval_presented.values().any(|start| {
                let end = *start + std::time::Duration::from_secs(1);
                previous_time < end && frame.elapsed >= end
            })
    }
    fn frame_request(&self, _frame: crate::anim::AnimFrame) -> crate::anim::FrameRequest {
        let mut request = self
            .state
            .motion
            .request()
            .merge(self.state.tooltip.request(self.state.motion.frame));
        for start in self.state.approval_presented.values() {
            let end = *start + std::time::Duration::from_secs(1);
            if end > self.state.motion.frame.elapsed {
                request = request.merge(crate::anim::FrameRequest::at(end));
            }
        }
        request
    }
    fn preferred_theme(&self) -> crate::theme::ThemeMode {
        self.state.theme_mode
    }
    fn theme_changed(
        &mut self,
        mode: crate::theme::ThemeMode,
        palette: crate::theme::ThemePalette,
    ) {
        self.state.theme_mode = mode;
        self.state.palette = palette;
    }
    fn render_mode_changed(&mut self, mode: crate::d2d::RenderMode) {
        self.state.render_label = match mode {
            crate::d2d::RenderMode::Hardware => "硬件渲染",
            crate::d2d::RenderMode::Warp => "WARP",
            crate::d2d::RenderMode::Cpu => "CPU",
        }
        .into();
    }
    fn titlebar_interactive_rects(&self) -> Vec<crate::Rect> {
        self.hits
            .regions()
            .iter()
            .filter(|hit| {
                hit.rect.y < crate::chrome::CAPTION_HEIGHT
                    && hit.rect.bottom() > 0.0
                    && !matches!(
                        hit.target,
                        HitTarget::Block
                            | HitTarget::ScrollBlock
                            | HitTarget::Scroll(ScrollTarget {
                                area: ScrollArea::Tabs,
                                ..
                            })
                    )
            })
            .map(|hit| hit.rect)
            .collect()
    }
    fn is_dragging(&self) -> bool {
        self.drag.is_some()
    }
    fn cursor(&self) -> CursorKind {
        if let Some(Drag::Splitter { side, .. }) = &self.drag {
            return match side {
                Splitter::Dock => CursorKind::ResizeVertical,
                Splitter::Left | Splitter::Right | Splitter::TableCol(_) => {
                    CursorKind::ResizeHorizontal
                }
            };
        }
        match &self.state.hovered {
            Some(HitTarget::Focus(_)) => CursorKind::Text,
            Some(HitTarget::Splitter(Splitter::Dock)) => CursorKind::ResizeVertical,
            Some(HitTarget::Splitter(_)) => CursorKind::ResizeHorizontal,
            Some(HitTarget::PinDrag(_)) => CursorKind::Crosshair,
            Some(
                HitTarget::Block
                | HitTarget::Disabled(_)
                | HitTarget::ScrollBlock
                | HitTarget::Scroll(_)
                | HitTarget::DismissOverlay
                | HitTarget::DismissRight,
            )
            | None => CursorKind::Arrow,
            _ => CursorKind::Hand,
        }
    }
}
