//! Overlay 窗口管理器 (协调者)
//!
//! 所有 Win32 窗口都在这里创建并运行消息泵，业务线程只通过
//! [`OverlaySender::wake_up`] 唤醒本线程重绘。

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{mpsc as std_mpsc, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use tokio::sync::{mpsc, watch};
use tracing::info;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_F1, VK_F10, VK_F11, VK_F12};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DestroyWindow, DispatchMessageW, GetMessageW,
    GetSystemMetrics, LoadCursorW, MessageBoxW, PostMessageW, PostQuitMessage, PostThreadMessageW,
    RegisterClassW, SetWindowLongPtrW, SetWindowPos, SetWindowsHookExW, ShowWindow,
    TranslateMessage, UnhookWindowsHookEx, GWLP_USERDATA, HC_ACTION, HWND_TOPMOST, IDC_ARROW, IDOK,
    KBDLLHOOKSTRUCT, MB_ICONINFORMATION, MB_ICONQUESTION, MB_OK, MB_OKCANCEL, MB_SETFOREGROUND,
    MSG, SM_CXSCREEN, SM_CYSCREEN, SWP_NOACTIVATE, SW_HIDE, SW_SHOWNOACTIVATE, WH_KEYBOARD_LL,
    WM_KEYDOWN, WM_QUIT, WM_USER, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};

use crate::win::base::SendHwnd;
use crate::win::renderer::HudRenderer;
use crate::win::{events, hud1, hud2, tray, winapi};
use lol_lcu_core::app::event::AppEvent;
use lol_lcu_core::app::ports::UiPort;
use lol_lcu_core::app::viewmodel::{AugmentRarity, ViewModel};

pub const WM_VM_UPDATED: u32 = WM_USER + 101;
pub const WM_VM_SHUTDOWN: u32 = WM_USER + 102;

pub struct WindowState {
    pub view_model: ViewModel,
    pub event_tx: mpsc::Sender<AppEvent>,
    pub renderer: HudRenderer,
    pub window_width: i32,
    pub window_height: i32,
}

#[derive(Clone)]
pub struct OverlaySender {
    pub hud_hwnd: SendHwnd,
}

impl UiPort for OverlaySender {
    fn wake(&self) {
        self.wake_up();
    }

    fn notify(&self, title: &str, message: &str) {
        // SAFETY: 消息与标题缓冲区在调用期间存活，MessageBoxW 只读取它们。
        unsafe {
            let text = winapi::to_wide(message);
            let caption = winapi::to_wide(title);
            MessageBoxW(
                HWND::default(),
                PCWSTR(text.as_ptr()),
                PCWSTR(caption.as_ptr()),
                MB_OK | MB_ICONINFORMATION | MB_SETFOREGROUND,
            );
        }
    }

    fn confirm(&self, title: &str, message: &str) -> bool {
        // SAFETY: 同上，MessageBoxW 只读取以 NUL 结尾的 UTF-16 缓冲区。
        unsafe {
            let text = winapi::to_wide(message);
            let caption = winapi::to_wide(title);
            MessageBoxW(
                HWND::default(),
                PCWSTR(text.as_ptr()),
                PCWSTR(caption.as_ptr()),
                MB_OKCANCEL | MB_ICONQUESTION | MB_SETFOREGROUND,
            ) == IDOK
        }
    }
}

impl OverlaySender {
    /// 主动唤醒 UI 线程执行更新检查与重绘。
    pub fn wake_up(&self) {
        // SAFETY: 句柄属于本进程的 UI 线程窗口，PostMessageW 只投递消息，不解引用指针。
        unsafe {
            let _ = PostMessageW(self.hud_hwnd.0, WM_VM_UPDATED, WPARAM(0), LPARAM(0));
        }
    }

    /// 通知 UI 线程退出消息泵。
    pub fn shutdown(&self) {
        // SAFETY: 同上，只投递退出消息。
        unsafe {
            let _ = PostMessageW(self.hud_hwnd.0, WM_VM_SHUTDOWN, WPARAM(0), LPARAM(0));
        }
    }
}

/// UI 线程句柄：持有发送端与线程，退出时可等待清理完成。
pub struct Overlay {
    pub sender: OverlaySender,
    thread: Option<thread::JoinHandle<()>>,
}

impl Overlay {
    /// 通知 UI 线程退出，并等待其完成托盘/钩子清理。
    pub fn shutdown(&mut self) {
        self.sender.shutdown();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

pub fn spawn_overlay_thread(
    event_tx: mpsc::Sender<AppEvent>,
    view_model_rx: watch::Receiver<ViewModel>,
) -> Overlay {
    let (hwnd_tx, hwnd_rx) = std_mpsc::channel();

    info!("启动核心 UI 线程...");
    let thread = thread::Builder::new()
        .name("overlay-ui".to_owned())
        .spawn(move || {
            let mut view_model_rx = view_model_rx;
            overlay_message_loop(&event_tx, &mut view_model_rx, &hwnd_tx);
        })
        .expect("启动 UI 线程失败");

    let hud_hwnd = hwnd_rx.recv().expect("无法获取 Overlay HWND");
    Overlay {
        sender: OverlaySender { hud_hwnd },
        thread: Some(thread),
    }
}

static HOOK_TX: OnceLock<mpsc::Sender<AppEvent>> = OnceLock::new();
static HOOK_THREAD_ID: AtomicU32 = AtomicU32::new(0);

fn overlay_message_loop(
    event_tx: &mpsc::Sender<AppEvent>,
    view_model_rx: &mut watch::Receiver<ViewModel>,
    hwnd_tx: &std_mpsc::Sender<SendHwnd>,
) {
    // SAFETY: GetModuleHandleW(None) 返回本进程模块句柄，不会失败到需要解引用的程度。
    let hinstance: HINSTANCE =
        unsafe { GetModuleHandleW(None).expect("无法获取当前模块句柄").into() };

    // 注册所有窗口类
    // SAFETY: 窗口类名与过程指针在消息泵生命周期内保持有效，且只在本线程注册。
    unsafe {
        let hud_class = winapi::to_wide("LOL_HUD_CLASS");
        let mut window_class = WNDCLASSW {
            lpfnWndProc: Some(hud1::hud_wnd_proc),
            hInstance: hinstance,
            lpszClassName: PCWSTR(hud_class.as_ptr()),
            hCursor: LoadCursorW(None, IDC_ARROW).expect("加载默认光标失败"),
            ..Default::default()
        };
        RegisterClassW(&window_class);

        let bench_class = winapi::to_wide("LOL_BENCH_CLASS");
        window_class.lpfnWndProc = Some(hud2::bench_wnd_proc);
        window_class.lpszClassName = PCWSTR(bench_class.as_ptr());
        RegisterClassW(&window_class);

        let tray_class = winapi::to_wide("LOL_TRAY_CLASS");
        window_class.lpfnWndProc = Some(tray::tray_wnd_proc);
        window_class.lpszClassName = PCWSTR(tray_class.as_ptr());
        RegisterClassW(&window_class);
    }

    // 创建窗口
    // SAFETY: 类名已在上面注册；窗口只在 UI 线程创建和访问。
    let hud_hwnd = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            PCWSTR(winapi::to_wide("LOL_HUD_CLASS").as_ptr()),
            PCWSTR(winapi::to_wide("LOL_HUD").as_ptr()),
            WS_POPUP,
            0,
            0,
            GetSystemMetrics(SM_CXSCREEN),
            GetSystemMetrics(SM_CYSCREEN),
            None,
            None,
            hinstance,
            None,
        )
        .expect("创建 HUD 窗口失败")
    };

    // SAFETY: 同上，类名已注册，窗口句柄由本线程持有。
    let bench_hwnd = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            PCWSTR(winapi::to_wide("LOL_BENCH_CLASS").as_ptr()),
            PCWSTR(winapi::to_wide("LOL_BENCH").as_ptr()),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            hinstance,
            None,
        )
        .expect("创建板凳席窗口失败")
    };

    // SAFETY: 同上，托盘窗口只用于接收托盘消息。
    let tray_hwnd = unsafe {
        CreateWindowExW(
            WS_EX_NOACTIVATE,
            PCWSTR(winapi::to_wide("LOL_TRAY_CLASS").as_ptr()),
            PCWSTR(winapi::to_wide("LOL_TRAY").as_ptr()),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            hinstance,
            None,
        )
        .expect("创建托盘窗口失败")
    };

    let initial_view_model = ViewModel::default();
    let renderer = HudRenderer::new(initial_view_model.hud_style);
    let state = Box::into_raw(Box::new(WindowState {
        view_model: initial_view_model,
        event_tx: event_tx.clone(),
        renderer,
        window_width: 1,
        window_height: 1,
    }));

    // SAFETY: 指针刚由 Box::into_raw 创建，三个窗口的 USERDATA 指向同一块存活到进程结束的内存。
    unsafe {
        SetWindowLongPtrW(hud_hwnd, GWLP_USERDATA, state as isize);
        SetWindowLongPtrW(bench_hwnd, GWLP_USERDATA, state as isize);
        SetWindowLongPtrW(tray_hwnd, GWLP_USERDATA, state as isize);

        tray::add_tray_icon(tray_hwnd);
    }

    let event_tx_hook = event_tx.clone();
    let hook_thread = thread::Builder::new()
        .name("keyboard-hook".to_owned())
        .spawn(move || {
            keyboard_hook_loop(event_tx_hook);
        })
        .expect("启动键盘钩子线程失败");
    let _ = hwnd_tx.send(SendHwnd(hud_hwnd));

    let mut last_sync = Instant::now();
    let mut force_sync = true;
    let mut needs_paint_hud = false;
    let mut needs_paint_bench = false;

    let mut shutting_down = false;
    let mut message = MSG::default();
    // SAFETY: GetMessageW 由拥有这些窗口的 UI 线程调用，message 是有效的栈缓冲。
    while unsafe { GetMessageW(&mut message, None, 0, 0).as_bool() } {
        if message.message == WM_VM_SHUTDOWN {
            shutting_down = true;
            // SAFETY: 三个窗口由本线程创建；钩子线程 ID 由其自身写入；清理只操作本进程资源。
            unsafe {
                tray::remove_tray_icon(tray_hwnd);
                let hook_thread_id = HOOK_THREAD_ID.load(Ordering::SeqCst);
                if hook_thread_id != 0 {
                    let _ = PostThreadMessageW(hook_thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
                }
                let _ = DestroyWindow(hud_hwnd);
                let _ = DestroyWindow(bench_hwnd);
                let _ = DestroyWindow(tray_hwnd);
                PostQuitMessage(0);
            }
            continue;
        }
        if shutting_down {
            continue;
        }

        // SAFETY: 消息来自本线程创建的窗口，Translate/Dispatch 只处理这些消息。
        unsafe {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }

        // 无论收到什么消息，都尝试检查 ViewModel 更新，确保响应速度
        if view_model_rx.has_changed().unwrap_or(false) {
            let new_view_model = view_model_rx.borrow_and_update().clone();
            // SAFETY: state 由本线程独占，Box 存活到进程结束。
            let state = unsafe { &mut *state };

            #[cfg(debug_assertions)]
            let start = Instant::now();

            if state.view_model.hud_style != new_view_model.hud_style {
                state.renderer.apply_style(new_view_model.hud_style);
                needs_paint_hud = true;
                needs_paint_bench = true;
            }

            // 可见性联动
            if state.view_model.hud1_visible != new_view_model.hud1_visible
                || state.view_model.augment_panel_visible != new_view_model.augment_panel_visible
            {
                needs_paint_hud = true;
                // SAFETY: hud_hwnd 是本线程创建的 HUD 窗口。
                unsafe {
                    let _ = ShowWindow(
                        hud_hwnd,
                        if new_view_model.hud1_visible || new_view_model.augment_panel_visible {
                            SW_SHOWNOACTIVATE
                        } else {
                            SW_HIDE
                        },
                    );
                }
            }
            if state.view_model.hud2_visible != new_view_model.hud2_visible {
                // SAFETY: bench_hwnd 是本线程创建的板凳席窗口。
                unsafe {
                    let _ = ShowWindow(
                        bench_hwnd,
                        if new_view_model.hud2_visible {
                            SW_SHOWNOACTIVATE
                        } else {
                            SW_HIDE
                        },
                    );
                }
            }

            // 内容变更检查
            if state.view_model.hud1_lines != new_view_model.hud1_lines
                || state.view_model.hud1_title != new_view_model.hud1_title
                || state.view_model.score_sections != new_view_model.score_sections
                || state.view_model.last_match_panel != new_view_model.last_match_panel
                || state.view_model.augment_table != new_view_model.augment_table
                || state.view_model.augment_lines != new_view_model.augment_lines
                || state.view_model.augment_title != new_view_model.augment_title
            {
                needs_paint_hud = true;
            }
            if state.view_model.hud2_selected_slot != new_view_model.hud2_selected_slot
                || state.view_model.bench_labels != new_view_model.bench_labels
            {
                needs_paint_bench = true;
                #[cfg(debug_assertions)]
                tracing::info!("Overlay: 检测到 HUD2 内容变更, 标记重绘");
            }

            state.view_model = new_view_model;
            force_sync = true;

            #[cfg(debug_assertions)]
            tracing::trace!("Overlay: VM 更新处理耗时: {:?}", start.elapsed());
        }

        // 窗口对齐逻辑 (频率限制，但 force_sync 时立即执行)
        if force_sync || Instant::now().duration_since(last_sync) >= Duration::from_millis(150) {
            last_sync = Instant::now();
            // SAFETY: 同前，state 由本线程独占。
            let state = unsafe { &mut *state };

            if state.view_model.lcu_rect.width > 0 {
                let width = state.view_model.lcu_rect.width;
                let height = state.view_model.lcu_rect.height;

                if width != state.window_width || height != state.window_height || force_sync {
                    state.window_width = width;
                    state.window_height = height;
                    needs_paint_hud = true;
                    needs_paint_bench = true;

                    let lcu_rect = RECT {
                        left: state.view_model.lcu_rect.x,
                        top: state.view_model.lcu_rect.y,
                        right: state.view_model.lcu_rect.x + width,
                        bottom: state.view_model.lcu_rect.y + height,
                    };
                    if state.view_model.hud2_visible {
                        let bench_rect = hud2::get_bench_container_rect(width, height);
                        let bench_x = lcu_rect.left + bench_rect.x.round() as i32;
                        let bench_y = lcu_rect.top + bench_rect.y.round() as i32;
                        let bench_width = bench_rect.width.round() as i32;
                        let bench_height = bench_rect.height.round() as i32;
                        // SAFETY: bench_hwnd 是本线程创建的窗口，坐标来自当前 LCU 窗口矩形。
                        unsafe {
                            let _ = SetWindowPos(
                                bench_hwnd,
                                HWND_TOPMOST,
                                bench_x,
                                bench_y,
                                bench_width,
                                bench_height,
                                SWP_NOACTIVATE,
                            );
                        }
                    }
                }
            }
            force_sync = false;
        }

        // 执行重绘 (在此处执行可确保在一次消息处理循环内完成从“收到变更”到“呈现”的全过程)
        // SAFETY: state 由本线程独占，Box 存活到进程结束。
        // SAFETY: state 由本线程独占，Box 存活到进程结束。
        let hud_visible = unsafe {
            let state = &*state;
            state.view_model.hud1_visible || state.view_model.augment_panel_visible
        };
        if needs_paint_hud && hud_visible {
            // SAFETY: hud_hwnd 有效，state 由本线程独占。
            unsafe {
                hud1::paint_hud(hud_hwnd, &mut *state);
            }
            needs_paint_hud = false;
        }
        // SAFETY: 同上，state 由本线程独占。
        if needs_paint_bench && unsafe { (*state).view_model.hud2_visible } {
            #[cfg(debug_assertions)]
            let paint_start = Instant::now();

            // SAFETY: bench_hwnd 有效，state 由本线程独占。
            unsafe {
                hud2::paint_bench(bench_hwnd, &mut *state);
            }
            needs_paint_bench = false;

            #[cfg(debug_assertions)]
            tracing::info!("Overlay: HUD2 重绘完成，耗时: {:?}", paint_start.elapsed());
        }
    }

    let _ = hook_thread.join();
    // SAFETY: 窗口已销毁，USERDATA 不再被引用；state 由本线程创建且只释放一次。
    unsafe {
        drop(Box::from_raw(state));
    }
}

fn keyboard_hook_loop(event_tx: mpsc::Sender<AppEvent>) {
    // SAFETY: 钩子过程是无捕获函数指针，事件发送器在 OnceLock 中存活到进程结束。
    unsafe {
        HOOK_THREAD_ID.store(GetCurrentThreadId(), Ordering::SeqCst);
        let hinstance: HINSTANCE = GetModuleHandleW(None).expect("无法获取当前模块句柄").into();
        let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(low_level_keyboard_proc), hinstance, 0)
            .expect("安装键盘钩子失败");
        let _ = HOOK_TX.set(event_tx);

        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
        let _ = UnhookWindowsHookEx(hook);
    }
}

unsafe extern "system" fn low_level_keyboard_proc(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: 钩子回调由系统在安装线程上调用，lparam 指向有效的 KBDLLHOOKSTRUCT。
    unsafe {
        if code == HC_ACTION as i32 && wparam.0 as u32 == WM_KEYDOWN {
            let keyboard = *(lparam.0 as *const KBDLLHOOKSTRUCT);
            let hotkey = match keyboard.vkCode {
                code if code == VK_F1.0 as u32 => Some(AppEvent::HotKeyF1),
                code if code == VK_F10.0 as u32 => {
                    Some(AppEvent::HotKeyAugment(AugmentRarity::Silver))
                }
                code if code == VK_F11.0 as u32 => {
                    Some(AppEvent::HotKeyAugment(AugmentRarity::Gold))
                }
                code if code == VK_F12.0 as u32 => {
                    Some(AppEvent::HotKeyAugment(AugmentRarity::Prismatic))
                }
                _ => None,
            };
            if let Some(event) = hotkey {
                if let Some(sender) = HOOK_TX.get() {
                    events::try_send(sender, event);
                }
            }
        }
        CallNextHookEx(None, code, wparam, lparam)
    }
}
