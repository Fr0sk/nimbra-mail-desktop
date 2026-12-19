//! Windows: Nimbra's icon in the notification area (`Shell_NotifyIconW`), on a hidden window
//! of its own on the main thread, whose messages GPUI's loop delivers. A click on the icon
//! opens Nimbra; a right-click shows its menu (Open Nimbra, Check for Mail, Quit Nimbra).
//! When Explorer restarts, the icon is added again (`TaskbarCreated`).

use std::cell::{Cell, RefCell};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS,
    DeleteObject,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION,
    NOTIFYICON_VERSION_4, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon,
    DestroyMenu, DestroyWindow, GetCursorPos, GetSystemMetrics, HICON, ICONINFO, IMAGE_ICON,
    LR_DEFAULTCOLOR, LoadImageW, MF_SEPARATOR, MF_STRING, PostMessageW, RegisterClassW,
    RegisterWindowMessageW, SM_CXSMICON, SM_CYSMICON, SetForegroundWindow, TPM_NONOTIFY,
    TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP,
    WM_CONTEXTMENU, WM_LBUTTONUP, WM_NULL, WNDCLASSW,
};
use windows::core::{HSTRING, PCWSTR, w};

use super::Clicked;
use crate::integration::{Event, post};

/// The window class of the icon's hidden window.
const CLASS: PCWSTR = w!("Nimbra.Tray");
/// What the icon sends its window.
const CALLBACK: u32 = WM_APP + 1;
/// The icon's id, Nimbra's only one.
const ICON_ID: u32 = 1;
/// Enter or Space on the icon (`WM_USER + 1`).
const NIN_KEYSELECT: u32 = 0x0401;
/// The menu's items.
const OPEN: usize = 1;
const CHECK: usize = 2;
const QUIT: usize = 3;

/// The menu's labels, in the app's language.
pub struct Labels {
    pub open: String,
    pub check: String,
    pub quit: String,
}

thread_local! {
    /// The hidden window the icon belongs to, while it shows.
    static WINDOW: Cell<isize> = const { Cell::new(0) };
    static LABELS: RefCell<Option<Labels>> = const { RefCell::new(None) };
    /// The message Explorer broadcasts when the taskbar is made again.
    static TASKBAR_CREATED: Cell<u32> = const { Cell::new(0) };
    /// The unread count the icon was last drawn for, and the icon itself, kept until the
    /// shell has another one.
    static UNREAD: Cell<u32> = const { Cell::new(0) };
    static ICON: RefCell<Option<HICON>> = const { RefCell::new(None) };
}

/// Shows the icon. False when Windows would not take it.
pub fn install(labels: Labels) -> bool {
    LABELS.with(|l| *l.borrow_mut() = Some(labels));
    // SAFETY: plain Win32 calls on the main thread; the class and window are this process's.
    unsafe {
        let Ok(module) = GetModuleHandleW(None) else {
            return false;
        };
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: module.into(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        // Registered once; again it fails, and the class is already there.
        RegisterClassW(&class);
        TASKBAR_CREATED.with(|t| t.set(RegisterWindowMessageW(w!("TaskbarCreated"))));
        // A top-level window, never shown: a message-only one would not hear of a new
        // taskbar.
        let Ok(window) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS,
            PCWSTR::null(),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            None,
            None,
            Some(module.into()),
            None,
        ) else {
            return false;
        };
        WINDOW.with(|w| w.set(window.0 as isize));
        if add_icon(window) {
            true
        } else {
            let _ = DestroyWindow(window);
            WINDOW.with(|w| w.set(0));
            false
        }
    }
}

/// Takes the icon away, with its window.
pub fn remove() {
    let window = HWND(WINDOW.with(|w| w.replace(0)) as *mut _);
    if !window.is_invalid() {
        // SAFETY: plain Win32 calls on the main thread, with this process's window.
        unsafe {
            let data = NOTIFYICONDATAW {
                cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: window,
                uID: ICON_ID,
                ..Default::default()
            };
            let _ = Shell_NotifyIconW(NIM_DELETE, &data);
            let _ = DestroyWindow(window);
        }
    }
    if let Some(icon) = ICON.with(|current| current.borrow_mut().take()) {
        // SAFETY: ours, and no longer in the tray.
        unsafe {
            let _ = DestroyIcon(icon);
        }
    }
}

/// Every Windows has a notification area.
pub fn available() -> bool {
    true
}

/// Draws `count` on the tray icon, or the plain icon for zero. Called on the main thread
/// whenever the taskbar's badge changes, so the two always agree.
pub fn set_badge(count: u32) {
    let previous = UNREAD.with(|current| current.replace(count));
    if previous == count {
        return;
    }
    let window = HWND(WINDOW.with(|w| w.get()) as *mut _);
    if window.is_invalid() {
        return;
    }
    let Some(icon) = icon_for(count) else {
        return;
    };
    let mut data = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: window,
        uID: ICON_ID,
        uFlags: NIF_ICON | NIF_TIP,
        hIcon: icon,
        ..Default::default()
    };
    for (to, from) in data.szTip.iter_mut().zip(tip(count).encode_utf16()) {
        *to = from;
    }
    // SAFETY: the main thread; the window is this process's and the shell copies the icon
    // before the old one is destroyed.
    let changed = unsafe { Shell_NotifyIconW(NIM_MODIFY, &data).as_bool() };
    if changed {
        if let Some(old) = ICON.with(|current| current.replace(Some(icon))) {
            // SAFETY: ours, and the shell has the new one.
            unsafe {
                let _ = DestroyIcon(old);
            }
        }
    } else {
        // SAFETY: never shown, so ours to destroy.
        unsafe {
            let _ = DestroyIcon(icon);
        }
    }
}

/// The tray's tip: the app's name, and the unread count when there is one.
fn tip(count: u32) -> String {
    if count == 0 {
        "Nimbra".to_string()
    } else {
        let unread = t!("system-taskbar-unread", n = count);
        format!("Nimbra — {unread}")
    }
}

/// Puts the icon in the notification area, with the unread count if there is one.
unsafe fn add_icon(window: HWND) -> bool {
    let count = UNREAD.with(Cell::get);
    let icon = icon_for(count).unwrap_or_default();
    let mut data = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: window,
        uID: ICON_ID,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: CALLBACK,
        hIcon: icon,
        ..Default::default()
    };
    for (to, from) in data.szTip.iter_mut().zip(tip(count).encode_utf16()) {
        *to = from;
    }
    data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
    // SAFETY: the caller's.
    unsafe {
        if !Shell_NotifyIconW(NIM_ADD, &data).as_bool() {
            if !icon.0.is_null() {
                let _ = DestroyIcon(icon);
            }
            return false;
        }
        if let Some(old) = ICON.with(|current| current.replace(Some(icon))) {
            let _ = DestroyIcon(old);
        }
        // Version 4: the icon's window hears of clicks as WM_CONTEXTMENU and the like.
        let _ = Shell_NotifyIconW(NIM_SETVERSION, &data);
    }
    true
}

/// nimbra.exe's icon at the small icon size, as the taskbar shows it (resource 1, set by
/// build.rs). None when the exe has none (a build without the SDK's tools).
unsafe fn app_icon() -> HICON {
    // SAFETY: the caller's; plain Win32 calls.
    unsafe {
        let Ok(module) = GetModuleHandleW(None) else {
            return HICON::default();
        };
        LoadImageW(
            Some(module.into()),
            PCWSTR(1 as *const u16),
            IMAGE_ICON,
            GetSystemMetrics(SM_CXSMICON),
            GetSystemMetrics(SM_CYSMICON),
            LR_DEFAULTCOLOR,
        )
        .map(|handle| HICON(handle.0))
        .unwrap_or_default()
    }
}

/// The icon for `count`: Nimbra's own for zero, and the same icon with a red count badge
/// in its corner otherwise. Falls back to the exe's own icon if the picture can't be read.
fn icon_for(count: u32) -> Option<HICON> {
    badge_icon(count).or_else(|| {
        // SAFETY: a plain Win32 call on the main thread.
        let icon = unsafe { app_icon() };
        (!icon.0.is_null()).then_some(icon)
    })
}

/// Draws the app icon with `count` on a red badge, at the size Windows asks for.
fn badge_icon(count: u32) -> Option<HICON> {
    // SAFETY: a plain Win32 call on the main thread.
    let size = unsafe { GetSystemMetrics(SM_CXSMICON) }.clamp(8, 64) as u32;
    let base = image::load_from_memory_with_format(
        include_bytes!("../assets/app-icon.png"),
        image::ImageFormat::Png,
    )
    .ok()?
    .to_rgba8();
    // Drawn four times as big and scaled down, so the circle and the digits keep smooth
    // edges at 16 or 24 pixels.
    let scale = 4;
    let large = size * scale;
    let mut canvas =
        image::imageops::resize(&base, large, large, image::imageops::FilterType::Lanczos3);
    draw_badge(&mut canvas, count);
    let picture =
        image::imageops::resize(&canvas, size, size, image::imageops::FilterType::Lanczos3);
    // SAFETY: our own pixels, turned into an icon Windows copies.
    unsafe { icon_from_rgba(&picture) }
}

/// A red circle in the corner, with the count in white (a plain dot above 99).
fn draw_badge(canvas: &mut image::RgbaImage, count: u32) {
    if count == 0 {
        return;
    }
    let size = canvas.width() as f32;
    let diameter = (size * 0.58).round().max(6.0);
    let center = size - diameter / 2.0 - 0.5;
    let radius = diameter / 2.0;
    for y in 0..canvas.height() {
        for x in 0..canvas.width() {
            let dx = x as f32 + 0.5 - center;
            let dy = y as f32 + 0.5 - center;
            let coverage = (radius - (dx * dx + dy * dy).sqrt() + 0.5).clamp(0.0, 1.0);
            if coverage <= 0.0 {
                continue;
            }
            let pixel = canvas.get_pixel_mut(x, y);
            let under = f32::from(pixel[3]) / 255.0;
            let alpha = coverage + under * (1.0 - coverage);
            let mix = |below: u8, above: u8| {
                let value = (f32::from(above) * coverage
                    + f32::from(below) * under * (1.0 - coverage))
                    / alpha.max(f32::EPSILON);
                value.round().clamp(0.0, 255.0) as u8
            };
            pixel[0] = mix(pixel[0], 0xc4);
            pixel[1] = mix(pixel[1], 0x2b);
            pixel[2] = mix(pixel[2], 0x1c);
            pixel[3] = (alpha * 255.0).round() as u8;
        }
    }
    if count > 99 {
        return;
    }
    draw_count(canvas, &count.to_string(), center, radius);
}

/// The count in white, centered on the badge, from a 3×5 digit font.
fn draw_count(canvas: &mut image::RgbaImage, text: &str, center: f32, radius: f32) {
    let digits = text.chars().count() as f32;
    let diameter = radius * 2.0;
    let scale = ((diameter * 0.55 / 5.0).min(diameter * 0.8 / (3.0 * digits + (digits - 1.0))))
        .floor()
        .max(1.0) as i32;
    let width = 3 * scale * text.chars().count() as i32 + (text.chars().count() as i32 - 1) * scale;
    let height = 5 * scale;
    let left = (center - width as f32 / 2.0).round() as i32;
    let top = (center - height as f32 / 2.0).round() as i32;
    for (index, digit) in text.chars().enumerate() {
        let Some(rows) = glyph(digit) else {
            continue;
        };
        let x = left + index as i32 * 4 * scale;
        for (row, bits) in rows.iter().enumerate() {
            for column in 0..3 {
                if *bits & (1 << (2 - column)) == 0 {
                    continue;
                }
                for dy in 0..scale {
                    for dx in 0..scale {
                        let px = x + column * scale + dx;
                        let py = top + row as i32 * scale + dy;
                        if px < 0
                            || py < 0
                            || px as u32 >= canvas.width()
                            || py as u32 >= canvas.height()
                        {
                            continue;
                        }
                        let pixel = canvas.get_pixel_mut(px as u32, py as u32);
                        pixel[0] = 255;
                        pixel[1] = 255;
                        pixel[2] = 255;
                        pixel[3] = 255;
                    }
                }
            }
        }
    }
}

/// A digit's rows, three bits wide, most significant bit first.
fn glyph(digit: char) -> Option<[u8; 5]> {
    Some(match digit {
        '0' => [0b111, 0b101, 0b101, 0b101, 0b111],
        '1' => [0b010, 0b110, 0b010, 0b010, 0b111],
        '2' => [0b111, 0b001, 0b111, 0b100, 0b111],
        '3' => [0b111, 0b001, 0b111, 0b001, 0b111],
        '4' => [0b101, 0b101, 0b111, 0b001, 0b001],
        '5' => [0b111, 0b100, 0b111, 0b001, 0b111],
        '6' => [0b111, 0b100, 0b111, 0b101, 0b111],
        '7' => [0b111, 0b001, 0b010, 0b010, 0b010],
        '8' => [0b111, 0b101, 0b111, 0b101, 0b111],
        '9' => [0b111, 0b101, 0b111, 0b001, 0b111],
        _ => return None,
    })
}

/// A 32-bit icon from straight RGBA pixels, its mask all opaque (the alpha decides).
unsafe fn icon_from_rgba(picture: &image::RgbaImage) -> Option<HICON> {
    let (width, height) = picture.dimensions();
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width as i32,
            biHeight: -(height as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits = std::ptr::null_mut();
    // SAFETY: a DIB section of our own; Windows gives its pixels in `bits`.
    let color =
        unsafe { CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0) }.ok()?;
    if bits.is_null() {
        // SAFETY: the bitmap was made, and nothing uses it.
        unsafe {
            let _ = DeleteObject(color.into());
        }
        return None;
    }
    // SAFETY: exactly the DIB's pixels, which live until the bitmap is deleted below.
    let pixels = unsafe {
        std::slice::from_raw_parts_mut(bits.cast::<u8>(), (width as usize) * (height as usize) * 4)
    };
    for (index, pixel) in picture.pixels().enumerate() {
        pixels[index * 4] = pixel[2];
        pixels[index * 4 + 1] = pixel[1];
        pixels[index * 4 + 2] = pixel[0];
        pixels[index * 4 + 3] = pixel[3];
    }
    // SAFETY: a plain mask and icon, both deleted after the icon has copied them.
    // Scan lines of a monochrome bitmap end on a WORD boundary.
    let stride = ((width as usize + 15) / 16) * 2;
    let mask_bits = vec![0u8; stride * height as usize];
    let mask = unsafe {
        CreateBitmap(
            width as i32,
            height as i32,
            1,
            1,
            Some(mask_bits.as_ptr().cast()),
        )
    };
    let icon = ICONINFO {
        fIcon: true.into(),
        xHotspot: 0,
        yHotspot: 0,
        hbmMask: mask,
        hbmColor: color,
    };
    // SAFETY: the caller's; both bitmaps are ours.
    let icon = unsafe { CreateIconIndirect(&icon) }.ok();
    // SAFETY: the icon copied both bitmaps.
    unsafe {
        let _ = DeleteObject(color.into());
        let _ = DeleteObject(mask.into());
    }
    icon
}

/// The menu at the pointer; what was picked.
unsafe fn show_menu(window: HWND, anchor: WPARAM) {
    let picked = LABELS.with(|labels| {
        let labels = labels.borrow();
        let labels = labels.as_ref()?;
        // SAFETY: plain Win32 calls on the main thread, with this process's window.
        unsafe {
            let menu = CreatePopupMenu().ok()?;
            let _ = AppendMenuW(menu, MF_STRING, OPEN, &HSTRING::from(labels.open.as_str()));
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                CHECK,
                &HSTRING::from(labels.check.as_str()),
            );
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, QUIT, &HSTRING::from(labels.quit.as_str()));
            // Version 4 gives where the menu belongs (by the icon, for the keyboard too) in
            // wparam's two words; the pointer when it gives none.
            let mut at = POINT {
                x: (anchor.0 & 0xffff) as u16 as i16 as i32,
                y: ((anchor.0 >> 16) & 0xffff) as u16 as i16 as i32,
            };
            if anchor.0 == 0 {
                let _ = GetCursorPos(&mut at);
            }
            // The menu closes on a click elsewhere only while its window is in front.
            let _ = SetForegroundWindow(window);
            let picked = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
                at.x,
                at.y,
                None,
                window,
                None,
            );
            let _ = PostMessageW(Some(window), WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(menu);
            Some(picked.0 as usize)
        }
    });
    let clicked = match picked {
        Some(OPEN) => Clicked::Open,
        Some(CHECK) => Clicked::Check,
        Some(QUIT) => Clicked::Quit,
        _ => return,
    };
    post(Event::Tray(clicked));
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == CALLBACK {
        // Version 4: the event is in the low word.
        match (lparam.0 & 0xffff) as u32 {
            // A click, or Enter or Space on the icon from the keyboard.
            WM_LBUTTONUP | NIN_KEYSELECT => post(Event::Tray(Clicked::Open)),
            // SAFETY: on the main thread, with this window.
            WM_CONTEXTMENU => unsafe { show_menu(window, wparam) },
            _ => {}
        }
        return LRESULT(0);
    }
    if message != 0 && message == TASKBAR_CREATED.with(Cell::get) {
        // SAFETY: on the main thread, with this window.
        unsafe { add_icon(window) };
        return LRESULT(0);
    }
    // SAFETY: the window's own messages, passed on.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}
