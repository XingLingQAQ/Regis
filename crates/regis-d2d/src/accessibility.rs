//! Read-only UI Automation projection. No registry values, editor buffers,
//! clipboard payloads, audit tokens, or invocation callbacks cross this boundary.
use crate::{
    Rect,
    ui::{HitTarget, RegisView, TextFocus, tooltip},
};
use std::sync::{Arc, RwLock};
use windows::{
    Win32::{
        Foundation::{E_NOTIMPL, E_OUTOFMEMORY, HWND, LPARAM, LRESULT, POINT, WPARAM},
        Graphics::Gdi::ClientToScreen,
        System::{
            Com::SAFEARRAY,
            Ole::{SafeArrayCreateVector, SafeArrayDestroy, SafeArrayPutElement},
            Variant::{VARIANT, VT_I4},
        },
        UI::{
            Accessibility::*,
            HiDpi::GetDpiForWindow,
            WindowsAndMessaging::{GetClientRect, GetForegroundWindow},
        },
    },
    core::{Error, HRESULT, IUnknown, Result, implement},
};

#[derive(Clone, Debug, PartialEq)]
pub struct Element {
    name: String,
    role: UIA_CONTROLTYPE_ID,
    rect: Rect,
    focus: bool,
    enabled: bool,
}

pub fn visible_controls(view: &RegisView) -> Vec<Element> {
    let state = &view.state;
    let mut controls = Vec::new();
    for hit in view.hit_map().regions() {
        let rect = hit.rect;
        if rect.width <= 0.0
            || rect.height <= 0.0
            || view.hit_map().hit_test(rect.center()) != Some(&hit.target)
        {
            continue;
        }
        let (target, enabled) = match &hit.target {
            HitTarget::Disabled(inner) => (inner.as_ref(), false),
            other => (other, true),
        };
        let (name, role) = match target {
            HitTarget::Tree(index) => (
                state.tree_nodes.get(*index).map(|item| item.label.clone()),
                UIA_TreeItemControlTypeId,
            ),
            HitTarget::Value(index) => (
                state.current_values.get(*index).map(|item| {
                    if item.value.name.is_empty() {
                        "默认值".into()
                    } else {
                        item.value.name.clone()
                    }
                }),
                UIA_DataItemControlTypeId,
            ),
            HitTarget::Tab(id) => (
                state
                    .tabs
                    .iter()
                    .find(|tab| tab.id == *id)
                    .map(|tab| tab.title.clone()),
                UIA_TabItemControlTypeId,
            ),
            HitTarget::Focus(focus) => (
                tooltip::label(target, state).or_else(|| {
                    Some(
                        match focus {
                            TextFocus::Inspector(_) => "编辑值数据",
                            TextFocus::NewName => "名称",
                            TextFocus::NewValueName => "初始值名称",
                            TextFocus::NewValueData => "初始值数据",
                            TextFocus::ConfirmName => "确认目标名称",
                            TextFocus::Command => "搜索命令",
                            TextFocus::Mcp => "消息输入",
                            _ => "文本输入",
                        }
                        .into(),
                    )
                }),
                UIA_EditControlTypeId,
            ),
            HitTarget::CloseOverlay => (Some("关闭对话框".into()), UIA_ButtonControlTypeId),
            HitTarget::ConfirmDanger => (Some("确认操作".into()), UIA_ButtonControlTypeId),
            HitTarget::SubmitNew => (Some("提交新建项目".into()), UIA_ButtonControlTypeId),
            HitTarget::Bookmark(index) if *index >= state.bookmarks.len() => continue,
            HitTarget::ExpandTree(index) if *index >= state.tree_nodes.len() => continue,
            // Clipboard payloads and generated prompts are not semantic names.
            HitTarget::McpQuick(_) => (Some("快捷指令".into()), UIA_ButtonControlTypeId),
            _ => (tooltip::label(target, state), UIA_ButtonControlTypeId),
        };
        let Some(name) = name else { continue };
        let focus = match target {
            HitTarget::Focus(focus) if state.text_focus.is_some() => {
                state.text_focus == Some(*focus)
            }
            _ => state.text_focus.is_none() && state.keyboard_focus.as_ref() == Some(target),
        };
        controls.push(Element {
            name,
            role,
            rect,
            focus,
            enabled,
        });
    }
    controls
}

#[derive(Default, Clone)]
pub(crate) struct Accessibility(Arc<RwLock<Document>>);
#[derive(Default)]
struct Document {
    hwnd: isize,
    revision: i32,
    nodes: Vec<Element>,
}
impl Accessibility {
    pub(crate) fn requested(&self) -> bool {
        self.0.read().is_ok_and(|doc| doc.hwnd != 0)
    }
    fn node(&self, index: usize, revision: i32) -> Node {
        Node {
            tree: self.clone(),
            index,
            revision,
        }
    }
    pub(crate) fn respond(&self, hwnd: HWND, w: WPARAM, l: LPARAM) -> LRESULT {
        if let Ok(mut doc) = self.0.write() {
            doc.hwnd = hwnd.0 as isize;
        }
        let root: IRawElementProviderSimple = self.node(0, 0).into();
        // SAFETY: WM_GETOBJECT originated from this window. The OS obtains its own COM reference.
        unsafe { UiaReturnRawElementProvider(hwnd, w, l, &root) }
    }
    pub(crate) fn disconnect(&self) {
        if let Ok(mut doc) = self.0.write() {
            doc.hwnd = 0;
            doc.nodes.clear();
            doc.revision = doc.revision.wrapping_add(1);
        }
    }
    pub(crate) fn update(&self, hwnd: HWND, mut nodes: Vec<Element>) {
        let mut origin = POINT::default();
        let mut rect = windows::Win32::Foundation::RECT::default();
        // SAFETY: stack buffers and this window's HWND remain valid for these synchronous calls.
        let (scale, foreground) = unsafe {
            if !ClientToScreen(hwnd, &mut origin).as_bool()
                || GetClientRect(hwnd, &mut rect).is_err()
            {
                return;
            }
            (
                GetDpiForWindow(hwnd) as f32 / 96.0,
                GetForegroundWindow() == hwnd,
            )
        };
        for node in &mut nodes {
            node.rect.x = origin.x as f32 + node.rect.x * scale;
            node.rect.y = origin.y as f32 + node.rect.y * scale;
            node.rect.width *= scale;
            node.rect.height *= scale;
            node.focus &= foreground;
        }
        nodes.insert(
            0,
            Element {
                name: "Regis".into(),
                role: UIA_WindowControlTypeId,
                rect: Rect::new(
                    origin.x as f32,
                    origin.y as f32,
                    rect.right as f32,
                    rect.bottom as f32,
                ),
                focus: false,
                enabled: true,
            },
        );
        let (structure, focus, revision) = self.replace(hwnd.0 as isize, nodes);
        // Never raise an event with the document lock held; readers can re-enter the provider.
        if structure {
            let root: IRawElementProviderSimple = self.node(0, revision).into();
            let _ = unsafe {
                UiaRaiseStructureChangedEvent(
                    &root,
                    StructureChangeType_ChildrenInvalidated,
                    std::ptr::null_mut(),
                    0,
                )
            };
        }
        if let Some(index) = focus {
            let focused: IRawElementProviderSimple = self.node(index, revision).into();
            let _ = unsafe { UiaRaiseAutomationEvent(&focused, UIA_AutomationFocusChangedEventId) };
        }
    }
    fn replace(&self, hwnd: isize, nodes: Vec<Element>) -> (bool, Option<usize>, i32) {
        let Ok(mut doc) = self.0.write() else {
            return (false, None, 0);
        };
        let old_focus = doc.nodes.iter().position(|n| n.focus);
        let focus = nodes.iter().position(|n| n.focus);
        let changed = nodes.len() != doc.nodes.len()
            || nodes
                .iter()
                .zip(&doc.nodes)
                .any(|(a, b)| a.name != b.name || a.role != b.role);
        if changed {
            doc.revision = doc.revision.wrapping_add(1);
        }
        doc.hwnd = hwnd;
        doc.nodes = nodes;
        (
            changed,
            focus.filter(|_| changed || old_focus != focus),
            doc.revision,
        )
    }
}

#[implement(
    IRawElementProviderSimple,
    IRawElementProviderFragment,
    IRawElementProviderFragmentRoot
)]
struct Node {
    tree: Accessibility,
    index: usize,
    revision: i32,
}

fn unavailable() -> Error {
    Error::from_hresult(HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32))
}

impl Node {
    fn document(&self) -> Result<std::sync::RwLockReadGuard<'_, Document>> {
        let doc = self.tree.0.read().map_err(|_| unavailable())?;
        if doc.hwnd == 0 || (self.index != 0 && self.revision != doc.revision) {
            return Err(unavailable());
        }
        Ok(doc)
    }
    fn element(&self) -> Result<Element> {
        self.document()?
            .nodes
            .get(self.index)
            .cloned()
            .ok_or_else(unavailable)
    }
}

#[allow(non_snake_case)]
impl IRawElementProviderSimple_Impl for Node_Impl {
    fn ProviderOptions(&self) -> Result<ProviderOptions> {
        Ok(ProviderOptions_ServerSideProvider)
    }
    fn GetPatternProvider(&self, _: UIA_PATTERN_ID) -> Result<IUnknown> {
        Err(Error::empty())
    }
    #[allow(non_upper_case_globals)] // Windows SDK UIA identifiers
    fn GetPropertyValue(&self, property: UIA_PROPERTY_ID) -> Result<VARIANT> {
        let e = self.element()?;
        Ok(match property {
            UIA_NamePropertyId => VARIANT::from(e.name.as_str()),
            UIA_ControlTypePropertyId => VARIANT::from(e.role.0),
            UIA_HasKeyboardFocusPropertyId => VARIANT::from(e.focus),
            UIA_IsEnabledPropertyId => VARIANT::from(e.enabled),
            UIA_IsControlElementPropertyId | UIA_IsContentElementPropertyId => VARIANT::from(true),
            _ => VARIANT::default(),
        })
    }
    fn HostRawElementProvider(&self) -> Result<IRawElementProviderSimple> {
        if self.index != 0 {
            return Err(Error::empty());
        }
        let handle = self.document()?.hwnd;
        unsafe { UiaHostProviderFromHwnd(HWND(handle as _)) }
    }
}

#[allow(non_snake_case)]
impl IRawElementProviderFragment_Impl for Node_Impl {
    #[allow(non_upper_case_globals)] // Windows SDK NavigateDirection constants
    fn Navigate(&self, direction: NavigateDirection) -> Result<IRawElementProviderFragment> {
        let doc = self.document()?;
        let len = doc.nodes.len();
        let index = match direction {
            NavigateDirection_Parent if self.index != 0 => 0,
            NavigateDirection_FirstChild if self.index == 0 && len > 1 => 1,
            NavigateDirection_LastChild if self.index == 0 && len > 1 => len - 1,
            NavigateDirection_NextSibling if self.index > 0 && self.index + 1 < len => {
                self.index + 1
            }
            NavigateDirection_PreviousSibling if self.index > 1 => self.index - 1,
            _ => return Err(Error::empty()),
        };
        Ok(self.tree.node(index, doc.revision).into())
    }
    fn GetRuntimeId(&self) -> Result<*mut SAFEARRAY> {
        if self.index == 0 {
            return Ok(std::ptr::null_mut());
        }
        self.element()?;
        let id = [UiaAppendRuntimeId as i32, self.revision, self.index as i32];
        // SAFETY: VT_I4 holds i32; the three in-range indices and values live through each
        // copy. On success the caller owns the array, on error we destroy it locally.
        unsafe {
            let array = SafeArrayCreateVector(VT_I4, 0, 3);
            if array.is_null() {
                return Err(Error::from_hresult(E_OUTOFMEMORY));
            }
            for (index, value) in id.iter().enumerate() {
                if let Err(e) =
                    SafeArrayPutElement(array, &(index as i32), std::ptr::from_ref(value).cast())
                {
                    let _ = SafeArrayDestroy(array);
                    return Err(e);
                }
            }
            Ok(array)
        }
    }
    fn BoundingRectangle(&self) -> Result<UiaRect> {
        let rect = self.element()?.rect;
        Ok(UiaRect {
            left: rect.x.into(),
            top: rect.y.into(),
            width: rect.width.into(),
            height: rect.height.into(),
        })
    }
    fn GetEmbeddedFragmentRoots(&self) -> Result<*mut SAFEARRAY> {
        Ok(std::ptr::null_mut())
    }
    fn SetFocus(&self) -> Result<()> {
        Err(Error::from_hresult(E_NOTIMPL))
    }
    fn FragmentRoot(&self) -> Result<IRawElementProviderFragmentRoot> {
        Ok(self.tree.node(0, self.document()?.revision).into())
    }
}

#[allow(non_snake_case)]
impl IRawElementProviderFragmentRoot_Impl for Node_Impl {
    fn ElementProviderFromPoint(&self, x: f64, y: f64) -> Result<IRawElementProviderFragment> {
        let doc = self.document()?;
        let index = doc
            .nodes
            .iter()
            .rposition(|n| n.rect.contains(crate::Point::new(x as f32, y as f32)))
            .ok_or_else(Error::empty)?;
        Ok(self.tree.node(index, doc.revision).into())
    }
    fn GetFocus(&self) -> Result<IRawElementProviderFragment> {
        let doc = self.document()?;
        let index = doc
            .nodes
            .iter()
            .position(|n| n.focus)
            .ok_or_else(Error::empty)?;
        Ok(self.tree.node(index, doc.revision).into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::core::Interface;
    fn test_node(name: &str, focus: bool) -> Element {
        Element {
            name: name.into(),
            role: UIA_TreeItemControlTypeId,
            rect: Rect::new(0.0, 0.0, 22.0, 24.0),
            focus,
            enabled: true,
        }
    }
    #[test]
    fn com_reads_visible_focus_and_invalidates_replaced_rows() -> Result<()> {
        let model = Accessibility::default();
        let update = model.replace(1, vec![test_node("root", false), test_node("树", true)]);
        assert!(update.0);
        assert_eq!(update.1, Some(1));
        let root: IRawElementProviderFragmentRoot = model.node(0, 0).into();
        // This in-memory provider test never calls the host HWND or starts an automation client.
        let focus = unsafe { root.GetFocus()? };
        let simple: IRawElementProviderSimple = focus.cast()?;
        assert!(bool::try_from(&unsafe {
            simple.GetPropertyValue(UIA_HasKeyboardFocusPropertyId)?
        })?);
        assert_eq!(unsafe { focus.BoundingRectangle()? }.height, 24.0);
        let id = unsafe { focus.GetRuntimeId()? };
        unsafe { SafeArrayDestroy(id)? };
        assert!(unsafe { focus.SetFocus() }.is_err());
        let parent = unsafe { focus.Navigate(NavigateDirection_Parent)? };
        assert_eq!(
            unsafe {
                parent
                    .Navigate(NavigateDirection_FirstChild)?
                    .BoundingRectangle()?
            }
            .width,
            22.0
        );
        let update = model.replace(1, vec![test_node("root", false), test_node("新行", false)]);
        assert!(update.0);
        assert!(unsafe { focus.BoundingRectangle() }.is_err());
        model.disconnect();
        assert!(unsafe { parent.BoundingRectangle() }.is_err());
        Ok(())
    }
}
