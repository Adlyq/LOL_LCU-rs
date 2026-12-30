//! 崩溃捕获。
//!
//! - 启动时打开配置目录下的 `crash.log` 并缓存句柄，异常路径尽量不分配内存。
//! - panic 钩子先落盘核心信息，再采集回溯。
//! - 独立看门狗进程以调试器身份附着，在原生异常或快速失败时写 minidump。
//! - 进程内未处理异常过滤器作为看门狗未就绪时的兜底。

use std::backtrace::Backtrace;
use std::ffi::c_void;
use std::fmt::Write as _;
use std::fs::{create_dir_all, File, OpenOptions};
use std::io::{stderr, Write};
use std::mem::size_of;
use std::os::windows::io::{AsRawHandle, IntoRawHandle};
use std::panic::{self, PanicHookInfo};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use std::{env, process, thread};

use lol_lcu_core::app::config::AppConfig;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, BOOL, HANDLE, NTSTATUS, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::Storage::FileSystem::WriteFile;
use windows::Win32::System::Diagnostics::Debug::{
    ContinueDebugEvent, DebugActiveProcess, DebugSetProcessKillOnExit, GetThreadContext,
    MiniDumpNormal, MiniDumpWithDataSegs, MiniDumpWithIndirectlyReferencedMemory,
    MiniDumpWithThreadInfo, MiniDumpWithUnloadedModules, MiniDumpWriteDump,
    SetUnhandledExceptionFilter, WaitForDebugEvent, CONTEXT, CONTEXT_ALL_AMD64,
    CREATE_PROCESS_DEBUG_EVENT, CREATE_THREAD_DEBUG_EVENT, DEBUG_EVENT, EXCEPTION_DEBUG_EVENT,
    EXCEPTION_POINTERS, EXCEPTION_RECORD, EXIT_PROCESS_DEBUG_EVENT, LOAD_DLL_DEBUG_EVENT,
    MINIDUMP_EXCEPTION_INFORMATION, MINIDUMP_TYPE,
};
use windows::Win32::System::Threading::{
    CreateEventW, CreateProcessW, GetCurrentProcess, GetCurrentProcessId, GetCurrentThreadId,
    OpenEventW, OpenProcess, OpenThread, SetEvent, WaitForSingleObject, CREATE_NO_WINDOW,
    EVENT_MODIFY_STATE, INFINITE, PROCESS_ALL_ACCESS, PROCESS_INFORMATION, STARTUPINFOW,
    THREAD_ALL_ACCESS,
};

use crate::win::winapi;

const DBG_CONTINUE: NTSTATUS = NTSTATUS(0x0001_0002);
const DBG_EXCEPTION_NOT_HANDLED: NTSTATUS = NTSTATUS(0x8001_0001_u32 as i32);
const EXCEPTION_EXECUTE_HANDLER: i32 = 1;
const EXCEPTION_CONTINUE_SEARCH: i32 = 0;
const BREAKPOINT_EXCEPTION: u32 = 0x8000_0003;
const WATCHDOG_READY_TIMEOUT_MS: u32 = 5_000;

static CRASH_LOG_HANDLE: AtomicIsize = AtomicIsize::new(0);
static CRASH_HANDLER_ENTERED: AtomicBool = AtomicBool::new(false);
static WATCHDOG_ACTIVE: AtomicBool = AtomicBool::new(false);
static WATCHDOG_PROCESS: AtomicIsize = AtomicIsize::new(0);

/// 崩溃日志路径：配置目录下的 `crash.log`。
fn crash_log_path() -> PathBuf {
    let mut path = AppConfig::config_path();
    path.set_file_name("crash.log");
    path
}

fn crash_dir() -> PathBuf {
    crash_log_path()
        .parent()
        .map_or_else(|| PathBuf::from("."), PathBuf::from)
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let day_of_era = (z - era * 146_097) as u64;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era as i64 + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * month_prime + 2) / 5 + 1) as u32;
    let month = if month_prime < 10 {
        month_prime + 3
    } else {
        month_prime - 9
    } as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

fn format_unix_utc(seconds: u64) -> String {
    let days = (seconds / 86_400) as i64;
    let remainder = seconds % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02} UTC",
        remainder / 3600,
        (remainder % 3600) / 60,
        remainder % 60
    )
}

fn format_compact_utc(seconds: u64) -> String {
    let days = (seconds / 86_400) as i64;
    let remainder = seconds % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}{month:02}{day:02}-{:02}{:02}{:02}",
        remainder / 3600,
        (remainder % 3600) / 60,
        remainder % 60
    )
}

fn init_crash_log() {
    if CRASH_LOG_HANDLE.load(Ordering::Relaxed) != 0 {
        return;
    }
    let path = crash_log_path();
    if let Some(parent) = path.parent() {
        let _ = create_dir_all(parent);
    }
    match OpenOptions::new().create(true).append(true).open(&path) {
        Ok(file) => {
            let raw = file.into_raw_handle() as isize;
            CRASH_LOG_HANDLE.store(raw, Ordering::Relaxed);
            log_lifecycle("crash.log 已打开");
        }
        Err(error) => {
            let _ = writeln!(stderr(), "打开崩溃日志失败 ({}): {error}", path.display());
        }
    }
}

fn write_crash_bytes(bytes: &[u8]) {
    let raw = CRASH_LOG_HANDLE.load(Ordering::Relaxed);
    if raw == 0 || bytes.is_empty() {
        return;
    }
    let mut written = 0u32;
    // SAFETY: 句柄由 `init_crash_log` 打开并保持有效到进程退出；字节切片在调用期间有效。
    let _ = unsafe {
        WriteFile(
            HANDLE(raw as *mut c_void),
            Some(bytes),
            Some(&mut written),
            None,
        )
    };
}

/// 固定栈缓冲，供异常过滤器避免堆分配。
struct CrashLine {
    buf: [u8; 512],
    len: usize,
}

impl CrashLine {
    fn new() -> Self {
        Self {
            buf: [0; 512],
            len: 0,
        }
    }

    fn push(&mut self, bytes: &[u8]) {
        let room = self.buf.len().saturating_sub(self.len);
        let count = room.min(bytes.len());
        self.buf[self.len..self.len + count].copy_from_slice(&bytes[..count]);
        self.len += count;
    }

    fn push_str(&mut self, text: &str) {
        self.push(text.as_bytes());
    }

    fn push_decimal(&mut self, mut value: u64) {
        if value == 0 {
            self.push(b"0");
            return;
        }
        let mut digits = [0u8; 20];
        let mut count = 0;
        while value > 0 {
            digits[count] = b'0' + (value % 10) as u8;
            count += 1;
            value /= 10;
        }
        while count > 0 {
            count -= 1;
            self.push(&[digits[count]]);
        }
    }

    fn push_decimal_width(&mut self, value: u64, width: usize) {
        let mut divisor = 1u64;
        for _ in 1..width {
            divisor *= 10;
        }
        for _ in 0..width {
            let digit = (value / divisor) % 10;
            self.push(&[b'0' + digit as u8]);
            divisor = (divisor / 10).max(1);
        }
    }

    fn push_hex(&mut self, value: u64, width: usize) {
        const HEX: &[u8; 16] = b"0123456789ABCDEF";
        for shift in (0..width).rev() {
            let digit = ((value >> (shift * 4)) & 0xf) as usize;
            self.push(&[HEX[digit]]);
        }
    }

    fn as_bytes(&self) -> &[u8] {
        &self.buf[..self.len]
    }
}

fn push_timestamp_utc(line: &mut CrashLine) {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs());
    let days = (seconds / 86_400) as i64;
    let remainder = seconds % 86_400;
    let (year, month, day) = civil_from_days(days);
    line.push_decimal_width(year as u64, 4);
    line.push_str("-");
    line.push_decimal_width(u64::from(month), 2);
    line.push_str("-");
    line.push_decimal_width(u64::from(day), 2);
    line.push_str(" ");
    line.push_decimal_width(remainder / 3600, 2);
    line.push_str(":");
    line.push_decimal_width((remainder % 3600) / 60, 2);
    line.push_str(":");
    line.push_decimal_width(remainder % 60, 2);
    line.push_str(" UTC");
}

fn log_native_exception(
    exception_code: u32,
    exception_address: usize,
    thread_id: u32,
    process_id: u32,
    watchdog_active: bool,
) {
    let mut line = CrashLine::new();
    line.push_str("==== ");
    push_timestamp_utc(&mut line);
    line.push_str(" | v");
    line.push_str(env!("CARGO_PKG_VERSION"));
    line.push_str(" | 原生异常 ====\n异常码: 0x");
    line.push_hex(u64::from(exception_code), 8);
    line.push_str("\n异常地址: 0x");
    line.push_hex(exception_address as u64, 16);
    line.push_str("\n线程: ");
    line.push_decimal(u64::from(thread_id));
    line.push_str(" | 进程: ");
    line.push_decimal(u64::from(process_id));
    if watchdog_active {
        line.push_str("\n处理: 已交由崩溃看门狗写转储\n\n");
    } else {
        line.push_str("\n处理: 进程内兜底转储\n\n");
    }
    write_crash_bytes(line.as_bytes());
}

fn install_panic_hook() {
    panic::set_hook(Box::new(|info: &PanicHookInfo<'_>| {
        let payload = info
            .payload()
            .downcast_ref::<&str>()
            .map(|text| (*text).to_owned())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "未知 panic 信息".to_owned());
        let location = info.location().map_or_else(
            || "未知位置".to_owned(),
            |location| {
                format!(
                    "{}:{}:{}",
                    location.file(),
                    location.line(),
                    location.column()
                )
            },
        );
        let current = thread::current();
        let thread_name = current.name().unwrap_or("<未命名线程>").to_owned();
        let timestamp = SystemTime::now().duration_since(UNIX_EPOCH).map_or_else(
            |error| format!("时间不可用 ({error})"),
            |duration| format_unix_utc(duration.as_secs()),
        );
        let header = format!(
            "==== {timestamp} | v{} | 线程: {thread_name} ====\npanic: {payload}\n位置: {location}\n",
            env!("CARGO_PKG_VERSION")
        );
        write_crash_bytes(header.as_bytes());
        let backtrace = Backtrace::force_capture();
        let tail = format!("{backtrace}\n\n");
        write_crash_bytes(tail.as_bytes());
        let _ = writeln!(stderr(), "{header}{tail}");
    }));
}

/// 未处理 SEH 异常时记录现场；看门狗未就绪时进程内尝试写 minidump。
unsafe extern "system" fn unhandled_exception_filter(info: *const EXCEPTION_POINTERS) -> i32 {
    if info.is_null() {
        return EXCEPTION_CONTINUE_SEARCH;
    }
    if CRASH_HANDLER_ENTERED.swap(true, Ordering::SeqCst) {
        return EXCEPTION_CONTINUE_SEARCH;
    }

    let (exception_code, exception_address) = {
        // SAFETY: info 由系统传入且已确认非空；ExceptionRecord 可能为空。
        let record = unsafe { (*info).ExceptionRecord };
        if record.is_null() {
            (0u32, 0usize)
        } else {
            // SAFETY: record 非空且指向有效的 EXCEPTION_RECORD。
            let record = unsafe { &*record };
            (
                record.ExceptionCode.0 as u32,
                record.ExceptionAddress as usize,
            )
        }
    };
    // SAFETY: 只查询当前进程与线程标识。
    let (process_id, thread_id) = unsafe { (GetCurrentProcessId(), GetCurrentThreadId()) };
    let watchdog_active = watchdog_ready();
    log_native_exception(
        exception_code,
        exception_address,
        thread_id,
        process_id,
        watchdog_active,
    );
    if watchdog_active {
        return EXCEPTION_CONTINUE_SEARCH;
    }

    let (dump_path, dump_status) = write_in_process_dump(info, process_id, thread_id);
    let path_text =
        dump_path.map_or_else(|| "未创建".to_owned(), |path| path.display().to_string());
    let entry = format!("转储: {path_text} ({dump_status})\n\n");
    write_crash_bytes(entry.as_bytes());
    EXCEPTION_EXECUTE_HANDLER
}

fn write_in_process_dump(
    info: *const EXCEPTION_POINTERS,
    process_id: u32,
    thread_id: u32,
) -> (Option<PathBuf>, String) {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs());
    let path = crash_dir().join(format!(
        "crash-{}-{process_id}.dmp",
        format_compact_utc(seconds)
    ));
    if let Some(parent) = path.parent() {
        let _ = create_dir_all(parent);
    }
    match File::create(&path) {
        Ok(file) => {
            let exception_info = MINIDUMP_EXCEPTION_INFORMATION {
                ThreadId: thread_id,
                ExceptionPointers: info as *mut EXCEPTION_POINTERS,
                ClientPointers: BOOL(0),
            };
            let dump_type = MINIDUMP_TYPE(
                MiniDumpNormal.0
                    | MiniDumpWithDataSegs.0
                    | MiniDumpWithIndirectlyReferencedMemory.0
                    | MiniDumpWithThreadInfo.0
                    | MiniDumpWithUnloadedModules.0,
            );
            // SAFETY: 当前进程句柄、有效文件句柄与 exception_info 在调用期间有效。
            let result = unsafe {
                MiniDumpWriteDump(
                    GetCurrentProcess(),
                    process_id,
                    HANDLE(file.as_raw_handle()),
                    dump_type,
                    Some(&exception_info as *const _),
                    None,
                    None,
                )
            };
            let status = match result {
                Ok(()) => "已写入".to_owned(),
                Err(error) => format!("写入失败: {error}"),
            };
            (Some(path), status)
        }
        Err(error) => (None, format!("创建失败: {error}")),
    }
}

fn watchdog_alive() -> bool {
    let handle = WATCHDOG_PROCESS.load(Ordering::Acquire);
    if handle == 0 {
        return false;
    }
    // SAFETY: 句柄由 start_watchdog 保存且保持有效；只查询是否已退出。
    let wait = unsafe { WaitForSingleObject(HANDLE(handle as *mut c_void), 0) };
    wait == WAIT_TIMEOUT
}

/// 崩溃看门狗是否已附着并存活。
pub fn watchdog_ready() -> bool {
    WATCHDOG_ACTIVE.load(Ordering::Acquire) && watchdog_alive()
}

/// 写入生命周期事件，便于定位正常退出或未捕获的中断路径。
pub fn log_lifecycle(message: &str) {
    let timestamp = SystemTime::now().duration_since(UNIX_EPOCH).map_or_else(
        |error| format!("时间不可用 ({error})"),
        |duration| format_unix_utc(duration.as_secs()),
    );
    let entry = format!(
        "==== {timestamp} | v{} | pid={} | 生命周期 ====\n{message}\n\n",
        env!("CARGO_PKG_VERSION"),
        process::id()
    );
    write_crash_bytes(entry.as_bytes());
}

fn log_watchdog_failure(reason: &str) {
    let timestamp = SystemTime::now().duration_since(UNIX_EPOCH).map_or_else(
        |error| format!("时间不可用 ({error})"),
        |duration| format_unix_utc(duration.as_secs()),
    );
    let entry = format!(
        "==== {timestamp} | v{} | 崩溃看门狗异常 ====\n{reason}\n\n",
        env!("CARGO_PKG_VERSION")
    );
    write_crash_bytes(entry.as_bytes());
}

/// 安装 panic 钩子与未处理异常过滤器。
pub fn install_handlers() {
    init_crash_log();
    install_panic_hook();
    // SAFETY: 注册进程级未处理异常过滤器；回调只做只读/原始句柄写入。
    unsafe {
        let _ = SetUnhandledExceptionFilter(Some(unhandled_exception_filter));
    }
}

/// 启动独立看门狗并以调试器身份附着当前进程。
pub fn start_watchdog() {
    // SAFETY: 只查询当前进程 ID。
    let process_id = unsafe { GetCurrentProcessId() };
    let ready_name = winapi::to_wide(&format!("Local\\LOL_LCU_DbgReady_{process_id}"));
    // SAFETY: 事件名以 NUL 结尾且在调用期间存活；句柄在函数末尾关闭。
    let Ok(ready_event) = (unsafe { CreateEventW(None, true, false, PCWSTR(ready_name.as_ptr())) })
    else {
        log_watchdog_failure("创建就绪事件失败");
        return;
    };
    let Ok(executable) = env::current_exe() else {
        log_watchdog_failure("获取当前可执行文件路径失败");
        // SAFETY: 关闭本次创建的事件句柄。
        let _ = unsafe { CloseHandle(ready_event) };
        return;
    };
    let executable_text = executable.to_string_lossy();
    let application = winapi::to_wide(&executable_text);
    let command_text = format!("\"{executable_text}\" --crash-watchdog {process_id}");
    let mut command = winapi::to_wide(&command_text);
    let startup = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut process_info = PROCESS_INFORMATION::default();
    // SAFETY: 应用路径与命令行均为以 NUL 结尾的缓冲；不继承句柄、无窗口。
    let spawn_result = unsafe {
        CreateProcessW(
            PCWSTR(application.as_ptr()),
            PWSTR(command.as_mut_ptr()),
            None,
            None,
            false,
            CREATE_NO_WINDOW,
            None,
            PCWSTR::null(),
            &startup,
            &mut process_info,
        )
    };
    if let Err(error) = spawn_result {
        log_watchdog_failure(&format!("启动看门狗进程失败: {error}"));
        // SAFETY: 关闭本次创建的事件句柄。
        let _ = unsafe { CloseHandle(ready_event) };
        return;
    }
    WATCHDOG_PROCESS.store(process_info.hProcess.0 as isize, Ordering::Release);
    // SAFETY: 线程句柄立即关闭；进程句柄用于异常时判断看门狗是否仍存活。
    let _ = unsafe { CloseHandle(process_info.hThread) };
    // SAFETY: 等待看门狗附着完成；超时后走进程内兜底。
    if unsafe { WaitForSingleObject(ready_event, WATCHDOG_READY_TIMEOUT_MS) } == WAIT_OBJECT_0 {
        WATCHDOG_ACTIVE.store(true, Ordering::Release);
    } else {
        log_watchdog_failure("看门狗未在超时内就绪，改用进程内兜底");
    }
    // SAFETY: 关闭本次创建的事件句柄。
    let _ = unsafe { CloseHandle(ready_event) };
}

/// 若命令行带有 `--crash-watchdog <pid>`，以看门狗模式运行并退出。
pub fn run_watchdog_if_requested() -> bool {
    let mut args = env::args();
    let _ = args.next();
    if args.next().as_deref() != Some("--crash-watchdog") {
        return false;
    }
    if let Some(process_id) = args.next().and_then(|value| value.parse::<u32>().ok()) {
        init_crash_log();
        run_watchdog(process_id);
    }
    process::exit(0);
}

fn run_watchdog(parent_pid: u32) {
    // SAFETY: 只附着到同用户的父进程，由系统管理调试端口。
    if let Err(error) = unsafe { DebugActiveProcess(parent_pid) } {
        log_watchdog_failure(&format!("附着调试器失败: {error}"));
        let _ = writeln!(stderr(), "[看门狗] 附着调试器失败: {error}");
        return;
    }
    // SAFETY: 看门狗退出时不要让被测进程一起结束。
    let _ = unsafe { DebugSetProcessKillOnExit(false) };
    let ready_name = winapi::to_wide(&format!("Local\\LOL_LCU_DbgReady_{parent_pid}"));
    // SAFETY: 事件名以 NUL 结尾且在调用期间存活。
    let ready_event = unsafe { OpenEventW(EVENT_MODIFY_STATE, false, PCWSTR(ready_name.as_ptr())) };
    if let Ok(ready_event) = ready_event {
        // SAFETY: 通知父进程看门狗已就绪，然后关闭事件句柄。
        unsafe {
            let _ = SetEvent(ready_event);
            let _ = CloseHandle(ready_event);
        }
    }

    let mut last_dump: Option<(u32, usize)> = None;
    let mut crash_reported = false;
    loop {
        let mut debug_event = DEBUG_EVENT::default();
        // SAFETY: 调试事件结构在调用期间有效。
        if let Err(error) = unsafe { WaitForDebugEvent(&mut debug_event, INFINITE) } {
            let _ = writeln!(stderr(), "[看门狗] WaitForDebugEvent 失败: {error}");
            break;
        }
        let event_code = debug_event.dwDebugEventCode.0;
        let mut continue_status = DBG_CONTINUE;
        let mut process_exited = false;

        if event_code == EXCEPTION_DEBUG_EVENT.0 {
            // SAFETY: 事件码为 EXCEPTION_DEBUG_EVENT，联合字段有效。
            let info = unsafe { debug_event.u.Exception };
            let record = info.ExceptionRecord;
            let exception_code = record.ExceptionCode.0 as u32;
            let exception_address = record.ExceptionAddress as usize;
            let first_chance = info.dwFirstChance != 0;
            if exception_code == BREAKPOINT_EXCEPTION && first_chance {
                continue_status = DBG_CONTINUE;
            } else {
                let should_dump = !first_chance || is_fatal_exception(exception_code);
                if should_dump && last_dump != Some((exception_code, exception_address)) {
                    log_watchdog_exception(
                        &record,
                        first_chance,
                        debug_event.dwThreadId,
                        parent_pid,
                    );
                    crash_reported = true;
                    let outcome = write_watchdog_dump(parent_pid, debug_event.dwThreadId, &record);
                    log_watchdog_dump(&outcome);
                    last_dump = Some((exception_code, exception_address));
                }
                continue_status = DBG_EXCEPTION_NOT_HANDLED;
            }
        } else if event_code == CREATE_PROCESS_DEBUG_EVENT.0 {
            // SAFETY: 事件码为 CREATE_PROCESS_DEBUG_EVENT，联合字段有效。
            let info = unsafe { debug_event.u.CreateProcessInfo };
            // SAFETY: 这些句柄由调试事件提供，看门狗负责关闭。
            unsafe {
                let _ = CloseHandle(info.hFile);
                let _ = CloseHandle(info.hThread);
                let _ = CloseHandle(info.hProcess);
            }
        } else if event_code == CREATE_THREAD_DEBUG_EVENT.0 {
            // SAFETY: 事件码为 CREATE_THREAD_DEBUG_EVENT，联合字段有效。
            let info = unsafe { debug_event.u.CreateThread };
            // SAFETY: 线程句柄由调试事件提供，看门狗负责关闭。
            let _ = unsafe { CloseHandle(info.hThread) };
        } else if event_code == LOAD_DLL_DEBUG_EVENT.0 {
            // SAFETY: 事件码为 LOAD_DLL_DEBUG_EVENT，联合字段有效。
            let info = unsafe { debug_event.u.LoadDll };
            // SAFETY: 文件句柄由调试事件提供，看门狗负责关闭。
            let _ = unsafe { CloseHandle(info.hFile) };
        } else if event_code == EXIT_PROCESS_DEBUG_EVENT.0 {
            // SAFETY: 事件码为 EXIT_PROCESS_DEBUG_EVENT，联合字段有效。
            let info = unsafe { debug_event.u.ExitProcess };
            log_watchdog_exit(info.dwExitCode, parent_pid, crash_reported);
            process_exited = true;
        }

        // SAFETY: 必须对每个调试事件调用 ContinueDebugEvent 才能恢复被测进程。
        let _ = unsafe {
            ContinueDebugEvent(
                debug_event.dwProcessId,
                debug_event.dwThreadId,
                continue_status,
            )
        };
        if process_exited {
            break;
        }
    }
}

fn is_fatal_exception(code: u32) -> bool {
    matches!(
        code,
        0xc000_0005
            | 0xc000_001d
            | 0xc000_0094
            | 0xc000_0095
            | 0xc000_00fd
            | 0xc000_0374
            | 0xc000_0409
            | 0xc000_0420
            | 0xc000_0602
    )
}

fn log_watchdog_exception(
    record: &EXCEPTION_RECORD,
    first_chance: bool,
    thread_id: u32,
    process_id: u32,
) {
    let timestamp = SystemTime::now().duration_since(UNIX_EPOCH).map_or_else(
        |error| format!("时间不可用 ({error})"),
        |duration| format_unix_utc(duration.as_secs()),
    );
    let exception_code = record.ExceptionCode.0 as u32;
    let exception_address = record.ExceptionAddress as usize;
    let param_count = (record.NumberParameters as usize).min(record.ExceptionInformation.len());
    let mut params = String::new();
    for (index, value) in record
        .ExceptionInformation
        .iter()
        .take(param_count)
        .enumerate()
    {
        if index > 0 {
            params.push_str(", ");
        }
        let _ = write!(params, "0x{value:016X}");
    }
    let params = if params.is_empty() { "-" } else { &params };
    let stage = if first_chance {
        "首次机会"
    } else {
        "二次机会"
    };
    let entry = format!(
        "==== {timestamp} | v{} | 看门狗捕获异常 ====\n异常码: 0x{exception_code:08X}\n异常地址: 0x{exception_address:016X}\n线程: {thread_id} | 进程: {process_id}\n阶段: {stage}\n参数: {params}\n\n",
        env!("CARGO_PKG_VERSION")
    );
    write_crash_bytes(entry.as_bytes());
}

struct DumpOutcome {
    path: Option<PathBuf>,
    status: String,
}

fn write_watchdog_dump(parent_pid: u32, thread_id: u32, record: &EXCEPTION_RECORD) -> DumpOutcome {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs());
    let path = crash_dir().join(format!(
        "crash-{}-{parent_pid}.dmp",
        format_compact_utc(seconds)
    ));
    if let Some(parent) = path.parent() {
        let _ = create_dir_all(parent);
    }
    // SAFETY: 打开父进程以读取内存并写转储。
    let process = match unsafe { OpenProcess(PROCESS_ALL_ACCESS, false, parent_pid) } {
        Ok(handle) => handle,
        Err(error) => {
            return DumpOutcome {
                path: Some(path),
                status: format!("打开进程失败: {error}"),
            };
        }
    };
    // SAFETY: 打开出错线程以读取异常上下文。
    let thread = unsafe { OpenThread(THREAD_ALL_ACCESS, false, thread_id) };
    let mut context = CONTEXT {
        ContextFlags: CONTEXT_ALL_AMD64,
        ..Default::default()
    };
    let context_ok = match &thread {
        // SAFETY: 线程处于调试事件暂停状态，CONTEXT 缓冲区在调用期间有效。
        Ok(handle) => unsafe { GetThreadContext(*handle, &mut context).is_ok() },
        Err(_) => false,
    };
    let status = match File::create(&path) {
        Ok(file) => {
            let mut record_copy = *record;
            let mut exception_pointers = EXCEPTION_POINTERS {
                ExceptionRecord: &mut record_copy,
                ContextRecord: &mut context,
            };
            let exception_info = MINIDUMP_EXCEPTION_INFORMATION {
                ThreadId: thread_id,
                ExceptionPointers: &mut exception_pointers,
                ClientPointers: BOOL(0),
            };
            let dump_type = MINIDUMP_TYPE(
                MiniDumpNormal.0
                    | MiniDumpWithDataSegs.0
                    | MiniDumpWithIndirectlyReferencedMemory.0
                    | MiniDumpWithThreadInfo.0
                    | MiniDumpWithUnloadedModules.0,
            );
            let exception_param = if context_ok {
                Some(&exception_info as *const MINIDUMP_EXCEPTION_INFORMATION)
            } else {
                None
            };
            // SAFETY: 进程句柄、文件句柄与异常上下文在 MiniDumpWriteDump 调用期间有效。
            let result = unsafe {
                MiniDumpWriteDump(
                    process,
                    parent_pid,
                    HANDLE(file.as_raw_handle()),
                    dump_type,
                    exception_param,
                    None,
                    None,
                )
            };
            match result {
                Ok(()) => "已写入".to_owned(),
                Err(error) => format!("写入失败: {error}"),
            }
        }
        Err(error) => format!("创建失败: {error}"),
    };
    if let Ok(handle) = thread {
        // SAFETY: 线程句柄由本函数打开，在此关闭。
        let _ = unsafe { CloseHandle(handle) };
    }
    // SAFETY: 进程句柄由本函数打开，在此关闭。
    let _ = unsafe { CloseHandle(process) };
    DumpOutcome {
        path: Some(path),
        status,
    }
}

fn log_watchdog_dump(outcome: &DumpOutcome) {
    let path_text = outcome
        .path
        .as_ref()
        .map_or_else(|| "未创建".to_owned(), |path| path.display().to_string());
    let entry = format!("转储: {path_text} ({})\n\n", outcome.status);
    write_crash_bytes(entry.as_bytes());
}

fn log_watchdog_exit(exit_code: u32, process_id: u32, crash_reported: bool) {
    let timestamp = SystemTime::now().duration_since(UNIX_EPOCH).map_or_else(
        |error| format!("时间不可用 ({error})"),
        |duration| format_unix_utc(duration.as_secs()),
    );
    let kind = if crash_reported {
        "看门狗退出记录（已有崩溃记录）"
    } else if exit_code == 0 {
        "看门狗退出记录（进程正常退出）"
    } else {
        "看门狗退出记录（未见异常事件）"
    };
    let entry = format!(
        "==== {timestamp} | v{} | {kind} ====\n退出码: 0x{exit_code:08X}\n进程: {process_id}\n\n",
        env!("CARGO_PKG_VERSION")
    );
    write_crash_bytes(entry.as_bytes());
}
