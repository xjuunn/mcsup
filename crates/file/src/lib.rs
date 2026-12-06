mod extract;
mod inspect;
mod nbt;

pub use extract::CommandExtractor;
pub use inspect::FileCoreInspector;

use async_trait::async_trait;
use domain::server::artifact::ChecksumAlgorithm;
use futures::{StreamExt, stream};
use port::{
    ArtifactDownloader, ByteSource, CancellationToken, DownloadError, DownloadRequest,
    DownloadedArtifact, ProgressSink, RangeSource, RemoteStat, SourceError,
};
use sha1::{Digest, Sha1};
use sha2::Sha256;
use std::collections::HashSet;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::io::{AsyncSeekExt, AsyncWriteExt};
use tokio::sync::Semaphore;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tokio::time::Instant;
use url::Url;

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(600);
/// 分段并发上限
///
/// 实测跨境 CDN 对**单条连接**限速在约 20–45 KiB/s，且极不稳定（p10 约
/// 13 KiB/s、p50 约 38、p90 约 44，偶发停滞）；聚合吞吐≈在途连接数×单连接
/// 速率，直到单节点约 15 MiB/s 的容量。单个大文件（如 `.mrpack`）是「取回
/// 整合包」一步的唯一事务，段并发就是它全部的加速手段。实测 192 MiB 单文件：
/// 128 并发约 1.2 MB/s，256 并发约 5–7 MB/s，384 并发反降至 2.4 MB/s——256 是
/// 单 IP 的饱和拐点。
const SEGMENT_CONCURRENCY: usize = 256;
/// 切片数相对并发度的富余倍数
///
/// 切片数与并发度相等时，先跑完的切片不会被补位：在途连接数一路
/// 256 → 255 → … → 1 衰减，聚合吞吐随之衰减，观感就是「越下越慢」。留几轮
/// 富余，队列里始终有活可派，吞吐才能持平到收尾。32 轮可覆盖到 2 GiB 的整合包
/// 仍按上限切；更大文件才合并成更粗的片。
const SEGMENT_WAVES: usize = 32;
/// 单个分段的目标上限
///
/// 现状（1 MiB 段）的问题是：192 MiB 只切出 192 段，仅够覆盖 128 并发不到
/// 1.5 轮，在途连接数很快跌破并发度、尾部塌到个位数，平均吞吐掉到 1.2 MB/s。
/// 把上限降到 256 KiB 后同样的文件切出 768 段，在途连接数全程贴近并发度，同一
/// 链路实测 5–7 MB/s（约 4–5 倍），批量清单也从 1.5 MB/s 提到约 3 MB/s。
/// 再往下切（64 KiB）反而变慢：请求数成倍上升，建连/首字节开销摊到更少字节上。
const SEGMENT_MIN_BYTES: u64 = 256 * 1024;
/// 小文件的目标分片数
///
/// 批量按体积降序下发（LPT），最后启动的是最小的一批文件；它们如果只能单流，
/// 单连接约 20–45 KiB/s，整批收尾就会从「秒级」拖成几十秒。按 1/32 切后小文件
/// 也至少摊到数条连接，收尾时间不再与文件大小绑定；1/32 比 1/8 更细，是为了让
/// 尾部的中小文件也能把在途连接数顶在并发度上，而不是收尾时塌成几条慢连接。
const SEGMENT_TARGET_SPLIT: u64 = 32;
/// 分片下限
///
/// 32 KiB：分段阈值已降到 64 KiB，若下限仍是 64 KiB，则 64–128 KiB 的文件会被
/// `clamp` 并成一片、又退回单流，恰好把阈值下调想救的这一档漏掉。降到 32 KiB
/// 让它们至少摊成两片、各占一条连接。再往下（16 KiB）请求数成倍上升、建连
/// （跨境一次握手约 1 秒）摊到更少字节上反而更慢——实测同一批 16 KiB 段明显慢于
/// 32 KiB 段。
const SEGMENT_FLOOR_BYTES: u64 = 32 * 1024;
/// 整体小于该大小直接单流
///
/// 64 KiB：整包下载的**尾部卡死**就出在这一档。低于分段阈值的文件只能单流，
/// 而批量并发（缺省 24）就是它们**总连接数**的上限——256 的在途预算里有两百
/// 多条名额闲置。跨境单连接被压到约 12 KiB/s、还频繁整段停滞时，聚合吞吐就被
/// 钉在 `24 × 单连接速率 ≈ 90 KB/s`，24 条连接同时静默时进度条整段冻住（用户
/// 实测 370 MB / 91.77 KB/s 卡死即此：91.77/1024 ≈ 24×3.8 KiB/s）。
///
/// 把这一档也分段，同一个文件的若干片各占一条连接，在途总数才顶得到 256、
/// 逼近链路容量；看门狗（[`SEGMENT_STALL_TIMEOUT`] / [`SEGMENT_MIN_RATE`]）
/// 也才开始对这些文件生效，停滞几条能被掐断换连、不会整批冻住。实测真实整合
/// 包里 64 KiB–2 MiB 的尾部一批：单流 127 KiB/s、最长 25 s 无进展；分段后
/// 491–545 KiB/s、最长仅 3 s（约 4 倍，且不再有「卡死」）。
///
/// 不再往下（16 KiB）是因为请求数成倍上升、建连摊到更少字节上反而更慢；几十 KiB
/// 的文件多一次 HEAD + 若干建连，秒级完成，收益抵不过开销。配合分片下限降到
/// 32 KiB，64–128 KiB 这一档也能摊成两片而不是被并成单流。
const MIN_SEGMENTED_SIZE: u64 = 64 * 1024;
/// 段停滞的重试次数（含首次）
///
/// 只对**零进展**的停滞计数：看门狗掐断一条慢连接后从断点续传剩余区间，只要
/// 每次都有字节落盘就不算「重试」，否则一个 256 KiB 段在 40 KiB/s 下被掐两三次
/// 就会误判为失败、连累整个文件。停滞每条都要等满 [`SEGMENT_STALL_TIMEOUT`]
/// 才判得出来、代价高，所以预算压得小。
const SEGMENT_STALL_ATTEMPTS: u32 = 3;
/// 段建连/读取类失败的重试次数（含首次）
///
/// 与停滞分开始计数：建连被拒、TLS 握手中断、连接重置这类**零进展**的可重试
/// 失败单次成本极低（快速失败）。跨境 CDN 在高频建连时会周期性丢弃新握手——
/// 实测 192 MiB 单文件跑到约三分之二处连续出现 `tls handshake eof`。这类失败
/// 换一次退避重试几乎总能恢复；若沿用停滞那个 3 次预算，一次瞬时风暴就会让某
/// 一段先耗尽、`stop.cancel()` 把整个文件一起取消（旧实现正是因此在 133 MiB
/// 处整体中止，而对照组 Python 在同样的 768 次握手量下 0 错误跑完）。给足预算
/// 后单段能扛过整段握手风暴，不必让整文件重下。
const SEGMENT_CONNECT_ATTEMPTS: u32 = 10;
/// 重发延迟（指数退避的起点）
const SEGMENT_RETRY_DELAY: Duration = Duration::from_millis(250);
/// 指数退避的上限
///
/// 建连失败若不留退避会连发成握手风暴：延迟从 [`SEGMENT_RETRY_DELAY`] 起按 2
/// 的幂增长，封顶该值——既让瞬时风暴过去，又不至于在源头彻底不可达时把整段
/// 停摆太久。
const SEGMENT_BACKOFF_CAP: Duration = Duration::from_secs(4);
/// 慢连接看门狗的停顿时限
///
/// 单连接被限速时偶发「几十秒不动」的停滞。一条停滞的连接会一直占着在途名额
/// 却零吞吐，把整个文件的收尾拖成一条慢连接的爬行。超过该间隔没有新字节进账
/// 就掐断这一路、从断点续传剩余区间（不丢已写的字节，不重下一整段）。
const SEGMENT_STALL_TIMEOUT: Duration = Duration::from_secs(6);
/// 慢连接看门狗的速率下限
///
/// 一条连接在 [`SEGMENT_RATE_WARMUP`] 之后的平均速率低于此值，就判定它慢到
/// 不值得继续占用名额，掐断后从断点换一条连接续传。20–45 KiB/s 是正常区间，
/// 16 KiB/s 只掐掉明显掉队的（实测把 192 MiB 单文件从 89 s 压到 30 s）。
const SEGMENT_MIN_RATE: u64 = 16 * 1024;
/// 速率判定的预热期：刚建连的慢启动、首字节延迟不计入，避免误杀
const SEGMENT_RATE_WARMUP: Duration = Duration::from_secs(5);
/// 单段最多重开连接的次数（安全阀）
///
/// 看门狗掐断后从断点续传，每次都有进展就不算失败——但也得有个上限，否则一个
/// 极端病态的来源（每次只吐一个字节就停滞）会让单段永远续下去。正常 256 KiB
/// 段在 16 KiB/s 下限下三五次即可跑完，留到 1024 次足够宽裕。
const SEGMENT_RESUME_LIMIT: u32 = 1024;
/// 取消标志的轮询粒度
const CANCEL_POLL: Duration = Duration::from_millis(25);
/// 批量下载未指定并发时的默认值
///
/// 与单文件内分段并发（[`SEGMENT_CONCURRENCY`]）是两层：批量并行让多个小文件
/// 同时在途，分段并行让单个大文件跑满一条链路。两者按场景各自生效，不叠加。
///
/// 低于 [`MIN_SEGMENTED_SIZE`] 的小文件只有单流，批量里的吞吐完全由这个并发数
/// 决定；阈值降到 64 KiB 后这一档只剩零头（清单里绝大多数文件都已分段，由
/// 分段并发与在途上限覆盖），24 路是给真正取不到范围能力的来源留的退路。
const BATCH_CONCURRENCY: usize = 24;
/// 文件级重试的最多尝试次数（含首次）
///
/// 清单类批量下载动辄数百个请求，瞬态 5xx / 连接重置必然出现；整批因此报废
/// 重来代价极高，值得给每个文件几次机会
const FILE_MAX_ATTEMPTS: u32 = 3;
/// 单文件 `download()` 自身的最多尝试次数（含首次）
///
/// 用于整合包 `.mrpack` 这类「一次取回、没有外层调度」的单文件事务：跨境链路
/// 上单次失败不该让调用方重下整份。与 [`FILE_MAX_ATTEMPTS`] 同量级——重试之间
/// 保留残片与段记录，第二次起从断点续传而不是从零重来。
const SINGLE_FILE_ATTEMPTS: u32 = 3;
/// 文件级重试退避基数（随尝试次数线性放大）
const FILE_RETRY_DELAY: Duration = Duration::from_millis(200);
/// 批量下载里的单文件进度换算
///
/// 每个文件独立的 `download` 回调报的是「本文件从 0 开始已传字节」，直接透传
/// 到批量进度条就是反复归零。本结构把它换算成**整批累计值**：
///
/// - `accounted` 记录本文件**历史最高**的已传字节。单文件进度不是单调的：
///   分段失败会退还该段已写字节、换镜像与「分段回退单流」都会从 0 重来。
///   只把超过高水位的部分计入，重传的字节才不会被重复累加——否则整批进度
///   会越过 100%，速度也会虚高（实测一个 88 MiB 的整合包显示到 88.9 MiB）。
/// - `cap` 是清单声明的大小。上游实际字节比声明大（清单过期）时，单个文件
///   最多计入声明大小，整批进度不越过总量；多出的部分由下载链路按校验结果
///   处置，不该由进度条表达。
struct BatchSink<'a> {
    /// 整批已完成字节（所有文件共享）
    done: Arc<AtomicU64>,
    /// 本文件已计入的历史最高字节（跨重试保留）
    accounted: Arc<AtomicU64>,
    /// 本文件最多可计入的字节（清单声明大小）
    cap: Option<u64>,
    /// 整批声明总字节
    total: Option<u64>,
    /// 上层 sink
    upstream: &'a dyn ProgressSink,
}

impl ProgressSink for BatchSink<'_> {
    fn on_progress(&self, transferred: u64, _total: Option<u64>) {
        let transferred = self.cap.map_or(transferred, |cap| transferred.min(cap));
        // 分段任务并发写同一个计数器，可能回退观测；`fetch_max` 只放行
        // 超过历史高水位的增量，退款后重传的同一段字节不会再算一遍
        let previous = self.accounted.fetch_max(transferred, Ordering::Relaxed);
        let delta = transferred.saturating_sub(previous);
        if delta == 0 {
            return;
        }
        let done = self.done.fetch_add(delta, Ordering::Relaxed) + delta;
        self.upstream.on_progress(done, self.total);
    }
}

/// 取消可打断的网络等待
///
/// [`CancellationToken`] 是原子标志、没有唤醒机制，只能轮询；而建连、跟随
/// 重定向、首字节、重试退避这些等待可能持续数百毫秒到数秒，期间网络 future
/// 不返回，循环里的取消检查就一直执行不到——Ctrl-C 后观感是「下载又继续了
/// 一秒」。把网络 future 与 [`wait_cancelled`] 竞争，取消在轮询粒度内立即
/// 生效，并丢弃进行中的请求（连接随之中止）。
///
/// `cancel` 是令牌列表：用户取消（Ctrl-C）与分段停止令牌都需要能打断等待，
/// 任一置位即返回 [`DownloadError::Cancelled`]。
async fn until_cancelled<T>(
    future: impl Future<Output = T>,
    cancel: &[&CancellationToken],
) -> Result<T, DownloadError> {
    tokio::select! {
        biased;
        () = wait_cancelled(cancel) => Err(DownloadError::Cancelled),
        value = future => Ok(value),
    }
}

/// 轮询到任一令牌被置位为止
async fn wait_cancelled(cancel: &[&CancellationToken]) {
    while !cancel.iter().any(|token| token.is_cancelled()) {
        tokio::time::sleep(CANCEL_POLL).await;
    }
}

/// 下载的传输算法
///
/// 选择规则集在 [`FileDownloader::plan`]; 将来新增算法，只需要扩展本枚举
enum TransferPlan {
    /// 单流顺序写入；`total` 是探测到的总字节数，仅用于进度总长
    Single { total: Option<u64> },
    /// 分段并发写入
    Segmented {
        range: Arc<dyn RangeSource>,
        stat: RemoteStat,
    },
}

/// 一个分段任务的全部输入
struct SegmentTask {
    range_source: Arc<dyn RangeSource>,
    location: Url,
    temp_path: PathBuf,
    bounds: RangeInclusive<u64>,
    /// 分段并发闸门：切片数多于并发度，多余的排在这里等前一片跑完补位
    gate: Arc<Semaphore>,
    /// 全局在途许可；`None` 表示不限（见 [`FileDownloader::with_inflight_limit`]）
    inflight: Option<Arc<Semaphore>>,
    /// 本段在 [`plan_segments`] 结果里的下标，写完时报给编排侧记账
    index: usize,
}

/// 编排 future 被丢弃时通知分段任务尽快退出
struct StopOnDrop(CancellationToken);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

/// 基于 [`ByteSource`] 的下载器
pub struct FileDownloader {
    source: Arc<dyn ByteSource>,
    range: Option<Arc<dyn RangeSource>>,
    timeout: Duration,
    /// 全部在途连接的上限（批量并行 × 分段并行 × 重试都在它之下）
    ///
    /// 两层并发各自有界，乘起来没有界：24 个文件各分 128 段就会想抽 3072 条连接，
    /// 超过多数家庭带宽与上游的连接上限，反而让每条约到的速率更低。
    /// `None` 表示不限，保持注入自定义来源时的既有行为。
    inflight: Option<Arc<Semaphore>>,
}

impl std::fmt::Debug for FileDownloader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FileDownloader")
            .field("timeout", &self.timeout)
            .field(
                "inflight_limit",
                &self
                    .inflight
                    .as_ref()
                    .map(|semaphore| semaphore.available_permits()),
            )
            .finish_non_exhaustive()
    }
}

impl FileDownloader {
    /// 构建下载器
    #[must_use]
    pub fn new(source: Arc<dyn ByteSource>) -> Self {
        Self {
            source,
            range: None,
            timeout: DEFAULT_TIMEOUT,
            inflight: None,
        }
    }

    /// 构建下载器
    #[must_use]
    pub fn with_timeout(source: Arc<dyn ByteSource>, timeout: Duration) -> Self {
        Self {
            source,
            range: None,
            timeout,
            inflight: None,
        }
    }

    /// 限制全部在途连接数
    ///
    /// 与批量并发、分段并发是三个独立维度：那两个决定「排多少条队」，
    /// 这个决定「同时放几条真的出去」。`0` 视为不限——配置层已经挡掉了 0，
    /// 真传进来时按不限处理比让下载永久阻塞安全。
    #[must_use]
    pub fn with_inflight_limit(mut self, limit: usize) -> Self {
        self.inflight = (limit > 0).then(|| Arc::new(Semaphore::new(limit)));
        self
    }

    /// 注入按字节范围读取的能力
    ///
    /// 注入后大文件将分段并发下载；上游不支持范围或者探测失败时自动回退单流
    #[must_use]
    pub fn with_range_source(mut self, range: Arc<dyn RangeSource>) -> Self {
        self.range = Some(range);
        self
    }

    /// 依据来源能力与文件大小选择透传算法
    ///
    /// 以下任一条件成立即回退单流：未注入范围能力、元信息探测失败、上游未声明范围支持、
    /// 对象小于 [`MIN_SEGMENTED_SIZE`]、声明大小与元信息不一致。回退只损失分段加速，
    /// 不影响正确性，因此探测失败不额外记录日志。
    ///
    /// 探测等待可被打断：取消发生在探测期间时直接返回错误，不退化成单流
    /// （退化会再发起一次注定被取消的建连）
    async fn plan(
        &self,
        request: &DownloadRequest,
        cancel: &CancellationToken,
    ) -> Result<TransferPlan, DownloadError> {
        // 未注入范围能力或探测失败：总长退化为调用方声明的大小
        let Some(range) = self.range.clone() else {
            return Ok(TransferPlan::Single {
                total: request.expected_size,
            });
        };
        // 已知大小且低于分段阈值：不探测直接单流。低于 64 KiB 的零头文件多为配置
        // 与小的资源，为它们各发一次 HEAD 只是纯往返；大小已知时「会不会分段」已可
        // 判定，单流本来也不需要范围能力，省下这一跳没有正确性风险。
        if request
            .expected_size
            .is_some_and(|size| size < MIN_SEGMENTED_SIZE)
        {
            return Ok(TransferPlan::Single {
                total: request.expected_size,
            });
        }
        let Ok(stat) = until_cancelled(range.stat(&request.location), &[cancel]).await? else {
            return Ok(TransferPlan::Single {
                total: request.expected_size,
            });
        };
        // 探测到的总长比 expected_size 可靠（多数源不声明大小），进度总长优先用它
        let known = Some(stat.size);
        if !stat.supports_range || stat.size < MIN_SEGMENTED_SIZE {
            return Ok(TransferPlan::Single { total: known });
        }
        if request
            .expected_size
            .is_some_and(|expected| expected != stat.size)
        {
            return Ok(TransferPlan::Single { total: known });
        }
        Ok(TransferPlan::Segmented { range, stat })
    }

    async fn transfer(
        &self,
        temp_path: &Path,
        request: &DownloadRequest,
        progress: Option<&dyn ProgressSink>,
        cancel: &CancellationToken,
    ) -> Result<u64, DownloadError> {
        match self.plan(request, cancel).await? {
            TransferPlan::Single { total } => {
                self.transfer_single(temp_path, request, total, progress, cancel)
                    .await
            }
            TransferPlan::Segmented { range, stat } => {
                self.transfer_segmented(range, stat, temp_path, request, progress, cancel)
                    .await
            }
        }
    }

    /// 单流顺序写入
    ///
    /// `total` 是调用方（[`Self::plan`]）探测到的总字节数，用于进度条总长；
    /// 未知时进度回显退化为 spinner + 已传字节
    async fn transfer_single(
        &self,
        temp_path: &Path,
        request: &DownloadRequest,
        total: Option<u64>,
        progress: Option<&dyn ProgressSink>,
        cancel: &CancellationToken,
    ) -> Result<u64, DownloadError> {
        // 拿在途许可也要可打断：排队等到一半用户按了 Ctrl-C 不能继续等。
        // 丢弃挂起的 `acquire_owned` future 时，tokio 会把许可释放回信号量，
        // 不会被已离开的等待者吞掉（`cancelled_inflight_wait_keeps_permits`
        // 锁住这一点）。
        let _permit = match self.inflight.as_ref() {
            Some(semaphore) => Some(
                until_cancelled(Arc::clone(semaphore).acquire_owned(), &[cancel])
                    .await
                    .map_err(|_| DownloadError::Cancelled)?
                    .map_err(|_| DownloadError::Cancelled)?,
            ),
            None => None,
        };
        // 建连 / 跟随重定向 / 响应头都在这里等待，取消必须能打断它
        let mut reader = until_cancelled(self.source.open(&request.location), &[cancel]).await??;
        let mut file = tokio::fs::File::create(temp_path)
            .await
            .map_err(DownloadError::Io)?;
        let mut hasher = match request.expected.as_ref() {
            Some(checksum) => Some(Hasher::new(checksum.algorithm())?),
            None => None,
        };
        let mut transferred: u64 = 0;
        loop {
            // 等字节同样可打断：服务端停顿时 Ctrl-C 不能等到读超时才生效
            let Some(chunk) = until_cancelled(reader.next_chunk(), &[cancel]).await?? else {
                break;
            };
            if let Some(hasher) = hasher.as_mut() {
                hasher.update(&chunk);
            }
            file.write_all(&chunk).await.map_err(DownloadError::Io)?;
            transferred += chunk.len() as u64;
            if let Some(sink) = progress {
                sink.on_progress(transferred, total);
            }
        }
        file.flush().await.map_err(DownloadError::Io)?;
        file.sync_all().await.map_err(DownloadError::Io)?;
        verify(request, hasher, transferred)?;
        Ok(transferred)
    }

    async fn transfer_segmented(
        &self,
        range: Arc<dyn RangeSource>,
        stat: RemoteStat,
        temp_path: &Path,
        request: &DownloadRequest,
        progress: Option<&dyn ProgressSink>,
        cancel: &CancellationToken,
    ) -> Result<u64, DownloadError> {
        let total = stat.size;
        let bounds_list = plan_segments(total);
        let marks_path = marks_path_for(temp_path);
        // 来源指纹：残片只有在同一上游时才可信续传。跨上游重试时 `download`
        // 会先清掉残片，这里再以来源作记录头，避免「同尺寸不同内容」被误续。
        let origin = request.location.host_str().unwrap_or("unknown").to_owned();
        let done =
            prepare_partial(temp_path, &marks_path, total, bounds_list.len(), &origin).await?;

        let stop = CancellationToken::new();
        let _stop_guard = StopOnDrop(stop.clone());
        let transferred = Arc::new(AtomicU64::new(0));
        // 已完成的段先把字节记进进度，否则续传时进度条会从 0 重来一遍
        for index in &done {
            if let Some(bounds) = bounds_list.get(*index) {
                transferred.fetch_add(bounds.end() - bounds.start() + 1, Ordering::Relaxed);
            }
        }
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<Option<usize>>();
        let gate = Arc::new(Semaphore::new(SEGMENT_CONCURRENCY));
        let mut handles = Vec::with_capacity(bounds_list.len() - done.len());
        for (index, bounds) in bounds_list.iter().enumerate() {
            if done.contains(&index) {
                continue;
            }
            let task = SegmentTask {
                range_source: range.clone(),
                location: request.location.clone(),
                temp_path: temp_path.to_path_buf(),
                bounds: bounds.clone(),
                gate: gate.clone(),
                inflight: self.inflight.clone(),
                index,
            };
            handles.push(tokio::spawn(run_segment(
                task,
                transferred.clone(),
                tx.clone(),
                cancel.clone(),
                stop.clone(),
            )));
        }
        drop(tx);

        let progress_total = request.expected_size.or(Some(stat.size));
        record_segments(
            rx,
            &marks_path,
            done.is_empty(),
            bounds_list.len(),
            &origin,
            &transferred,
            progress_total,
            progress,
        )
        .await?;
        let mut cancelled = false;
        let mut failure: Option<DownloadError> = None;
        for handle in handles {
            match handle.await {
                Err(err) => return Err(DownloadError::Io(std::io::Error::other(err))),
                Ok(Ok(())) => {}
                Ok(Err(DownloadError::Cancelled)) => cancelled = true,
                Ok(Err(err)) => {
                    if failure.is_none() {
                        failure = Some(err);
                    }
                }
            }
        }
        if cancel.is_cancelled() {
            return Err(DownloadError::Cancelled);
        }
        if let Some(err) = failure {
            // 3 类状态码说明「问题不在数据本身，而在传输方式」：
            // - `200`：上游忽略了 Range，整段回传
            // - `416`：大小探测与实际不符，区间越界
            // - `404`：入口主机只对不带 Range 的请求重定向/放行，带 Range 一律
            //   拒绝（实测 `edge.forgecdn.net`）。上游 `HttpByteSource` 会先尝试
            //   改发落点；落点也不支持时单流同样能取到完整内容，退化为单流即可。
            if matches!(
                err,
                DownloadError::Source(SourceError::Status {
                    status: 200 | 404 | 416
                })
            ) {
                return self
                    .transfer_single(temp_path, request, Some(stat.size), progress, cancel)
                    .await;
            }
            return Err(err);
        }
        if cancelled {
            return Err(DownloadError::Cancelled);
        }
        let transferred = transferred.load(Ordering::Relaxed);
        sync_quiet(temp_path).await?;
        let hasher = match request.expected.as_ref() {
            Some(checksum) => Some(hash_file(temp_path, checksum.algorithm()).await?),
            None => None,
        };
        verify(request, hasher, transferred)?;
        Ok(transferred)
    }
}

#[async_trait]
impl ArtifactDownloader for FileDownloader {
    /// 单文件下载：带瞬态重试
    ///
    /// `.mrpack` 这类单文件事务没有外层调度，失败一次就得由调用方整份重下。
    /// 这里对 [`DownloadError::retryable`] 的失败重试 `SINGLE_FILE_ATTEMPTS` 次，
    /// 且**保留残片与段记录**——第二次起从断点续传，而不是从零再来一遍。重试
    /// 之间的退避随尝试次数线性放大，可被取消打断。
    ///
    /// 候选地址（镜像）、换源、校验与残片策略见 `FileDownloader::download_once`。
    async fn download(
        &self,
        request: &DownloadRequest,
        progress: Option<&dyn ProgressSink>,
        cancel: &CancellationToken,
    ) -> Result<DownloadedArtifact, DownloadError> {
        let mut attempt = 1_u32;
        loop {
            match self.download_once(request, progress, cancel).await {
                Ok(artifact) => return Ok(artifact),
                Err(err)
                    if err.retryable()
                        && attempt < SINGLE_FILE_ATTEMPTS
                        && !cancel.is_cancelled() =>
                {
                    until_cancelled(tokio::time::sleep(FILE_RETRY_DELAY * attempt), &[cancel])
                        .await
                        .map_err(|_| DownloadError::Cancelled)?;
                    attempt += 1;
                }
                Err(err) => return Err(err),
            }
        }
    }

    /// 批量下载：有界并发 + 整批进度 + 单文件瞬态重试
    ///
    /// 四件事叠加起来才谈得上「快」：
    ///
    /// 1. **并发**：批量里的文件彼此独立，串行时链路大部分时间在等首字节；
    ///    有界并发让多个文件的重叠等待段并起来，聚合吞吐成倍提升
    /// 2. **整批进度**：`BatchSink` 把每个文件的从零进度换算成整批累计值，
    ///    进度条一条线走到底，不再被单个文件的完成反复归零
    /// 3. **文件级瞬态重试**：批量动辄数百请求，偶发 5xx / 连接重置不该毁掉整批；
    ///    只对 [`DownloadError::retryable`] 的失败重试，校验失败与取消不重试
    /// 4. **串行收尾重试**：并发本身可能招致 CDN 的握手风暴，第一段仍失败的可
    ///    重试项降到并发 1 再下一次。这一步复用同一份 `done` / `accounted`
    ///    高水位账本，续传与重传的字节不重复计数，进度连续不回退、不跳变
    ///
    /// 结果顺序与入参一致，某个文件彻底失败不影响其余文件继续下载。
    async fn download_many(
        &self,
        requests: &[DownloadRequest],
        concurrency: usize,
        progress: Option<&dyn ProgressSink>,
        cancel: &CancellationToken,
    ) -> Vec<Result<DownloadedArtifact, DownloadError>> {
        let total: u64 = requests.iter().filter_map(|r| r.expected_size).sum();
        let all_known = requests.iter().all(|r| r.expected_size.is_some());
        let total = all_known.then_some(total);
        let done = Arc::new(AtomicU64::new(0));
        if let Some(sink) = progress {
            sink.on_progress(0, total);
        }
        // 并发为 0 时取默认值：调用方只想「并行」而不关心具体路数
        let concurrency = if concurrency == 0 {
            BATCH_CONCURRENCY
        } else {
            concurrency
        }
        .min(requests.len().max(1));

        // 每个文件一份高水位账本：并发阶段与串行重试阶段共用同一份，
        // 续传重传的字节才不会被重复计入整批进度
        let accounted: Vec<Arc<AtomicU64>> = requests
            .iter()
            .map(|_| Arc::new(AtomicU64::new(0)))
            .collect();

        // 先把每个文件的 future 实体化到 Vec，再交给 stream：
        // 直接在 `stream::iter(iter.map(..))` 里构造会让闭包绑定到某一个具体
        // 生命周期，`buffer_unordered` 要求它对任意生命周期成立，编译器会报
        // 「FnOnce is not general enough」。收集到 Vec 后生命周期在构建时即固定。
        let pending: Vec<_> = requests
            .iter()
            .enumerate()
            .map(|(index, request)| {
                let done = Arc::clone(&done);
                let accounted = Arc::clone(&accounted[index]);
                async move {
                    let ctx = BatchContext {
                        done: &done,
                        total,
                        progress,
                        cancel,
                    };
                    let outcome = self
                        .download_with_retry(request, &accounted, FILE_MAX_ATTEMPTS, &ctx)
                        .await;
                    (index, outcome)
                }
            })
            .collect();

        let mut outcomes: Vec<(usize, Result<DownloadedArtifact, DownloadError>)> =
            stream::iter(pending)
                .buffer_unordered(concurrency)
                .collect()
                .await;

        // 并发完成顺序是乱的，按入参下标归位，保证结果与调用方预期一一对应
        outcomes.sort_by_key(|(index, _)| *index);
        let mut results: Vec<Result<DownloadedArtifact, DownloadError>> =
            outcomes.into_iter().map(|(_, outcome)| outcome).collect();

        // 第二段：并发阶段的瞬态失败降到并发 1，逐文件再下一次。
        //
        // 跨境 CDN 在大量并发握手时容易重置连接，把同时在途的文件数降到 1 才
        // 避得开握手风暴——并发正是失败的原因。这里复用第一段的 `done` 与每文件
        // 的 `accounted` 高水位：下载器报告的是本文件累计已传字节（分段续传时含
        // 已写前缀），高水位只放行超出部分，已计入的字节不再重算，进度条接着往
        // 上走而不是静默后一次跳满。串行重试仍失败即真实故障，原样返回、不跳过。
        for (index, outcome) in results.iter_mut().enumerate() {
            if outcome.is_ok() || cancel.is_cancelled() {
                continue;
            }
            let retryable = outcome.as_ref().err().is_some_and(DownloadError::retryable);
            if !retryable {
                continue;
            }
            let accounted = Arc::clone(&accounted[index]);
            let ctx = BatchContext {
                done: &done,
                total,
                progress,
                cancel,
            };
            *outcome = self
                .download_with_retry(&requests[index], &accounted, 1, &ctx)
                .await;
        }

        results
    }
}

impl FileDownloader {
    /// 单次尝试：按候选地址依次尝试，全部失败才报错
    ///
    /// 候选语义见 [`DownloadRequest::mirrors`]：同一内容的多个入口，校验和与
    /// 大小对全部候选成立，因此换源不放宽正确性判定。
    ///
    /// 换源时的取舍：
    ///
    /// - **丢弃残片与段记录**。残片是上一个主机给的前缀，换主机后无法保证
    ///   逐字节一致（镜像回源滞后、分块边界不同都会让同一段字节不同）；
    ///   留着续传等于把两个来源的字节拼成一个文件，最后只能靠整体校验兜底，
    ///   而那时已经白传了一整遍。
    /// - **本地错误不换源**。`Io` 与 `UnsupportedAlgorithm` 是本机的问题，
    ///   换个远端不会变好，直接返回。
    /// - **校验失败优先上报**。若某个候选下完了但校验对不上，说明清单哈希
    ///   可能过期，这个信号比「连接失败」有价值得多，不能被后面的传输错误
    ///   覆盖——上层（整合包）正是凭它去回源确认权威哈希。
    /// - **瞬态失败保留残片**。网络类失败（可重试）时残片与段记录留着，供上层
    ///   重试或下次同目标重跑续传；只有校验/大小不符才判定残片不可用而清掉。
    async fn download_once(
        &self,
        request: &DownloadRequest,
        progress: Option<&dyn ProgressSink>,
        cancel: &CancellationToken,
    ) -> Result<DownloadedArtifact, DownloadError> {
        if cancel.is_cancelled() {
            return Err(DownloadError::Cancelled);
        }
        let destination = request.destination.clone();
        let parent = destination
            .parent()
            .filter(|dir| !dir.as_os_str().is_empty())
            .ok_or_else(|| invalid_input("destination has no parent directory"))?;
        tokio::fs::create_dir_all(&parent)
            .await
            .map_err(DownloadError::Io)?;
        let temp_path = temp_path_for(&destination, request.expected_size);
        let marks_path = marks_path_for(&temp_path);

        // 校验失败单独记：它比传输失败更能说明发生了什么
        let mut mismatch: Option<DownloadError> = None;
        // 主地址的错误：候选全灭时以它为准，因为那是「选中的源」给出的答复
        let mut primary: Option<DownloadError> = None;
        let mut last: Option<DownloadError> = None;

        for (index, location) in request.candidates().enumerate() {
            if index > 0 {
                if cancel.is_cancelled() {
                    return Err(DownloadError::Cancelled);
                }
                // 换源：上一个主机的残片不能与这一轮的字节拼接
                remove_quietly(&temp_path).await;
                remove_quietly(&marks_path).await;
            }
            let attempt = DownloadRequest {
                location: location.clone(),
                ..request.clone()
            };
            let outcome = tokio::time::timeout(
                self.timeout,
                self.transfer(&temp_path, &attempt, progress, cancel),
            )
            .await;
            let size = match outcome {
                Ok(Ok(size)) => size,
                Ok(Err(err)) => {
                    // 取消与本地错误终止整次下载，换源没有意义
                    if matches!(err, DownloadError::Cancelled)
                        || matches!(err, DownloadError::Io(_))
                        || matches!(err, DownloadError::UnsupportedAlgorithm)
                    {
                        return Err(err);
                    }
                    discard_if_unusable(&temp_path, &marks_path, &err).await;
                    if discards_partial(&err) {
                        if mismatch.is_none() {
                            mismatch = Some(err);
                        }
                    } else if index == 0 {
                        primary = Some(err);
                    } else {
                        last = Some(err);
                    }
                    continue;
                }
                Err(_elapsed) => {
                    // 超时是可重试的瞬态失败，残片留着供下一轮续传
                    if index == 0 {
                        primary = Some(DownloadError::Timeout);
                    } else {
                        last = Some(DownloadError::Timeout);
                    }
                    continue;
                }
            };
            if let Err(err) = tokio::fs::rename(&temp_path, &destination).await {
                remove_quietly(&temp_path).await;
                remove_quietly(&marks_path).await;
                return Err(DownloadError::Io(err));
            }
            // 落盘成功，段记录随之作废；留着会让下一次同目标的下载误以为已经写完
            remove_quietly(&marks_path).await;
            return Ok(DownloadedArtifact {
                path: destination,
                size,
            });
        }

        let result = mismatch
            .or(primary)
            .or(last)
            .unwrap_or(DownloadError::Cancelled);
        // 可重试的瞬态失败保留残片：上层重试或下次同目标重跑可接着续传。
        // 校验/大小不符已在上面清掉；其余不可重试错误也清掉，避免留下无主残片。
        if !result.retryable() {
            remove_quietly(&marks_path).await;
        }
        Err(result)
    }
}

/// 批量下载跨文件共享的进度与取消上下文
///
/// 并发阶段与串行重试阶段共用同一份：`done` 是整批累计字节，进度上报与取消都从
/// 这里取，避免把同一组参数逐层透传、把 [`FileDownloader::download_with_retry`]
/// 的签名撑到难读。
struct BatchContext<'a> {
    /// 整批已完成字节（所有文件共享）
    done: &'a Arc<AtomicU64>,
    /// 整批声明总字节
    total: Option<u64>,
    /// 上层进度 sink
    progress: Option<&'a dyn ProgressSink>,
    /// 取消令牌
    cancel: &'a CancellationToken,
}

impl FileDownloader {
    /// 带瞬态重试的单文件下载
    ///
    /// 高水位账本（`ctx.done` 与 `accounted`）由批量编排持有并跨阶段复用：重试、
    /// 换镜像、分段回退都会让单文件进度从 0 重来，只按历史最高值计入才不会把同一
    /// 段字节算两遍。`accounted` 因此不在函数内新建——并发阶段与串行重试阶段共用
    /// 同一份，续传时进度才能接着往上走，而不是被重置回 0。
    async fn download_with_retry(
        &self,
        request: &DownloadRequest,
        accounted: &Arc<AtomicU64>,
        max_attempts: u32,
        ctx: &BatchContext<'_>,
    ) -> Result<DownloadedArtifact, DownloadError> {
        let mut attempt = 1_u32;
        loop {
            let batch = ctx.progress.map(|upstream| BatchSink {
                done: Arc::clone(ctx.done),
                accounted: Arc::clone(accounted),
                cap: request.expected_size,
                total: ctx.total,
                upstream,
            });
            let sink = batch.as_ref().map(|sink| sink as &dyn ProgressSink);
            match self.download_once(request, sink, ctx.cancel).await {
                Ok(artifact) => return Ok(artifact),
                Err(err)
                    if err.retryable() && attempt < max_attempts && !ctx.cancel.is_cancelled() =>
                {
                    tokio::time::sleep(FILE_RETRY_DELAY * attempt).await;
                    attempt += 1;
                }
                Err(err) => return Err(err),
            }
        }
    }
}

/// 把总量切成闭区间列表
///
/// 目标片大小是 `clamp(total / 32, 32 KiB, 256 KiB)`：大文件按 256 KiB 切，中小
/// 文件按体积的 1/32 切。核心是让**切片数远多于并发度**——某条连接跑完立刻有
/// 排队的分片补位，在途连接数才不会一路衰减到 1。实测把上限从 1 MiB 降到
/// 256 KiB 后，192 MiB 单文件从 192 段变成 768 段，平均吞吐 1.2 MB/s → 5–7 MB/s。
///
/// 片数上限是并发度的 [`SEGMENT_WAVES`] 倍：超出上限才合并，避免超大文件切出
/// 成千上万段（记录文件与请求数都要有界）。
fn plan_segments(total: u64) -> Vec<RangeInclusive<u64>> {
    if total == 0 {
        return Vec::new();
    }
    let cap = (SEGMENT_CONCURRENCY * SEGMENT_WAVES) as u64;
    let target = (total / SEGMENT_TARGET_SPLIT).clamp(SEGMENT_FLOOR_BYTES, SEGMENT_MIN_BYTES);
    let count = total.div_ceil(target).clamp(1, cap);
    let chunk = total.div_ceil(count);
    (0..count)
        .map(|index| {
            let start = index.saturating_mul(chunk);
            let end = (index + 1).saturating_mul(chunk).min(total) - 1;
            start..=end
        })
        .collect()
}

/// 一条段连接的结束方式
enum SegmentOutcome {
    /// 整段写完
    Done,
    /// 慢连接看门狗掐断；已写字节保留在 `cursor`，调用方由断点续传
    Stalled,
}

/// 单段任务
///
/// 内部是一个**断点续传循环**：从段的起点开始，每条连接以 `cursor` 为起点只
/// 请求 `cursor..=end`。看门狗掐断一条停滞/过慢的连接后，`fetch_segment` 返回
/// [`SegmentOutcome::Stalled`]，这里带着已写到的 `cursor` 重开一条连接继续，
/// **不丢已写字节、不重下整段**——这才是把「尾部一条慢连接拖垮整个文件」变成
/// 「换条连接接着跑」的关键。
///
/// [`SEGMENT_STALL_ATTEMPTS`] / [`SEGMENT_CONNECT_ATTEMPTS`] 只对**零进展**的失败
/// 计数：只要每次连接都有字节落盘，就不算一次重试；否则一个 256 KiB 段在
/// 40 KiB/s 下被看门狗掐两三次就会被误判为失败、连累整个文件。两类失败分开
/// 计数——停滞代价高、预算小，建连/读取类快速失败、预算大（见常量注释）。
async fn run_segment(
    task: SegmentTask,
    transferred: Arc<AtomicU64>,
    progress: UnboundedSender<Option<usize>>,
    cancel: CancellationToken,
    stop: CancellationToken,
) -> Result<(), DownloadError> {
    let mut cursor = *task.bounds.start();
    let mut stall_attempts = 0u32;
    let mut connect_attempts = 0u32;
    let mut connections = 0u32;
    loop {
        connections += 1;
        if connections > SEGMENT_RESUME_LIMIT {
            stop.cancel();
            return Err(DownloadError::Timeout);
        }
        let before = cursor;
        match fetch_segment(&task, &mut cursor, &transferred, &progress, &cancel, &stop).await {
            Ok(SegmentOutcome::Done) => {
                // 记账交给编排侧：并发写同一个记录文件会互相盖掉
                let _ = progress.send(Some(task.index));
                return Ok(());
            }
            Ok(SegmentOutcome::Stalled) => {
                if cursor > before {
                    // 有进展的停滞：换一条连接立即从断点续，不计失败
                    stall_attempts = 0;
                    connect_attempts = 0;
                    continue;
                }
                // 零进展的停滞（首字节迟迟不到）：当作一次失败，退避后重试
                stall_attempts += 1;
                if stall_attempts >= SEGMENT_STALL_ATTEMPTS {
                    stop.cancel();
                    return Err(DownloadError::Timeout);
                }
                segment_backoff(&task, stall_attempts, &cancel, &stop).await?;
            }
            Err(err) => {
                if !err.retryable() {
                    stop.cancel();
                    return Err(err);
                }
                if cursor > before {
                    // 连接中途断开但已有字节落盘：保留进度、立即从断点续
                    stall_attempts = 0;
                    connect_attempts = 0;
                    continue;
                }
                // 零进展的可重试失败：建连/TLS 握手/连接重置，用更大预算扛风暴
                connect_attempts += 1;
                if connect_attempts >= SEGMENT_CONNECT_ATTEMPTS {
                    stop.cancel();
                    return Err(err);
                }
                segment_backoff(&task, connect_attempts, &cancel, &stop).await?;
            }
        }
    }
}

/// 段失败后的确定性退避：按段起点与尝试次数错开，且可被取消打断
async fn segment_backoff(
    task: &SegmentTask,
    attempt: u32,
    cancel: &CancellationToken,
    stop: &CancellationToken,
) -> Result<(), DownloadError> {
    let jitter_ms = (task.bounds.start() % 200) + (u64::from(attempt) * 37 % 200);
    // 指数退避：250ms、500ms、1s、2s、4s……封顶 SEGMENT_BACKOFF_CAP
    let shift = attempt.saturating_sub(1).min(4);
    let base = SEGMENT_RETRY_DELAY * (1u32 << shift);
    let delay = base.min(SEGMENT_BACKOFF_CAP) + Duration::from_millis(jitter_ms);
    // 退避也要可打断：Ctrl-C 不等退避结束
    until_cancelled(tokio::time::sleep(delay), &[cancel, stop])
        .await
        .map_err(|_| DownloadError::Cancelled)
}

/// 从 `cursor` 起拉取一条连接到段末，带慢连接看门狗
///
/// 每读到一块就把字节写到 `cursor` 对应的文件偏移、推进 `cursor` 与进度计数。
/// 看门狗在两种情况下掐断这条连接并返回 [`SegmentOutcome::Stalled`]：
///
/// - **停滞**：超过 [`SEGMENT_STALL_TIMEOUT`] 没有新字节进账（一条卡死的连接
///   会一直占着在途名额却零吞吐）；
/// - **过慢**：建连超过 [`SEGMENT_RATE_WARMUP`] 后平均速率仍低于
///   [`SEGMENT_MIN_RATE`]（跨境 CDN 会把单连接压到几 KiB/s，换一条通常就能恢复）。
///
/// 两种掐断都不丢已写字节：`cursor` 已推进到最新位置，调用方据此续传。连接层面
/// 的错误同样带着 `cursor` 返回，由调用方决定是否从断点续。
async fn fetch_segment(
    task: &SegmentTask,
    cursor: &mut u64,
    transferred: &Arc<AtomicU64>,
    progress: &UnboundedSender<Option<usize>>,
    cancel: &CancellationToken,
    stop: &CancellationToken,
) -> Result<SegmentOutcome, DownloadError> {
    if cancel.is_cancelled() || stop.is_cancelled() {
        return Err(DownloadError::Cancelled);
    }
    let start = *task.bounds.start();
    let end = *task.bounds.end();
    let expected = end - start + 1;
    // 先排队等分段闸门，再要全局在途许可：顺序固定才不会互相堵住
    // （切片数多于并发度，绝大多数任务都停在这一步等前一片收尾）
    let _gate = until_cancelled(Arc::clone(&task.gate).acquire_owned(), &[cancel, stop])
        .await
        .map_err(|_| DownloadError::Cancelled)?
        .map_err(|_| DownloadError::Cancelled)?;
    // 拿在途许可也要可打断：排队等到一半用户按了 Ctrl-C 不能继续等。
    // 丢弃挂起的 `acquire_owned` future 时 tokio 会把许可释放回信号量，
    // 不会被已离开的等待者吞掉（见 `cancelled_inflight_wait_keeps_permits`）。
    let _permit = match task.inflight.as_ref() {
        Some(semaphore) => Some(
            until_cancelled(Arc::clone(semaphore).acquire_owned(), &[cancel, stop])
                .await
                .map_err(|_| DownloadError::Cancelled)?
                .map_err(|_| DownloadError::Cancelled)?,
        ),
        None => None,
    };
    // 只请求还没拿到的子区间（`cursor..=end`），断点续传不重下一次整段
    let range = *cursor..=end;
    // 段连接的建立也要可打断：取消发生在建连期间不等响应头
    let mut reader = until_cancelled(
        task.range_source.open_range(&task.location, range),
        &[cancel, stop],
    )
    .await??;
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .open(&task.temp_path)
        .await
        .map_err(DownloadError::Io)?;
    file.seek(std::io::SeekFrom::Start(*cursor))
        .await
        .map_err(DownloadError::Io)?;
    let conn_base = *cursor;
    let conn_start = Instant::now();
    loop {
        // 停滞看门狗：把每次读块与停顿时限竞争，超时即判停滞
        let read = tokio::time::timeout(
            SEGMENT_STALL_TIMEOUT,
            until_cancelled(reader.next_chunk(), &[cancel, stop]),
        )
        .await;
        let chunk = match read {
            Err(_elapsed) => return Ok(SegmentOutcome::Stalled),
            Ok(Err(cancelled)) => return Err(cancelled),
            Ok(Ok(Err(source))) => return Err(DownloadError::Source(source)),
            Ok(Ok(Ok(Some(chunk)))) => chunk,
            Ok(Ok(Ok(None))) => {
                // 连接自然结束：读完即完成，否则是短读
                if *cursor > end {
                    return Ok(SegmentOutcome::Done);
                }
                let got = *cursor - start;
                return Err(DownloadError::Source(SourceError::Network(Box::new(
                    std::io::Error::other(format!("short segment read: {got} of {expected}")),
                ))));
            }
        };
        file.write_all(&chunk).await.map_err(DownloadError::Io)?;
        let len = chunk.len() as u64;
        *cursor += len;
        transferred.fetch_add(len, Ordering::Relaxed);
        // `None` 只表示「有字节进账」，让编排侧刷新进度；
        // 段真正写完由 `run_segment` 发 `Some(下标)` 记账
        let _ = progress.send(None);
        // 收到段末即完成：不必再向连接要一次「没了」才知道
        if *cursor > end {
            return Ok(SegmentOutcome::Done);
        }
        // 速率看门狗：预热期之后仍明显掉队就换一条连接（整数比较，避免浮点）
        let elapsed = conn_start.elapsed();
        if elapsed >= SEGMENT_RATE_WARMUP {
            let conn_bytes = u128::from(*cursor - conn_base);
            let elapsed_ms = elapsed.as_millis();
            if conn_bytes * 1000 < u128::from(SEGMENT_MIN_RATE) * elapsed_ms {
                return Ok(SegmentOutcome::Stalled);
            }
        }
    }
}

async fn hash_file(path: &Path, algorithm: ChecksumAlgorithm) -> Result<Hasher, DownloadError> {
    use tokio::io::AsyncReadExt;
    let mut hasher = Hasher::new(algorithm)?;
    let mut file = tokio::fs::File::open(path)
        .await
        .map_err(DownloadError::Io)?;
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).await.map_err(DownloadError::Io)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher)
}

async fn sync_quiet(path: &Path) -> Result<(), DownloadError> {
    let file = tokio::fs::OpenOptions::new()
        .write(true)
        .open(path)
        .await
        .map_err(DownloadError::Io)?;
    file.sync_all().await.map_err(DownloadError::Io)
}

fn verify(
    request: &DownloadRequest,
    hasher: Option<Hasher>,
    transferred: u64,
) -> Result<(), DownloadError> {
    if let (Some(expected), Some(hasher)) = (request.expected.as_ref(), hasher) {
        let actual = hasher.finalize_hex();
        if !expected.matches(&actual) {
            return Err(DownloadError::ChecksumMismatch {
                expected: expected.hex().to_owned(),
                actual,
            });
        }
        // 校验和匹配即字节完整，这是比 `expected_size` 更强的正确性证明。清单里
        // `file_size` 字段过期（例如比实际小 246 字节）时不该致命失败：字节数只
        // 在没有可用校验和时才作为与期望对照的唯一信号。
        return Ok(());
    }
    if let Some(expected) = request.expected_size
        && expected != transferred
    {
        return Err(DownloadError::SizeMismatch {
            expected,
            actual: transferred,
        });
    }
    Ok(())
}

enum Hasher {
    Sha1(Sha1),
    Sha256(Sha256),
}

impl Hasher {
    fn new(algorithm: ChecksumAlgorithm) -> Result<Self, DownloadError> {
        match algorithm {
            ChecksumAlgorithm::Sha1 => Ok(Self::Sha1(Sha1::new())),
            ChecksumAlgorithm::Sha256 => Ok(Self::Sha256(Sha256::new())),
            _ => Err(DownloadError::UnsupportedAlgorithm),
        }
    }

    fn update(&mut self, data: &[u8]) {
        match self {
            Self::Sha1(hasher) => hasher.update(data),
            Self::Sha256(hasher) => hasher.update(data),
        }
    }

    fn finalize_hex(self) -> String {
        match self {
            Self::Sha1(hasher) => to_hex(&hasher.finalize()),
            Self::Sha256(hasher) => to_hex(&hasher.finalize()),
        }
    }
}

fn to_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut out, byte| {
            let _ = write!(out, "{byte:02x}");
            out
        })
}

async fn remove_quietly(path: &Path) {
    let _ = tokio::fs::remove_file(path).await;
}

fn invalid_input(message: &str) -> DownloadError {
    DownloadError::Io(std::io::Error::new(
        std::io::ErrorKind::InvalidInput,
        message,
    ))
}

/// 失败时按 [`discards_partial`] 决定是否清掉残片与段记录
async fn discard_if_unusable(temp_path: &Path, marks_path: &Path, err: &DownloadError) {
    if discards_partial(err) {
        remove_quietly(temp_path).await;
        remove_quietly(marks_path).await;
    }
}

/// 收段完成事件：记账并刷新进度，直到所有段任务结束
///
/// `fresh` 为真表示这一轮不是续传：残片已经重建，旧记录必须先截断，
/// 否则上一轮的段序号会被下一轮当成已写完的段直接跳过。
#[allow(clippy::too_many_arguments)] // 记账、进度、取消分属不同参数，打包成结构只会增加噪声
async fn record_segments(
    mut rx: UnboundedReceiver<Option<usize>>,
    marks_path: &Path,
    fresh: bool,
    segments: usize,
    origin: &str,
    transferred: &Arc<AtomicU64>,
    progress_total: Option<u64>,
    progress: Option<&dyn ProgressSink>,
) -> Result<(), DownloadError> {
    let mut marks_file = if fresh {
        tokio::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(marks_path)
            .await
    } else {
        tokio::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(marks_path)
            .await
    }
    .map_err(DownloadError::Io)?;
    if fresh {
        // 首行写分段数与来源指纹：续传时据此判断「第 i 段」还是不是同一块字节、
        // 残片是不是从同一个上游拿的
        marks_file
            .write_all(format!("#{segments} {origin}\n").as_bytes())
            .await
            .map_err(DownloadError::Io)?;
    }
    while let Some(event) = rx.recv().await {
        if let Some(index) = event {
            marks_file
                .write_all(format!("{index}\n").as_bytes())
                .await
                .map_err(DownloadError::Io)?;
            marks_file.flush().await.map_err(DownloadError::Io)?;
        }
        if let Some(sink) = progress {
            sink.on_progress(transferred.load(Ordering::Relaxed), progress_total);
        }
    }
    if let Some(sink) = progress {
        sink.on_progress(transferred.load(Ordering::Relaxed), progress_total);
    }
    Ok(())
}

/// 打开（或重建）残片，返回可以跳过的段
///
/// 残片只有在长度与上游一致时才可信：长度不符说明是别的版本或上次写坏了，
/// 此时整份重来。记录读不懂同样按「没有可续进度」处理——它只是加速手段，
/// 不该让下载失败。
async fn prepare_partial(
    temp_path: &Path,
    marks_path: &Path,
    total: u64,
    segments: usize,
    origin: &str,
) -> Result<HashSet<usize>, DownloadError> {
    let complete = tokio::fs::metadata(temp_path)
        .await
        .is_ok_and(|meta| meta.len() == total);
    let done: HashSet<usize> = if complete {
        read_marks(marks_path, segments, origin).await
    } else {
        HashSet::new()
    };
    let file = tokio::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(done.is_empty())
        .open(temp_path)
        .await
        .map_err(DownloadError::Io)?;
    file.set_len(total).await.map_err(DownloadError::Io)?;
    Ok(done)
}

/// 下载中的临时文件路径
///
/// 刻意**确定**（不再用随机名）：同一目标的重试与跨进程重跑都要落回同一个
/// 文件，才谈得上接着上次写完的段续传。名字里带上清单声明的大小，换了版本
/// 就不会误用上一版的残片；若上游改了内容而大小恰好相同，收尾的整体校验会
/// 以 `ChecksumMismatch` 拒绝它——只浪费一次传输，不会落盘错内容。
fn temp_path_for(destination: &Path, expected_size: Option<u64>) -> PathBuf {
    let name = destination
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("download");
    let suffix = expected_size.map_or_else(|| "part".to_owned(), |size| format!("{size}.part"));
    destination.with_file_name(format!(".{name}.{suffix}"))
}

/// 段完成记录：每行一个已写完的段序号
fn marks_path_for(temp_path: &Path) -> PathBuf {
    let mut marks = temp_path.as_os_str().to_owned();
    marks.push(".marks");
    PathBuf::from(marks)
}

/// 读已完成的段序号
///
/// 首行是分段数与来源指纹（`#<n> <origin>`）：分段方案变了，旧记录说的「第 i 段」
/// 就不是同一块字节；来源变了，残片可能由另一个上游的字节拼成，不能与这一轮拼接。
/// 两种情况都必须整体作废——否则会把残缺或错源的字节当成已完成直接跳过。
///
/// 旧格式只有分段数、没有来源指纹，按「允许续传」处理：升级前的残片与当时的行为
/// 保持一致，收尾的整体校验仍会拒绝错内容。
///
/// 记录缺失、格式不认识、分段数不符或来源不符都当作「没有可续的进度」：这份记录
/// 只是加速手段，读不懂就从零重来，不该让下载失败。
async fn read_marks(path: &Path, segments: usize, origin: &str) -> HashSet<usize> {
    let Ok(text) = tokio::fs::read_to_string(path).await else {
        return HashSet::new();
    };
    let mut lines = text.lines();
    let Some(header) = lines
        .next()
        .map(str::trim)
        .and_then(|line| line.strip_prefix('#'))
    else {
        return HashSet::new();
    };
    let mut fields = header.split_whitespace();
    if fields.next().and_then(|count| count.parse::<usize>().ok()) != Some(segments) {
        return HashSet::new();
    }
    if let Some(recorded) = fields.next()
        && recorded != origin
    {
        return HashSet::new();
    }
    lines
        .filter_map(|line| line.trim().parse::<usize>().ok())
        .filter(|index| *index < segments)
        .collect()
}

/// 失败后残片是否必须丢弃
///
/// 只有校验对不上时才丢：那些字节已被证明不是要的内容，续传会把错的拼进去。
/// 其余失败（瞬态网络、超时、用户取消）一律保留——续传的全部意义正在于这些
/// 场景，丢掉就等于每次中断都从头再来。
fn discards_partial(err: &DownloadError) -> bool {
    matches!(
        err,
        DownloadError::ChecksumMismatch { .. } | DownloadError::SizeMismatch { .. }
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use domain::server::artifact::Checksum;
    use port::{ByteReader, ByteSource, SourceError};
    use std::error::Error;
    use std::fmt::Write as _;
    use std::sync::atomic::AtomicU32;
    use tempfile::tempdir;
    use url::Url;

    struct FakeSource {
        chunks: Vec<Vec<u8>>,
    }

    struct FakeReader {
        chunks: std::vec::IntoIter<Vec<u8>>,
    }

    #[async_trait]
    impl ByteSource for FakeSource {
        async fn open(&self, _location: &Url) -> Result<Box<dyn ByteReader>, SourceError> {
            Ok(Box::new(FakeReader {
                chunks: self.chunks.clone().into_iter(),
            }))
        }
    }

    #[async_trait]
    impl ByteReader for FakeReader {
        async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, SourceError> {
            Ok(self.chunks.next())
        }
    }

    fn fake_source(chunks: &[&[u8]]) -> Arc<dyn ByteSource> {
        Arc::new(FakeSource {
            chunks: chunks.iter().map(|chunk| chunk.to_vec()).collect(),
        })
    }

    fn sha1_hex(data: &[u8]) -> String {
        let mut hasher = Sha1::new();
        hasher.update(data);
        to_hex(&hasher.finalize())
    }

    struct FakeRangeSource {
        data: Arc<Vec<u8>>,
        supports_range: bool,
        stat_calls: AtomicU32,
        open_calls: AtomicU32,
        fail_opens: AtomicU32,
        short_reads: AtomicU32,
        range_ignored: bool,
        /// 非空时任何区间请求都返回该状态码
        reject_status: Option<u16>,
        cancel: Option<CancellationToken>,
    }

    #[async_trait]
    impl RangeSource for FakeRangeSource {
        async fn stat(&self, _location: &Url) -> Result<RemoteStat, SourceError> {
            self.stat_calls.fetch_add(1, Ordering::Relaxed);
            Ok(RemoteStat {
                size: self.data.len() as u64,
                supports_range: self.supports_range,
            })
        }

        async fn open_range(
            &self,
            _location: &Url,
            range: RangeInclusive<u64>,
        ) -> Result<Box<dyn ByteReader>, SourceError> {
            self.open_calls.fetch_add(1, Ordering::Relaxed);
            if self.fail_opens.load(Ordering::Relaxed) > 0 {
                self.fail_opens.fetch_sub(1, Ordering::Relaxed);
                return Err(SourceError::Network(Box::new(std::io::Error::other(
                    "transient",
                ))));
            }
            if self.range_ignored || !self.supports_range {
                return Err(SourceError::Status { status: 200 });
            }
            if let Some(status) = self.reject_status {
                return Err(SourceError::Status { status });
            }
            let start = usize::try_from(*range.start()).expect("range start fits usize");
            let end = usize::try_from(*range.end()).expect("range end fits usize");
            let mut slice = self
                .data
                .get(start..=end)
                .ok_or(SourceError::Status { status: 416 })?
                .to_vec();
            // 只有真正能截短时才消耗一次「短读」额度：断点续传会以 1 字节
            // 的尾部子区间重开连接，那种请求不该白白吃掉一次短读名额
            if slice.len() > 1
                && self
                    .short_reads
                    .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |left| {
                        left.checked_sub(1)
                    })
                    .is_ok()
            {
                slice.pop();
            }
            let reader: Box<dyn ByteReader> = match &self.cancel {
                Some(cancel) => Box::new(CancellingReader {
                    chunks: vec![slice].into_iter(),
                    cancel: cancel.clone(),
                    fired: false,
                }),
                None => Box::new(FakeReader {
                    chunks: vec![slice].into_iter(),
                }),
            };
            Ok(reader)
        }
    }

    struct CancellingReader {
        chunks: std::vec::IntoIter<Vec<u8>>,
        cancel: CancellationToken,
        fired: bool,
    }

    #[async_trait]
    impl ByteReader for CancellingReader {
        async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, SourceError> {
            let chunk = self.chunks.next();
            if !self.fired {
                self.fired = true;
                self.cancel.cancel();
            }
            Ok(chunk)
        }
    }

    fn fake_range(data: &[u8], supports_range: bool) -> Arc<FakeRangeSource> {
        Arc::new(FakeRangeSource {
            data: Arc::new(data.to_vec()),
            supports_range,
            stat_calls: AtomicU32::new(0),
            open_calls: AtomicU32::new(0),
            fail_opens: AtomicU32::new(0),
            short_reads: AtomicU32::new(0),
            range_ignored: false,
            reject_status: None,
            cancel: None,
        })
    }

    /// 大于 8MiB 触发分段；长度故意不整除，覆盖余数段
    fn big_payload() -> Vec<u8> {
        vec![0xA5; 8 * 1024 * 1024 + 4096]
    }

    #[derive(Default)]
    struct RecordSink {
        calls: std::sync::Mutex<Vec<(u64, Option<u64>)>>,
    }

    impl ProgressSink for RecordSink {
        fn on_progress(&self, transferred: u64, total: Option<u64>) {
            self.calls.lock().expect("lock").push((transferred, total));
        }
    }

    fn request_for(
        destination: &Path,
        payload: &[u8],
        expected: Option<Checksum>,
    ) -> DownloadRequest {
        DownloadRequest {
            location: "https://example.com/server.jar".parse().expect("url"),
            destination: destination.to_path_buf(),
            expected,
            expected_size: Some(payload.len() as u64),
            mirrors: Vec::new(),
        }
    }

    #[tokio::test]
    async fn verifies_and_atomically_replaces() -> Result<(), Box<dyn Error>> {
        let dir = tempdir()?;
        let destination = dir.path().join("server.jar");
        let payload = b"hello minecraft";
        let expected = Checksum::new(ChecksumAlgorithm::Sha1, sha1_hex(payload));

        let downloader = FileDownloader::new(fake_source(&[b"hello ", b"minecraft"]));
        let request = DownloadRequest {
            location: "https://example.com/server.jar".parse()?,
            destination: destination.clone(),
            expected: Some(expected),
            expected_size: Some(payload.len() as u64),
            mirrors: Vec::new(),
        };

        let done = downloader
            .download(&request, None, &CancellationToken::new())
            .await?;

        assert_eq!(done.size, payload.len() as u64);
        assert_eq!(std::fs::read(&destination)?, payload);
        assert_eq!(std::fs::read_dir(dir.path())?.count(), 1);
        Ok(())
    }

    #[tokio::test]
    async fn rejects_checksum_mismatch_and_cleans_up() -> Result<(), Box<dyn Error>> {
        let dir = tempdir()?;
        let destination = dir.path().join("server.jar");
        let wrong = Checksum::new(
            ChecksumAlgorithm::Sha1,
            "0000000000000000000000000000000000000000",
        );

        let downloader = FileDownloader::new(fake_source(&[b"data"]));
        let request = DownloadRequest {
            location: "https://example.com/server.jar".parse()?,
            destination: destination.clone(),
            expected: Some(wrong),
            expected_size: None,
            mirrors: Vec::new(),
        };

        let result = downloader
            .download(&request, None, &CancellationToken::new())
            .await;

        assert!(matches!(
            result,
            Err(DownloadError::ChecksumMismatch { .. })
        ));
        assert!(!destination.exists());
        assert_eq!(std::fs::read_dir(dir.path())?.count(), 0);
        Ok(())
    }

    #[tokio::test]
    async fn checksum_match_accepts_stale_size() -> Result<(), Box<dyn Error>> {
        let dir = tempdir()?;
        let destination = dir.path().join("server.jar");
        let payload = b"hello minecraft";
        let expected = Checksum::new(ChecksumAlgorithm::Sha1, sha1_hex(payload));

        let downloader = FileDownloader::new(fake_source(&[b"hello ", b"minecraft"]));
        // 清单字节数字段过期：多声明 246 字节，与真实字节数对不上
        let request = DownloadRequest {
            location: "https://example.com/server.jar".parse()?,
            destination: destination.clone(),
            expected: Some(expected),
            expected_size: Some(payload.len() as u64 + 246),
            mirrors: Vec::new(),
        };

        let done = downloader
            .download(&request, None, &CancellationToken::new())
            .await?;

        assert_eq!(done.size, payload.len() as u64);
        assert_eq!(std::fs::read(&destination)?, payload);
        Ok(())
    }

    #[tokio::test]
    async fn aborts_when_cancelled() -> Result<(), Box<dyn Error>> {
        let dir = tempdir()?;
        let cancel = CancellationToken::new();
        cancel.cancel();

        let downloader = FileDownloader::new(fake_source(&[b"data"]));
        let request = DownloadRequest {
            location: "https://example.com/server.jar".parse()?,
            destination: dir.path().join("server.jar"),
            expected: None,
            expected_size: None,
            mirrors: Vec::new(),
        };

        let result = downloader.download(&request, None, &cancel).await;
        assert!(matches!(result, Err(DownloadError::Cancelled)));
        Ok(())
    }

    /// 建连 / 首字节等待期间按下 Ctrl-C：不等网络返回就中止
    ///
    /// 取消检查不能只放在分块循环顶部——网络 future 不返回，检查就执行不到，
    /// 观感是 Ctrl-C 后下载又继续了一秒。这里 open 永不完成，取消必须仍能打断
    /// （回归时表现为 5s 超时而非正常返回）。
    #[tokio::test]
    async fn cancel_during_hanging_open_returns_promptly() -> Result<(), Box<dyn Error>> {
        struct HangingSource;

        #[async_trait]
        impl ByteSource for HangingSource {
            async fn open(&self, _location: &Url) -> Result<Box<dyn ByteReader>, SourceError> {
                std::future::pending().await
            }
        }

        let dir = tempdir()?;
        let destination = dir.path().join("server.jar");
        let cancel = CancellationToken::new();
        let downloader = FileDownloader::new(Arc::new(HangingSource));
        let request = DownloadRequest {
            location: "https://example.com/server.jar".parse()?,
            destination: destination.clone(),
            expected: None,
            expected_size: None,
            mirrors: Vec::new(),
        };

        let token = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            token.cancel();
        });

        let outcome = tokio::time::timeout(
            Duration::from_secs(5),
            downloader.download(&request, None, &cancel),
        )
        .await;
        let result = outcome.expect("cancel must abort the hanging connection, not wait on it");
        assert!(matches!(result, Err(DownloadError::Cancelled)));
        assert!(!destination.exists());
        assert_eq!(std::fs::read_dir(dir.path())?.count(), 0);
        Ok(())
    }

    #[tokio::test]
    async fn segmented_download_verifies_and_reports_progress() -> Result<(), Box<dyn Error>> {
        let dir = tempdir()?;
        let destination = dir.path().join("server.jar");
        let payload = big_payload();
        let expected = Checksum::new(ChecksumAlgorithm::Sha1, sha1_hex(&payload));

        let downloader = FileDownloader::new(fake_source(&[&payload]))
            .with_range_source(fake_range(&payload, true));
        let request = request_for(&destination, &payload, Some(expected));
        let sink = RecordSink::default();

        let done = downloader
            .download(&request, Some(&sink), &CancellationToken::new())
            .await?;

        assert_eq!(done.size, payload.len() as u64);
        assert_eq!(std::fs::read(&destination)?, payload);
        assert_eq!(std::fs::read_dir(dir.path())?.count(), 1);
        let calls = sink.calls.lock().expect("lock");
        assert!(
            calls.iter().any(
                |(transferred, total)| *transferred > 0 && *total == Some(payload.len() as u64)
            )
        );
        Ok(())
    }

    /// 断点续传：残片与段记录都在时，只补没写完的那一段
    #[tokio::test]
    async fn resumes_from_partial_segments() -> Result<(), Box<dyn Error>> {
        let dir = tempdir()?;
        let destination = dir.path().join("server.jar");
        let payload = big_payload();
        let total = payload.len() as u64;
        let bounds = plan_segments(total);
        assert!(bounds.len() > 1, "载荷要够大才谈得上分段");

        // 造一个「除最后一段外都已完成」的残片：长度对齐上游，已完成段的字节是真的
        let temp = temp_path_for(&destination, Some(total));
        let marks = marks_path_for(&temp);
        let missing = bounds.len() - 1;
        let missing_start = usize::try_from(*bounds[missing].start())?;
        let mut partial = vec![0_u8; payload.len()];
        partial[..missing_start].copy_from_slice(&payload[..missing_start]);
        std::fs::write(&temp, &partial)?;
        let mut recorded = format!("#{}\n", bounds.len());
        for index in 0..missing {
            writeln!(recorded, "{index}")?;
        }
        std::fs::write(&marks, recorded)?;

        let range = fake_range(&payload, true);
        let downloader =
            FileDownloader::new(fake_source(&[&payload])).with_range_source(range.clone());
        let request = request_for(
            &destination,
            &payload,
            Some(Checksum::new(ChecksumAlgorithm::Sha1, sha1_hex(&payload))),
        );
        let done = downloader
            .download(&request, None, &CancellationToken::new())
            .await?;

        assert_eq!(done.size, total);
        assert_eq!(std::fs::read(&destination)?, payload);
        assert_eq!(
            range.open_calls.load(Ordering::Relaxed),
            1,
            "只该补最后一段，其余从残片续上"
        );
        // 段记录随成功作废；留着会让下一次同目标的下载以为已经写完
        assert!(!marks.exists(), "续传记录应被清掉");
        Ok(())
    }

    /// 分段方案变了，旧记录说的「第 i 段」就不是同一块字节：必须整体作废
    ///
    /// 残片长度和上游一致仍然成立，所以只靠长度查不出来。记录首行带分段数，
    /// 对不上就从零重来——否则会把残缺的字节当成已完成直接跳过，最后只剩校验
    /// 失败一次（白传一整份）。
    #[tokio::test]
    async fn stale_segment_plan_is_not_resumed() -> Result<(), Box<dyn Error>> {
        let dir = tempdir()?;
        let destination = dir.path().join("server.jar");
        let payload = big_payload();
        let total = payload.len() as u64;
        let bounds = plan_segments(total);

        let temp = temp_path_for(&destination, Some(total));
        let marks = marks_path_for(&temp);
        std::fs::write(&temp, vec![0_u8; payload.len()])?;
        // 首行声明的分段数与本次计划不同（例如升级前是 2 段）
        std::fs::write(&marks, "#2\n0\n")?;

        let range = fake_range(&payload, true);
        let downloader =
            FileDownloader::new(fake_source(&[&payload])).with_range_source(range.clone());
        let request = request_for(
            &destination,
            &payload,
            Some(Checksum::new(ChecksumAlgorithm::Sha1, sha1_hex(&payload))),
        );
        downloader
            .download(&request, None, &CancellationToken::new())
            .await?;

        assert_eq!(std::fs::read(&destination)?, payload);
        assert_eq!(
            range.open_calls.load(Ordering::Relaxed),
            u32::try_from(bounds.len())?,
            "方案不符必须整份重下"
        );
        Ok(())
    }

    /// 来源变了：记录头里的主机对不上，残片可能来自另一个上游的字节，必须整份重下
    ///
    /// 分段数与长度都相同，只有来源不同——仅靠这两项查不出来，收尾校验才会失败，
    /// 白白错拼一整份。记录头带来源指纹就是为了在这里提前判掉。
    #[tokio::test]
    async fn different_origin_is_not_resumed() -> Result<(), Box<dyn Error>> {
        let dir = tempdir()?;
        let destination = dir.path().join("server.jar");
        let payload = big_payload();
        let total = payload.len() as u64;
        let bounds = plan_segments(total);
        assert!(bounds.len() > 1, "载荷要够大才谈得上分段");

        let temp = temp_path_for(&destination, Some(total));
        let marks = marks_path_for(&temp);
        std::fs::write(&temp, vec![0_u8; payload.len()])?;
        // 分段数、长度都与本轮一致，但记录头的来源主机不同
        let mut recorded = format!("#{} mirror.example\n", bounds.len());
        for index in 0..bounds.len() - 1 {
            writeln!(recorded, "{index}")?;
        }
        std::fs::write(&marks, recorded)?;

        let range = fake_range(&payload, true);
        let downloader =
            FileDownloader::new(fake_source(&[&payload])).with_range_source(range.clone());
        let request = request_for(
            &destination,
            &payload,
            Some(Checksum::new(ChecksumAlgorithm::Sha1, sha1_hex(&payload))),
        );
        downloader
            .download(&request, None, &CancellationToken::new())
            .await?;

        assert_eq!(std::fs::read(&destination)?, payload);
        assert_eq!(
            range.open_calls.load(Ordering::Relaxed),
            u32::try_from(bounds.len())?,
            "来源不符必须整份重下"
        );
        Ok(())
    }

    /// 切片数必须多于并发度，否则跑完的连接不会被补位，吞吐一路衰减
    #[test]
    fn plan_has_spare_slices_beyond_concurrency() {
        // 320MiB 的整合包：按 256 KiB 上限切，片数远超并发度
        let bounds = plan_segments(320 * 1024 * 1024);
        let expected = usize::try_from(320 * 1024 * 1024 / SEGMENT_MIN_BYTES).expect("fits");
        assert_eq!(bounds.len(), expected, "大文件按上限分片");
        assert!(
            bounds.len() > SEGMENT_CONCURRENCY,
            "切片数不多于并发度就没有补位余地"
        );
        // 首尾相接、无缝无洞
        assert_eq!(*bounds.first().expect("非空").start(), 0);
        assert_eq!(*bounds.last().expect("非空").end(), 320 * 1024 * 1024 - 1);
        for pair in bounds.windows(2) {
            assert_eq!(*pair[1].start(), *pair[0].end() + 1, "切片必须首尾相接");
        }

        // 中等文件每条连接不超过 256 KiB
        let medium = plan_segments(8 * 1024 * 1024);
        assert!(medium.len() >= 8, "8 MiB 至少要 8 条连接: {}", medium.len());
        assert!(
            medium
                .iter()
                .all(|bounds| bounds.end() - bounds.start() < SEGMENT_MIN_BYTES),
            "单条连接不该扛超过 256 KiB"
        );
        // 超大文件按上限切，不无限细分（记录文件与请求数都要有界）
        assert_eq!(
            plan_segments(8 * 1024 * 1024 * 1024).len(),
            SEGMENT_CONCURRENCY * SEGMENT_WAVES
        );
        // 小于分片下限直接一片
        assert_eq!(plan_segments(1).len(), 1);
    }

    /// 批量尾部的小文件必须摊到多条连接
    ///
    /// LPT 把最小的文件排在最后，它们若只能单流，单连接约 12–45 KiB/s 会把整批的
    /// 收尾拖成几十秒、甚至整段冻住 —— 这正是「快下完了却突然卡死」的来源。这里
    /// 锁住小文件的分片夹具：64 KiB 以上至少 2 条连接，较大的至少 4 条。
    #[test]
    fn plan_splits_small_tail_files() {
        for total in [
            64 * 1024,
            128 * 1024,
            512 * 1024,
            1024 * 1024,
            1536 * 1024,
            2 * 1024 * 1024,
            4 * 1024 * 1024,
        ] {
            let bounds = plan_segments(total);
            assert!(
                bounds.len() >= 2,
                "{total} 字节应分段，实际只有 {} 片",
                bounds.len()
            );
            assert_eq!(*bounds.first().expect("非空").start(), 0);
            assert_eq!(*bounds.last().expect("非空").end(), total - 1);
            for pair in bounds.windows(2) {
                assert_eq!(*pair[1].start(), *pair[0].end() + 1, "切片必须首尾相接");
            }
            let widest = bounds
                .iter()
                .map(|bounds| bounds.end() - bounds.start() + 1)
                .max()
                .expect("非空");
            // 任何一片都不会超过分段上限（大文件按 256 KiB 切，中小文件更细）
            assert!(
                widest <= SEGMENT_MIN_BYTES,
                "{total} 字节的最大分片 {widest} 超过分段上限"
            );
        }
    }

    /// 残片长度与上游不符时不得续传：那是别的版本或上次写坏的
    #[tokio::test]
    async fn partial_with_wrong_size_is_not_resumed() -> Result<(), Box<dyn Error>> {
        let dir = tempdir()?;
        let destination = dir.path().join("server.jar");
        let payload = big_payload();
        let total = payload.len() as u64;
        let bounds = plan_segments(total);

        let temp = temp_path_for(&destination, Some(total));
        let marks = marks_path_for(&temp);
        std::fs::write(&temp, vec![7_u8; 16])?;
        std::fs::write(&marks, "0\n")?;

        let range = fake_range(&payload, true);
        let downloader =
            FileDownloader::new(fake_source(&[&payload])).with_range_source(range.clone());
        let request = request_for(
            &destination,
            &payload,
            Some(Checksum::new(ChecksumAlgorithm::Sha1, sha1_hex(&payload))),
        );
        downloader
            .download(&request, None, &CancellationToken::new())
            .await?;

        assert_eq!(std::fs::read(&destination)?, payload);
        assert_eq!(
            range.open_calls.load(Ordering::Relaxed),
            u32::try_from(bounds.len())?,
            "长度不符必须整份重下，一个段都不能省"
        );
        Ok(())
    }

    #[tokio::test]
    async fn falls_back_to_single_stream_without_range_support() -> Result<(), Box<dyn Error>> {
        let dir = tempdir()?;
        let destination = dir.path().join("server.jar");
        let payload = big_payload();
        let range = fake_range(&payload, false);

        let downloader =
            FileDownloader::new(fake_source(&[&payload])).with_range_source(range.clone());
        let request = request_for(
            &destination,
            &payload,
            Some(Checksum::new(ChecksumAlgorithm::Sha1, sha1_hex(&payload))),
        );

        let done = downloader
            .download(&request, None, &CancellationToken::new())
            .await?;

        assert_eq!(done.size, payload.len() as u64);
        assert_eq!(std::fs::read(&destination)?, payload);
        assert_eq!(range.open_calls.load(Ordering::Relaxed), 0);
        Ok(())
    }

    /// 已知大小的小文件既不探测也不分段：`expected_size` 已能判定它无需分段，
    /// HEAD 与范围请求都省掉，只剩一次单流拉取
    #[tokio::test]
    async fn small_file_skips_probe_and_segmentation() -> Result<(), Box<dyn Error>> {
        let dir = tempdir()?;
        let destination = dir.path().join("server.jar");
        // 必须低于分段阈值（64 KiB），否则会走 HEAD + 分段
        let payload = vec![0x5A; 32 * 1024];
        let range = fake_range(&payload, true);

        let downloader =
            FileDownloader::new(fake_source(&[&payload])).with_range_source(range.clone());
        let request = request_for(&destination, &payload, None);

        let done = downloader
            .download(&request, None, &CancellationToken::new())
            .await?;

        assert_eq!(done.size, payload.len() as u64);
        assert_eq!(std::fs::read(&destination)?, payload);
        assert_eq!(range.open_calls.load(Ordering::Relaxed), 0);
        assert_eq!(range.stat_calls.load(Ordering::Relaxed), 0);
        Ok(())
    }

    /// 刚过分段阈值（64 KiB）的文件必须真正分段，而不是退回单流
    ///
    /// 这是「整包尾部卡死」修复的核心：阈值从 512 KiB 降到 64 KiB、分片下限从
    /// 64 KiB 降到 32 KiB，就是为了让这一档的文件摊到多条连接，而不是各占一条
    /// 单流连接、把总吞吐钉死在批量并发数上。这里锁住：支持范围、大小刚过阈值
    /// 时会发出多次范围请求（即确实分段），而非单流一次 open。
    #[tokio::test]
    async fn file_just_above_threshold_is_segmented() -> Result<(), Box<dyn Error>> {
        let dir = tempdir()?;
        let destination = dir.path().join("server.jar");
        let payload = vec![0x3C; 192 * 1024]; // > 64 KiB 阈值
        let range = fake_range(&payload, true);

        let downloader =
            FileDownloader::new(fake_source(&[&payload])).with_range_source(range.clone());
        let request = request_for(
            &destination,
            &payload,
            Some(Checksum::new(ChecksumAlgorithm::Sha1, sha1_hex(&payload))),
        );

        let done = downloader
            .download(&request, None, &CancellationToken::new())
            .await?;

        assert_eq!(done.size, payload.len() as u64);
        assert_eq!(std::fs::read(&destination)?, payload);
        // 192 KiB 在 32 KiB 下限下切成 6 片，应发出多条范围连接而不是单流一次
        assert!(
            range.open_calls.load(Ordering::Relaxed) >= 2,
            "刚过阈值应分段，实际范围连接数 {}",
            range.open_calls.load(Ordering::Relaxed)
        );
        Ok(())
    }

    #[tokio::test]
    async fn retries_retryable_segment_failures() -> Result<(), Box<dyn Error>> {
        let dir = tempdir()?;
        let destination = dir.path().join("server.jar");
        let payload = big_payload();
        let segments = plan_segments(payload.len() as u64).len();
        let range = fake_range(&payload, true);
        // 其中 4 段首次失败一次
        range.fail_opens.store(4, Ordering::Relaxed);

        let downloader =
            FileDownloader::new(fake_source(&[&payload])).with_range_source(range.clone());
        let request = request_for(
            &destination,
            &payload,
            Some(Checksum::new(ChecksumAlgorithm::Sha1, sha1_hex(&payload))),
        );

        let done = downloader
            .download(&request, None, &CancellationToken::new())
            .await?;

        assert_eq!(done.size, payload.len() as u64);
        assert_eq!(std::fs::read(&destination)?, payload);
        // 4 段各失败一次后重试成功：首试 N + 重试 4
        assert_eq!(
            range.open_calls.load(Ordering::Relaxed),
            u32::try_from(segments)? + 4
        );
        Ok(())
    }

    /// 回归：跨境 CDN 会周期性丢弃新 TLS 握手（`tls handshake eof`）。同一段连续
    /// 拿不到连接超过旧预算（3 次）时，整次下载不能被 `stop.cancel()` 拖死——这
    /// 正是修复前 192 MiB 单文件在约三分之二处整体中止的根因。这里让 0 号段连续
    /// 失败 5 次（> 旧预算、< 新预算）后放行，断言整文件最终逐字节正确。
    #[tokio::test]
    async fn survives_repeated_handshake_failures_on_one_segment() -> Result<(), Box<dyn Error>> {
        /// 只对起点为 `failed_start` 的那一段建连失败 `fails_left` 次，其余正常。
        struct HandshakeFlakySource {
            data: Arc<Vec<u8>>,
            failed_start: u64,
            fails_left: AtomicU32,
            open_calls: AtomicU32,
        }

        #[async_trait]
        impl RangeSource for HandshakeFlakySource {
            async fn stat(&self, _location: &Url) -> Result<RemoteStat, SourceError> {
                Ok(RemoteStat {
                    size: self.data.len() as u64,
                    supports_range: true,
                })
            }

            async fn open_range(
                &self,
                _location: &Url,
                range: RangeInclusive<u64>,
            ) -> Result<Box<dyn ByteReader>, SourceError> {
                self.open_calls.fetch_add(1, Ordering::Relaxed);
                if *range.start() == self.failed_start
                    && self
                        .fails_left
                        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |left| {
                            left.checked_sub(1)
                        })
                        .is_ok()
                {
                    return Err(SourceError::Network(Box::new(std::io::Error::other(
                        "tls handshake eof",
                    ))));
                }
                let start = usize::try_from(*range.start()).expect("range start fits usize");
                let end = usize::try_from(*range.end()).expect("range end fits usize");
                let slice = self
                    .data
                    .get(start..=end)
                    .expect("range within payload")
                    .to_vec();
                Ok(Box::new(FakeReader {
                    chunks: vec![slice].into_iter(),
                }))
            }
        }

        let dir = tempdir()?;
        let destination = dir.path().join("server.jar");
        let payload = big_payload();
        let segments = plan_segments(payload.len() as u64).len();
        let range = Arc::new(HandshakeFlakySource {
            data: Arc::new(payload.clone()),
            failed_start: 0,
            fails_left: AtomicU32::new(5),
            open_calls: AtomicU32::new(0),
        });

        let downloader =
            FileDownloader::new(fake_source(&[&payload])).with_range_source(range.clone());
        let request = request_for(
            &destination,
            &payload,
            Some(Checksum::new(ChecksumAlgorithm::Sha1, sha1_hex(&payload))),
        );

        let done = downloader
            .download(&request, None, &CancellationToken::new())
            .await?;

        assert_eq!(done.size, payload.len() as u64);
        assert_eq!(
            std::fs::read(&destination)?,
            payload,
            "握手风暴后字节必须逐字正确"
        );
        // 首试 N + 0 号段额外 5 次建连失败，其余段只开一次
        assert_eq!(
            range.open_calls.load(Ordering::Relaxed),
            u32::try_from(segments)? + 5
        );
        Ok(())
    }

    #[tokio::test]
    async fn retries_short_segment_reads() -> Result<(), Box<dyn Error>> {
        let dir = tempdir()?;
        let destination = dir.path().join("server.jar");
        let payload = big_payload();
        let segments = plan_segments(payload.len() as u64).len();
        let range = fake_range(&payload, true);
        range.short_reads.store(4, Ordering::Relaxed);

        let downloader =
            FileDownloader::new(fake_source(&[&payload])).with_range_source(range.clone());
        let request = request_for(
            &destination,
            &payload,
            Some(Checksum::new(ChecksumAlgorithm::Sha1, sha1_hex(&payload))),
        );

        let done = downloader
            .download(&request, None, &CancellationToken::new())
            .await?;

        assert_eq!(done.size, payload.len() as u64);
        assert_eq!(std::fs::read(&destination)?, payload);
        // 4 段首轮各短读一次后重试成功：首试 N + 重试 4
        assert_eq!(
            range.open_calls.load(Ordering::Relaxed),
            u32::try_from(segments)? + 4
        );
        Ok(())
    }

    /// 段内连接中途断开后，必须从断点续传剩余子区间，而不是把整段从头再下一遍
    ///
    /// 现场：跨境 CDN 偶发在传输中途重置连接，且被看门狗掐断的慢连接也要能续。
    /// 这条测试让每个新建连接在吐出一块（≥64 KiB）后就报连接重置，断言：多字节
    /// 段能靠「从 cursor 重开连接」跑完、内容逐字节正确，且没有把整段从头重下。
    #[allow(clippy::too_many_lines)] // 自定义 Reader/Source 与断言同处一段，拆开只增跳转
    #[tokio::test]
    async fn resumes_within_segment_after_midstream_disconnect() -> Result<(), Box<dyn Error>> {
        /// 每条连接先成功发一块（推进 cursor），随后若还有重置额度就报连接重置，
        /// 从而真正走到「保留已写字节、从断点重开连接」的分支
        struct ResetReader {
            data: Arc<Vec<u8>>,
            pos: usize,
            remaining: u64,
            chunk: usize,
            sent: bool,
            resets_left: Arc<AtomicU32>,
        }

        #[async_trait]
        impl ByteReader for ResetReader {
            async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, SourceError> {
                if self.remaining == 0 {
                    return Ok(None);
                }
                if self.sent
                    && self
                        .resets_left
                        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |left| {
                            left.checked_sub(1)
                        })
                        .is_ok()
                {
                    return Err(SourceError::Network(Box::new(std::io::Error::other(
                        "connection reset",
                    ))));
                }
                let send = usize::try_from(
                    self.remaining
                        .min(u64::try_from(self.chunk).expect("chunk fits u64")),
                )
                .expect("send fits usize");
                let bytes = self.data[self.pos..self.pos + send].to_vec();
                self.pos += send;
                self.remaining -= send as u64;
                self.sent = true;
                Ok(Some(bytes))
            }
        }

        struct ResetSource {
            data: Arc<Vec<u8>>,
            open_calls: Arc<AtomicU32>,
            resets_left: Arc<AtomicU32>,
            chunk: usize,
        }

        #[async_trait]
        impl RangeSource for ResetSource {
            async fn stat(&self, _location: &Url) -> Result<RemoteStat, SourceError> {
                Ok(RemoteStat {
                    size: self.data.len() as u64,
                    supports_range: true,
                })
            }
            async fn open_range(
                &self,
                _location: &Url,
                range: RangeInclusive<u64>,
            ) -> Result<Box<dyn ByteReader>, SourceError> {
                self.open_calls.fetch_add(1, Ordering::Relaxed);
                Ok(Box::new(ResetReader {
                    data: self.data.clone(),
                    pos: usize::try_from(*range.start()).expect("fits usize"),
                    remaining: *range.end() - *range.start() + 1,
                    chunk: self.chunk,
                    sent: false,
                    resets_left: self.resets_left.clone(),
                }))
            }
        }

        let dir = tempdir()?;
        let destination = dir.path().join("server.jar");
        let payload = vec![0x3C; 6 * 1024 * 1024];
        let open_calls = Arc::new(AtomicU32::new(0));
        let resets_left = Arc::new(AtomicU32::new(3));
        let range = Arc::new(ResetSource {
            data: Arc::new(payload.clone()),
            open_calls: open_calls.clone(),
            resets_left: resets_left.clone(),
            chunk: 96 * 1024,
        });
        // 单流打开不会用到（分段走 range_source），但下载器仍要求一个 ByteSource
        let downloader =
            FileDownloader::new(fake_source(&[&payload])).with_range_source(range.clone());
        let request = request_for(
            &destination,
            &payload,
            Some(Checksum::new(ChecksumAlgorithm::Sha1, sha1_hex(&payload))),
        );

        let done = downloader
            .download(&request, None, &CancellationToken::new())
            .await?;

        assert_eq!(done.size, payload.len() as u64);
        assert_eq!(
            std::fs::read(&destination)?,
            payload,
            "断点续传后字节必须逐字正确"
        );
        // 3 次重置各多开一条连接（在分段并行的基础上），且次数有界：没有把整段
        // 从头重下（否则 6 MiB / 256 KiB = 24 段每段都会重来一遍）
        assert_eq!(
            open_calls.load(Ordering::Relaxed),
            u32::try_from(plan_segments(payload.len() as u64).len()).expect("fits u32") + 3,
            "只该为每条断开的连接各补一次，不重下整段"
        );
        Ok(())
    }

    #[tokio::test]
    async fn falls_back_to_single_stream_when_range_ignored() -> Result<(), Box<dyn Error>> {
        let dir = tempdir()?;
        let destination = dir.path().join("server.jar");
        let payload = big_payload();
        let range = Arc::new(FakeRangeSource {
            data: Arc::new(payload.clone()),
            supports_range: true,
            stat_calls: AtomicU32::new(0),
            open_calls: AtomicU32::new(0),
            fail_opens: AtomicU32::new(0),
            short_reads: AtomicU32::new(0),
            range_ignored: true,
            reject_status: None,
            cancel: None,
        });

        let downloader =
            FileDownloader::new(fake_source(&[&payload])).with_range_source(range.clone());
        let request = request_for(
            &destination,
            &payload,
            Some(Checksum::new(ChecksumAlgorithm::Sha1, sha1_hex(&payload))),
        );

        let done = downloader
            .download(&request, None, &CancellationToken::new())
            .await?;

        assert_eq!(done.size, payload.len() as u64);
        assert_eq!(std::fs::read(&destination)?, payload);
        assert!(range.open_calls.load(Ordering::Relaxed) >= 1);
        assert_eq!(std::fs::read_dir(dir.path())?.count(), 1);
        Ok(())
    }

    #[tokio::test]
    async fn falls_back_to_single_stream_when_range_rejected_404() -> Result<(), Box<dyn Error>> {
        // 入口主机对带 Range 的请求回 404、对普通请求放行：分段全部失败后
        // 必须退化为单流，而不是把整次下载判死。
        let dir = tempdir()?;
        let destination = dir.path().join("server.jar");
        let payload = big_payload();
        let range = Arc::new(FakeRangeSource {
            data: Arc::new(payload.clone()),
            supports_range: true,
            stat_calls: AtomicU32::new(0),
            open_calls: AtomicU32::new(0),
            fail_opens: AtomicU32::new(0),
            short_reads: AtomicU32::new(0),
            range_ignored: false,
            reject_status: Some(404),
            cancel: None,
        });

        let downloader =
            FileDownloader::new(fake_source(&[&payload])).with_range_source(range.clone());
        let request = request_for(&destination, &payload, None);

        let done = downloader
            .download(&request, None, &CancellationToken::new())
            .await?;

        assert_eq!(done.size, payload.len() as u64);
        assert_eq!(std::fs::read(&destination)?, payload);
        assert!(range.open_calls.load(Ordering::Relaxed) >= 1);
        assert_eq!(std::fs::read_dir(dir.path())?.count(), 1);
        Ok(())
    }

    #[tokio::test]
    async fn segment_checksum_mismatch_cleans_up() -> Result<(), Box<dyn Error>> {
        let dir = tempdir()?;
        let destination = dir.path().join("server.jar");
        let payload = big_payload();
        let wrong = Checksum::new(
            ChecksumAlgorithm::Sha1,
            "0000000000000000000000000000000000000000",
        );

        let downloader = FileDownloader::new(fake_source(&[&payload]))
            .with_range_source(fake_range(&payload, true));
        let request = request_for(&destination, &payload, Some(wrong));

        let result = downloader
            .download(&request, None, &CancellationToken::new())
            .await;

        assert!(matches!(
            result,
            Err(DownloadError::ChecksumMismatch { .. })
        ));
        assert!(!destination.exists());
        assert_eq!(std::fs::read_dir(dir.path())?.count(), 0);
        Ok(())
    }

    #[tokio::test]
    async fn size_conflict_falls_back_and_fails_verification() -> Result<(), Box<dyn Error>> {
        let dir = tempdir()?;
        let destination = dir.path().join("server.jar");
        let payload = big_payload();
        let range = fake_range(&payload, true);

        let downloader =
            FileDownloader::new(fake_source(&[&payload])).with_range_source(range.clone());
        let mut request = request_for(&destination, &payload, None);
        request.expected_size = Some(1);

        let result = downloader
            .download(&request, None, &CancellationToken::new())
            .await;

        assert!(matches!(
            result,
            Err(DownloadError::SizeMismatch { expected: 1, .. })
        ));
        assert_eq!(range.open_calls.load(Ordering::Relaxed), 0);
        Ok(())
    }

    #[tokio::test]
    async fn mid_flight_cancel_aborts_segmented_download() -> Result<(), Box<dyn Error>> {
        let dir = tempdir()?;
        let destination = dir.path().join("server.jar");
        let payload = big_payload();
        let cancel = CancellationToken::new();
        let range = Arc::new(FakeRangeSource {
            data: Arc::new(payload.clone()),
            supports_range: true,
            stat_calls: AtomicU32::new(0),
            open_calls: AtomicU32::new(0),
            fail_opens: AtomicU32::new(0),
            short_reads: AtomicU32::new(0),
            range_ignored: false,
            reject_status: None,
            cancel: Some(cancel.clone()),
        });

        let downloader = FileDownloader::new(fake_source(&[&payload])).with_range_source(range);
        let request = request_for(&destination, &payload, None);

        let result = downloader.download(&request, None, &cancel).await;

        assert!(matches!(result, Err(DownloadError::Cancelled)));
        assert!(!destination.exists());
        Ok(())
    }

    /// 记录收到的每个进度样本
    struct RecordingSink {
        samples: std::sync::Mutex<Vec<(u64, Option<u64>)>>,
    }

    impl RecordingSink {
        fn new() -> Self {
            Self {
                samples: std::sync::Mutex::new(Vec::new()),
            }
        }

        fn samples(&self) -> Vec<(u64, Option<u64>)> {
            self.samples.lock().expect("samples").clone()
        }
    }

    impl ProgressSink for RecordingSink {
        fn on_progress(&self, transferred: u64, total: Option<u64>) {
            self.samples
                .lock()
                .expect("samples")
                .push((transferred, total));
        }
    }

    fn batch_request(dir: &Path, name: &str, payload: &[u8]) -> DownloadRequest {
        DownloadRequest {
            location: format!("https://example.com/{name}").parse().expect("url"),
            destination: dir.join(name),
            expected: Some(Checksum::new(ChecksumAlgorithm::Sha1, sha1_hex(payload))),
            expected_size: Some(payload.len() as u64),
            mirrors: Vec::new(),
        }
    }

    /// 批量下载：全部落盘、结果顺序与入参一致、进度是整批口径且单调
    #[tokio::test]
    async fn download_many_reports_batch_level_monotonic_progress() -> Result<(), Box<dyn Error>> {
        let dir = tempdir()?;
        let payload = b"chunk-of-mod";
        let requests: Vec<DownloadRequest> = (0..6)
            .map(|index| batch_request(dir.path(), &format!("m{index}.jar"), payload))
            .collect();
        let sink = RecordingSink::new();

        let downloader = FileDownloader::new(fake_source(&[payload]));
        let outcomes = downloader
            .download_many(&requests, 4, Some(&sink), &CancellationToken::new())
            .await;

        assert_eq!(outcomes.len(), requests.len());
        for (index, outcome) in outcomes.iter().enumerate() {
            let artifact = outcome.as_ref().map_err(|err| format!("{err:?}"))?;
            // 顺序必须与入参一一对应：第 index 项落在第 index 个路径
            assert_eq!(artifact.path, requests[index].destination);
            assert!(requests[index].destination.is_file(), "m{index} 未落盘");
        }

        let expected_total = payload.len() as u64 * requests.len() as u64;
        let samples = sink.samples();
        // 每个样本的 total 都是整批字节总和
        assert!(
            samples
                .iter()
                .all(|(_, total)| *total == Some(expected_total)),
            "total 必须是整批字节：{samples:?}"
        );
        // 单调不回退，且最终到达整批总量
        let mut last = 0;
        for (done, _) in &samples {
            assert!(*done >= last, "进度回退：{samples:?}");
            last = *done;
        }
        assert_eq!(
            samples.last().map(|(done, _)| *done),
            Some(expected_total),
            "最终样本必须到达整批总量：{samples:?}"
        );
        Ok(())
    }

    /// 单文件进度回退（分段重试退款、换源从 0 重来）不得让整批重复计数
    ///
    /// 现场：整合包显示 `88.93 MiB/88.41 MiB`——退款后重传的同一段字节被再算
    /// 了一遍，进度越过总量，速度也跟着虚高。
    #[test]
    fn batch_sink_counts_only_high_water_mark() {
        let done = Arc::new(AtomicU64::new(0));
        let accounted = Arc::new(AtomicU64::new(0));
        let upstream = RecordingSink::new();
        let sink = BatchSink {
            done: Arc::clone(&done),
            accounted: Arc::clone(&accounted),
            cap: Some(100),
            total: Some(100),
            upstream: &upstream,
        };

        sink.on_progress(60, None);
        // 段失败：退款 40，计数回到 20
        sink.on_progress(20, None);
        // 重传回到 60：这段已计入，不能再加一遍
        sink.on_progress(60, None);
        sink.on_progress(100, None);

        assert_eq!(done.load(Ordering::Relaxed), 100, "整批不得越过声明总量");
        assert_eq!(upstream.samples().last().map(|(done, _)| *done), Some(100));
    }

    /// 上游实际字节多于清单声明（清单过期）：单文件按声明大小封顶
    #[test]
    fn batch_sink_caps_file_at_declared_size() {
        let done = Arc::new(AtomicU64::new(0));
        let accounted = Arc::new(AtomicU64::new(0));
        let upstream = RecordingSink::new();
        let sink = BatchSink {
            done: Arc::clone(&done),
            accounted: Arc::clone(&accounted),
            cap: Some(100),
            total: Some(100),
            upstream: &upstream,
        };

        sink.on_progress(150, None);

        assert_eq!(done.load(Ordering::Relaxed), 100);
    }

    /// 分段重试真实发生退款时，整批进度仍收敛到总量且从不超过它
    #[tokio::test]
    async fn batch_progress_stays_within_total_after_segment_retries() -> Result<(), Box<dyn Error>>
    {
        let dir = tempdir()?;
        let payload = big_payload();
        let range = fake_range(&payload, true);
        // 8 段里有 4 段首轮短读：每段都会先报字节、再退款、重传
        range.short_reads.store(4, Ordering::Relaxed);
        let request = batch_request(dir.path(), "big.jar", &payload);
        let sink = RecordingSink::new();

        let downloader =
            FileDownloader::new(fake_source(&[&payload])).with_range_source(range.clone());
        let outcomes = downloader
            .download_many(
                std::slice::from_ref(&request),
                1,
                Some(&sink),
                &CancellationToken::new(),
            )
            .await;

        assert!(outcomes[0].is_ok(), "分段重试后仍应成功");
        let total = payload.len() as u64;
        let samples = sink.samples();
        assert!(
            samples.iter().all(|(done, _)| *done <= total),
            "整批进度越过总量：{samples:?}"
        );
        assert_eq!(
            samples.last().map(|(done, _)| *done),
            Some(total),
            "最终样本必须到达整批总量：{samples:?}"
        );
        Ok(())
    }

    /// 批量下载：单个文件失败不拖垮整批，失败项留在原位置
    #[tokio::test]
    async fn download_many_keeps_going_after_one_failure() -> Result<(), Box<dyn Error>> {
        let dir = tempdir()?;
        let payload = b"ok";
        let mut requests: Vec<DownloadRequest> = (0..3)
            .map(|index| batch_request(dir.path(), &format!("m{index}.jar"), payload))
            .collect();
        // 中间那个声明了错误的哈希，必然校验失败
        requests[1].expected = Some(Checksum::new(ChecksumAlgorithm::Sha1, "00".repeat(20)));

        let downloader = FileDownloader::new(fake_source(&[payload]));
        let outcomes = downloader
            .download_many(&requests, 2, None, &CancellationToken::new())
            .await;

        assert_eq!(outcomes.len(), 3);
        assert!(outcomes[0].is_ok(), "{:?}", outcomes[0]);
        assert!(
            matches!(outcomes[1], Err(DownloadError::ChecksumMismatch { .. })),
            "{:?}",
            outcomes[1]
        );
        assert!(outcomes[2].is_ok(), "{:?}", outcomes[2]);
        assert!(requests[0].destination.is_file());
        assert!(requests[2].destination.is_file());
        // 校验失败不应留下半成品
        assert!(!requests[1].destination.exists());
        Ok(())
    }

    /// 批量下载：并发度 0 取默认值，空批次不 panic
    #[tokio::test]
    async fn download_many_handles_empty_and_zero_concurrency() -> Result<(), Box<dyn Error>> {
        let downloader = FileDownloader::new(fake_source(&[b"x"]));
        let empty = downloader
            .download_many(&[], 0, None, &CancellationToken::new())
            .await;
        assert!(empty.is_empty());

        let dir = tempdir()?;
        let requests = vec![batch_request(dir.path(), "one.jar", b"x")];
        let outcomes = downloader
            .download_many(&requests, 0, None, &CancellationToken::new())
            .await;
        assert_eq!(outcomes.len(), 1);
        assert!(outcomes[0].is_ok());
        Ok(())
    }

    /// 并发阶段瞬态失败的文件，由批量内的串行重试以连续进度补齐，且不重复计数
    ///
    /// 现场：跨境 CDN 在并发握手时重置连接，部分文件在并发段失败后转入**静默**的
    /// 串行重试——进度条冻结在某一点，重试全部完成后一次跳满。修复后串行重试
    /// 复用同一份高水位账本，进度在这段时间里接着往上走。
    ///
    /// 用「前 N 次连接在传了首块后中断」的来源模拟握手风暴：并发段耗尽
    /// `FILE_MAX_ATTEMPTS` 后失败，串行重试才成功。断言恢复、单调、不越过总量、
    /// 最终到满，且中途存在来自串行重试的多个中间样本（不是从冻结值一次跳满）。
    #[tokio::test]
    async fn download_many_serial_retry_reports_continuous_progress() -> Result<(), Box<dyn Error>>
    {
        struct FlakyReader {
            chunks: std::vec::IntoIter<Vec<u8>>,
            /// 只发出首块后即报连接重置，模拟传输中途断开
            break_after_first: bool,
            sent_one: bool,
        }

        #[async_trait]
        impl ByteReader for FlakyReader {
            async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, SourceError> {
                if self.break_after_first && self.sent_one {
                    return Err(SourceError::Network(Box::new(std::io::Error::other(
                        "connection reset",
                    ))));
                }
                match self.chunks.next() {
                    Some(chunk) => {
                        if self.break_after_first {
                            self.sent_one = true;
                        }
                        Ok(Some(chunk))
                    }
                    None => Ok(None),
                }
            }
        }

        struct FlakySource {
            chunks: Vec<Vec<u8>>,
            /// 前若干次连接在首块后中断（递减，消耗完即恢复正常）
            break_left: AtomicU32,
        }

        #[async_trait]
        impl ByteSource for FlakySource {
            async fn open(&self, _location: &Url) -> Result<Box<dyn ByteReader>, SourceError> {
                let left = self.break_left.load(Ordering::SeqCst);
                let break_after_first = left > 0;
                if break_after_first {
                    self.break_left.store(left - 1, Ordering::SeqCst);
                }
                Ok(Box::new(FlakyReader {
                    chunks: self.chunks.clone().into_iter(),
                    break_after_first,
                    sent_one: false,
                }))
            }
        }

        let dir = tempdir()?;
        // 未注入范围能力 → 单流；400 KiB、4 块，每块一次进度回调
        let chunk = vec![b'x'; 100_000];
        let chunks = vec![chunk.clone(), chunk.clone(), chunk.clone(), chunk];
        let payload: Vec<u8> = chunks.concat();
        let total = payload.len() as u64;

        // 并发段会尝试 FILE_MAX_ATTEMPTS 次、每次首块后断；串行重试才成功
        let source = Arc::new(FlakySource {
            chunks,
            break_left: AtomicU32::new(FILE_MAX_ATTEMPTS),
        });
        let downloader = FileDownloader::new(source);
        let requests = vec![batch_request(dir.path(), "flaky.jar", &payload)];
        let sink = RecordingSink::new();

        let outcomes = downloader
            .download_many(&requests, 1, Some(&sink), &CancellationToken::new())
            .await;

        assert!(outcomes[0].is_ok(), "串行重试应恢复：{:?}", outcomes[0]);
        assert_eq!(std::fs::read(dir.path().join("flaky.jar"))?, payload);

        let samples = sink.samples();
        let mut last = 0;
        for (done, _) in &samples {
            assert!(*done >= last, "进度回退：{samples:?}");
            assert!(*done <= total, "进度越过总量：{samples:?}");
            last = *done;
        }
        assert_eq!(last, total, "最终必须到达总量：{samples:?}");
        // 串行重试阶段必须连续上报，不能冻结后一次跳满
        let intermediate = samples
            .iter()
            .filter(|(done, _)| *done > 0 && *done < total)
            .count();
        assert!(intermediate >= 2, "串行重试应产生多个中间样本：{samples:?}");
        Ok(())
    }

    /// 记录并发峰值的来源：`open` 进入即占坑，读到流末尾才放
    #[derive(Default)]
    struct CountingState {
        live: AtomicU32,
        peak: AtomicU32,
    }

    struct CountingSource {
        state: Arc<CountingState>,
        payload: Vec<u8>,
    }

    struct CountingReader {
        payload: Option<Vec<u8>>,
        state: Arc<CountingState>,
    }

    #[async_trait]
    impl ByteSource for CountingSource {
        async fn open(&self, _location: &Url) -> Result<Box<dyn ByteReader>, SourceError> {
            let live = self.state.live.fetch_add(1, Ordering::SeqCst) + 1;
            self.state.peak.fetch_max(live, Ordering::SeqCst);
            Ok(Box::new(CountingReader {
                payload: Some(self.payload.clone()),
                state: Arc::clone(&self.state),
            }))
        }
    }

    #[async_trait]
    impl ByteReader for CountingReader {
        async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, SourceError> {
            let Some(payload) = self.payload.take() else {
                return Ok(None);
            };
            Ok(Some(payload))
        }
    }

    impl Drop for CountingReader {
        fn drop(&mut self) {
            self.state.live.fetch_sub(1, Ordering::SeqCst);
        }
    }

    /// 在途上限必须真的压住峰值：不限时 8 个文件会同时开 8 条连接
    #[tokio::test]
    async fn inflight_limit_caps_concurrent_connections() -> Result<(), Box<dyn Error>> {
        let dir = tempdir()?;
        let state = Arc::new(CountingState::default());
        let source = Arc::new(CountingSource {
            state: Arc::clone(&state),
            payload: b"jar!".to_vec(),
        });
        let downloader = FileDownloader::new(source).with_inflight_limit(2);
        let requests: Vec<_> = (0..8)
            .map(|index| batch_request(dir.path(), &format!("m{index}.jar"), b"jar!"))
            .collect();
        let outcomes = downloader
            .download_many(&requests, 8, None, &CancellationToken::new())
            .await;
        assert!(outcomes.iter().all(Result::is_ok), "{outcomes:?}");
        let peak = state.peak.load(Ordering::SeqCst);
        assert!(peak <= 2, "在途上限 2 却观测到峰值 {peak}");
        // 全部结束后坑位必须回零，否则上限会随下载次数累积泄漏
        assert_eq!(state.live.load(Ordering::SeqCst), 0, "在途计数未归零");
        Ok(())
    }

    /// 排队等在途许可时被取消：立即返回，且许可不被吞掉
    ///
    /// 名额被占满时取消排在后面的下载，不能等到名额空出才返回；取消之后再下载
    /// 仍要能拿到名额，否则反复取消会把上限漏到 0。tokio 在丢弃挂起的
    /// `acquire_owned` future 时会把已分配的许可释放回信号量，这条用例锁住它。
    #[tokio::test]
    async fn cancelled_inflight_wait_keeps_permits() -> Result<(), Box<dyn Error>> {
        struct GateSource {
            entered: Arc<tokio::sync::Notify>,
            release: Arc<tokio::sync::Notify>,
            /// 只有第一次 `open` 挡住（占住名额），后续请求直接返回
            block_next: std::sync::atomic::AtomicBool,
            payload: Vec<u8>,
        }

        #[async_trait]
        impl ByteSource for GateSource {
            async fn open(&self, _location: &Url) -> Result<Box<dyn ByteReader>, SourceError> {
                if self.block_next.swap(false, Ordering::SeqCst) {
                    self.entered.notify_one();
                    self.release.notified().await;
                }
                Ok(Box::new(CountingReader {
                    payload: Some(self.payload.clone()),
                    state: Arc::new(CountingState::default()),
                }))
            }
        }

        let dir = tempdir()?;
        let entered = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let source = Arc::new(GateSource {
            entered: Arc::clone(&entered),
            release: Arc::clone(&release),
            block_next: std::sync::atomic::AtomicBool::new(true),
            payload: b"jar!".to_vec(),
        });
        let downloader = Arc::new(FileDownloader::new(source).with_inflight_limit(1));

        // 第一个下载占住唯一的名额，卡在建连里
        let first = {
            let downloader = Arc::clone(&downloader);
            let request = batch_request(dir.path(), "held.jar", b"jar!");
            tokio::spawn(async move {
                downloader
                    .download(&request, None, &CancellationToken::new())
                    .await
            })
        };
        tokio::time::timeout(Duration::from_secs(5), entered.notified())
            .await
            .expect("第一个下载应已拿到名额并进入建连");

        // 第二个下载排在许可队列里，取消后必须立刻返回而不是等名额空出
        let cancel = CancellationToken::new();
        let second = {
            let downloader = Arc::clone(&downloader);
            let cancel = cancel.clone();
            let request = batch_request(dir.path(), "queued.jar", b"jar!");
            tokio::spawn(async move { downloader.download(&request, None, &cancel).await })
        };
        tokio::time::sleep(Duration::from_millis(50)).await;
        cancel.cancel();

        let outcome = tokio::time::timeout(Duration::from_secs(2), second)
            .await
            .expect("取消排队中的下载应立即返回")
            .expect("下载任务不应 panic");
        assert!(
            matches!(outcome, Err(DownloadError::Cancelled)),
            "{outcome:?}"
        );

        // 放行第一个下载，许可归还
        release.notify_one();

        tokio::time::timeout(Duration::from_secs(5), first)
            .await
            .expect("第一个下载应能完成")
            .expect("下载任务不应 panic")?;

        // 许可没有被取消吞掉：还能再下载（回归时这里会等满超时而不是卡死）
        let request = batch_request(dir.path(), "after.jar", b"jar!");
        let third = tokio::time::timeout(
            Duration::from_secs(5),
            downloader.download(&request, None, &CancellationToken::new()),
        )
        .await
        .expect("取消排队中的下载后许可被吞掉，后续下载拿不到名额");
        third.map_err(|err| format!("取消后许可丢失: {err}"))?;
        Ok(())
    }

    // ------------------------------------------------------- 候选地址回退

    /// 按地址分派的字节源：指定地址按指定状态码失败，其余按给定内容成功
    struct DispatchSource {
        payload: Vec<u8>,
        /// 失败地址 → 状态码
        failing: Vec<(String, u16)>,
        /// 每个地址被请求的次数
        opened: std::sync::Mutex<Vec<String>>,
    }

    #[async_trait]
    impl ByteSource for DispatchSource {
        async fn open(&self, location: &Url) -> Result<Box<dyn ByteReader>, SourceError> {
            let raw = location.to_string();
            self.opened.lock().expect("opened").push(raw.clone());
            if let Some((_, status)) = self.failing.iter().find(|(address, _)| *address == raw) {
                return Err(SourceError::Status { status: *status });
            }
            Ok(Box::new(FakeReader {
                chunks: vec![self.payload.clone()].into_iter(),
            }))
        }
    }

    fn dispatch_source(payload: &[u8], failing: &[(&str, u16)]) -> Arc<DispatchSource> {
        Arc::new(DispatchSource {
            payload: payload.to_vec(),
            failing: failing
                .iter()
                .map(|(address, status)| ((*address).to_owned(), *status))
                .collect(),
            opened: std::sync::Mutex::new(Vec::new()),
        })
    }

    fn candidate_request(destination: &Path, size: u64, mirrors: &[&str]) -> DownloadRequest {
        DownloadRequest {
            location: "https://official.example/data/pack.mrpack"
                .parse()
                .expect("url"),
            destination: destination.to_path_buf(),
            expected: None,
            expected_size: Some(size),
            mirrors: mirrors
                .iter()
                .map(|address| address.parse().expect("url"))
                .collect(),
        }
    }

    /// 主地址失败后按序尝试镜像，成功的那个落盘
    #[tokio::test]
    async fn falls_back_to_mirror_when_primary_fails() -> Result<(), Box<dyn Error>> {
        let dir = tempdir()?;
        let destination = dir.path().join("pack.mrpack");
        let payload = b"mirrored bytes";
        let source = dispatch_source(
            payload,
            &[("https://official.example/data/pack.mrpack", 503)],
        );
        let downloader = FileDownloader::new(Arc::clone(&source) as Arc<dyn ByteSource>);

        let request = candidate_request(
            &destination,
            payload.len() as u64,
            &["https://mirror.example/data/pack.mrpack"],
        );
        let done = downloader
            .download(&request, None, &CancellationToken::new())
            .await?;

        assert_eq!(done.size, payload.len() as u64);
        assert_eq!(std::fs::read(&destination)?, payload);
        assert_eq!(
            source.opened.lock().expect("opened").as_slice(),
            [
                "https://official.example/data/pack.mrpack",
                "https://mirror.example/data/pack.mrpack",
            ],
            "官方在前，镜像在其失败后才请求"
        );
        Ok(())
    }

    /// 主地址可用时不该碰镜像：多打一次请求就是白花的首字节等待
    #[tokio::test]
    async fn primary_success_does_not_touch_mirrors() -> Result<(), Box<dyn Error>> {
        let dir = tempdir()?;
        let destination = dir.path().join("pack.mrpack");
        let payload = b"official bytes";
        let source = dispatch_source(payload, &[]);
        let downloader = FileDownloader::new(Arc::clone(&source) as Arc<dyn ByteSource>);

        let request = candidate_request(
            &destination,
            payload.len() as u64,
            &["https://mirror.example/data/pack.mrpack"],
        );
        downloader
            .download(&request, None, &CancellationToken::new())
            .await?;

        assert_eq!(
            source.opened.lock().expect("opened").len(),
            1,
            "主地址成功就不得再请求镜像"
        );
        Ok(())
    }

    /// 全部候选失败时要报出主地址的错误：那是「选中的源」给的答复
    #[tokio::test]
    async fn all_candidates_failing_reports_primary_error() -> Result<(), Box<dyn Error>> {
        let dir = tempdir()?;
        let source = dispatch_source(
            b"",
            &[
                ("https://official.example/data/pack.mrpack", 503),
                ("https://mirror.example/data/pack.mrpack", 502),
            ],
        );
        let downloader = FileDownloader::new(Arc::clone(&source) as Arc<dyn ByteSource>);
        let request = candidate_request(
            &dir.path().join("pack.mrpack"),
            10,
            &["https://mirror.example/data/pack.mrpack"],
        );
        let err = downloader
            .download(&request, None, &CancellationToken::new())
            .await
            .expect_err("全部候选失败");

        match err {
            DownloadError::Source(SourceError::Status { status }) => {
                assert_eq!(status, 503, "应报主地址的状态码，而非最后一个候选");
            }
            other => panic!("期望主地址的 503，实际 {other:?}"),
        }
        Ok(())
    }

    /// 按次数失败；前 `fails_left` 次 `open` 报 503，之后成功
    struct FlakySource {
        payload: Vec<u8>,
        fails_left: AtomicU32,
    }

    #[async_trait]
    impl ByteSource for FlakySource {
        async fn open(&self, _location: &Url) -> Result<Box<dyn ByteReader>, SourceError> {
            let remaining = self.fails_left.load(Ordering::SeqCst);
            if remaining > 0 {
                self.fails_left.store(remaining - 1, Ordering::SeqCst);
                return Err(SourceError::Status { status: 503 });
            }
            Ok(Box::new(FakeReader {
                chunks: vec![self.payload.clone()].into_iter(),
            }))
        }
    }

    /// 单文件 `download()` 自身要对瞬态失败重试：调用方不该为一次 503 重下整份。
    ///
    /// 这是「单 URL 无外层重试」缺口的回归护栏——首次 503、第二次成功，最终产物
    /// 必须落盘且逐字节正确。
    #[tokio::test]
    async fn single_download_retries_transient_failure() -> Result<(), Box<dyn Error>> {
        let dir = tempdir()?;
        let destination = dir.path().join("server.jar");
        let payload = b"flaky-but-recoverable".to_vec();
        let source = Arc::new(FlakySource {
            payload: payload.clone(),
            fails_left: AtomicU32::new(1),
        });
        let downloader = FileDownloader::new(Arc::clone(&source) as Arc<dyn ByteSource>);
        let request = DownloadRequest {
            location: "https://example.com/server.jar".parse()?,
            destination: destination.clone(),
            expected: None,
            expected_size: Some(payload.len() as u64),
            mirrors: Vec::new(),
        };

        let done = downloader
            .download(&request, None, &CancellationToken::new())
            .await?;

        assert_eq!(done.size, payload.len() as u64);
        assert_eq!(
            std::fs::read(&destination)?,
            payload,
            "重试成功后字节必须正确"
        );
        Ok(())
    }

    /// 单文件重试不得无限进行：一直失败时在预算内返回错误，而不是永远挂着
    #[tokio::test]
    async fn single_download_gives_up_after_retry_budget() -> Result<(), Box<dyn Error>> {
        let dir = tempdir()?;
        let payload = b"never".to_vec();
        let source = Arc::new(FlakySource {
            payload: payload.clone(),
            fails_left: AtomicU32::new(u32::MAX),
        });
        let downloader = FileDownloader::new(Arc::clone(&source) as Arc<dyn ByteSource>);
        let request = DownloadRequest {
            location: "https://example.com/server.jar".parse()?,
            destination: dir.path().join("server.jar"),
            expected: None,
            expected_size: Some(payload.len() as u64),
            mirrors: Vec::new(),
        };

        let err = downloader
            .download(&request, None, &CancellationToken::new())
            .await
            .expect_err("持续失败应在预算内返回错误");
        assert!(err.retryable(), "最终仍是可重试的网络错误");
        Ok(())
    }

    /// 某个候选下完但校验不符时，这个信号必须盖过后续的传输失败
    ///
    /// 上层凭 `ChecksumMismatch` 判断「清单哈希过期」，进而回源确认权威哈希；
    /// 被一个 502 覆盖掉，整条修复路径就断了。
    #[tokio::test]
    async fn checksum_mismatch_outranks_transport_failure() -> Result<(), Box<dyn Error>> {
        let dir = tempdir()?;
        // 主地址给错内容（长度对、哈希不对），镜像直接 502
        let source = dispatch_source(
            b"wrong-but-sized",
            &[("https://mirror.example/data/pack.mrpack", 502)],
        );
        let downloader = FileDownloader::new(Arc::clone(&source) as Arc<dyn ByteSource>);
        let payload = b"expected-bytes";
        let expected = Checksum::new(ChecksumAlgorithm::Sha1, sha1_hex(payload));
        let mut request = candidate_request(
            &dir.path().join("pack.mrpack"),
            b"wrong-but-sized".len() as u64,
            &["https://mirror.example/data/pack.mrpack"],
        );
        request.expected = Some(expected);

        let err = downloader
            .download(&request, None, &CancellationToken::new())
            .await
            .expect_err("校验不符");

        assert!(
            matches!(err, DownloadError::ChecksumMismatch { .. }),
            "期望 ChecksumMismatch，实际 {err:?}"
        );
        Ok(())
    }
}
