//! 顶部页签：每个页签对应一个领域（服务器 / 备份 / Mod / Java / 远端 / 插件 / 配置 / 帮助）

use crate::locale::Lang;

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
        Tab::Java,
        Tab::Remotes,
        Tab::Plugins,
        Tab::Config,
        Tab::Help,
    ];

    /// 标题
    pub(crate) const fn label(self, lang: Lang) -> &'static str {
        match self {
            Tab::Servers => crate::i18n::text(lang, "服务器", "servers"),
            Tab::Backups => crate::i18n::text(lang, "备份", "backups"),
            Tab::Mods => "Mod",
            Tab::Java => "Java",
            Tab::Remotes => crate::i18n::text(lang, "远端", "remotes"),
            Tab::Plugins => crate::i18n::text(lang, "插件", "plugins"),
            Tab::Config => crate::i18n::text(lang, "配置", "config"),
            Tab::Help => crate::i18n::text(lang, "帮助", "help"),
        }
    }

    /// 序号（1 起，用于 `1..7` 快捷跳转；隐藏页签返回 0）
    pub(crate) fn number(self) -> usize {
        Self::ALL
            .iter()
            .position(|t| *t == self)
            .map_or(0, |i| i + 1)
    }

    /// 从 1 起的序号取页签
    pub(crate) fn from_number(n: usize) -> Option<Tab> {
        Self::ALL.get(n.checked_sub(1)?).copied()
    }

    /// 下一个 / 上一个（循环）
    pub(crate) fn step(self, forward: bool) -> Tab {
        let Some(idx) = Self::ALL.iter().position(|t| *t == self) else {
            return Self::Servers;
        };
        let len = Self::ALL.len();
        let next = if forward {
            (idx + 1) % len
        } else {
            (idx + len - 1) % len
        };
        Self::ALL[next]
    }
}
