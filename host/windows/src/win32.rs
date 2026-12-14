//! The window thread owns the STA and posts input, including during native
//! move and resize loops. It neither calls the engine nor borrows its state.
use exact_plan::Plan;
use exact_windows::{dispatch, Frame, Held, Host, Input};
use std::{
    mem::size_of,
    ptr::{null, null_mut},
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender},
    thread,
    time::{Duration, Instant},
};
use windows_sys::{
    core::w,
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::{LibraryLoader::GetModuleHandleW, Ole::*},
        UI::{HiDpi::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
};

const STOPPED: u32 = WM_APP + 1;

fn error(operation: &str) -> String {
    format!("{operation}: {}", std::io::Error::last_os_error())
}

pub fn run(plan: Plan) -> Result<(), String> {
    unsafe {
        let result = OleInitialize(null());
        if result < 0 {
            return Err(format!("OleInitialize failed ({result:#x})"));
        }
        let outcome = window(plan);
        OleUninitialize();
        outcome
    }
}

unsafe fn window(plan: Plan) -> Result<(), String> {
    if SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2).is_null() {
        return Err(error("SetThreadDpiAwarenessContext"));
    }
    let class = WNDCLASSW {
        hInstance: GetModuleHandleW(null()),
        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        lpszClassName: w!("ExactWindow"),
        lpfnWndProc: Some(procedure),
        ..Default::default()
    };
    if RegisterClassW(&class) == 0 {
        return Err(error("RegisterClassW"));
    }
    let (tx, rx) = mpsc::channel();
    // The sender stays at one address until DestroyWindow returns. The
    // procedure clones it before any call that can dispatch recursively.
    let hwnd = CreateWindowExW(
        0,
        class.lpszClassName,
        w!("Exact"),
        WS_OVERLAPPEDWINDOW,
        CW_USEDEFAULT,
        CW_USEDEFAULT,
        640,
        480,
        null_mut(),
        null_mut(),
        class.hInstance,
        null(),
    );
    if hwnd.is_null() {
        return Err(error("CreateWindowExW"));
    }
    SetLastError(0);
    SetWindowLongPtrW(hwnd, GWLP_USERDATA, &tx as *const Sender<Input> as isize);
    let result = if GetLastError() == 0 {
        pump(hwnd, plan, rx, &tx)
    } else {
        Err(error("SetWindowLongPtrW"))
    };
    DestroyWindow(hwnd);
    UnregisterClassW(class.lpszClassName, class.hInstance);
    result
}

unsafe fn pump(
    hwnd: HWND,
    plan: Plan,
    rx: Receiver<Input>,
    tx: &Sender<Input>,
) -> Result<(), String> {
    let mut rect = RECT::default();
    if GetClientRect(hwnd, &mut rect) == 0 {
        return Err(error("GetClientRect"));
    }
    let size = (rect.right as u32, rect.bottom as u32);
    let handle = hwnd as usize;
    ShowWindow(hwnd, SW_SHOWNORMAL);
    let worker = thread::Builder::new()
        .stack_size(8 << 20)
        .spawn(move || {
            let result = std::panic::catch_unwind(move || engine(handle, plan, size, rx));
            PostMessageW(handle as HWND, STOPPED, 0, 0);
            result.map_err(|_| "engine panicked".to_string())?
        })
        .map_err(|e| format!("engine thread: {e}"))?;
    let mut msg = MSG::default();
    let status = loop {
        match GetMessageW(&mut msg, null_mut(), 0, 0) {
            -1 => break Err(error("GetMessageW")),
            0 if msg.wParam == 0 => break Ok(()),
            0 => break Err("window procedure failed".into()),
            _ => {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    };
    let _ = tx.send(Input::Close);
    worker.join().map_err(|_| "worker failed")??;
    status
}

unsafe extern "system" fn procedure(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    std::panic::catch_unwind(|| handle(hwnd, message, wparam, lparam)).unwrap_or_else(|_| {
        PostQuitMessage(1);
        0
    })
}

unsafe fn handle(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let sender = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Sender<Input>;
    if sender.is_null() {
        return DefWindowProcW(hwnd, message, wparam, lparam);
    }
    let tx = (*sender).clone();
    let post = |input| {
        let _ = tx.send(input);
    };
    let x = lparam as i16 as i32;
    let y = (lparam >> 16) as i16 as i32;
    match message {
        WM_CLOSE => post(Input::Close),
        WM_QUERYENDSESSION => return 1,
        WM_ENDSESSION if wparam != 0 => post(Input::Close),
        STOPPED => PostQuitMessage(0),
        WM_NCDESTROY => {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            return DefWindowProcW(hwnd, message, wparam, lparam);
        }
        WM_PAINT => {
            let mut paint = PAINTSTRUCT::default();
            BeginPaint(hwnd, &mut paint);
            EndPaint(hwnd, &paint);
            post(Input::Expose);
        }
        WM_SIZE if wparam != SIZE_MINIMIZED as usize => {
            post(Input::Size(x as u16 as u32, y as u16 as u32));
        }
        WM_DPICHANGED => {
            let r = *(lparam as *const RECT);
            SetWindowPos(
                hwnd,
                null_mut(),
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        WM_LBUTTONDOWN => {
            SetCapture(hwnd);
            post(Input::Down(x, y));
        }
        WM_LBUTTONUP => {
            post(Input::Up(x, y));
            if GetCapture() == hwnd {
                ReleaseCapture();
            }
        }
        WM_CAPTURECHANGED | WM_KILLFOCUS | WM_CANCELMODE => {
            post(Input::Cancel);
            return DefWindowProcW(hwnd, message, wparam, lparam);
        }
        WM_MOUSEWHEEL => {
            let mut point = POINT { x, y };
            if ScreenToClient(hwnd, &mut point) != 0 {
                let delta = (wparam >> 16) as i16 as f32;
                post(Input::Wheel(
                    point.x,
                    point.y,
                    -delta * 48.0 / WHEEL_DELTA as f32,
                ));
            }
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let held = Held {
                shift: GetKeyState(VK_SHIFT as i32) < 0,
                control: GetKeyState(VK_CONTROL as i32) < 0,
                alt: GetKeyState(VK_MENU as i32) < 0,
                meta: GetKeyState(VK_LWIN as i32) < 0 || GetKeyState(VK_RWIN as i32) < 0,
            };
            let name = match wparam as u16 {
                VK_LEFT if held.alt => "BrowserBack",
                _ if message == WM_SYSKEYDOWN => {
                    return DefWindowProcW(hwnd, message, wparam, lparam)
                }
                VK_LEFT => "ArrowLeft",
                VK_RIGHT => "ArrowRight",
                VK_UP => "ArrowUp",
                VK_DOWN => "ArrowDown",
                VK_TAB => "Tab",
                VK_RETURN => "Enter",
                VK_ESCAPE => "Escape",
                VK_SPACE => " ",
                VK_HOME => "Home",
                VK_END => "End",
                VK_NEXT => "PageDown",
                VK_PRIOR => "PageUp",
                VK_BROWSER_BACK => "BrowserBack",
                _ => return DefWindowProcW(hwnd, message, wparam, lparam),
            };
            post(Input::Stroke(name, held, lparam & (1 << 30) != 0));
        }
        _ => return DefWindowProcW(hwnd, message, wparam, lparam),
    }
    0
}

fn engine(handle: usize, plan: Plan, size: (u32, u32), rx: Receiver<Input>) -> Result<(), String> {
    let mut host = Host::boot(plan, "/", (), (), size)?;
    let start = Instant::now();
    let now = move || start.elapsed().as_secs_f64() * 1000.0;
    host.lend_clock(Box::new(now))?;

    // One frame in flight. Only the engine thread waits for the result.
    let (frames, incoming) = mpsc::sync_channel::<Frame>(0);
    let (results, done) = mpsc::sync_channel(0);
    thread::scope(|scope| {
        scope.spawn(move || {
            for frame in incoming {
                if results
                    .send(present(handle as HWND, &frame).map(|_| frame))
                    .is_err()
                {
                    break;
                }
            }
        });
        let show = move |frame: Frame| {
            frames.send(frame).map_err(|_| "presenter stopped")?;
            done.recv().map_err(|_| "presenter stopped")?
        };
        let mut input = Input::Tick;
        while dispatch(&mut host, input, &show)? {
            input = match host.deadline() {
                Some(at) => {
                    let wait = Duration::from_secs_f64((at - now()).max(0.0) / 1000.0);
                    match rx.recv_timeout(wait) {
                        Ok(event) => event,
                        Err(RecvTimeoutError::Timeout) => Input::Tick,
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                }
                None => match rx.recv() {
                    Ok(event) => event,
                    Err(_) => break,
                },
            };
            // Neither a continuous input stream nor a timer faster than
            // the display should starve the other.
            host.wake(now())?;
        }
        Ok(())
    })
}

// The shared painter stores opaque 0xFFRRGGBB pixels. A negative height
// selects top-down rows, so the DIB needs no conversion or row reversal.
fn present(hwnd: HWND, frame: &Frame) -> Result<(), String> {
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: frame.width as i32,
            biHeight: -(frame.height as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..Default::default()
        },
        ..Default::default()
    };
    unsafe {
        let dc = GetDC(hwnd);
        if dc.is_null() {
            return Err(error("GetDC"));
        }
        let rows = SetDIBitsToDevice(
            dc,
            0,
            0,
            frame.width,
            frame.height,
            0,
            0,
            0,
            frame.height,
            frame.pixels.as_ptr().cast(),
            &info,
            DIB_RGB_COLORS,
        );
        ReleaseDC(hwnd, dc);
        if rows == 0 && IsIconic(hwnd) == 0 {
            return Err("could not display the window frame".into());
        }
    }
    Ok(())
}
