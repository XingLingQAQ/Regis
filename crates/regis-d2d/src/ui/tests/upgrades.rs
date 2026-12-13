use super::*;
use regis_core::{RegType, shield::RiskTier};

fn sample_app_filter() -> AppFilterState {
    AppFilterState {
        apps: vec![
            AppEntry {
                id: "vscode".into(),
                name: "Visual Studio Code".into(),
                publisher: "Microsoft Corporation".into(),
                version: "1.96.0".into(),
                install_path: r"C:\Users\Dev\AppData\Local\Programs\Microsoft VS Code".into(),
                arch: AppArch::X64,
                hit_count: 3,
                portable: false,
            },
            AppEntry {
                id: "7zip".into(),
                name: "7-Zip".into(),
                publisher: "Igor Pavlov".into(),
                version: "24.08".into(),
                install_path: r"C:\Program Files\7-Zip".into(),
                arch: AppArch::X64,
                hit_count: 1,
                portable: false,
            },
        ],
        apps_state: LoadState::Ready,
        app_icons: std::collections::HashMap::new(),
        selected_app: Some(0),
        app_query: String::new(),
        hits: vec![
            AppRegistryHit {
                path: r"HKCU\Software\Microsoft\VSCode".into(),
                value_name: Some("TelemetryLevel".into()),
                preview: "off".into(),
                reg_type: Some(RegType::Sz),
                category: AppCategory::Config,
                confidence: AppConfidence::Exact,
                tier: RiskTier::T2,
                view_32: false,
            },
            AppRegistryHit {
                path: r"HKCU\Software\Classes\.rs".into(),
                value_name: Some("(默认)".into()),
                preview: "VSCode.rs".into(),
                reg_type: Some(RegType::Sz),
                category: AppCategory::FileAssoc,
                confidence: AppConfidence::Exact,
                tier: RiskTier::T2,
                view_32: false,
            },
            AppRegistryHit {
                path: r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run".into(),
                value_name: Some("CodeHelper".into()),
                preview: r"C:\Users\Dev\code.exe".into(),
                reg_type: Some(RegType::Sz),
                category: AppCategory::StartupService,
                confidence: AppConfidence::Inferred,
                tier: RiskTier::T1,
                view_32: false,
            },
        ],
        hits_state: LoadState::Ready,
        selected_hit: None,
        category: AppCategory::All,
        include_inferred: false,
        result_query: String::new(),
        apps_scroll: 0.0,
        results_scroll: 0.0,
        ..AppFilterState::default()
    }
}

#[test]
fn context_menu_place_prevents_window_overflow() {
    let bounds = crate::Rect::new(0.0, 0.0, 960.0, 600.0);
    let size = crate::Size::new(240.0, 260.0);
    let bottom_right = crate::ui::widgets::context_menu::place_menu(
        crate::Point::new(950.0, 590.0),
        size,
        bounds,
    );
    assert!(bottom_right.x >= 6.0);
    assert!(bottom_right.y >= 6.0);
    assert!(bottom_right.right() <= bounds.right() - 6.0 + 0.01);
    assert!(bottom_right.bottom() <= bounds.bottom() - 6.0 + 0.01);

    let top_left = crate::ui::widgets::context_menu::place_menu(
        crate::Point::new(0.0, 0.0),
        size,
        bounds,
    );
    assert!(top_left.x >= 6.0);
    assert!(top_left.y >= 6.0);
}

#[test]
fn context_menu_covers_all_six_areas_with_disabled_states_and_dispatch() {
    let mut s = sample::workspace();
    // 1. TreeNode on subkey vs root key
    let subkey = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced";
    s.context_menu = Some(ContextMenu::new(
        crate::Point::default(),
        ContextMenuKind::TreeNode {
            path: subkey.into(),
            index: 1,
        },
    ));
    let entries = s.context_entries(s.context_menu.as_ref().unwrap());
    for action in [
        ContextAction::ToggleExpand,
        ContextAction::NewKey,
        ContextAction::Rename,
        ContextAction::Delete,
        ContextAction::CopyPath,
        ContextAction::CopyKeyName,
        ContextAction::MirrorHive,
        ContextAction::MirrorWow64,
        ContextAction::ToggleBookmark,
        ContextAction::ExportKeyReg,
        ContextAction::ScanKeyLinter,
        ContextAction::AnalyzeKeyBloat,
    ] {
        assert!(
            entries
                .iter()
                .any(|e| matches!(e, ContextMenuEntry::Item { action: a, .. } if *a == action)),
            "missing tree action {action:?}"
        );
    }
    assert_eq!(
        s.activate(HitTarget::Context(ContextAction::ExportKeyReg)),
        [UiCommand::ExportKeyReg(subkey.into())]
    );

    s.context_menu = Some(ContextMenu::new(
        crate::Point::default(),
        ContextMenuKind::TreeNode {
            path: subkey.into(),
            index: 1,
        },
    ));
    assert_eq!(
        s.activate(HitTarget::Context(ContextAction::ScanKeyLinter)),
        [UiCommand::ScanKeyLinter(subkey.into())]
    );

    s.context_menu = Some(ContextMenu::new(
        crate::Point::default(),
        ContextMenuKind::TreeNode {
            path: subkey.into(),
            index: 1,
        },
    ));
    assert_eq!(
        s.activate(HitTarget::Context(ContextAction::AnalyzeKeyBloat)),
        [UiCommand::AnalyzeKeyBloat(subkey.into())]
    );

    // Root key disables Rename and Delete
    let root_menu = ContextMenu::new(
        crate::Point::default(),
        ContextMenuKind::TreeNode {
            path: "HKCU".into(),
            index: 0,
        },
    );
    let root_entries = s.context_entries(&root_menu);
    for action in [ContextAction::Rename, ContextAction::Delete] {
        let enabled = root_entries.iter().find_map(|e| match *e {
            ContextMenuEntry::Item {
                action: a, enabled, ..
            } if a == action => Some(enabled),
            _ => None,
        });
        assert_eq!(enabled, Some(false));
    }

    // 2. ValueRow & 3. ValueBlank
    let val_menu = ContextMenu::new(
        crate::Point::default(),
        ContextMenuKind::ValueRow {
            path: subkey.into(),
            index: 0,
        },
    );
    let val_entries = s.context_entries(&val_menu);
    for action in [
        ContextAction::EditValue,
        ContextAction::RenameValue,
        ContextAction::Delete,
        ContextAction::CopyName,
        ContextAction::CopyData,
        ContextAction::CopyHex,
        ContextAction::NewTypedValue(RegType::Sz),
        ContextAction::NewTypedValue(RegType::Dword),
        ContextAction::NewTypedValue(RegType::Qword),
        ContextAction::NewTypedValue(RegType::MultiSz),
        ContextAction::NewTypedValue(RegType::ExpandSz),
        ContextAction::NewTypedValue(RegType::Binary),
    ] {
        assert!(
            val_entries
                .iter()
                .any(|e| matches!(e, ContextMenuEntry::Item { action: a, .. } if *a == action)),
            "missing value action {action:?}"
        );
    }

    s.context_menu = Some(ContextMenu::new(
        crate::Point::default(),
        ContextMenuKind::ValueBlank {
            path: subkey.into(),
        },
    ));
    assert_eq!(
        s.activate(HitTarget::Context(ContextAction::Refresh)),
        [UiCommand::Refresh]
    );

    // 4. Tab context menu
    let tab_id = s.tabs[0].id;
    s.context_menu = Some(ContextMenu::new(
        crate::Point::default(),
        ContextMenuKind::Tab { tab_id, index: 0 },
    ));
    let tab_entries = s.context_entries(s.context_menu.as_ref().unwrap());
    assert!(tab_entries.iter().any(|e| matches!(
        e,
        ContextMenuEntry::Item {
            action: ContextAction::DuplicateTab,
            enabled: true,
            ..
        }
    )));
    assert_eq!(
        s.activate(HitTarget::Context(ContextAction::DuplicateTab)),
        [UiCommand::DuplicateTab(tab_id)]
    );

    // 5. TextInput context menu (with selection enabled vs empty)
    s.text_focus = Some(TextFocus::Address);
    s.address_input = "HKCU".into();
    s.text_selection = crate::ui::text_input::TextSelection {
        anchor: 0,
        caret: 4,
    };
    s.text_can_undo = true;
    s.text_can_redo = false;
    let text_menu = ContextMenu::new(
        crate::Point::default(),
        ContextMenuKind::TextInput {
            focus: TextFocus::Address,
        },
    );
    let text_entries = s.context_entries(&text_menu);
    for (action, expected_enabled) in [
        (ContextAction::TextUndo, true),
        (ContextAction::TextRedo, false),
        (ContextAction::TextCut, true),
        (ContextAction::TextCopy, true),
        (ContextAction::TextSelectAll, true),
        (ContextAction::TextClear, true),
    ] {
        let enabled = text_entries.iter().find_map(|e| match *e {
            ContextMenuEntry::Item {
                action: a, enabled, ..
            } if a == action => Some(enabled),
            _ => None,
        });
        assert_eq!(enabled, Some(expected_enabled), "text action {action:?}");
    }

    // 6. HistoryEntry context menu (with RollbackHistory)
    s.context_menu = Some(ContextMenu::new(
        crate::Point::default(),
        ContextMenuKind::HistoryEntry {
            target: None,
            id: 42,
            path: subkey.into(),
            value_text: Some("1".into()),
        },
    ));
    let hist_entries = s.context_entries(s.context_menu.as_ref().unwrap());
    assert!(hist_entries.iter().any(|e| matches!(
        e,
        ContextMenuEntry::Item {
            action: ContextAction::RollbackHistory,
            enabled: true,
            ..
        }
    )));
    assert_eq!(
        s.activate(HitTarget::Context(ContextAction::RollbackHistory)),
        [UiCommand::RollbackHistory(42)]
    );
}

#[test]
fn context_menu_keyboard_step_skips_separators_and_disabled_items() {
    let mut s = sample::workspace();
    s.context_menu = Some(ContextMenu::new(
        crate::Point::default(),
        ContextMenuKind::TreeNode {
            path: "HKCU".into(),
            index: 0,
        },
    ));
    let entries = s.context_entries(s.context_menu.as_ref().unwrap());
    for _ in 0..entries.len() {
        s.step_context_menu(true);
        let sel = s.context_menu.as_ref().unwrap().selected.unwrap();
        assert!(matches!(
            entries[sel],
            ContextMenuEntry::Item { enabled: true, .. }
        ));
    }
}

#[test]
fn app_filter_view_state_filtering_and_commands_work_end_to_end() {
    let mut s = sample::workspace();
    assert_eq!(s.sidebar_mode, SidebarMode::RegistryTree);
    assert_eq!(
        s.activate(HitTarget::SidebarMode(SidebarMode::ByApp)),
        [UiCommand::LoadInstalledApps]
    );
    assert_eq!(s.sidebar_mode, SidebarMode::ByApp);

    s.app_filter = sample_app_filter();
    assert_eq!(s.app_filter.visible_apps(), [0, 1]);
    s.app_filter.app_query = "code".into();
    assert_eq!(s.app_filter.visible_apps(), [0]);
    assert_eq!(
        s.activate(HitTarget::AppScanPortable),
        [UiCommand::ScanPortableApp("code".into())]
    );

    assert_eq!(
        s.activate(HitTarget::AppItem(1)),
        [UiCommand::SelectApp("7zip".into())]
    );
    assert_eq!(s.app_filter.selected_app, Some(1));
    assert!(s.app_filter.hits.is_empty());
    assert!(s.activate(HitTarget::AppExport).is_empty());
    s.app_filter = sample_app_filter();

    // Exact only by default -> hides index 2 (Inferred)
    assert_eq!(s.app_filter.visible_hits(), [0, 1]);
    assert!(s.activate(HitTarget::AppConfidence(true)).is_empty());
    assert_eq!(s.app_filter.visible_hits(), [0, 1, 2]);
    assert!(
        s.activate(HitTarget::AppCategory(AppCategory::FileAssoc))
            .is_empty()
    );
    assert_eq!(s.app_filter.visible_hits(), [1]);
    assert!(
        s.activate(HitTarget::AppCategory(AppCategory::All))
            .is_empty()
    );
    s.app_filter.result_query = "telemetry".into();
    assert_eq!(s.app_filter.visible_hits(), [0]);
    s.app_filter.result_query.clear();

    // Single click selects hit, opens Inspector, and dispatches NavigateToValue
    assert_eq!(
        s.activate(HitTarget::AppResult(0)),
        [UiCommand::NavigateToValue {
            path: r"HKCU\Software\Microsoft\VSCode".into(),
            name: "TelemetryLevel".into(),
        }]
    );
    assert_eq!(s.app_filter.selected_hit, Some(0));
    assert!(s.right_open);
    assert_eq!(s.right_mode, RightMode::Inspector);

    assert_eq!(
        s.activate(HitTarget::AppExport),
        [UiCommand::ExportAppReg("vscode".into())]
    );
    assert_eq!(
        s.activate(HitTarget::AppRefresh),
        [UiCommand::RefreshAppFilter]
    );
}

#[cfg(windows)]
mod native {
    use super::*;
    use crate::{
        D2dResources, IconKind, Point, Rect, RenderSurface, Result, Size,
        window::{InputEvent, Modifiers, MouseButton, WindowHandler},
    };

    fn paint(view: &mut RegisView, surface: &mut RenderSurface, size: Size) -> Result<()> {
        surface.draw(|ctx| {
            view.paint(ctx, size);
            Ok(())
        })
    }

    #[test]
    fn text_context_menu_actions_run_locally_and_escape_closes_menu_first() -> Result<()> {
        let mut view = RegisView::new(sample::workspace());
        view.activate(HitTarget::Focus(TextFocus::ValueFilter));
        for ch in "abc".chars() {
            view.on_event(InputEvent::Char(ch));
        }
        assert_eq!(view.state.value_filter, "abc");

        // Open text context menu and run TextClear locally
        view.state.context_menu = Some(ContextMenu::new(
            Point::new(20.0, 20.0),
            ContextMenuKind::TextInput {
                focus: TextFocus::ValueFilter,
            },
        ));
        view.activate(HitTarget::Context(ContextAction::TextClear));
        assert_eq!(view.state.value_filter, "");
        assert!(view.drain_commands().is_empty());

        // Undo via context menu restores text locally
        view.state.context_menu = Some(ContextMenu::new(
            Point::new(20.0, 20.0),
            ContextMenuKind::TextInput {
                focus: TextFocus::ValueFilter,
            },
        ));
        view.activate(HitTarget::Context(ContextAction::TextUndo));
        assert_eq!(view.state.value_filter, "abc");

        // Esc closes context menu before clearing text focus
        view.state.context_menu = Some(ContextMenu::new(
            Point::new(20.0, 20.0),
            ContextMenuKind::TextInput {
                focus: TextFocus::ValueFilter,
            },
        ));
        view.on_event(InputEvent::KeyDown {
            key: 0x1B,
            repeat: false,
            modifiers: Modifiers::default(),
        });
        assert!(view.state.context_menu.is_none());
        assert_eq!(view.state.text_focus, Some(TextFocus::ValueFilter));
        Ok(())
    }

    #[test]
    fn minimum_960x600_renders_app_filter_view_context_menu_and_brand_mark() -> Result<()> {
        let resources = D2dResources::new()?;
        let size = Size::new(960.0, 600.0);
        let mut surface = RenderSurface::offscreen(&resources, 960, 600, 96.0)?;

        let mut state = sample::workspace();
        state.sidebar_mode = SidebarMode::ByApp;
        state.app_filter = sample_app_filter();
        let mut view = RegisView::new(state);
        view.on_event(InputEvent::Resize { size, dpi: 96.0 });
        paint(&mut view, &mut surface, size)?;

        // Verify sidebar segmented toggle, app item, and result row are registered and inside 960x600
        let regions = view.hit_map().regions();
        assert!(
            regions
                .iter()
                .any(|h| h.target == HitTarget::SidebarMode(SidebarMode::ByApp))
        );
        let app_hit = regions
            .iter()
            .find(|h| h.target == HitTarget::AppItem(0))
            .expect("app item should render");
        assert!(app_hit.rect.right() <= 960.0 && app_hit.rect.bottom() <= 600.0);
        let result_hit = regions
            .iter()
            .find(|h| h.target == HitTarget::AppResult(0))
            .expect("app result row should render");
        assert!(result_hit.rect.right() <= 960.0 && result_hit.rect.bottom() <= 600.0);

        // Right-click on app result row opens AppHit context menu
        let pt = Point::new(result_hit.rect.x + 12.0, result_hit.rect.y + 10.0);
        view.on_event(InputEvent::MouseDown {
            position: pt,
            button: MouseButton::Right,
            modifiers: Modifiers::default(),
        });
        assert!(matches!(
            view.state.context_menu.as_ref().map(|m| &m.kind),
            Some(ContextMenuKind::AppHit { .. })
        ));
        paint(&mut view, &mut surface, size)?;

        // Also render BrandMark at 16px and 20px on a clean surface
        let mut icon_surface = RenderSurface::offscreen(&resources, 48, 48, 96.0)?;
        icon_surface.draw(|ctx| {
            let fg = crate::theme::Color::from_hex(0xFFFFFF);
            ctx.draw_icon(IconKind::BrandMark, Rect::new(4.0, 4.0, 16.0, 16.0), fg)?;
            ctx.draw_icon(IconKind::BrandMark, Rect::new(24.0, 4.0, 20.0, 20.0), fg)?;
            Ok(())
        })?;
        Ok(())
    }

    #[test]
    fn inline_search_and_pure_command_palette_work_end_to_end() -> Result<()> {
        let resources = D2dResources::new()?;
        let size = Size::new(1280.0, 720.0);
        let mut surface = RenderSurface::offscreen(&resources, 1280, 720, 96.0)?;
        let ctrl = Modifiers {
            control: true,
            ..Modifiers::default()
        };

        let mut view = RegisView::new(sample::workspace());
        view.on_event(InputEvent::Resize { size, dpi: 96.0 });

        // Ctrl+K opens pure command palette modal (not search)
        view.on_event(InputEvent::KeyDown {
            key: b'K' as u32,
            repeat: false,
            modifiers: ctrl,
        });
        assert_eq!(view.state.active_modal, Some(ActiveModal::Commands));
        assert!(!view.state.search_active);
        paint(&mut view, &mut surface, size)?;
        assert!(
            view.hit_map()
                .regions()
                .iter()
                .any(|h| matches!(h.target, HitTarget::RunCommand(_)))
        );
        view.activate(HitTarget::CloseOverlay);
        assert!(view.state.active_modal.is_none());

        // Ctrl+F focuses navbar inline search box and replaces value table without modal backdrop
        view.on_event(InputEvent::KeyDown {
            key: b'F' as u32,
            repeat: false,
            modifiers: ctrl,
        });
        assert!(view.state.search_active);
        assert!(view.state.active_modal.is_none());
        assert_eq!(view.state.text_focus, Some(TextFocus::Search));
        paint(&mut view, &mut surface, size)?;

        // Scope toggle switches between Global and CurrentKey
        let results = view.state.search_results.clone();
        view.activate(HitTarget::SearchScope(false));
        assert_eq!(view.state.search_filters.range, SearchRange::CurrentKey);
        assert!(view.state.search_results.is_empty());
        view.activate(HitTarget::SearchScope(true));
        assert_eq!(view.state.search_filters.range, SearchRange::All);
        // Emulate the new search response, never navigate stale pre-filter rows.
        assert!(view.state.search_results.is_empty());
        view.activate(HitTarget::SearchResult(0));
        assert!(view.drain_commands().is_empty());
        view.state.search_results = results;
        paint(&mut view, &mut surface, size)?;

        // Single-click syncs Inspector while remaining in inline search
        view.activate(HitTarget::SearchResult(0));
        assert!(view.state.search_active);
        assert!(view.state.right_open);
        assert_eq!(view.state.right_mode, RightMode::Inspector);
        assert!(!view.drain_commands().is_empty());

        // Right-click on inline search result opens SearchHit context menu
        let row_rect = view
            .hit_map()
            .regions()
            .iter()
            .find(|h| h.target == HitTarget::SearchResult(0))
            .expect("inline search row")
            .rect;
        view.on_event(InputEvent::MouseDown {
            position: row_rect.center(),
            button: MouseButton::Right,
            modifiers: Modifiers::default(),
        });
        assert!(matches!(
            view.state.context_menu.as_ref().map(|m| &m.kind),
            Some(ContextMenuKind::SearchHit { .. })
        ));
        view.activate(HitTarget::Context(ContextAction::LocateInTree));
        assert!(!view.state.search_active);
        assert!(!view.drain_commands().is_empty());

        Ok(())
    }

    #[test]
    fn key_load_error_distinguishes_not_found_and_access_denied() -> Result<()> {
        let resources = D2dResources::new()?;
        let size = Size::new(1280.0, 720.0);
        let mut surface = RenderSurface::offscreen(&resources, 1280, 720, 96.0)?;

        // NotFound via legacy LoadState::Error("... os error 2 ...")
        let mut view = RegisView::new(sample::workspace());
        view.state.values_state = LoadState::Error("系统找不到指定的文件。 (os error 2)".into());
        assert!(matches!(
            view.state.effective_key_load_error(),
            Some(KeyLoadError::NotFound(_))
        ));
        paint(&mut view, &mut surface, size)?;
        assert!(
            view.hit_map()
                .regions()
                .iter()
                .any(|h| h.target == HitTarget::Back)
        );
        assert!(
            !view
                .hit_map()
                .regions()
                .iter()
                .any(|h| h.target == HitTarget::InspectorPivot(InspectorPivot::Permissions)
                    && h.rect.x < 700.0)
        );

        // AccessDenied via explicit KeyLoadError
        view.state
            .set_key_load_error(KeyLoadError::access_denied("拒绝访问 (os error 5)"));
        assert!(matches!(
            view.state.effective_key_load_error(),
            Some(KeyLoadError::AccessDenied(_))
        ));
        paint(&mut view, &mut surface, size)?;
        assert!(
            view.hit_map()
                .regions()
                .iter()
                .any(|h| h.target == HitTarget::InspectorPivot(InspectorPivot::Permissions))
        );
        Ok(())
    }

    #[test]
    fn undo_redo_use_fluent_curved_glyphs_and_gpu_enumerates_dxgi_adapters() {
        assert_eq!(IconKind::Undo.glyph(), Some('\u{E7A7}'));
        assert_eq!(IconKind::Redo.glyph(), Some('\u{E7A6}'));
        let adapters = crate::d2d::enumerate_dxgi_adapters();
        // Enumeration never panics and reports adapter flags accurately.
        for adapter in &adapters {
            assert!(!adapter.name.is_empty());
        }
    }

    #[test]
    fn round2_text_input_unicode_surrogate_and_out_of_bounds_drag_stay_safe() -> Result<()> {
        use crate::ui::text_input::TextSelection;
        let resources = D2dResources::new()?;
        let size = Size::new(960.0, 600.0);
        let mut surface = RenderSurface::offscreen(&resources, 960, 600, 96.0)?;
        let mut view = RegisView::new(sample::workspace());

        // Empty string word selection & constrained clamping
        let mut sel = TextSelection { anchor: 99, caret: 99 };
        sel.select_word("", 5);
        assert_eq!(sel.range(), 0..0);

        // Multi-byte Chinese + UTF-16 surrogate pair emoji
        let unicode = "注册表😀测试Key";
        let mut sel_uni = TextSelection { anchor: 1, caret: 11 };
        let safe = sel_uni.constrained(unicode);
        assert!(unicode.is_char_boundary(safe.anchor));
        assert!(unicode.is_char_boundary(safe.caret));
        sel_uni.select_word(unicode, 11); // mid-emoji byte index
        assert!(unicode.is_char_boundary(sel_uni.anchor));
        assert!(unicode.is_char_boundary(sel_uni.caret));

        // DirectWrite editor layout handles mid-char & out-of-range caret safely
        let layout = resources.scrolled_editor_layout(
            unicode,
            Rect::new(0.0, 0.0, 120.0, 24.0),
            crate::d2d::TextStyle::sans(13.0, crate::d2d::FontWeight::Regular),
            999,
            false,
            Point::default(),
        )?;
        let _ = layout.position(11)?;

        // Dragging outside input bounds & clearing focus mid-drag never panics
        paint(&mut view, &mut surface, size)?;
        let search_rect = view
            .hit_map()
            .regions()
            .iter()
            .find(|h| h.target == HitTarget::Focus(TextFocus::Search))
            .expect("search input rect")
            .rect;
        view.on_event(InputEvent::MouseDown {
            position: search_rect.center(),
            button: MouseButton::Left,
            modifiers: Modifiers::default(),
        });
        view.insert_text(TextFocus::Search, unicode);
        view.on_event(InputEvent::MouseMove {
            position: Point::new(-50.0, -20.0),
            modifiers: Modifiers::default(),
        });
        view.state.text_focus = None;
        view.on_event(InputEvent::MouseMove {
            position: Point::new(1500.0, 900.0),
            modifiers: Modifiers::default(),
        });
        view.on_event(InputEvent::MouseUp {
            position: Point::new(1500.0, 900.0),
            button: MouseButton::Left,
            modifiers: Modifiers::default(),
        });
        Ok(())
    }

    #[test]
    fn round2_minimum_and_hidpi_layouts_modal_heights_and_idle_timers() -> Result<()> {
        let resources = D2dResources::new()?;
        let size = Size::new(960.0, 600.0);

        for dpi in [96.0_f32, 144.0, 192.0] {
            let mut surface = RenderSurface::offscreen(
                &resources,
                (size.width * dpi / 96.0).round() as u32,
                (size.height * dpi / 96.0).round() as u32,
                dpi,
            )?;
            let mut state = sample::workspace();
            state.sidebar_mode = SidebarMode::ByApp;
            state.app_filter = sample_app_filter();
            state.right_open = false;
            let mut view = RegisView::new(state);
            view.on_event(InputEvent::Resize { size, dpi });
            paint(&mut view, &mut surface, size)?;

            // App filter segmented toggle and result input never overlap chips
            let seg = view
                .hit_map()
                .regions()
                .iter()
                .find(|h| h.target == HitTarget::AppConfidence(false))
                .expect("app confidence toggle")
                .rect;
            let chip = view
                .hit_map()
                .regions()
                .iter()
                .find(|h| h.target == HitTarget::AppCategory(AppCategory::All))
                .expect("app category chip")
                .rect;
            assert!(seg.y >= chip.bottom(), "seg {seg:?} overlaps chip {chip:?}");
            let filter_input = view
                .hit_map()
                .regions()
                .iter()
                .find(|h| h.target == HitTarget::Focus(TextFocus::AppResultFilter))
                .expect("app result filter")
                .rect;
            assert!(filter_input.x >= seg.right());

            // BrandMark renders cleanly at 16px and 20px
            surface.draw(|ctx| {
                IconKind::BrandMark.draw(
                    ctx,
                    Rect::new(8.0, 8.0, 16.0, 16.0),
                    crate::theme::INK,
                )?;
                IconKind::BrandMark.draw(
                    ctx,
                    Rect::new(32.0, 8.0, 20.0, 20.0),
                    crate::theme::INK,
                )
            })?;
        }

        // Empty/loading/error modal heights & centered layouts at 960x600
        let mut surface = RenderSurface::offscreen(&resources, 960, 600, 96.0)?;
        let mut view = RegisView::new(sample::workspace());
        view.state.recordings.clear();
        view.state.open_modal(ActiveModal::Recordings);
        paint(&mut view, &mut surface, size)?;
        let rec_block = view
            .hit_map()
            .regions()
            .iter()
            .rfind(|h| h.target == HitTarget::ScrollBlock)
            .expect("recordings modal frame")
            .rect;
        assert!(rec_block.height <= 340.0);

        view.state.linter_slot.state = LoadState::Error("访问被拒绝".into());
        view.state.open_modal(ActiveModal::Toolbox(ToolboxTab::Linter));
        paint(&mut view, &mut surface, size)?;

        view.state.history.clear();
        view.state.close_overlays();
        view.state.open_drawer(ActiveDrawer::History);
        paint(&mut view, &mut surface, size)?;

        // Idle CPU check: after settling animations with no hover/caret/spinner/toast,
        // frame_request() must return IDLE.
        view.state.close_overlays();
        view.state.text_focus = None;
        view.state.hovered = None;
        view.state.toasts.clear();
        view.state.values_state = LoadState::Ready;
        view.state.search_state = LoadState::Idle;
        for node in &mut view.state.tree_nodes {
            node.children_state = LoadState::Ready;
        }
        let mut clock = crate::anim::AnimClock::new();
        let mut last_frame = clock.tick(false);
        for _ in 0..4 {
            let mut frame = clock.tick(false);
            frame.elapsed += std::time::Duration::from_secs(2);
            let _ = view.on_frame(frame);
            last_frame = frame;
        }
        assert_eq!(
            view.frame_request(last_frame),
            crate::anim::FrameRequest::IDLE
        );

        // Tooltip labels reflect inline search shortcut
        assert_eq!(
            crate::ui::widgets::tooltip::label(
                &HitTarget::Focus(TextFocus::Search),
                &view.state
            )
            .as_deref(),
            Some("全局搜索注册表 (Ctrl+F / Ctrl+E)")
        );
        Ok(())
    }

    #[test]
    fn titlebar_blank_area_returns_htcaption_while_controls_return_htclient() -> Result<()> {
        use crate::window::{WindowHandler, chrome_hit_test_with_interactive};
        use windows::Win32::UI::WindowsAndMessaging::{
            HTCAPTION, HTCLIENT, HTRIGHT, HTTOP, HTTOPLEFT,
        };

        let resources = D2dResources::new()?;
        let size = Size::new(1280.0, 720.0);
        let mut surface = RenderSurface::offscreen(&resources, 1280, 720, 96.0)?;
        let mut view = RegisView::new(sample::workspace());
        paint(&mut view, &mut surface, size)?;

        let interactive = view.titlebar_interactive_rects();
        let hit_code = |point: Point, maximized: bool| {
            let is_interactive = point.y < crate::chrome::CAPTION_HEIGHT
                && interactive.iter().any(|r| r.contains(point));
            chrome_hit_test_with_interactive(point, size, maximized, is_interactive)
        };

        // Blank logo/title area and blank space to the right of the '+' button must drag.
        assert_eq!(hit_code(Point::new(24.0, 20.0), false), HTCAPTION);
        let new_tab = view
            .hit_map()
            .regions()
            .iter()
            .find(|h| h.target == HitTarget::NewTab)
            .expect("new tab button")
            .rect;
        let read_only = view
            .hit_map()
            .regions()
            .iter()
            .find(|h| h.target == HitTarget::ReadOnly)
            .expect("read-only capsule")
            .rect;
        let blank_x = (new_tab.right() + read_only.x) * 0.5;
        assert!(blank_x > new_tab.right() && blank_x < read_only.x);
        assert_eq!(hit_code(Point::new(blank_x, 20.0), false), HTCAPTION);

        // Interactive titlebar controls must return HTCLIENT.
        for target in [
            HitTarget::Tab(view.state.tabs[0].id),
            HitTarget::NewTab,
            HitTarget::ReadOnly,
            HitTarget::OpenMcp,
            HitTarget::Privilege,
            HitTarget::Theme,
            HitTarget::Minimize,
            HitTarget::Maximize,
            HitTarget::WindowClose,
        ] {
            let rect = view
                .hit_map()
                .regions()
                .iter()
                .find(|h| h.target == target)
                .unwrap_or_else(|| panic!("missing {target:?}"))
                .rect;
            assert_eq!(
                hit_code(rect.center(), false),
                HTCLIENT,
                "control {target:?} must be HTCLIENT"
            );
        }

        // Top 5px resize edge when unmaximized; caption buttons stay HTCLIENT when maximized.
        assert_eq!(hit_code(Point::new(blank_x, 2.0), false), HTTOP);
        assert_eq!(hit_code(Point::new(2.0, 2.0), false), HTTOPLEFT);
        assert_eq!(hit_code(Point::new(size.width - 2.0, 45.0), false), HTRIGHT);
        assert_eq!(
            hit_code(Point::new(size.width - 10.0, 2.0), true),
            HTCLIENT
        );

        // Bottom dock and status bar must remain completely inside standard & minimum windows.
        for win_size in [Size::new(960.0, 600.0), Size::new(1440.0, 900.0)] {
            for dock_open in [false, true] {
                let mut opts = view.state.workspace_options();
                opts.dock_open = dock_open;
                let l = crate::WorkspaceLayout::new(win_size, opts);
                assert!(l.dock.bottom() <= l.statusbar.y);
                assert_eq!(l.statusbar.bottom(), win_size.height);
                assert!(l.statusbar.height >= crate::theme::STATUSBAR_H);
            }
        }
        Ok(())
    }

    #[test]
    fn app_filter_renders_real_app_icon_bitmaps_and_fallback() -> Result<()> {
        let resources = D2dResources::new()?;
        let size = Size::new(1280.0, 720.0);
        let mut surface = RenderSurface::offscreen(&resources, 1280, 720, 96.0)?;

        let mut state = sample::workspace();
        state.sidebar_mode = SidebarMode::ByApp;
        state.app_filter = sample_app_filter();
        // 4x4 RGBA icon (premultiplied to BGRA internally)
        let rgba = [0x26, 0x94, 0xF4, 0xFF].repeat(16);
        let icon = AppIconBitmap::from_rgba(4, 4, &rgba).expect("valid 4x4 icon");
        state.app_filter.set_app_icon("app.chrome", icon);

        let mut view = RegisView::new(state);
        paint(&mut view, &mut surface, size)?;
        // Paint a second time to exercise the D2D bitmap cache hit path.
        paint(&mut view, &mut surface, size)?;
        assert!(view.state.app_filter.app_icon("app.chrome").is_some());
        assert!(view.state.app_filter.app_icon("app.vscode").is_none());
        Ok(())
    }

    #[test]
    fn splitter_hit_zones_are_wide_and_anchor_drag_has_zero_drift() -> Result<()> {
        let resources = D2dResources::new()?;
        let size = Size::new(1440.0, 900.0);
        let mut surface = RenderSurface::offscreen(&resources, 1440, 900, 96.0)?;

        let mut state = sample::workspace();
        state.dock_open = true;
        let mut view = RegisView::new(state);
        paint(&mut view, &mut surface, size)?;

        let find_splitter = |view: &RegisView, side: Splitter| {
            view.hit_map()
                .regions()
                .iter()
                .rev()
                .find(|h| h.target == HitTarget::Splitter(side))
                .map(|h| h.rect)
        };

        let left_hit = find_splitter(&view, Splitter::Left).expect("left splitter hit");
        let right_hit = find_splitter(&view, Splitter::Right).expect("right splitter hit");
        let dock_hit = find_splitter(&view, Splitter::Dock).expect("dock splitter hit");
        let col0_hit = find_splitter(&view, Splitter::TableCol(0)).expect("col0 splitter hit");
        let col1_hit = find_splitter(&view, Splitter::TableCol(1)).expect("col1 splitter hit");
        let col2_hit = find_splitter(&view, Splitter::TableCol(2)).expect("col2 splitter hit");

        assert!(left_hit.width >= 8.0 && left_hit.width <= 12.0);
        assert!(right_hit.width >= 8.0 && right_hit.width <= 12.0);
        assert!(dock_hit.height >= 8.0 && dock_hit.height <= 12.0);
        assert!(col0_hit.width >= 8.0 && col1_hit.width >= 8.0 && col2_hit.width >= 8.0);

        // Grab 4px off center of left splitter (within 10px wide hit zone).
        let grab = Point::new(left_hit.center().x + 3.5, left_hit.center().y);
        assert_eq!(
            view.hit_map().hit_test(grab),
            Some(&HitTarget::Splitter(Splitter::Left))
        );

        let start_left = view.state.left_width;
        assert!(view.on_event(InputEvent::MouseDown {
            position: grab,
            button: MouseButton::Left,
            modifiers: Modifiers::default(),
        }));
        assert!(view.is_dragging());
        assert_eq!(view.cursor(), crate::window::CursorKind::ResizeHorizontal);

        // Many intermediate moves + returning to anchor must have zero drift and keep resize cursor.
        for dx in [12.3_f32, 47.8, 120.4, -35.2, 64.0, 0.0] {
            let pos = Point::new(grab.x + dx, grab.y);
            assert!(view.on_event(InputEvent::MouseMove {
                position: pos,
                modifiers: Modifiers::default(),
            }));
            assert_eq!(view.cursor(), crate::window::CursorKind::ResizeHorizontal);
            assert_eq!(
                view.state.hovered,
                Some(HitTarget::Splitter(Splitter::Left))
            );
        }
        assert!((view.state.left_width - start_left).abs() < 1e-4);

        // Clamp check at max and min.
        view.on_event(InputEvent::MouseMove {
            position: Point::new(grab.x + 800.0, grab.y),
            modifiers: Modifiers::default(),
        });
        assert_eq!(view.state.left_width, crate::theme::LEFT_MAX_W);

        view.on_event(InputEvent::MouseMove {
            position: Point::new(grab.x - 800.0, grab.y),
            modifiers: Modifiers::default(),
        });
        assert_eq!(view.state.left_width, crate::theme::LEFT_MIN_W);

        // Background state update during drag must preserve the active splitter drag.
        view.update_state(|s| s.undo_depth += 1);
        assert!(view.is_dragging());
        assert_eq!(view.cursor(), crate::window::CursorKind::ResizeHorizontal);

        view.on_event(InputEvent::MouseUp {
            position: Point::new(grab.x + 40.0, grab.y),
            button: MouseButton::Left,
            modifiers: Modifiers::default(),
        });
        assert!(!view.is_dragging());

        // Dock vertical splitter drag + cursor check.
        paint(&mut view, &mut surface, size)?;
        let dock_grab = find_splitter(&view, Splitter::Dock)
            .expect("dock splitter")
            .center();
        let start_dock = view.state.dock_height;
        view.on_event(InputEvent::MouseDown {
            position: dock_grab,
            button: MouseButton::Left,
            modifiers: Modifiers::default(),
        });
        assert_eq!(view.cursor(), crate::window::CursorKind::ResizeVertical);
        view.on_event(InputEvent::MouseMove {
            position: Point::new(dock_grab.x, dock_grab.y - 50.0),
            modifiers: Modifiers::default(),
        });
        assert!((view.state.dock_height - (start_dock + 50.0)).abs() < 1e-4);
        view.on_event(InputEvent::MouseUp {
            position: Point::new(dock_grab.x, dock_grab.y - 50.0),
            button: MouseButton::Left,
            modifiers: Modifiers::default(),
        });

        // Table column divider drag check.
        paint(&mut view, &mut surface, size)?;
        let col0_grab = find_splitter(&view, Splitter::TableCol(0))
            .expect("col0 splitter")
            .center();
        let start_col0 = view.state.table_col_name_width;
        view.on_event(InputEvent::MouseDown {
            position: col0_grab,
            button: MouseButton::Left,
            modifiers: Modifiers::default(),
        });
        assert_eq!(view.cursor(), crate::window::CursorKind::ResizeHorizontal);
        view.on_event(InputEvent::MouseMove {
            position: Point::new(col0_grab.x + 45.0, col0_grab.y),
            modifiers: Modifiers::default(),
        });
        assert!((view.state.table_col_name_width - (start_col0 + 45.0)).abs() < 1e-4);
        view.on_event(InputEvent::MouseUp {
            position: Point::new(col0_grab.x + 45.0, col0_grab.y),
            button: MouseButton::Left,
            modifiers: Modifiers::default(),
        });
        Ok(())
    }

    #[test]
    fn indexing_progress_state_layout_and_rendering_do_not_block_cached_data() -> Result<()> {
        let resources = D2dResources::new()?;
        let size = Size::new(1280.0, 720.0);
        let mut surface = RenderSurface::offscreen(&resources, 1280, 720, 96.0)?;

        let mut state = sample::workspace();
        state.sidebar_mode = SidebarMode::ByApp;
        state.app_filter = sample_app_filter();
        state.app_filter.index_from_cache = true;
        state.app_filter.index_last_updated_label = "2分钟前更新".into();
        assert_eq!(
            state.app_filter.freshness_label(),
            "已缓存 · 2分钟前更新"
        );

        let main_rect = Rect::new(260.0, 88.0, 700.0, 600.0);
        assert!(app_filter_view::index_banner_rect(main_rect, &state.app_filter).is_none());

        // Clicking refresh emits RefreshAppFilter and immediately activates indexing progress UI
        // without clobbering cached hits.
        let cmds = state.activate(HitTarget::AppRefresh);
        assert_eq!(cmds, vec![UiCommand::RefreshAppFilter]);
        assert!(state.app_filter.index_in_progress);
        assert_eq!(state.app_filter.hits_state, LoadState::Ready);

        state.app_filter.update_indexing(
            0.45,
            "正在索引应用与注册表…",
            12_480,
            42,
        );
        assert_eq!(
            state.app_filter.indexing_summary_text(),
            "正在索引应用与注册表… 45% · 已扫描 12,480 键 · 已索引 42 个应用"
        );

        let banner = app_filter_view::index_banner_rect(main_rect, &state.app_filter)
            .expect("indexing progress banner rect");
        assert_eq!(banner.x, main_rect.x);
        assert_eq!(banner.width, main_rect.width);
        assert_eq!(banner.height, app_filter_view::INDEX_BANNER_H);
        assert!(banner.bottom() < main_rect.bottom());

        // Render determinate progress banner + status bar pill.
        let mut view = RegisView::new(state);
        paint(&mut view, &mut surface, size)?;
        assert!(
            view.hit_map()
                .regions()
                .iter()
                .any(|h| matches!(h.target, HitTarget::AppResult(_))),
            "cached results must remain interactive while indexing"
        );

        // Render indeterminate animated progress bar as well.
        view.state.app_filter.begin_indexing("正在扫描卸载项…");
        paint(&mut view, &mut surface, size)?;

        // Finish indexing and verify idle freshness label.
        view.state
            .app_filter
            .finish_indexing(48, 15_200, "刚刚更新", true);
        assert!(!view.state.app_filter.index_in_progress);
        assert_eq!(view.state.app_filter.freshness_label(), "已缓存 · 刚刚更新");
        paint(&mut view, &mut surface, size)?;
        Ok(())
    }

    #[test]
    fn by_app_single_click_populates_inspector_key_summary_and_hidden_inferred_hint()
    -> crate::Result<()> {
        let resources = D2dResources::new()?;
        let size = Size::new(1280.0, 820.0);
        let mut surface = RenderSurface::offscreen(&resources, 1280, 820, 96.0)?;
        let mut state = UiState {
            sidebar_mode: SidebarMode::ByApp,
            right_open: false,
            ..UiState::default()
        };
        state.app_filter.apps = vec![AppEntry {
            id: "machine:64:android-studio".into(),
            name: "Android Studio".into(),
            publisher: "Google LLC".into(),
            version: "2024.2".into(),
            install_path: String::new(),
            arch: AppArch::X64,
            hit_count: 3,
            portable: false,
        }];
        state.app_filter.selected_app = Some(0);
        state.app_filter.hits_state = LoadState::Ready;
        state.app_filter.include_inferred = false;
        let key_path =
            r"HKEY_LOCAL_MACHINE\Software\Microsoft\Windows\CurrentVersion\Uninstall\Android Studio";
        state.app_filter.hits = vec![
            AppRegistryHit {
                path: key_path.into(),
                value_name: None,
                preview: "exact uninstall key".into(),
                reg_type: None,
                category: AppCategory::InstallUninstall,
                confidence: AppConfidence::Exact,
                tier: RiskTier::T1,
                view_32: false,
            },
            AppRegistryHit {
                path: key_path.into(),
                value_name: Some("DisplayName".into()),
                preview: "Android Studio".into(),
                reg_type: Some(RegType::Sz),
                category: AppCategory::InstallUninstall,
                confidence: AppConfidence::Inferred,
                tier: RiskTier::T1,
                view_32: false,
            },
            AppRegistryHit {
                path: r"HKEY_CURRENT_USER\Software\Google\AndroidStudio".into(),
                value_name: None,
                preview: "heuristic match".into(),
                reg_type: None,
                category: AppCategory::Config,
                confidence: AppConfidence::Inferred,
                tier: RiskTier::T2,
                view_32: false,
            },
        ];

        assert_eq!(state.app_filter.visible_hits(), vec![0]);
        assert_eq!(state.app_filter.hidden_inferred_count(), 2);

        // Single-click key-level footprint row -> emits Navigate, opens Inspector, selects hit.
        let cmds = state.activate(HitTarget::AppResult(0));
        assert_eq!(cmds, vec![UiCommand::Navigate(key_path.into())]);
        assert_eq!(state.app_filter.selected_hit, Some(0));
        assert!(state.right_open);
        assert_eq!(state.right_mode, RightMode::Inspector);
        assert!(state.inspected_app_hit().is_some());

        // Simulate backend navigation populating key metadata + values (no value selected yet).
        state.tabs[0].path = key_path.into();
        state.values_state = LoadState::Ready;
        state.subkey_count = 0;
        state.current_values = vec![ValueState::new(RegValue::new(
            "DisplayName",
            RegValueData::string("Android Studio"),
        ))];
        state.owner = "O:SY".into();
        state.acl_summary = vec!["Administrators: FullControl".into()];

        let mut view = RegisView::new(state);
        paint(&mut view, &mut surface, size)?;

        // Key Summary must render the "在注册表树中打开" button and clickable value preview rows,
        // and app_filter_view must render the hidden-inferred hint bar.
        assert!(
            view.hit_map()
                .regions()
                .iter()
                .any(|h| h.target == HitTarget::InspectorOpenInTree),
            "key-level footprint must render Key Summary with open-in-tree button"
        );
        assert!(
            view.hit_map()
                .regions()
                .iter()
                .any(|h| h.target == HitTarget::Value(0)),
            "key-level footprint must render clickable value preview rows"
        );
        assert!(
            view.hit_map()
                .regions()
                .iter()
                .any(|h| h.target == HitTarget::AppConfidence(true)),
            "hidden inferred hint bar must be clickable to reveal inferred items"
        );

        // Single-click value-level footprint row -> emits NavigateToValue and populates draft.
        let val_cmds = view.state.activate(HitTarget::AppResult(1));
        assert_eq!(
            val_cmds,
            vec![UiCommand::NavigateToValue {
                path: key_path.into(),
                name: "DisplayName".into(),
            }]
        );
        view.state.select_value(0);
        assert!(view.state.inspector_draft.is_some());

        // Clicking InspectorOpenInTree switches back to RegistryTree mode.
        let jump_cmds = view.state.activate(HitTarget::InspectorOpenInTree);
        assert_eq!(view.state.sidebar_mode, SidebarMode::RegistryTree);
        assert_eq!(
            jump_cmds,
            vec![UiCommand::NavigateToValue {
                path: key_path.into(),
                name: "DisplayName".into(),
            }]
        );
        Ok(())
    }

    fn hit_rect(view: &RegisView, target: HitTarget) -> Rect {
        view.hit_map()
            .regions()
            .iter()
            .rev()
            .find(|h| h.target == target)
            .unwrap_or_else(|| panic!("missing hit target {target:?}"))
            .rect
    }

    fn click_point(view: &mut RegisView, position: Point) {
        use crate::window::{InputEvent, Modifiers, MouseButton, WindowHandler};
        view.on_event(InputEvent::MouseDown {
            position,
            button: MouseButton::Left,
            modifiers: Modifiers::default(),
        });
        view.on_event(InputEvent::MouseUp {
            position,
            button: MouseButton::Left,
            modifiers: Modifiers::default(),
        });
    }

    #[test]
    fn topbar_four_status_pills_are_htclient_and_clickable_end_to_end() -> Result<()> {
        use crate::window::{WindowHandler, chrome_hit_test_with_interactive};
        use windows::Win32::UI::WindowsAndMessaging::{HTCAPTION, HTCLIENT};

        let resources = D2dResources::new()?;
        let size = Size::new(1280.0, 720.0);
        let mut surface = RenderSurface::offscreen(&resources, 1280, 720, 96.0)?;
        let mut view = RegisView::new(sample::workspace());
        paint(&mut view, &mut surface, size)?;

        let interactive = view.titlebar_interactive_rects();
        let hit_code = |point: Point| {
            let is_interactive = point.y < crate::chrome::CAPTION_HEIGHT
                && interactive.iter().any(|r| r.contains(point));
            chrome_hit_test_with_interactive(point, size, false, is_interactive)
        };

        let read_only = hit_rect(&view, HitTarget::ReadOnly);
        let open_mcp = hit_rect(&view, HitTarget::OpenMcp);
        let privilege = hit_rect(&view, HitTarget::Privilege);
        let theme = hit_rect(&view, HitTarget::Theme);

        for (label, pill_rect) in [
            ("只读锁", read_only),
            ("MCP", open_mcp),
            ("标准用户", privilege),
            ("浅色", theme),
        ] {
            assert!(
                interactive.iter().any(|r| r.contains(pill_rect.center())),
                "titlebar_interactive_rects must include {label}"
            );
            assert_eq!(
                hit_code(pill_rect.center()),
                HTCLIENT,
                "{label} pill must return HTCLIENT"
            );
        }

        let new_tab = hit_rect(&view, HitTarget::NewTab);
        let blank_x = (new_tab.right() + read_only.x) * 0.5;
        assert_eq!(hit_code(Point::new(blank_x, 20.0)), HTCAPTION);

        // End-to-end click verification for all 4 pills.
        click_point(&mut view, read_only.center());
        assert_eq!(view.drain_commands(), vec![UiCommand::ToggleReadOnly]);

        view.state.right_open = false;
        click_point(&mut view, open_mcp.center());
        assert!(view.state.right_open);
        assert_eq!(view.state.right_mode, RightMode::Mcp);

        let before_theme = view.state.theme_mode;
        click_point(&mut view, theme.center());
        assert_ne!(view.state.theme_mode, before_theme);

        click_point(&mut view, privilege.center());
        assert_eq!(view.state.active_modal, Some(ActiveModal::Privilege));
        Ok(())
    }

    #[test]
    fn dry_run_infobar_is_compact_vertically_centered_and_close_exits_rehearsal() -> Result<()> {
        let resources = D2dResources::new()?;
        let size = Size::new(1280.0, 720.0);
        let mut surface = RenderSurface::offscreen(&resources, 1280, 720, 96.0)?;
        let mut state = sample::workspace();
        state.rehearsing = true;
        state.info_bar = Some(InfoBar {
            kind: InfoKind::Warning,
            message: "演练模式：真实注册表保持不变。再次点击演练按钮可放弃变更并退出。".into(),
            action: None,
        });
        let mut view = RegisView::new(state);
        paint(&mut view, &mut surface, size)?;

        let mut single_metrics = None;
        let mut narrow_metrics = None;
        surface.draw(|ctx| {
            let mut hits = crate::HitMap::default();
            let painter = crate::ui::widgets::painter::Painter::new(
                ctx,
                &mut hits,
                &view.state,
                Rect::new(0.0, 0.0, size.width, size.height),
            );
            single_metrics = Some(crate::ui::widgets::info_bar::measure(
                &painter, 20.0, 120.0, 760.0,
            )?);
            narrow_metrics = Some(crate::ui::widgets::info_bar::measure(
                &painter, 20.0, 120.0, 260.0,
            )?);
            Ok(())
        })?;

        let m = single_metrics.expect("single-line metrics");
        assert!(!m.wrapped, "single-line dry-run banner must not wrap at 760 DIP");
        assert_eq!(m.rect.height, crate::ui::widgets::info_bar::SINGLE_LINE_HEIGHT);
        assert!((m.rect.height - 36.0).abs() <= 2.0);
        assert_eq!(m.icon.center().y, m.rect.center().y);
        assert_eq!(m.text.center().y, m.rect.center().y);
        assert_eq!(m.close.center().y, m.rect.center().y);

        let narrow = narrow_metrics.expect("narrow wrapped metrics");
        assert!(narrow.wrapped, "narrow banner must wrap cleanly");
        assert_eq!(narrow.rect.height, crate::ui::widgets::info_bar::WRAPPED_HEIGHT);
        assert_eq!(narrow.icon.center().y, narrow.rect.center().y);
        assert_eq!(narrow.close.center().y, narrow.rect.center().y);

        // Clicking the rendered × button exits Dry-Run mode and dismisses the banner.
        let close_rect = hit_rect(&view, HitTarget::DismissInfo);
        click_point(&mut view, close_rect.center());
        assert_eq!(view.drain_commands(), vec![UiCommand::ToggleRehearsal]);
        assert!(!view.state.rehearsing);
        assert!(view.state.info_bar.is_none());
        Ok(())
    }

    #[test]
    fn disabled_buttons_draw_no_background_or_border_highlight() -> Result<()> {
        let resources = D2dResources::new()?;
        let mut surface = RenderSurface::offscreen(&resources, 1440, 900, 96.0)?;
        let size = Size::new(1440.0, 900.0);
        let mut state = sample::workspace();
        state.tabs[0].can_forward = false;
        state.undo_depth = 0;
        let mut view = RegisView::new(state);
        paint(&mut view, &mut surface, size)?;

        let fwd_rect = hit_rect(&view, HitTarget::Disabled(Box::new(HitTarget::Forward)));
        // Sample the navbar background just outside the disabled button and inside its corner.
        let bg_px = surface.read_pixel((fwd_rect.x - 2.0) as u32, (fwd_rect.y + 1.0) as u32)?;
        let corner_px = surface.read_pixel((fwd_rect.x + 1.0) as u32, (fwd_rect.y + 1.0) as u32)?;
        assert_eq!(
            corner_px, bg_px,
            "disabled Forward button must not paint a background or border box"
        );

        // Even when hovered, disabled button must remain transparent.
        view.state.hovered = Some(HitTarget::Disabled(Box::new(HitTarget::Forward)));
        paint(&mut view, &mut surface, size)?;
        let hovered_corner =
            surface.read_pixel((fwd_rect.x + 1.0) as u32, (fwd_rect.y + 1.0) as u32)?;
        assert_eq!(
            hovered_corner, bg_px,
            "hovered disabled button must not highlight"
        );
        Ok(())
    }

    #[test]
    fn read_only_and_writable_pill_uses_dynamic_width() -> Result<()> {
        let resources = D2dResources::new()?;
        let mut surface = RenderSurface::offscreen(&resources, 1440, 900, 96.0)?;
        let size = Size::new(1440.0, 900.0);

        let mut locked_state = sample::workspace();
        locked_state.read_only_lock = true;
        let mut locked_view = RegisView::new(locked_state);
        paint(&mut locked_view, &mut surface, size)?;
        let locked_w = hit_rect(&locked_view, HitTarget::ReadOnly).width;

        let mut writable_state = sample::workspace();
        writable_state.read_only_lock = false;
        let mut writable_view = RegisView::new(writable_state);
        paint(&mut writable_view, &mut surface, size)?;
        let writable_w = hit_rect(&writable_view, HitTarget::ReadOnly).width;

        assert!(
            writable_w < locked_w - 4.0,
            "expected '可写' pill ({writable_w}) to be narrower than '只读锁' pill ({locked_w})"
        );
        Ok(())
    }

    #[test]
    fn clicking_inspector_more_opens_context_menu_even_when_read_only_or_no_value() -> Result<()> {
        let resources = D2dResources::new()?;
        let mut surface = RenderSurface::offscreen(&resources, 1440, 900, 96.0)?;
        let size = Size::new(1440.0, 900.0);

        let mut state = sample::workspace();
        state.read_only_lock = true;
        state.selected_value = None;
        state.inspector_draft = None;
        state.right_open = true;
        state.right_mode = RightMode::Inspector;
        let mut view = RegisView::new(state);
        paint(&mut view, &mut surface, size)?;

        let more_rect = hit_rect(&view, HitTarget::MoreValue);
        click_point(&mut view, more_rect.center());
        assert!(
            matches!(
                view.state.context_menu.as_ref().map(|m| &m.kind),
                Some(ContextMenuKind::InspectorMore { .. })
            ),
            "clicking Inspector ... button must open InspectorMore context menu"
        );
        paint(&mut view, &mut surface, size)?;
        assert!(
            view.hit_map()
                .regions()
                .iter()
                .any(|h| h.target == HitTarget::Context(ContextAction::CopyPath)),
            "InspectorMore menu must offer 复制键路径"
        );
        assert!(
            view.hit_map()
                .regions()
                .iter()
                .any(|h| h.target == HitTarget::Context(ContextAction::CloseInspector)),
            "InspectorMore menu must offer 关闭键检查器"
        );
        Ok(())
    }

    #[test]
    fn modal_caption_buttons_do_not_paint_opaque_backing_over_smoke_scrim() -> Result<()> {
        let resources = D2dResources::new()?;
        let mut surface = RenderSurface::offscreen(&resources, 1440, 900, 96.0)?;
        let size = Size::new(1440.0, 900.0);

        let mut state = sample::workspace();
        state.open_drawer(ActiveDrawer::History);
        let mut view = RegisView::new(state);
        paint(&mut view, &mut surface, size)?;

        let min_rect = crate::chrome::CaptionButton::Minimize.rect(size);
        // Sample the dimmed titlebar just left of the minimize button, and an empty corner inside minimize.
        let dimmed_titlebar_px = surface.read_pixel((min_rect.x - 4.0) as u32, 4)?;
        let caption_bg_px = surface.read_pixel((min_rect.x + 2.0) as u32, 4)?;
        assert_eq!(
            caption_bg_px, dimmed_titlebar_px,
            "caption buttons over a modal must not paint an opaque white backing rectangle"
        );
        Ok(())
    }

    #[test]
    fn new_tab_button_sits_immediately_adjacent_to_last_tab() -> Result<()> {
        let resources = D2dResources::new()?;
        let size = Size::new(1440.0, 900.0);
        let mut surface = RenderSurface::offscreen(&resources, 1440, 900, 96.0)?;
        let mut state = sample::workspace();
        state.tabs.truncate(1);
        state.active_tab = 0;
        let only_tab_id = state.tabs[0].id;
        let mut view = RegisView::new(state);
        paint(&mut view, &mut surface, size)?;

        let last_tab = hit_rect(&view, HitTarget::Tab(only_tab_id));
        let new_tab = hit_rect(&view, HitTarget::NewTab);
        let read_only = hit_rect(&view, HitTarget::ReadOnly);

        assert!(
            (new_tab.x - last_tab.right()).abs() <= 8.0,
            "NewTab button ({}) must sit immediately after the last tab ({})",
            new_tab.x,
            last_tab.right()
        );
        assert!(
            read_only.x - new_tab.right() > 200.0,
            "NewTab button must not float at the far right next to ReadOnly"
        );
        Ok(())
    }

    #[test]
    fn mirror_hive_button_is_disabled_when_mirror_available_is_false() -> Result<()> {
        let resources = D2dResources::new()?;
        let size = Size::new(1280.0, 720.0);
        let mut surface = RenderSurface::offscreen(&resources, 1280, 720, 96.0)?;
        let mut state = sample::workspace();
        state.tabs[0].path = r"HKEY_CURRENT_USER\AppEvents".into();
        state.mirror_available = false;
        let mut view = RegisView::new(state);
        paint(&mut view, &mut surface, size)?;

        assert!(
            !view
                .hit_map()
                .regions()
                .iter()
                .any(|h| h.target == HitTarget::MirrorHive),
            "MirrorHive must not be clickable when mirror_available is false"
        );
        assert!(
            view.hit_map()
                .regions()
                .iter()
                .any(|h| h.target == HitTarget::Disabled(Box::new(HitTarget::MirrorHive))),
            "MirrorHive must render as Disabled when mirror_available is false"
        );
        assert!(view.state.activate(HitTarget::MirrorHive).is_empty());
        assert_eq!(
            crate::ui::widgets::tooltip::label(
                &HitTarget::Disabled(Box::new(HitTarget::MirrorHive)),
                &view.state
            )
            .as_deref(),
            Some(r"对应根键不存在（HKEY_LOCAL_MACHINE\AppEvents）")
        );
        Ok(())
    }

    #[test]
    fn privilege_modal_two_step_confirm_and_cancel_flow() -> Result<()> {
        use regis_core::model::PrivilegeLevel;

        let resources = D2dResources::new()?;
        let size = Size::new(1280.0, 720.0);
        let mut surface = RenderSurface::offscreen(&resources, 1280, 720, 96.0)?;
        let mut view = RegisView::new(sample::workspace());
        paint(&mut view, &mut surface, size)?;
        assert_eq!(view.state.privilege_level, PrivilegeLevel::Admin);

        // Open privilege modal via mouse click — pending defaults to current, focus ring stays hidden.
        let priv_pill = hit_rect(&view, HitTarget::Privilege);
        click_point(&mut view, priv_pill.center());
        assert_eq!(view.state.active_modal, Some(ActiveModal::Privilege));
        assert_eq!(view.state.pending_privilege, PrivilegeLevel::Admin);
        assert!(
            view.state.suppress_focus_ring,
            "mouse-opened privilege modal must not paint a focus ring on 完成"
        );

        let press_key = |view: &mut RegisView, key: u32| {
            view.on_event(InputEvent::KeyDown {
                key,
                modifiers: Modifiers::default(),
                repeat: false,
            });
        };

        paint(&mut view, &mut surface, size)?;
        // Tab restores keyboard focus ring.
        press_key(&mut view, 0x09);
        assert!(
            !view.state.suppress_focus_ring,
            "Tab navigation must restore keyboard focus ring"
        );

        // Unchanged selection + clicking 完成 -> closes modal without emitting SetPrivilege.
        let done_rect = hit_rect(&view, HitTarget::ConfirmPrivilege);
        click_point(&mut view, done_rect.center());
        assert_eq!(
            view.state.active_modal, None,
            "clicking 完成 must close the privilege modal"
        );
        assert!(
            view.drain_commands().is_empty(),
            "confirming unchanged privilege must not emit SetPrivilege"
        );

        // Reopen and click a different privilege card -> updates pending only, stays open, no command.
        view.state.open_modal(ActiveModal::Privilege);
        assert_eq!(view.state.pending_privilege, PrivilegeLevel::Admin);
        paint(&mut view, &mut surface, size)?;
        let standard_card = hit_rect(&view, HitTarget::SetPrivilege(PrivilegeLevel::Standard));
        click_point(&mut view, standard_card.center());
        assert_eq!(view.state.active_modal, Some(ActiveModal::Privilege));
        assert_eq!(view.state.pending_privilege, PrivilegeLevel::Standard);
        assert_eq!(view.state.privilege_level, PrivilegeLevel::Admin);
        assert!(
            view.drain_commands().is_empty(),
            "clicking a privilege card must not immediately emit SetPrivilege"
        );

        // Clicking 完成 now emits SetPrivilege(Standard) and closes modal.
        paint(&mut view, &mut surface, size)?;
        let done_rect = hit_rect(&view, HitTarget::ConfirmPrivilege);
        click_point(&mut view, done_rect.center());
        assert_eq!(view.state.active_modal, None);
        assert_eq!(
            view.drain_commands(),
            vec![UiCommand::SetPrivilege(PrivilegeLevel::Standard)]
        );

        // Selecting another card and pressing Enter confirms and emits SetPrivilege.
        view.state.privilege_level = PrivilegeLevel::Standard;
        view.state.open_modal(ActiveModal::Privilege);
        paint(&mut view, &mut surface, size)?;
        let admin_card = hit_rect(&view, HitTarget::SetPrivilege(PrivilegeLevel::Admin));
        click_point(&mut view, admin_card.center());
        assert_eq!(view.state.pending_privilege, PrivilegeLevel::Admin);
        press_key(&mut view, 0x0D);
        assert_eq!(view.state.active_modal, None);
        assert_eq!(
            view.drain_commands(),
            vec![UiCommand::SetPrivilege(PrivilegeLevel::Admin)]
        );

        // Selecting another card and clicking × cancels without emitting SetPrivilege.
        view.state.open_modal(ActiveModal::Privilege);
        paint(&mut view, &mut surface, size)?;
        let admin_card = hit_rect(&view, HitTarget::SetPrivilege(PrivilegeLevel::Admin));
        click_point(&mut view, admin_card.center());
        let close_x = hit_rect(&view, HitTarget::CloseOverlay);
        click_point(&mut view, close_x.center());
        assert_eq!(view.state.active_modal, None);
        assert!(view.drain_commands().is_empty());

        // Selecting another card and pressing Esc cancels without emitting SetPrivilege.
        view.state.open_modal(ActiveModal::Privilege);
        paint(&mut view, &mut surface, size)?;
        let admin_card = hit_rect(&view, HitTarget::SetPrivilege(PrivilegeLevel::Admin));
        click_point(&mut view, admin_card.center());
        press_key(&mut view, 0x1B);
        assert_eq!(view.state.active_modal, None);
        assert!(view.drain_commands().is_empty());
        Ok(())
    }
}
