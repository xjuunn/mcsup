//! 进程级系统资源调整
//!
//! 下载器会同时开大量套接字：批量并发 × 单文件分段并发，加上换源与重试。
//! 每个在途连接占一个文件描述符（Windows 上是句柄），配额是进程级资源，
//! 而 macOS 的 Terminal 会话默认只给 256 个——远小于一次大整合包安装的峰值。
//! 配额用尽时 `connect` 与 `getaddrinfo` 都会失败，报成 `Too many open files`
//! 或莫名其妙的 DNS 错误，用户很难从错误信息里看到真正原因。
//!
//! 这里在进程启动早期把 fd 的**软上限**抬到硬上限。软上限是「当前能用多少」，
//! 硬上限是「最多能提到多少」；登录会话把软上限压得很低，多数桌面系统允许
//! 进程自行在硬上限之内提高软上限，不需要任何特权。抬高失败不是错误：只是
//! 回到「按原配额工作」，下载器自身的在途闸门仍会控制峰值。

/// 一次进程内调用即可，抬高之后没有继续抬的理由
#[cfg(unix)]
pub fn raise_fd_limit() {
    use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
    let rlimit = getrlimit(Resource::Nofile);
    // `current` / `maximum` 为 `None` 表示 `RLIM_INFINITY`（rustix 如此映射）。
    // 软上限已经等于硬上限就没有可抬的空间。
    if rlimit.current == rlimit.maximum {
        return;
    }
    // 目标取硬上限：硬上限为无限时软上限也设为无限（实际可用仍受系统
    // `maxfilesperproc` 约束，但远大于登录会话的 256）
    let _ = setrlimit(
        Resource::Nofile,
        Rlimit {
            current: rlimit.maximum,
            maximum: rlimit.maximum,
        },
    );
}

/// 非 Unix 平台：fd 由运行时管理，无需调整
#[cfg(not(unix))]
pub fn raise_fd_limit() {}

#[cfg(test)]
mod tests {
    use super::*;

    /// 抬高后软上限只能变大不能变小，且不应超过硬上限
    #[cfg(unix)]
    #[test]
    fn raise_fd_limit_never_lowers_and_reaches_hard_cap() {
        use rustix::process::{Resource, getrlimit};

        let before = getrlimit(Resource::Nofile);
        raise_fd_limit();
        let after = getrlimit(Resource::Nofile);

        // `None`（无限）视作最大值参与比较
        let cmp = |value: Option<u64>| value.unwrap_or(u64::MAX);
        assert!(
            cmp(after.current) >= cmp(before.current),
            "软上限被降低：{:?} -> {:?}",
            before.current,
            after.current
        );
        if let (Some(soft), Some(hard)) = (after.current, after.maximum) {
            assert!(soft <= hard, "软上限超过硬上限：{soft} > {hard}");
        }
        // 抬高后软上限应到达硬上限（无限时两者都为 None）
        assert_eq!(after.current, after.maximum, "未抬到硬上限");
    }
}
