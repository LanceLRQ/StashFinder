//! Keep UI Automation traversal proportional to the viewport of an owner-data list.
//! The stock ListView proxy enumerates every logical row, even without backing data.
#![allow(non_upper_case_globals)] // Match the Windows SDK's UIA constants directly.
use std::{ops::Range, ptr::null_mut};
use windows::{
    Win32::{
        Foundation::{E_INVALIDARG, E_OUTOFMEMORY, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::Gdi::{ClientToScreen, ScreenToClient},
        System::{
            Com::SAFEARRAY,
            Ole::{SafeArrayCreateVector, SafeArrayDestroy, SafeArrayPutElement},
            Variant::{VARIANT, VT_I4, VT_UNKNOWN},
        },
        UI::{
            Accessibility::*,
            Controls::*,
            Input::KeyboardAndMouse::{GetFocus, SetFocus},
            Shell::{DefSubclassProc, SetWindowSubclass},
            WindowsAndMessaging::*,
        },
    },
    core::{
        BOOL, ComObject, Error, HRESULT, IUnknown, IUnknownImpl, Interface, PWSTR, Ref, Result,
        implement,
    },
};

pub fn install(list: HWND, open_command: usize) -> Result<()> {
    // SAFETY: Subclassing is local to the list's owning UI thread, with no borrowed state.
    unsafe { SetWindowSubclass(list, Some(list_proc), 1, open_command).ok() }
}

unsafe extern "system" fn list_proc(
    hwnd: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    _: usize,
    open_command: usize,
) -> LRESULT {
    // SAFETY: Only UIA root requests use our provider. Keep MSAA and the default
    // provider for small lists. Release the UIA window mapping at teardown.
    unsafe {
        if msg == WM_GETOBJECT && l.0 as i32 == UiaRootObjectId {
            let list = List { hwnd, open_command };
            if list.count() > 256 {
                let root: IRawElementProviderSimple = list.into();
                return UiaReturnRawElementProvider(hwnd, w, l, &root);
            }
        }
        if msg == WM_NCDESTROY {
            UiaReturnRawElementProvider(hwnd, WPARAM(0), LPARAM(0), None);
        }
        DefSubclassProc(hwnd, msg, w, l)
    }
}

#[implement(
    IRawElementProviderSimple,
    IRawElementProviderFragment,
    IRawElementProviderFragmentRoot,
    IItemContainerProvider,
    ISelectionProvider,
    IGridProvider
)]
struct List {
    hwnd: HWND,
    open_command: usize,
}

#[implement(
    IRawElementProviderSimple,
    IRawElementProviderFragment,
    IVirtualizedItemProvider,
    IScrollItemProvider,
    ISelectionItemProvider,
    IInvokeProvider,
    IGridItemProvider
)]
struct Item {
    list: ComObject<List>,
    index: i32,
    column: Option<i32>,
}

fn unavailable() -> Error {
    Error::from_hresult(HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32))
}

impl List {
    fn send(&self, msg: u32, w: i32, l: isize) -> i32 {
        // SAFETY: All buffers are owned by the calling method for this synchronous call.
        unsafe { SendMessageW(self.hwnd, msg, Some(WPARAM(w as usize)), Some(LPARAM(l))).0 as i32 }
    }

    fn count(&self) -> i32 {
        self.send(LVM_GETITEMCOUNT, 0, 0)
    }

    fn header(&self, message: u32, column: i32) -> i32 {
        // SAFETY: The header is owned by this list. Preserve the full pointer-sized HWND.
        unsafe {
            let header = SendMessageW(self.hwnd, LVM_GETHEADER, None, None);
            SendMessageW(
                HWND(header.0 as *mut _),
                message,
                Some(WPARAM(column as usize)),
                None,
            )
            .0 as i32
        }
    }

    fn visible(&self) -> Range<i32> {
        let count = self.count();
        if self.send(LVM_GETVIEW, 0, 0) == LV_VIEW_ICON as i32 {
            let (columns, height, offset, viewport) = grid_metrics(self.hwnd);
            let first = offset / height * columns;
            let end = (offset + viewport).div_ceil(height) * columns;
            return first as i32..(end as i32).min(count);
        }
        let first = self.send(LVM_GETTOPINDEX, 0, 0).max(0);
        let full = self.send(LVM_GETCOUNTPERPAGE, 0, 0).max(1);
        first..(first + full + 1).min(count)
    }
}

// In icon view GETTOPINDEX is always zero and GETCOUNTPERPAGE can return the
// entire item count. Use the same geometry for accessibility and image loading.
pub fn grid_metrics(hwnd: HWND) -> (usize, usize, usize, usize) {
    let mut client = RECT::default();
    let mut origin = POINT::default();
    // SAFETY: The list belongs to this thread and both outputs live through the calls.
    let spacing = unsafe {
        let _ = GetClientRect(hwnd, &mut client);
        SendMessageW(
            hwnd,
            LVM_GETORIGIN,
            None,
            Some(LPARAM((&raw mut origin) as isize)),
        );
        SendMessageW(hwnd, LVM_GETITEMSPACING, None, None).0 as u32
    };
    let width = (spacing & 0xffff).max(1) as usize;
    let height = (spacing >> 16).max(1) as usize;
    let columns = (client.right as usize / width).max(1);
    let offset = origin.y.max(0) as usize;
    (columns, height, offset, client.bottom as usize)
}

impl List_Impl {
    fn item(&self, index: i32) -> Result<IRawElementProviderFragment> {
        if !(0..self.count()).contains(&index) {
            return Err(Error::empty());
        }
        Ok(Item {
            list: self.to_object(),
            index,
            column: None,
        }
        .into())
    }
}

impl IRawElementProviderSimple_Impl for List_Impl {
    fn ProviderOptions(&self) -> Result<ProviderOptions> {
        Ok(ProviderOptions_ServerSideProvider)
    }
    fn GetPatternProvider(&self, id: UIA_PATTERN_ID) -> Result<IUnknown> {
        match id {
            UIA_ItemContainerPatternId | UIA_SelectionPatternId => Ok(self.to_interface()),
            UIA_GridPatternId if self.send(LVM_GETVIEW, 0, 0) == LV_VIEW_DETAILS as i32 => {
                Ok(self.to_interface())
            }
            _ => Err(Error::empty()),
        }
    }
    fn GetPropertyValue(&self, id: UIA_PROPERTY_ID) -> Result<VARIANT> {
        Ok(match id {
            UIA_ControlTypePropertyId => UIA_ListControlTypeId.0.into(),
            UIA_IsControlElementPropertyId | UIA_IsContentElementPropertyId => true.into(),
            _ => VARIANT::default(),
        })
    }
    fn HostRawElementProvider(&self) -> Result<IRawElementProviderSimple> {
        // SAFETY: The native window supplies its name, position and parent.
        unsafe { UiaHostProviderFromHwnd(self.hwnd) }
    }
}

impl IRawElementProviderFragment_Impl for List_Impl {
    fn Navigate(&self, direction: NavigateDirection) -> Result<IRawElementProviderFragment> {
        match direction {
            NavigateDirection_FirstChild => self.item(self.visible().start),
            NavigateDirection_LastChild => self.item(self.visible().end - 1),
            _ => Err(Error::empty()),
        }
    }
    fn GetRuntimeId(&self) -> Result<*mut SAFEARRAY> {
        Ok(null_mut())
    }
    fn BoundingRectangle(&self) -> Result<UiaRect> {
        let mut bounds = RECT::default();
        // SAFETY: The caller owns the output rectangle.
        unsafe {
            GetWindowRect(self.hwnd, &mut bounds)?;
        }
        Ok(rectangle(bounds))
    }
    fn GetEmbeddedFragmentRoots(&self) -> Result<*mut SAFEARRAY> {
        Ok(null_mut())
    }
    fn SetFocus(&self) -> Result<()> {
        // SAFETY: UIA dispatches server-side providers on the control's UI thread.
        unsafe {
            let _ = SetFocus(Some(self.hwnd));
        }
        Ok(())
    }
    fn FragmentRoot(&self) -> Result<IRawElementProviderFragmentRoot> {
        Ok(self.to_interface())
    }
}

fn rectangle(r: RECT) -> UiaRect {
    UiaRect {
        left: r.left.into(),
        top: r.top.into(),
        width: (r.right - r.left).into(),
        height: (r.bottom - r.top).into(),
    }
}

impl IRawElementProviderFragmentRoot_Impl for List_Impl {
    fn ElementProviderFromPoint(&self, x: f64, y: f64) -> Result<IRawElementProviderFragment> {
        let mut hit = LVHITTESTINFO {
            pt: POINT {
                x: x as i32,
                y: y as i32,
            },
            ..Default::default()
        };
        // SAFETY: Hit testing expects client coordinates and a live LVHITTESTINFO.
        unsafe {
            ScreenToClient(self.hwnd, &mut hit.pt).ok()?;
        }
        self.item(self.send(LVM_SUBITEMHITTEST, 0, (&raw mut hit) as isize))
    }
    fn GetFocus(&self) -> Result<IRawElementProviderFragment> {
        self.item(self.send(LVM_GETNEXTITEM, -1, LVNI_FOCUSED as isize))
    }
}

impl Item {
    fn subitem(&self) -> i32 {
        self.column
            .map_or(0, |col| self.list.header(HDM_ORDERTOINDEX, col))
    }

    fn state(&self, mask: LIST_VIEW_ITEM_STATE_FLAGS, enabled: bool) -> Result<()> {
        if self.index >= self.list.count() {
            return Err(unavailable());
        }
        let item = LVITEMW {
            stateMask: mask,
            state: if enabled { mask } else { Default::default() },
            ..Default::default()
        };
        if self
            .list
            .send(LVM_SETITEMSTATE, self.index, (&raw const item) as isize)
            == 0
        {
            return Err(unavailable());
        }
        Ok(())
    }

    fn label(&self) -> Result<String> {
        let mut text = [0u16; 512];
        let mut item = LVITEMW {
            mask: LVIF_TEXT,
            iItem: self.index,
            iSubItem: self.subitem(),
            pszText: PWSTR(text.as_mut_ptr()),
            cchTextMax: text.len() as i32,
            ..Default::default()
        };
        if self.list.send(LVM_GETITEMW, 0, (&raw mut item) as isize) == 0 {
            return Err(unavailable());
        }
        let len = text.iter().position(|&c| c == 0).unwrap_or(text.len());
        Ok(String::from_utf16_lossy(&text[..len]))
    }
}

impl IRawElementProviderSimple_Impl for Item_Impl {
    fn ProviderOptions(&self) -> Result<ProviderOptions> {
        Ok(ProviderOptions_ServerSideProvider)
    }
    fn GetPatternProvider(&self, id: UIA_PATTERN_ID) -> Result<IUnknown> {
        match (self.column, id) {
            (Some(_), UIA_GridItemPatternId) => Ok(self.to_interface()),
            (
                None,
                UIA_InvokePatternId
                | UIA_VirtualizedItemPatternId
                | UIA_ScrollItemPatternId
                | UIA_SelectionItemPatternId,
            ) => Ok(self.to_interface()),
            _ => Err(Error::empty()),
        }
    }
    fn GetPropertyValue(&self, id: UIA_PROPERTY_ID) -> Result<VARIANT> {
        Ok(match id {
            UIA_ControlTypePropertyId if self.column.is_some() => UIA_TextControlTypeId.0.into(),
            UIA_ControlTypePropertyId => UIA_ListItemControlTypeId.0.into(),
            UIA_IsControlElementPropertyId
            | UIA_IsContentElementPropertyId
            | UIA_IsEnabledPropertyId => true.into(),
            UIA_IsKeyboardFocusablePropertyId => self.column.is_none().into(),
            UIA_NamePropertyId => self.label()?.as_str().into(),
            UIA_SelectionItemIsSelectedPropertyId => self.IsSelected()?.as_bool().into(),
            UIA_PositionInSetPropertyId => (self.index + 1).into(),
            UIA_SizeOfSetPropertyId => self.list.count().into(),
            UIA_IsOffscreenPropertyId => (!self.list.visible().contains(&self.index)).into(),
            UIA_HasKeyboardFocusPropertyId => {
                // SAFETY: GetFocus queries the current UI thread.
                (unsafe { GetFocus() } == self.list.hwnd
                    && self.list.send(LVM_GETNEXTITEM, -1, LVNI_FOCUSED as isize) == self.index)
                    .into()
            }
            _ => VARIANT::default(),
        })
    }
    fn HostRawElementProvider(&self) -> Result<IRawElementProviderSimple> {
        Err(Error::empty())
    }
}

impl IRawElementProviderFragment_Impl for Item_Impl {
    fn Navigate(&self, direction: NavigateDirection) -> Result<IRawElementProviderFragment> {
        if self.column.is_some() {
            return match direction {
                NavigateDirection_Parent => self.list.item(self.index),
                _ => Err(Error::empty()),
            };
        }
        let index = match direction {
            NavigateDirection_Parent => return Ok(self.list.to_interface()),
            NavigateDirection_PreviousSibling => self.index - 1,
            NavigateDirection_NextSibling => self.index + 1,
            _ => return Err(Error::empty()),
        };
        if !self.list.visible().contains(&index) {
            return Err(Error::empty());
        }
        self.list.item(index)
    }
    fn GetRuntimeId(&self) -> Result<*mut SAFEARRAY> {
        let values = [
            UiaAppendRuntimeId as i32,
            self.index,
            self.column.unwrap_or(-1),
        ];
        // SAFETY: Fill the runtime ID with integers. UIA takes ownership on success.
        unsafe {
            let id = SafeArrayCreateVector(VT_I4, 0, values.len() as u32);
            if id.is_null() {
                return Err(E_OUTOFMEMORY.into());
            }
            for (i, value) in values.iter().enumerate() {
                if let Err(error) =
                    SafeArrayPutElement(id, &(i as i32), (value as *const i32).cast())
                {
                    let _ = SafeArrayDestroy(id);
                    return Err(error);
                }
            }
            Ok(id)
        }
    }
    fn BoundingRectangle(&self) -> Result<UiaRect> {
        let mut rect = RECT::default();
        let subitem = self.subitem();
        let message = if self.column.is_some() {
            rect.top = subitem;
            LVM_GETSUBITEMRECT
        } else {
            LVM_GETITEMRECT
        };
        if self
            .list
            .send(message, self.index, (&raw mut rect) as isize)
            == 0
        {
            return Err(unavailable());
        }
        if self.column.is_some() && subitem == 0 {
            rect.right = rect.left + self.list.send(LVM_GETCOLUMNWIDTH, 0, 0);
        }
        let mut origin = POINT::default();
        // SAFETY: The list supplies client bounds, UIA requires screen coordinates.
        unsafe {
            ClientToScreen(self.list.hwnd, &mut origin).ok()?;
        }
        let mut bounds = rectangle(rect);
        bounds.left += f64::from(origin.x);
        bounds.top += f64::from(origin.y);
        Ok(bounds)
    }
    fn GetEmbeddedFragmentRoots(&self) -> Result<*mut SAFEARRAY> {
        Ok(null_mut())
    }
    fn SetFocus(&self) -> Result<()> {
        self.ScrollIntoView()?;
        self.state(LVIS_FOCUSED, true)?;
        // SAFETY: UIA dispatches on the control's UI thread.
        unsafe {
            let _ = SetFocus(Some(self.list.hwnd));
        }
        Ok(())
    }
    fn FragmentRoot(&self) -> Result<IRawElementProviderFragmentRoot> {
        Ok(self.list.to_interface())
    }
}

impl IGridProvider_Impl for List_Impl {
    fn GetItem(&self, row: i32, column: i32) -> Result<IRawElementProviderSimple> {
        if !(0..self.count()).contains(&row) || !(0..self.ColumnCount()?).contains(&column) {
            return Err(E_INVALIDARG.into());
        }
        // Materialize individual cells only on request, never the whole grid.
        Ok(Item {
            list: self.to_object(),
            index: row,
            column: Some(column),
        }
        .into())
    }
    fn RowCount(&self) -> Result<i32> {
        Ok(self.count())
    }
    fn ColumnCount(&self) -> Result<i32> {
        Ok(self.header(HDM_GETITEMCOUNT, 0))
    }
}

impl IGridItemProvider_Impl for Item_Impl {
    fn Row(&self) -> Result<i32> {
        Ok(self.index)
    }
    fn Column(&self) -> Result<i32> {
        self.column.ok_or_else(unavailable)
    }
    fn RowSpan(&self) -> Result<i32> {
        Ok(1)
    }
    fn ColumnSpan(&self) -> Result<i32> {
        Ok(1)
    }
    fn ContainingGrid(&self) -> Result<IRawElementProviderSimple> {
        Ok(self.list.to_interface())
    }
}

impl IInvokeProvider_Impl for Item_Impl {
    fn Invoke(&self) -> Result<()> {
        if !self.list.visible().contains(&self.index) || self.label()? == "…" {
            return Err(unavailable());
        }
        self.Select()?;
        // SAFETY: Only the installed list supplies its owner's menu command.
        // Post it so a modal command cannot block the automation client.
        unsafe {
            PostMessageW(
                Some(GetParent(self.list.hwnd)?),
                WM_COMMAND,
                WPARAM(self.list.open_command),
                LPARAM(0),
            )
        }
    }
}

impl IItemContainerProvider_Impl for List_Impl {
    fn FindItemByProperty(
        &self,
        after: Ref<IRawElementProviderSimple>,
        id: UIA_PROPERTY_ID,
        value: &VARIANT,
    ) -> Result<IRawElementProviderSimple> {
        let start = if let Some(previous) = after.as_ref() {
            let item = previous.cast_object_ref::<Item>()?;
            if item.list.hwnd != self.hwnd {
                return Err(E_INVALIDARG.into());
            }
            item.index + 1
        } else {
            0
        };
        // No synchronous lookup of names outside the loaded page.
        let index = match id {
            UIA_PROPERTY_ID(0) => start,
            UIA_PositionInSetPropertyId => i32::try_from(value)?.saturating_sub(1),
            UIA_SelectionItemIsSelectedPropertyId if bool::try_from(value)? => {
                self.send(LVM_GETNEXTITEM, start - 1, LVNI_SELECTED as isize)
            }
            _ => return Err(E_INVALIDARG.into()),
        };
        if index < start {
            return Err(Error::empty());
        }
        self.item(index)?.cast()
    }
}

impl IVirtualizedItemProvider_Impl for Item_Impl {
    fn Realize(&self) -> Result<()> {
        self.ScrollIntoView()
    }
}

impl IScrollItemProvider_Impl for Item_Impl {
    fn ScrollIntoView(&self) -> Result<()> {
        if self.list.send(LVM_ENSUREVISIBLE, self.index, 0) == 0 {
            return Err(unavailable());
        }
        Ok(())
    }
}

impl ISelectionItemProvider_Impl for Item_Impl {
    fn Select(&self) -> Result<()> {
        self.ScrollIntoView()?;
        let clear = LVITEMW {
            stateMask: LVIS_SELECTED,
            ..Default::default()
        };
        self.list
            .send(LVM_SETITEMSTATE, -1, (&raw const clear) as isize);
        self.state(
            LIST_VIEW_ITEM_STATE_FLAGS(LVIS_SELECTED.0 | LVIS_FOCUSED.0),
            true,
        )
    }
    fn AddToSelection(&self) -> Result<()> {
        self.state(LVIS_SELECTED, true)
    }
    fn RemoveFromSelection(&self) -> Result<()> {
        self.state(LVIS_SELECTED, false)
    }
    fn IsSelected(&self) -> Result<BOOL> {
        Ok((self
            .list
            .send(LVM_GETITEMSTATE, self.index, LVIS_SELECTED.0 as isize)
            != 0)
            .into())
    }
    fn SelectionContainer(&self) -> Result<IRawElementProviderSimple> {
        Ok(self.list.to_interface())
    }
}

impl ISelectionProvider_Impl for List_Impl {
    fn GetSelection(&self) -> Result<*mut SAFEARRAY> {
        // Return realized selection only, even for Ctrl+A on millions of rows.
        // ItemContainer also allows clients to locate off-screen selections.
        let selected = self
            .visible()
            .filter(|&row| self.send(LVM_GETITEMSTATE, row, LVIS_SELECTED.0 as isize) != 0)
            .map(|row| self.item(row)?.cast::<IRawElementProviderSimple>())
            .collect::<Result<Vec<_>>>()?;
        // SAFETY: VT_UNKNOWN elements are AddRef'd by SafeArrayPutElement.
        // The array belongs to the caller unless population fails.
        unsafe {
            let items = SafeArrayCreateVector(VT_UNKNOWN, 0, selected.len() as u32);
            if items.is_null() {
                return Err(E_OUTOFMEMORY.into());
            }
            for (i, item) in selected.iter().enumerate() {
                if let Err(error) = SafeArrayPutElement(items, &(i as i32), item.as_raw()) {
                    let _ = SafeArrayDestroy(items);
                    return Err(error);
                }
            }
            Ok(items)
        }
    }
    fn CanSelectMultiple(&self) -> Result<BOOL> {
        Ok(true.into())
    }
    fn IsSelectionRequired(&self) -> Result<BOOL> {
        Ok(false.into())
    }
}
