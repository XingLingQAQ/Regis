#[cfg(windows)]
mod native {
    use regis_app::{
        AppResult,
        controller::{AppController, ControllerOptions},
        gui::RegisAppHost,
        platform,
    };
    use regis_d2d::{
        DrawCtx, RenderMode, Size,
        anim::{AnimFrame, FrameRequest},
        theme::{ThemeMode, ThemePalette},
        ui::{ActiveModal, HitTarget, InspectorPivot, RegisView, TextFocus},
        window::{CursorKind, InputEvent, WindowHandler, WindowWake, run_window},
    };
    use std::{
        collections::VecDeque,
        time::{Duration, Instant},
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        PostMessageW, WM_CLOSE, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    };

    struct Probe<'a> {
        host: RegisAppHost<'a>,
        steps: VecDeque<(&'static str, HitTarget)>,
        deadline: Duration,
        held: Option<(&'static str, HitTarget, isize)>,
        pending: Option<(&'static str, HitTarget, Instant)>,
        released: bool,
        scale: f32,
        records: Vec<String>,
        output: std::path::PathBuf,
    }

    impl Probe<'_> {
        fn window(&self) -> windows_sys::Win32::Foundation::HWND {
            let hwnd =
                unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow() };
            assert!(!hwnd.is_null());
            hwnd
        }

        fn post(&self, message: u32, wparam: usize, lparam: isize) {
            assert_ne!(
                unsafe { PostMessageW(self.window(), message, wparam, lparam) },
                0
            );
        }

        fn check(&self, target: &HitTarget) {
            let state = &self.host.view.state;
            match target {
                HitTarget::InspectorPivot(pivot) => assert_eq!(state.inspector_pivot, *pivot),
                HitTarget::Settings => assert_eq!(state.active_modal, Some(ActiveModal::Settings)),
                HitTarget::CloseOverlay => {
                    assert!(state.active_modal.is_none() && state.active_drawer.is_none())
                }
                HitTarget::Focus(focus) => assert_eq!(state.text_focus, Some(*focus)),
                HitTarget::Tab(id) => assert_eq!(state.active().id, *id),
                _ => {}
            }
        }
    }

    impl WindowHandler for Probe<'_> {
        fn connected(&mut self, wake: WindowWake) {
            self.host.connected(wake);
        }
        fn preferred_theme(&self) -> ThemeMode {
            self.host.preferred_theme()
        }
        fn theme_changed(&mut self, mode: ThemeMode, palette: ThemePalette) {
            self.host.theme_changed(mode, palette);
        }
        fn render_mode_changed(&mut self, mode: RenderMode) {
            eprintln!("Render mode: {mode:?}");
            self.host.render_mode_changed(mode);
        }
        fn cursor(&self) -> CursorKind {
            self.host.cursor()
        }
        fn on_event(&mut self, event: InputEvent) -> bool {
            if let InputEvent::Resize { dpi, .. } = &event {
                self.scale = dpi / 96.0;
            }
            self.released |= matches!(event, InputEvent::MouseUp { .. });
            self.host.on_event(event)
        }
        fn paint(&mut self, ctx: &mut DrawCtx<'_>, size: Size) {
            self.host.paint(ctx, size);
            if self.released
                && let Some((label, target, start)) = self.pending.take()
            {
                self.check(&target);
                self.records.push(format!(
                    "{label},{},{}",
                    start.elapsed().as_micros(),
                    self.host.view.state.tabs.len()
                ));
                self.released = false;
            }
        }
        fn on_frame(&mut self, frame: AnimFrame) -> bool {
            let changed = self.host.on_frame(frame);
            if frame.elapsed < self.deadline {
                return changed;
            }
            if let Some((label, target, xy)) = self.held.take() {
                self.pending = Some((label, target, Instant::now()));
                self.post(WM_LBUTTONUP, 0, xy);
                self.deadline = frame.elapsed + Duration::from_millis(300);
                return changed;
            }
            let Some((label, mut target)) = self.steps.pop_front() else {
                let mut output = String::from("target,post_to_paint_us,tabs\n");
                output.push_str(&self.records.join("\n"));
                std::fs::write(&self.output, output).unwrap();
                self.post(WM_CLOSE, 0, 0);
                self.deadline = frame.elapsed + Duration::from_secs(60);
                return changed;
            };
            if matches!(target, HitTarget::CloseTab(0)) {
                target = HitTarget::CloseTab(self.host.view.state.active().id);
            }
            let hit = self
                .host
                .view
                .hit_map()
                .regions()
                .iter()
                .find(|hit| hit.target == target)
                .unwrap_or_else(|| panic!("Missing target: {label} / {target:?}"));
            let center = hit.rect.center();
            let xy = ((center.x * self.scale) as isize & 65535)
                | (((center.y * self.scale) as isize) << 16);
            self.post(WM_MOUSEMOVE, 0, xy);
            self.post(WM_LBUTTONDOWN, 1, xy);
            self.held = Some((label, target, xy));
            self.deadline = frame.elapsed + Duration::from_millis(40);
            changed
        }
        fn frame_request(&self, frame: AnimFrame) -> FrameRequest {
            self.host
                .frame_request(frame)
                .merge(FrameRequest::at(self.deadline))
        }
    }

    pub fn run() -> AppResult<()> {
        let directory = std::path::PathBuf::from("artifacts/input-probe-data");
        let backend = platform::system_backend()?;
        let (controller, state) = AppController::new(
            &backend,
            ControllerOptions {
                directory,
                sid: platform::current_sid()?,
                ..Default::default()
            },
        )?;
        let mut steps = VecDeque::new();
        for _ in 0..5 {
            steps.extend([
                ("theme", HitTarget::Theme),
                (
                    "pivot.permissions",
                    HitTarget::InspectorPivot(InspectorPivot::Permissions),
                ),
                (
                    "pivot.history",
                    HitTarget::InspectorPivot(InspectorPivot::History),
                ),
                (
                    "pivot.data",
                    HitTarget::InspectorPivot(InspectorPivot::Data),
                ),
                ("dock", HitTarget::ToggleDock),
                ("inspector.hide", HitTarget::ToggleRight),
                ("inspector.show", HitTarget::ToggleRight),
                ("settings.open", HitTarget::Settings),
                ("settings.close", HitTarget::CloseOverlay),
                ("tab.new", HitTarget::NewTab),
                ("tab.close", HitTarget::CloseTab(0)),
                ("tab.select", HitTarget::Tab(1)),
                ("tree.expand", HitTarget::ExpandTree(1)),
                ("tree.collapse", HitTarget::ExpandTree(1)),
            ]);
        }
        steps.push_back(("address.focus", HitTarget::Focus(TextFocus::Address)));
        let host = RegisAppHost::new(controller, RegisView::new(state));
        run_window(
            "Regis input probe",
            1440.0,
            900.0,
            Probe {
                host,
                steps,
                deadline: Duration::from_secs(2),
                held: None,
                pending: None,
                released: false,
                scale: 1.0,
                records: Vec::new(),
                output: "artifacts/input-probe.csv".into(),
            },
        )?;
        Ok(())
    }
}

#[cfg(windows)]
fn main() -> regis_app::AppResult<()> {
    native::run()
}

#[cfg(not(windows))]
fn main() {}
