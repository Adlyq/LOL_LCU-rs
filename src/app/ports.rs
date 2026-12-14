//! 应用层端口：由平台层实现，application 只依赖这些抽象。

/// UI 呈现端口。
pub trait UiPort: Send + Sync {
    /// 唤醒 UI 线程重绘。
    fn wake(&self);

    /// 显示信息提示。
    fn notify(&self, title: &str, message: &str);

    /// 显示确认对话框，返回用户是否确认。
    fn confirm(&self, title: &str, message: &str) -> bool;
}

/// LCU 窗口的屏幕矩形。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// 窗口控制端口。
pub trait WindowPort: Send + Sync {
    /// 返回 LCU 主窗口的屏幕矩形。
    fn lcu_window_rect(&self) -> Option<WindowRect>;

    /// 按缩放比例修复 LCU 窗口。
    fn fix_lcu_window(&self, zoom_scale: f64, forced: bool);
}
