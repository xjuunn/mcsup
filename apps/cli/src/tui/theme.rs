//! TUI 设计令牌：调色板、符号、焦点/状态样式集中一处
//!
//! 所有组件只从这里取颜色与符号，不各写一份 `Color::X`。换肤、适配无色终端、
//! 统一状态配色都只改这一个文件——这是「样式统一」的落点。

use ratatui::style::{Color, Modifier, Style};

/// 服务器运行状态（TUI 侧的轻量视图，与领域 `ServerStatus` 同构）
///
/// 单独的枚举而不是直接用 `domain::ServerStatus`：骨架阶段先用样例数据渲染，
/// 与领域解耦，之后接真实数据时再在同一处做映射，组件不受影响。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StatusKind {
    /// 运行中
    Running,
    /// 启动中
    Starting,
    /// 停止中
    Stopping,
    /// 未运行
    Stopped,
    /// 崩溃
    Crashed,
}

impl StatusKind {
    /// 状态圆点符号
    pub(crate) const fn dot(self) -> &'static str {
        match self {
            Self::Running => "●",
            Self::Starting => "◐",
            Self::Stopping => "◑",
            Self::Stopped => "○",
            Self::Crashed => "✕",
        }
    }
}

/// 主题：颜色 + 样式 + 符号
#[derive(Debug, Clone, Copy)]
pub(crate) struct Theme {
    /// 全局背景
    pub(crate) bg: Color,
    /// 主前景
    pub(crate) fg: Color,
    /// 次级（说明、次要信息）
    pub(crate) dim: Color,
    /// 更淡（分隔、占位）
    pub(crate) faint: Color,
    /// 强调色（品牌 / 焦点）
    pub(crate) accent: Color,
    /// 次强调（徽标、提示）
    pub(crate) accent_alt: Color,
    /// 面板边框
    pub(crate) border: Color,
    /// 顶部标题栏背景
    pub(crate) header_bg: Color,
    /// 底部状态栏背景
    pub(crate) footer_bg: Color,
    /// 状态：运行中
    pub(crate) running: Color,
    /// 状态：启动中
    pub(crate) starting: Color,
    /// 状态：停止中
    pub(crate) stopping: Color,
    /// 状态：未运行
    pub(crate) stopped: Color,
    /// 状态：崩溃
    pub(crate) crashed: Color,
}

impl Theme {
    /// 默认深色主题（青绿品牌色）
    pub(crate) const fn dark() -> Self {
        Self {
            bg: Color::Rgb(17, 19, 26),
            fg: Color::Rgb(202, 208, 218),
            dim: Color::Rgb(120, 128, 142),
            faint: Color::Rgb(64, 70, 84),
            accent: Color::Rgb(86, 202, 190),
            accent_alt: Color::Rgb(174, 145, 250),
            border: Color::Rgb(58, 64, 78),
            header_bg: Color::Rgb(22, 26, 34),
            footer_bg: Color::Rgb(22, 26, 34),
            running: Color::Rgb(126, 204, 130),
            starting: Color::Rgb(232, 194, 92),
            stopping: Color::Rgb(120, 162, 232),
            stopped: Color::Rgb(128, 136, 150),
            crashed: Color::Rgb(232, 116, 116),
        }
    }

    /// 状态色
    pub(crate) const fn status(self, kind: StatusKind) -> Color {
        match kind {
            StatusKind::Running => self.running,
            StatusKind::Starting => self.starting,
            StatusKind::Stopping => self.stopping,
            StatusKind::Stopped => self.stopped,
            StatusKind::Crashed => self.crashed,
        }
    }

    /// 基础文字
    pub(crate) fn text(self) -> Style {
        Style::default().fg(self.fg).bg(self.bg)
    }

    /// 强调文字
    pub(crate) fn accent_style(self) -> Style {
        Style::default()
            .fg(self.accent)
            .add_modifier(Modifier::BOLD)
    }

    /// 面板边框（普通 / 聚焦）
    pub(crate) fn border_style(self, focused: bool) -> Style {
        if focused {
            Style::default().fg(self.accent)
        } else {
            Style::default().fg(self.border)
        }
    }

    /// 选中行
    pub(crate) fn selected(self) -> Style {
        Style::default()
            .fg(self.bg)
            .bg(self.accent)
            .add_modifier(Modifier::BOLD)
    }
}

impl Theme {
    /// 浅色主题
    pub(crate) const fn light() -> Self {
        Self {
            bg: Color::Rgb(248, 249, 252),
            fg: Color::Rgb(32, 36, 44),
            dim: Color::Rgb(92, 100, 116),
            faint: Color::Rgb(150, 156, 168),
            accent: Color::Rgb(13, 132, 124),
            accent_alt: Color::Rgb(122, 68, 214),
            border: Color::Rgb(200, 205, 214),
            header_bg: Color::Rgb(236, 239, 245),
            footer_bg: Color::Rgb(236, 239, 245),
            running: Color::Rgb(34, 139, 74),
            starting: Color::Rgb(176, 124, 0),
            stopping: Color::Rgb(40, 96, 180),
            stopped: Color::Rgb(110, 116, 128),
            crashed: Color::Rgb(190, 48, 48),
        }
    }

    /// 高对比主题（纯黑底、亮色强调，弱光/低视力友好）
    pub(crate) const fn high_contrast() -> Self {
        Self {
            bg: Color::Rgb(0, 0, 0),
            fg: Color::Rgb(255, 255, 255),
            dim: Color::Rgb(190, 190, 190),
            faint: Color::Rgb(130, 130, 130),
            accent: Color::Rgb(0, 255, 200),
            accent_alt: Color::Rgb(255, 128, 255),
            border: Color::Rgb(200, 200, 200),
            header_bg: Color::Rgb(20, 20, 20),
            footer_bg: Color::Rgb(20, 20, 20),
            running: Color::Rgb(0, 255, 100),
            starting: Color::Rgb(255, 220, 0),
            stopping: Color::Rgb(120, 180, 255),
            stopped: Color::Rgb(200, 200, 200),
            crashed: Color::Rgb(255, 80, 80),
        }
    }

    /// 全部主题名（`:theme` 补全 / 循环用）
    pub(crate) const NAMES: &'static [&'static str] = &["dark", "light", "high-contrast"];

    /// 按名取主题
    pub(crate) fn by_name(name: &str) -> Option<Self> {
        match name.trim() {
            "dark" => Some(Self::dark()),
            "light" => Some(Self::light()),
            "high-contrast" | "contrast" | "hc" => Some(Self::high_contrast()),
            _ => None,
        }
    }

    /// 循环到下一个主题，返回其名字
    pub(crate) fn next_name(current: &str) -> &'static str {
        let idx = Self::NAMES.iter().position(|n| *n == current).unwrap_or(0);
        Self::NAMES[(idx + 1) % Self::NAMES.len()]
    }
}

impl Default for Theme {
    fn default() -> Self {
        Self::dark()
    }
}
