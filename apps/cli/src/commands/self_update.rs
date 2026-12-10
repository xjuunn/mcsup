//! `mcsup update`：检查并升级自身到最新 Release

use crate::bootstrap;
use crate::i18n::pick;
use crate::output::{OutputFormat, Printer};
use crate::progress::{BarSink, TaskSpinner};
use anyhow::Result;
use mcsup::protocol::cli::UpdateInfoJson;
use mcsup::service::UpdateOutcome;

pub(crate) async fn run(check: bool, json: bool, printer: Printer) -> Result<()> {
    let printer = if json {
        printer.with_format(OutputFormat::Json)
    } else {
        printer
    };
    let lang = printer.lang();
    let service = bootstrap::open_self_update_service()?;

    let spinner = TaskSpinner::new(
        pick(lang, "检查更新", "checking for updates"),
        printer.is_human(),
    );
    let sink = BarSink::new(
        spinner.handle(),
        pick(lang, "下载 mcsup", "downloading mcsup"),
    );
    let outcome = service.run(check, Some(&sink)).await?;
    spinner.finish();

    render(outcome, printer)
}

fn render(outcome: UpdateOutcome, printer: Printer) -> Result<()> {
    let lang = printer.lang();
    match outcome {
        UpdateOutcome::UpToDate { current } => {
            let human = pick(
                lang,
                format!("已是最新版本 {current}"),
                format!("already up to date ({current})"),
            );
            let payload = UpdateInfoJson {
                current: &current,
                update_available: false,
                latest: None,
                asset: None,
                url: None,
                updated: false,
            };
            printer.print_outcome(&human, &payload)
        }
        UpdateOutcome::Available {
            current,
            latest,
            asset,
            url,
        } => {
            let human = pick(
                lang,
                format!("发现新版本 {latest}（当前 {current}）\n运行 `mcsup update` 升级"),
                format!(
                    "new version {latest} available (current {current})\nrun `mcsup update` to upgrade"
                ),
            );
            let payload = UpdateInfoJson {
                current: &current,
                update_available: true,
                latest: Some(&latest),
                asset: Some(&asset),
                url: Some(&url),
                updated: false,
            };
            printer.print_outcome(&human, &payload)
        }
        UpdateOutcome::Updated { from, to, .. } => {
            let human = pick(
                lang,
                format!("已从 {from} 升级到 {to}"),
                format!("updated from {from} to {to}"),
            );
            let payload = UpdateInfoJson {
                current: &to,
                update_available: false,
                latest: Some(&to),
                asset: None,
                url: None,
                updated: true,
            };
            printer.print_outcome(&human, &payload)
        }
    }
}
