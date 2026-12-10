//! Thread-affine Win32 workbench with separate child windows for canvas and controls.
mod input;
mod watcher;
use crate::{
    render::{D3D11UiRenderer, RendererAdapter},
    scene::{FrameScene, HostInputEvent, MouseButton},
};
use input::InputState;
use lychee_emulate::CursorShape;
use std::{
    cell::{Cell, RefCell},
    io,
    ptr::{null, null_mut},
    rc::Rc,
};
pub use watcher::{ChangeBatch, DEBOUNCE, DirectoryWatcher, ReloadKind};
use windows::{
    Win32::Graphics::Dxgi::{Common::DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG, IDXGISwapChain1},
    core::Result,
};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::{ScreenToClient, ValidateRect},
        System::{
            DataExchange::{
                CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
            },
            LibraryLoader::GetModuleHandleW,
            Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock},
        },
        UI::{
            HiDpi::*,
            Input::{Ime::*, KeyboardAndMouse::*},
            WindowsAndMessaging::*,
        },
    },
    w,
};

const CF_UNICODETEXT: u32 = 13;
const WM_MOUSELEAVE_MSG: u32 = 0x02A3;

/// Read UTF-16 text from the Windows clipboard.
pub struct SystemClipboard;

impl lychee_emulate::input_dispatch::ClipboardPort for SystemClipboard {
    fn read(&mut self) -> Option<String> {
        get_clipboard_text()
    }
    fn write(&mut self, text: &str) -> bool {
        set_clipboard_text(text)
    }
}

pub fn get_clipboard_text() -> Option<String> {
    unsafe {
        if OpenClipboard(null_mut()) == 0 {
            return None;
        }
        let result = (|| {
            let handle = GetClipboardData(CF_UNICODETEXT);
            if handle.is_null() {
                return None;
            }
            let ptr = GlobalLock(handle) as *const u16;
            if ptr.is_null() {
                return None;
            }
            let mut len = 0usize;
            while *ptr.add(len) != 0 {
                len += 1;
                if len > 4 * 1024 * 1024 {
                    break;
                }
            }
            let slice = std::slice::from_raw_parts(ptr, len);
            let text = String::from_utf16_lossy(slice);
            let _ = GlobalUnlock(handle);
            Some(text)
        })();
        let _ = CloseClipboard();
        result
    }
}

/// Write UTF-16 text to the Windows clipboard.
pub fn set_clipboard_text(text: &str) -> bool {
    let utf16: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes = utf16.len() * std::mem::size_of::<u16>();
    unsafe {
        if OpenClipboard(null_mut()) == 0 {
            return false;
        }
        let ok = (|| {
            if EmptyClipboard() == 0 {
                return false;
            }
            let hmem = GlobalAlloc(GMEM_MOVEABLE, bytes);
            if hmem.is_null() {
                return false;
            }
            let ptr = GlobalLock(hmem) as *mut u16;
            if ptr.is_null() {
                let _ = GlobalFree(hmem);
                return false;
            }
            std::ptr::copy_nonoverlapping(utf16.as_ptr(), ptr, utf16.len());
            let _ = GlobalUnlock(hmem);
            if SetClipboardData(CF_UNICODETEXT, hmem).is_null() {
                let _ = GlobalFree(hmem);
                return false;
            }
            true
        })();
        let _ = CloseClipboard();
        ok
    }
}

pub fn canvas_size(client: [u32; 2], panel_width_dip: u32, dpi: u32) -> [u32; 2] {
    let panel = (u64::from(panel_width_dip) * u64::from(dpi) + 48) / 96;
    [
        client[0].saturating_sub(panel.min(u64::from(u32::MAX)) as u32),
        client[1],
    ]
}
struct State {
    root: Cell<HWND>,
    canvas: Cell<HWND>,
    panel: Cell<HWND>,
    panel_width: u32,
    size: Cell<[u32; 2]>,
    dpi: Cell<u32>,
    caret: Cell<[i32; 2]>,
    cursor: Cell<CursorShape>,
    input: RefCell<InputState>,
}
pub struct Workbench {
    renderer: D3D11UiRenderer,
    chain: IDXGISwapChain1,
    texture_size: [u32; 2],
    state: NativeWindow,
}
impl State {
    fn apply_cursor(&self) {
        let id = match self.cursor.get() {
            CursorShape::Arrow => IDC_ARROW,
            CursorShape::IBeam => IDC_IBEAM,
            CursorShape::Hand => IDC_HAND,
            CursorShape::SizeAll => IDC_SIZEALL,
            CursorShape::SizeNwSe => IDC_SIZENWSE,
            CursorShape::SizeNeSw => IDC_SIZENESW,
            CursorShape::SizeWe => IDC_SIZEWE,
            CursorShape::SizeNs => IDC_SIZENS,
        };
        unsafe { SetCursor(LoadCursorW(null_mut(), id)) };
    }

    fn arrange(&self) {
        unsafe {
            let mut rect = std::mem::zeroed();
            if GetClientRect(self.root.get(), &mut rect) == 0 {
                return;
            }
            let client = [rect.right as u32, rect.bottom as u32];
            let size = canvas_size(client, self.panel_width, self.dpi.get());
            if self.size.replace(size) != size {
                self.input
                    .borrow_mut()
                    .events
                    .push(HostInputEvent::Resize(size));
            }
            if !self.canvas.get().is_null() {
                MoveWindow(self.canvas.get(), 0, 0, size[0] as i32, size[1] as i32, 1);
            }
            if !self.panel.get().is_null() {
                MoveWindow(
                    self.panel.get(),
                    size[0] as i32,
                    0,
                    (client[0] - size[0]) as i32,
                    size[1] as i32,
                    1,
                );
            }
        }
    }
}
// Win32 can call the window procedure synchronously while DestroyWindow runs.
struct NativeWindow(Rc<State>);
impl std::ops::Deref for NativeWindow {
    type Target = State;
    fn deref(&self) -> &State {
        &self.0
    }
}
impl Drop for NativeWindow {
    fn drop(&mut self) {
        unsafe {
            if !self.root.get().is_null() {
                DestroyWindow(self.root.get());
            }
        }
    }
}
impl Workbench {
    pub fn new(
        title: &str,
        size: [u32; 2],
        panel_width_dip: u32,
        adapter: RendererAdapter,
        visible: bool,
    ) -> Result<Self> {
        let class = w!("LycheeEmulateWorkbench");
        let title: Vec<_> = title.encode_utf16().chain(Some(0)).collect();
        unsafe {
            let instance = GetModuleHandleW(null());
            let prev = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            if prev.is_null() {
                return Err(windows::core::Error::from_win32());
            }
            struct Restore(DPI_AWARENESS_CONTEXT);
            impl Drop for Restore {
                fn drop(&mut self) {
                    unsafe {
                        SetThreadDpiAwarenessContext(self.0);
                    }
                }
            }
            let _dpi = Restore(prev);
            let wc = WNDCLASSW {
                lpfnWndProc: Some(window_proc),
                hInstance: instance,
                lpszClassName: class,
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                ..std::mem::zeroed()
            };
            if RegisterClassW(&wc) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
                return Err(windows::core::Error::from_win32());
            }
            let state = NativeWindow(Rc::new(State {
                root: Cell::new(null_mut()),
                canvas: Cell::new(null_mut()),
                panel: Cell::new(null_mut()),
                panel_width: panel_width_dip,
                size: Cell::new([0, 0]),
                dpi: Cell::new(96),
                caret: Cell::new([0, 0]),
                cursor: Cell::new(CursorShape::Arrow),
                input: RefCell::default(),
            }));
            let ptr = Rc::as_ptr(&state.0).cast();
            let style = WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN;
            let mut outer = RECT {
                left: 0,
                top: 0,
                right: i32::try_from(size[0]).map_err(|_| windows::Win32::Foundation::E_INVALIDARG)?,
                bottom: i32::try_from(size[1]).map_err(|_| windows::Win32::Foundation::E_INVALIDARG)?,
            };
            let _ = AdjustWindowRectExForDpi(&mut outer, style, 0, 0, GetDpiForSystem());
            let root = CreateWindowExW(
                0,
                class,
                title.as_ptr(),
                style,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                outer.right - outer.left,
                outer.bottom - outer.top,
                null_mut(),
                null_mut(),
                instance,
                ptr,
            );
            if root.is_null() {
                return Err(windows::core::Error::from_win32());
            }
            state.root.set(root);
            let win_dpi = GetDpiForWindow(root);
            state.dpi.set(win_dpi);
            if win_dpi != GetDpiForSystem() {
                let mut adj = RECT {
                    left: 0,
                    top: 0,
                    right: i32::try_from(size[0]).unwrap_or(1600),
                    bottom: i32::try_from(size[1]).unwrap_or(900),
                };
                if AdjustWindowRectExForDpi(&mut adj, style, 0, 0, win_dpi) != 0 {
                    SetWindowPos(
                        root,
                        null_mut(),
                        0,
                        0,
                        adj.right - adj.left,
                        adj.bottom - adj.top,
                        SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
            }
            let canvas = CreateWindowExW(
                0,
                class,
                w!("Canvas"),
                WS_CHILD | WS_VISIBLE | WS_TABSTOP,
                0,
                0,
                1,
                1,
                root,
                null_mut(),
                instance,
                ptr,
            );
            if canvas.is_null() {
                return Err(windows::core::Error::from_win32());
            }
            state.canvas.set(canvas);
            if panel_width_dip > 0 {
                let panel = CreateWindowExW(
                    WS_EX_CLIENTEDGE,
                    w!("EDIT"),
                    w!(""),
                    WS_CHILD
                        | WS_VISIBLE
                        | WS_TABSTOP
                        | WS_VSCROLL
                        | (ES_MULTILINE | ES_AUTOVSCROLL) as u32,
                    0,
                    0,
                    1,
                    1,
                    root,
                    null_mut(),
                    instance,
                    null(),
                );
                if panel.is_null() {
                    return Err(windows::core::Error::from_win32());
                }
                state.panel.set(panel);
            }
            state.arrange();
            let texture_size = state.size.get().map(|n| n.max(1));
            let renderer = D3D11UiRenderer::new(texture_size, adapter)?;
            let chain = renderer.swapchain(windows::Win32::Foundation::HWND(canvas))?;
            if visible {
                ShowWindow(root, SW_SHOWNORMAL);
            }
            Ok(Self {
                renderer,
                chain,
                texture_size,
                state,
            })
        }
    }
    pub fn renderer_mut(&mut self) -> &mut D3D11UiRenderer {
        &mut self.renderer
    }
    pub fn canvas_size(&self) -> [u32; 2] {
        self.state.size.get()
    }
    pub fn is_open(&self) -> bool {
        !self.state.root.get().is_null()
    }
    pub fn set_title(&self, title: &str) {
        let text: Vec<_> = title.encode_utf16().chain(Some(0)).collect();
        // SAFETY: The workbench owns the root HWND and the terminated text lives through the call.
        unsafe { SetWindowTextW(self.state.root.get(), text.as_ptr()) };
    }
    pub fn set_ime_caret(&self, position: [i32; 2]) {
        self.state.caret.set(position);
        if !self.state.canvas.get().is_null() {
            set_composition_position(self.state.canvas.get(), position);
        }
    }
    pub fn set_cursor(&self, shape: CursorShape) {
        if self.state.cursor.replace(shape) != shape {
            self.state.apply_cursor();
        }
    }
    pub fn set_panel_text(&self, text: &str) -> io::Result<()> {
        let data: Vec<_> = text.encode_utf16().chain(Some(0)).collect();
        if unsafe { SetWindowTextW(self.state.panel.get(), data.as_ptr()) } == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }
    pub fn poll(&self) -> Vec<HostInputEvent> {
        unsafe {
            let mut msg = std::mem::zeroed();
            while !self.state.root.get().is_null()
                && PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0
            {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        std::mem::take(&mut self.state.input.borrow_mut().events)
    }
    pub fn draw(&mut self, scene: &FrameScene) -> Result<()> {
        let size = self.state.size.get();
        if size.contains(&0) || !self.is_open() {
            return Ok(());
        }
        if size != self.texture_size {
            unsafe {
                self.chain.ResizeBuffers(
                    0,
                    size[0],
                    size[1],
                    DXGI_FORMAT_UNKNOWN,
                    DXGI_SWAP_CHAIN_FLAG(0),
                )?;
            }
            self.texture_size = size;
        }
        self.renderer.resize(size)?;
        self.renderer.render(scene)?;
        self.renderer.present_to_swapchain(&self.chain)
    }
}
fn set_composition_position(hwnd: HWND, [x, y]: [i32; 2]) {
    unsafe {
        let himc = ImmGetContext(hwnd);
        if !himc.is_null() {
            let form = COMPOSITIONFORM {
                dwStyle: CFS_POINT,
                ptCurrentPos: POINT { x, y },
                rcArea: std::mem::zeroed(),
            };
            ImmSetCompositionWindow(himc, &form);
            ImmReleaseContext(hwnd, himc);
        }
    }
}
fn composition(himc: HIMC, flag: IME_COMPOSITION_STRING) -> Option<String> {
    unsafe {
        let n = ImmGetCompositionStringW(himc, flag, null_mut(), 0);
        if n < 0 || n % 2 != 0 {
            return None;
        }
        let mut text = vec![0u16; n as usize / 2];
        let used = ImmGetCompositionStringW(himc, flag, text.as_mut_ptr().cast(), n as u32);
        if used < 0 || used > n || used % 2 != 0 {
            return None;
        }
        Some(String::from_utf16_lossy(&text[..used as usize / 2]))
    }
}
unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        if msg == WM_NCCREATE {
            let create = &*(l as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lpCreateParams as isize);
        }
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const State;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, w, l);
        }
        let state = &*ptr;
        if msg == WM_NCDESTROY {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            if state.root.get() == hwnd {
                state.root.set(null_mut());
                state.panel.set(null_mut());
            }
            if state.canvas.get() == hwnd {
                state.canvas.set(null_mut());
            }
            return DefWindowProcW(hwnd, msg, w, l);
        }
        if hwnd == state.root.get() {
            match msg {
                WM_SIZE => {
                    state.arrange();
                    return 0;
                }
                WM_DPICHANGED => {
                    let dpi = (w & 0xffff) as u32;
                    state.dpi.set(dpi);
                    state
                        .input
                        .borrow_mut()
                        .events
                        .push(HostInputEvent::Dpi(dpi));
                    let rect = &*(l as *const RECT);
                    SetWindowPos(
                        hwnd,
                        null_mut(),
                        rect.left,
                        rect.top,
                        rect.right - rect.left,
                        rect.bottom - rect.top,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                    state.arrange();
                    return 0;
                }
                _ => {}
            }
        }
        // Before the first canvas click, keyboard focus can still be on the root.
        match msg {
            WM_SYSKEYDOWN | WM_SYSKEYUP if w == usize::from(VK_F4) && l & (1 << 29) != 0 => {
                // SAFETY: Route the close shortcut to the owning top-level window.
                return DefWindowProcW(state.root.get(), msg, w, l);
            }
            WM_KEYDOWN | WM_KEYUP | WM_SYSKEYDOWN | WM_SYSKEYUP => {
                state
                    .input
                    .borrow_mut()
                    .key(w as u32, matches!(msg, WM_KEYDOWN | WM_SYSKEYDOWN));
                return 0;
            }
            WM_CHAR => {
                state.input.borrow_mut().character(w as u16);
                return 0;
            }
            // TranslateMessage can emit this for an Alt shortcut already delivered above.
            WM_SYSCHAR => return 0,
            _ => {}
        }
        if hwnd != state.canvas.get() {
            return DefWindowProcW(hwnd, msg, w, l);
        }
        let pos = [(l as u16 as i16) as i32, ((l >> 16) as u16 as i16) as i32];
        match msg {
            WM_SETCURSOR if l as u16 == HTCLIENT as u16 => {
                state.apply_cursor();
                return 1;
            }
            WM_MOUSEMOVE => {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                let _ = TrackMouseEvent(&mut tme);
                state
                    .input
                    .borrow_mut()
                    .events
                    .push(HostInputEvent::MouseMove(pos));
            }
            WM_MOUSELEAVE_MSG => {
                state
                    .input
                    .borrow_mut()
                    .events
                    .push(HostInputEvent::MouseMove([-1, -1]));
            }
            WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONDOWN | WM_RBUTTONUP | WM_MBUTTONDOWN
            | WM_MBUTTONUP | WM_XBUTTONDOWN | WM_XBUTTONUP => {
                let button = match msg {
                    WM_LBUTTONDOWN | WM_LBUTTONUP => MouseButton::Left,
                    WM_RBUTTONDOWN | WM_RBUTTONUP => MouseButton::Right,
                    WM_MBUTTONDOWN | WM_MBUTTONUP => MouseButton::Middle,
                    _ if w >> 16 == 1 => MouseButton::X1,
                    _ => MouseButton::X2,
                };
                let down = matches!(
                    msg,
                    WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN
                );
                if down {
                    SetFocus(hwnd);
                    SetCapture(hwnd);
                }
                state.input.borrow_mut().button(button, pos, down);
                if !down && !state.input.borrow().pressed() && GetCapture() == hwnd {
                    ReleaseCapture();
                }
                if matches!(msg, WM_XBUTTONDOWN | WM_XBUTTONUP) {
                    return 1;
                }
            }
            WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
                let mut pt = POINT {
                    x: pos[0],
                    y: pos[1],
                };
                ScreenToClient(hwnd, &mut pt);
                let d = (w >> 16) as i16 as i32;
                state
                    .input
                    .borrow_mut()
                    .events
                    .push(HostInputEvent::MouseWheel {
                        position: [pt.x, pt.y],
                        delta: if msg == WM_MOUSEWHEEL { [0, d] } else { [d, 0] },
                    });
            }
            WM_KILLFOCUS => {
                state.input.borrow_mut().blur();
                if GetCapture() == hwnd {
                    ReleaseCapture();
                }
            }
            WM_CAPTURECHANGED => {
                if state.input.borrow().pressed() {
                    state.input.borrow_mut().blur();
                }
            }
            WM_IME_STARTCOMPOSITION => {
                state.input.borrow_mut().start();
                set_composition_position(hwnd, state.caret.get());
            }
            WM_IME_COMPOSITION => {
                let himc = ImmGetContext(hwnd);
                if !himc.is_null() {
                    if l as u32 & GCS_RESULTSTR != 0
                        && let Some(s) = composition(himc, GCS_RESULTSTR)
                    {
                        state.input.borrow_mut().commit(s);
                    }
                    if l as u32 & (GCS_COMPSTR | GCS_CURSORPOS) != 0
                        && let Some(s) = composition(himc, GCS_COMPSTR)
                        && (l as u32 & GCS_RESULTSTR == 0 || !s.is_empty())
                    {
                        let cursor =
                            ImmGetCompositionStringW(himc, GCS_CURSORPOS, std::ptr::null_mut(), 0);
                        state.input.borrow_mut().preedit(s, cursor);
                    }
                    ImmReleaseContext(hwnd, himc);
                }
            }
            WM_IME_ENDCOMPOSITION => state.input.borrow_mut().end(),
            WM_PAINT => {
                ValidateRect(hwnd, null());
            }
            _ => return DefWindowProcW(hwnd, msg, w, l),
        }
        0
    }
}

#[cfg(test)]
mod cursor_tests {
    use super::*;

    #[test]
    fn workbench_delivers_system_shortcuts_and_updates_its_root_title() {
        let wb = Workbench::new("bindings", [200, 150], 0, RendererAdapter::Warp, false).unwrap();
        let root = wb.state.root.get();
        let canvas = wb.state.canvas.get();
        wb.set_title("[Reloading...] 魔兽");
        let mut title = [0; 64];
        // SAFETY: The hidden workbench owns both HWNDs and title is a writable UTF-16 buffer.
        unsafe {
            let n = GetWindowTextW(root, title.as_mut_ptr(), title.len() as i32);
            assert_eq!(
                String::from_utf16_lossy(&title[..n as usize]),
                "[Reloading...] 魔兽"
            );
            SendMessageW(root, WM_SYSKEYDOWN, usize::from(VK_F10), 0);
            SendMessageW(root, WM_SYSKEYUP, usize::from(VK_F10), 0);
            SendMessageW(canvas, WM_SYSKEYDOWN, 0x41, 1 << 29);
            SendMessageW(canvas, WM_SYSCHAR, 0x61, 1 << 29);
            SendMessageW(canvas, WM_SYSKEYUP, 0x41, 1 << 29);
        }
        assert!(wb.state.input.borrow().events.ends_with(&[
            HostInputEvent::KeyDown(u32::from(VK_F10)),
            HostInputEvent::KeyUp(u32::from(VK_F10)),
            HostInputEvent::KeyDown(0x41),
            HostInputEvent::KeyUp(0x41),
        ]));
        // SAFETY: All HWNDs belong to this test thread. Windows routes Alt+F4 to its active window.
        unsafe {
            let previous = SetActiveWindow(root);
            SendMessageW(canvas, WM_SYSKEYDOWN, usize::from(VK_F4), 0x203e_0001);
            let mut msg = std::mem::zeroed();
            let posted = PeekMessageW(&mut msg, root, WM_SYSCOMMAND, WM_SYSCOMMAND, PM_REMOVE);
            SetActiveWindow(previous);
            assert_ne!(posted, 0);
            assert_eq!(msg.wParam, SC_CLOSE as usize);
        }
    }

    #[test]
    fn canvas_applies_and_restores_the_selected_system_cursor() {
        let wb =
            Workbench::new("cursor test", [200, 150], 0, RendererAdapter::Warp, false).unwrap();
        let canvas = wb.state.canvas.get();
        unsafe {
            let previous = GetCursor();
            for (shape, resource) in [
                (CursorShape::IBeam, IDC_IBEAM),
                (CursorShape::Hand, IDC_HAND),
                (CursorShape::SizeAll, IDC_SIZEALL),
                (CursorShape::SizeNwSe, IDC_SIZENWSE),
                (CursorShape::SizeNeSw, IDC_SIZENESW),
                (CursorShape::SizeWe, IDC_SIZEWE),
                (CursorShape::SizeNs, IDC_SIZENS),
                (CursorShape::Arrow, IDC_ARROW),
            ] {
                let expected = LoadCursorW(null_mut(), resource);
                wb.set_cursor(shape);
                assert_eq!(GetCursor(), expected);
                SetCursor(null_mut());
                assert_eq!(
                    SendMessageW(canvas, WM_SETCURSOR, canvas as usize, HTCLIENT as isize),
                    1
                );
                assert_eq!(GetCursor(), expected);
            }
            SetCursor(previous);
        }
    }
}
