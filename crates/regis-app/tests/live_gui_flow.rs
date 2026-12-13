#![cfg(windows)]
// Production host + controller + renderer; intentionally never connect a desktop
// window (no clipboard polling/pipe) or instantiate the Windows registry backend.
mod common;
use common::{Directory, SID};
use regis_app::{
    backend::BackendRouter,
    cli::GuiOptions,
    controller::{AppController, ControllerOptions},
    gui::RegisAppHost,
};
use regis_backend::MemoryBackend;
use regis_core::{
    CanonicalPath, CanonicalRoot, RegBackend, RegPath, RegReadBackend, RegValueData, RegView,
    tx::RawValue,
};
use regis_d2d::{
    D2dResources, RenderSurface, Size,
    ui::*,
    window::{InputEvent, Modifiers, MouseButton, WindowHandler},
};
use std::{
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

fn key(host: &mut RegisAppHost<'_>, key: u32, control: bool) {
    host.on_event(InputEvent::KeyDown {
        key,
        repeat: false,
        modifiers: Modifiers {
            control,
            ..Default::default()
        },
    });
}
fn action(host: &mut RegisAppHost<'_>, target: HitTarget) {
    host.view.activate(target);
    host.on_event(InputEvent::Tick);
}
fn confirm(host: &mut RegisAppHost<'_>) {
    assert_eq!(host.view.state.active_modal, Some(ActiveModal::DangerGuard));
    assert!(!host.view.state.confirmation_changes.is_empty());
    assert_eq!(
        host.view.state.keyboard_focus,
        Some(HitTarget::CloseOverlay)
    );
    action(host, HitTarget::ConfirmDanger);
    assert!(host.view.state.active_modal.is_none());
}

#[test]
fn live_gui_memory_host_roundtrip() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let id = format!(
        "{:08x}-{:04x}-4{:03x}-8{:03x}-{:012x}",
        std::process::id(),
        (nonce >> 48) & 0xffff,
        (nonce >> 36) & 0xfff,
        (nonce >> 24) & 0xfff,
        nonce & 0xffffffffffff
    );
    let isolated = std::env::temp_dir().join(format!("regis-gui-{id}"));
    std::fs::create_dir(&isolated).unwrap();
    {
        // Drop removes only the directory just created; no reuse of an old journal.
        let temp = Directory(isolated.clone());
        let backend = Arc::new(MemoryBackend::new());
        let root = CanonicalRoot::Hku(SID.into());
        backend.mount_root(root.clone()).unwrap();
        let mut path = CanonicalPath::new(root, RegView::Bits64, vec![]).unwrap();
        let subkey = format!("Software\\Regis-{id}\\中文 测试");
        for name in subkey.split('\\') {
            path = path.join(&name.encode_utf16().collect::<Vec<_>>()).unwrap();
            backend.create_key(&path).unwrap();
        }
        let original = RawValue {
            name: "示例 数字".encode_utf16().collect(),
            data: RegValueData::Dword(31),
        };
        backend.set_value(&path, &original).unwrap();
        let router = Arc::new(BackendRouter::new(backend.clone()));
        let options = ControllerOptions {
            initial: GuiOptions {
                path: Some(RegPath::parse(&format!("HKCU\\{subkey}")).unwrap()),
                ..Default::default()
            },
            directory: temp.0.clone(),
            sid: SID.into(),
            windows_watch: false,
            start_http: false,
            auto_index: false,
            index_cache_path: None,
            auto_refresh_interval: None,
            ..Default::default()
        };
        let (controller, state) = AppController::new(&router, options).unwrap();
        let mut host = RegisAppHost::new(controller, RegisView::new(state));
        let resources = D2dResources::new().unwrap();
        let mut surface = RenderSurface::offscreen(&resources, 1440, 900, 96.0).unwrap();
        let mut paint = |host: &mut RegisAppHost<'_>| {
            surface
                .draw(|ctx| {
                    host.paint(ctx, Size::new(1440., 900.));
                    Ok(())
                })
                .unwrap();
        };
        assert!(host.view.state.read_only_lock);
        assert!(host.view.state.path().ends_with("中文 测试"));
        assert_eq!(host.view.state.current_values.len(), 1);
        paint(&mut host);
        let position = host
            .view
            .hit_map()
            .regions()
            .iter()
            .find(|h| h.target == HitTarget::Value(0))
            .expect("visible value row")
            .rect
            .center();
        host.on_event(InputEvent::MouseDown {
            position,
            button: MouseButton::Left,
            modifiers: Modifiers::default(),
        });
        host.on_event(InputEvent::MouseUp {
            position,
            button: MouseButton::Left,
            modifiers: Modifiers::default(),
        });
        assert_eq!(host.view.state.selected_value, Some(0));
        assert_eq!(
            backend.list_values(&path).unwrap(),
            std::slice::from_ref(&original)
        );

        // Toggle only the isolated controller lock. No system action or elevation.
        action(&mut host, HitTarget::ReadOnly);
        assert!(!host.view.state.read_only_lock);
        action(
            &mut host,
            HitTarget::Focus(TextFocus::Inspector(InspectorField::Hex)),
        );
        key(&mut host, b'A' as u32, true);
        for c in "0x2A".chars() {
            host.on_event(InputEvent::Char(c));
        }
        key(&mut host, 13, true);
        assert_eq!(
            backend.list_values(&path).unwrap(),
            std::slice::from_ref(&original)
        );
        paint(&mut host);
        key(&mut host, 27, false);
        assert!(host.view.state.active_modal.is_none());
        assert!(!host.view.state.inspector_draft.as_ref().unwrap().submitting);
        action(&mut host, HitTarget::ApplyEdit);
        confirm(&mut host);
        assert_eq!(
            backend.read_value(&path, &original.name).unwrap().data,
            RegValueData::Dword(42)
        );

        action(&mut host, HitTarget::Export);
        let deadline = Instant::now() + Duration::from_secs(8);
        while host.view.state.export_preview.is_empty() && Instant::now() < deadline {
            host.on_event(InputEvent::Tick);
            std::thread::sleep(Duration::from_millis(10));
        }
        let preview = host.view.state.export_preview.clone();
        assert!(preview.contains("中文 测试") && preview.contains("示例 数字"));
        paint(&mut host);
        // Keep the dialog boundary in memory. Never invoke a file picker, shell,
        // clipboard or registry handler. Use the same parser as the host.
        let bytes: Vec<u8> = std::iter::once(0xfeffu16)
            .chain(preview.trim_start_matches('\u{feff}').encode_utf16())
            .flat_map(u16::to_le_bytes)
            .collect();
        let document = regis_app::reg_file::parse(&bytes).unwrap();
        action(&mut host, HitTarget::CloseOverlay);
        action(&mut host, HitTarget::Undo);
        confirm(&mut host);
        assert_eq!(
            backend.list_values(&path).unwrap(),
            std::slice::from_ref(&original)
        );
        host.controller
            .import_document(&mut host.view.state, &document)
            .unwrap();
        confirm(&mut host);
        assert_eq!(
            backend.read_value(&path, &original.name).unwrap().data,
            RegValueData::Dword(42)
        );
        assert!(!host.on_event(InputEvent::Close));
    }
    assert!(!isolated.exists());
}
