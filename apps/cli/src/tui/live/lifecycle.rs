//! 生命周期启动 / 停止 / 重启辅助

use super::{
    Duration, Lang, LifecycleError, Mcsup, Path, StartOptions, StartResult, StopSpec, pick,
};

/// 组装启动选项
pub(super) fn start_options(exe: &Path) -> StartOptions {
    StartOptions {
        // TUI 不替用户同意 EULA：缺失时由 service 返回错误，界面据此弹窗确认
        accept_eula: false,
        skip_mod_check: false,
        ram_mib: None,
        supervisor_exe: exe.to_path_buf(),
        supervisor_args: vec![std::ffi::OsString::from("__supervise")],
    }
}

/// 启动并返回结构化结果（区分 EULA）
pub(super) fn run_start(
    mc: &Mcsup,
    exe: &Path,
    name: &str,
    accept_eula: bool,
    lang: Lang,
) -> StartResult {
    let mut opts = start_options(exe);
    opts.accept_eula = accept_eula;
    match mc.lifecycle.start(name, &opts, &mut || {}, &mut |_| {}) {
        Ok(out) => StartResult::Ok(pick(
            lang,
            format!("已启动 {name}（PID {}）", out.supervisor_pid),
            format!("started {name} (PID {})", out.supervisor_pid),
        )),
        Err(LifecycleError::EulaRequired) => StartResult::EulaRequired,
        Err(err) => StartResult::Err(err.to_string()),
    }
}

/// 停止
pub(super) fn run_stop(mc: &Mcsup, name: &str, lang: Lang) -> Result<String, String> {
    let spec = StopSpec {
        grace: Duration::from_secs(30),
        force: false,
    };
    mc.lifecycle
        .stop(name, spec)
        .map(|_| pick(lang, format!("已停止 {name}"), format!("stopped {name}")))
        .map_err(|err| err.to_string())
}

/// 重启：先停再启动
pub(super) fn run_restart(
    mc: &Mcsup,
    exe: &Path,
    name: &str,
    lang: Lang,
) -> Result<String, String> {
    run_stop(mc, name, lang)?;
    match run_start(mc, exe, name, false, lang) {
        StartResult::Ok(msg) => Ok(msg),
        StartResult::EulaRequired => Err(pick(
            lang,
            "未同意 Mojang EULA",
            "Mojang EULA is not accepted",
        )),
        StartResult::Err(err) => Err(err),
    }
}
