//! 顶部页签：每个页签对应一个领域（服务器 / 备份 / Mod / Java / 远端 / 插件 / 配置 / 帮助）

/// 页签
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tab {
    /// 服务器（列表 + 控制台）
    Servers,
    /// 备份
    Backups,
    /// Mod
    Mods,
    /// Java
    Java,
    /// 远端
    Remotes,
    /// 插件
    Plugins,
    /// 配置
    Config,
    /// 帮助
    Help,
}

impl Tab {
    /// 全部页签（顺序即展示顺序）
    pub(crate) const ALL: &'static [Tab] = &[
        Tab::Servers,
        Tab::Backups,
        Tab::Mods,
        Tab::Java,
        Tab::Remotes,
        Tab::Plugins,
        Tab::Config,
        Tab::Help,
    ];

    /// 标题
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Tab::Servers => "服务器",
            Tab::Backups => "备份",
            Tab::Mods => "Mod",
            Tab::Java => "Java",
            Tab::Remotes => "远端",
            Tab::Plugins => "插件",
            Tab::Config => "配置",
            Tab::Help => "帮助",
        }
    }

    /// 序号（1 起，用于 `1..8` 快捷跳转）
    pub(crate) fn number(self) -> usize {
        Self::ALL.iter().position(|t| *t == self).unwrap_or(0) + 1
    }

    /// 从 1 起的序号取页签
    pub(crate) fn from_number(n: usize) -> Option<Tab> {
        Self::ALL.get(n.checked_sub(1)?).copied()
    }

    /// 下一个 / 上一个（循环）
    pub(crate) fn step(self, forward: bool) -> Tab {
        let len = Self::ALL.len();
        let idx = Self::ALL.iter().position(|t| *t == self).unwrap_or(0);
        let next = if forward {
            (idx + 1) % len
        } else {
            (idx + len - 1) % len
        };
        Self::ALL[next]
    }
}
