use async_trait::async_trait;
use domain::server::version::VersionId;
use port::{ByteReader, ByteSource, RangeSource, RemoteStat, SourceError};
use reqwest::Client;
use serde::de::DeserializeOwned;
use std::collections::HashMap;
use std::ops::RangeInclusive;
use std::sync::{Arc, Mutex, Once, OnceLock};
use std::time::Duration;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use url::Url;

/// 元数据请求超时
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// 建立连接的超时
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// 流式响应两次可读之间的最大间隔
const READ_TIMEOUT: Duration = Duration::from_secs(30);
/// 每个 host 保留的空闲连接数
///
/// 要覆盖三层并发：批量下载的文件级并发、单文件内的分片并发，以及两者合起来
/// 的在途连接上限（`download-inflight`，缺省 256）。取 256 让在途连接在段与段、
/// 文件与文件之间都能复用到已建立的连接，不为握手反复付钱。
const IDLE_CONNECTIONS_PER_HOST: usize = 256;
/// 本进程流式下载的在途连接上限（缺省）
///
/// 每个在途连接占一个套接字（Unix 上是文件描述符，Windows 上是句柄），配额
/// 是进程级资源，而下载器里的在途上限（`download-inflight`）只在宿主确实
/// 经 `McsupBuilder` 注入配置时才生效。这里再兜一层：不依赖装配细节，装配
/// 漏掉配置时仍有上界。缺省与 [`IDLE_CONNECTIONS_PER_HOST`] 相等，让在途
/// 连接尽量复用连接池；配置调高（上限 512）时闸门随之放宽。
const DEFAULT_INFLIGHT_CONNECTIONS: usize = IDLE_CONNECTIONS_PER_HOST;
/// 闸门里实际放行的在途连接数
static INFLIGHT_CONNECTIONS: OnceLock<usize> = OnceLock::new();

/// 设定全部流式下载共用的在途连接上限
///
/// 进程级一次：后续新建的流式客户端都按这个上限排队，与装配顺序无关。
/// 上限本身由配置层校验（`download-inflight` 不超过 512）；这里只挡住 0，
/// 否则闸门容量为 0 会让所有下载永久排队。
pub fn set_inflight_connections(limit: usize) {
    let _ = INFLIGHT_CONNECTIONS.set(limit.max(1));
}

fn inflight_connections() -> usize {
    *INFLIGHT_CONNECTIONS.get_or_init(|| DEFAULT_INFLIGHT_CONNECTIONS)
}

/// 流式下载共用的在途连接闸门
///
/// 串流客户端都是长连接、逐块读取，每次 `open` / `open_range` 都占着一个在途
/// 名额直到读完（见 [`HttpBody`]）。放在模块级而不是客户端实例上：服务器安装、
/// Java 运行时、Modrinth CDN 各自构造客户端，套接字却都记在同一个进程头上，
/// 闸门按客户端分开就等于没有闸门。
fn inflight_gate() -> Arc<Semaphore> {
    static GATE: OnceLock<Arc<Semaphore>> = OnceLock::new();
    Arc::clone(GATE.get_or_init(|| Arc::new(Semaphore::new(inflight_connections()))))
}
/// 空闲连接保留时长
///
/// 批量下载的文件是一个接一个取走的，间隔通常是毫秒级；留 90 秒足够跨过
/// 短暂的排队与重试退避，又不至于长期占着不放。
const POOL_IDLE_TIMEOUT: Duration = Duration::from_secs(90);
const USER_AGENT: &str = concat!("mcsup/", env!("CARGO_PKG_VERSION"));

/// 安装 rustls 的 ring crypto provider（进程内一次）
///
/// reqwest 走 `rustls-no-provider`（TLS 栈不锁 aws-lc，见 provider 的
/// Cargo.toml 注释），provider 由本 crate 显式提供：进程内首次构造
/// reqwest Client 前装一次；宿主已装过自己的 provider 时（try 语义）
/// 尊重宿主选择，不覆盖。
#[allow(deprecated)]
pub(crate) fn install_crypto_provider() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // rustls 0.23.48 起把 ring 的 `default_provider` 标记为 deprecated：
        // ring 不含后量子算法。改用默认的 aws-lc-rs 需要 C 工具链，本 crate
        // 为免除该依赖继续用 ring，故在这里显式忽略该建议。
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

/// 元数据客户端
pub(crate) fn build_client() -> Result<Client, SourceError> {
    install_crypto_provider();
    Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(REQUEST_TIMEOUT)
        .user_agent(USER_AGENT)
        .redirect(redirect_policy())
        .build()
        .map_err(|e| SourceError::Init(Box::new(e)))
}

/// 大文件客户端
///
/// 空闲连接池按**并发下载路数**留足：reqwest 默认每个 host 只留 1 条空闲连接，
/// 批量下载（整合包清单动辄上百个文件、并发 24 路，单文件内还有分段并发）会
/// 反复丢弃并重建连接，每次都交一次 TCP + TLS 握手的钱。池子留够之后，同一
/// CDN host 的连接被复用，握手成本摊薄到接近零——大整合包的下载时间差别相当
/// 明显。
pub(crate) fn build_stream_client() -> Result<Client, SourceError> {
    install_crypto_provider();
    Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .read_timeout(READ_TIMEOUT)
        .user_agent(USER_AGENT)
        .http1_only()
        .pool_max_idle_per_host(IDLE_CONNECTIONS_PER_HOST)
        .pool_idle_timeout(POOL_IDLE_TIMEOUT)
        .redirect(redirect_policy())
        .build()
        .map_err(|e| SourceError::Init(Box::new(e)))
}

/// 重定向策略：只跟 HTTP(S)，禁止 HTTPS 降级到 HTTP，最多 5 跳
///
/// 默认策略会跟随任意跳转。上游被篡改时，一次 `https -> http` 跳转就能把
/// 后续请求降成明文；跨协议跳转（例如 `file:`）也不该由下载器跟随。
fn redirect_policy() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= 5 {
            return attempt.error(std::io::Error::other("too many redirects"));
        }
        let scheme = attempt.url().scheme().to_owned();
        if !matches!(scheme.as_str(), "http" | "https") {
            return attempt.error(std::io::Error::other(format!(
                "unsupported redirect scheme: {scheme}"
            )));
        }
        let downgrade = attempt
            .previous()
            .last()
            .is_some_and(|previous| previous.scheme() == "https" && scheme == "http");
        if downgrade {
            return attempt.error(std::io::Error::other(
                "refusing to downgrade an https redirect to http",
            ));
        }
        attempt.follow()
    })
}

/// 请求 URL 只接受 HTTP(S)
fn ensure_http_url(url: &Url) -> Result<(), SourceError> {
    match url.scheme() {
        "http" | "https" => Ok(()),
        other => Err(SourceError::Decode(Box::new(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("unsupported URL scheme: {other}"),
        )))),
    }
}

/// 字符串形式的 URL 校验后返回解析结果
fn parse_http_url(url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(url).map_err(|err| SourceError::Decode(Box::new(err)))?;
    ensure_http_url(&parsed)?;
    Ok(parsed)
}

/// 元数据响应体的上限
///
/// 上游正常返回是 KB 到数 MB（搜索结果、版本列表）；上限只兜异常响应，
/// 避免一次请求把任意大的 body 读进内存。
const RESPONSE_LIMIT: usize = 16 * 1024 * 1024;
/// 失败后重试一次前的等待
///
/// 上游的 429 / 5xx 多是瞬时排队或实例切换；一次短退避足以跨过，过长的
/// 退避会把单条命令拖慢，调用方自己的重试策略仍然保留。
const RETRY_DELAY: Duration = Duration::from_millis(250);

/// 发一个幂等请求，传输错误或 429 / 5xx 时重试一次
///
/// 只用于元数据 GET / HEAD。POST 不在此列：写请求重放可能重复生效，重试
/// 必须由明确知道语义的调用方决定。
async fn send_with_retry<F>(mut build: F, url: &str) -> Result<reqwest::Response, SourceError>
where
    F: FnMut() -> reqwest::RequestBuilder,
{
    match build().send().await {
        Ok(response) if is_retryable_status(response.status()) => {
            tracing::debug!(
                %url,
                status = response.status().as_u16(),
                "metadata request returned a retryable status; retrying once"
            );
            tokio::time::sleep(RETRY_DELAY).await;
            build().send().await.map_err(map_transport)
        }
        Ok(response) => Ok(response),
        Err(err) => {
            tracing::debug!(%url, %err, "metadata request failed; retrying once");
            tokio::time::sleep(RETRY_DELAY).await;
            build().send().await.map_err(map_transport)
        }
    }
}

/// 上游状态是否值得原样重试一次
fn is_retryable_status(status: reqwest::StatusCode) -> bool {
    status == reqwest::StatusCode::TOO_MANY_REQUESTS || status.is_server_error()
}

/// 读取响应体，超过 [`RESPONSE_LIMIT`] 时报解码错误
///
/// `content_length` 只能提前拦住声明过大的响应；分块传输没有长度，必须
/// 边读边计数，否则上限形同虚设。
async fn read_body_limited(mut response: reqwest::Response) -> Result<Vec<u8>, SourceError> {
    if response
        .content_length()
        .is_some_and(|length| length > RESPONSE_LIMIT as u64)
    {
        return Err(SourceError::Decode(Box::new(std::io::Error::other(
            format!("response body exceeds {RESPONSE_LIMIT} bytes"),
        ))));
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(map_transport)? {
        if body.len() + chunk.len() > RESPONSE_LIMIT {
            return Err(SourceError::Decode(Box::new(std::io::Error::other(
                format!("response body exceeds {RESPONSE_LIMIT} bytes"),
            ))));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

/// 只读响应体开头 `limit` 字节并转成文本
///
/// 用于错误说明：不关心完整 body，也不该为了一句文案把超大响应读完。
async fn read_text_prefix(mut response: reqwest::Response, limit: usize) -> String {
    let mut body = Vec::new();
    while body.len() < limit {
        let Ok(Some(chunk)) = response.chunk().await else {
            break;
        };
        let take = (limit - body.len()).min(chunk.len());
        body.extend_from_slice(&chunk[..take]);
        if take < chunk.len() {
            break;
        }
    }
    String::from_utf8_lossy(&body).into_owned()
}

/// 已记住的重定向落点上限
///
/// 分区下载的入口地址是稳定的，几百条足以覆盖一次批量安装；写满后不再缓存，
/// 只让后续请求多走一次探测，不影响正确性。
const RESOLVED_CACHE_MAX: usize = 512;

/// 基于 HTTP 的字节来源
#[derive(Debug)]
pub struct HttpByteSource {
    http: Client,
    /// 入口地址到重定向落点的映射
    ///
    /// CDN 的常见形态：入口主机（如 `edge.forgecdn.net`）对**带 Range** 的
    /// 请求直接回 `404`，只有不带 Range 的请求才回 `302`。分段下载按入口地址
    /// 发 Range 就永远拿不到数据，而单流跟随重定向即可成功。这里记住入口地址
    /// 解析出的真实落点，让分段请求改发到落点。
    resolved: Mutex<HashMap<String, Url>>,
}

impl HttpByteSource {
    /// 构建字节来源
    ///
    /// # Errors
    ///
    /// HTTP 客户端构建失败时返回 [`SourceError::Init`]
    pub fn new() -> Result<Self, SourceError> {
        Ok(Self {
            http: build_stream_client()?,
            resolved: Mutex::new(HashMap::new()),
        })
    }

    fn lock_resolved(&self) -> std::sync::MutexGuard<'_, HashMap<String, Url>> {
        // 缓存只做加速，持锁期间不执行任何可能 panic 的操作；即使上一次持锁
        // 线程中途 panic，污染的数据结构本身仍可用，直接取回即可。
        self.resolved
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// 记住入口地址到落点的映射；落点与入口相同则无需记录
    fn remember_redirect(&self, requested: &Url, resolved: &Url) {
        if requested == resolved {
            return;
        }
        let mut cache = self.lock_resolved();
        if cache.len() < RESOLVED_CACHE_MAX {
            cache.insert(requested.as_str().to_owned(), resolved.clone());
        }
    }

    fn cached_redirect(&self, requested: &Url) -> Option<Url> {
        self.lock_resolved().get(requested.as_str()).cloned()
    }

    /// 用不带 Range 的 HEAD 探测入口地址被重定向到哪里
    ///
    /// 只有分段请求已经失败时才调用。HEAD 跟随重定向成功且落点与入口不同
    /// 才返回落点，否则返回 `None` 让调用方保留原始错误。
    async fn redirect_target(&self, location: &Url) -> Option<Url> {
        let response = self.http.head(location.clone()).send().await.ok()?;
        if !response.status().is_success() {
            return None;
        }
        let resolved = response.url().clone();
        (resolved != *location).then_some(resolved)
    }

    /// 向给定地址发一次带 Range 的 GET，要求上游以 `206` 返回区间
    ///
    /// 名额随响应体一起交出：区间读完、读者被丢弃时才归还。
    async fn request_range(
        &self,
        location: &Url,
        range: &RangeInclusive<u64>,
    ) -> Result<HttpBody, SourceError> {
        let body = HttpBody::open(self.http.get(location.clone()).header(
            reqwest::header::RANGE,
            format!("bytes={}-{}", range.start(), range.end()),
        ))
        .await?;
        let status = body.response.status();
        if status != reqwest::StatusCode::PARTIAL_CONTENT {
            return Err(SourceError::Status {
                status: status.as_u16(),
            });
        }
        Ok(body)
    }

    /// 校验区间响应的 `Content-Range` 并交出响应体
    ///
    /// `body` 在 `Err` 分支里随函数返回被丢弃，名额随之归还。
    fn finish_range(
        body: HttpBody,
        range: &RangeInclusive<u64>,
    ) -> Result<Box<dyn ByteReader>, SourceError> {
        let expected_prefix = format!("bytes {}-{}/", range.start(), range.end());
        let content_range = body
            .response
            .headers()
            .get(reqwest::header::CONTENT_RANGE)
            .and_then(|value| value.to_str().ok())
            .ok_or_else(|| {
                SourceError::Decode(Box::new(std::io::Error::other("missing content-range")))
            })?;
        if !content_range.starts_with(&expected_prefix) {
            return Err(SourceError::Decode(Box::new(std::io::Error::other(
                format!(
                    "content-range mismatch: expected `{expected_prefix}*`, got `{content_range}`"
                ),
            ))));
        }
        Ok(Box::new(body))
    }
}

#[async_trait]
impl ByteSource for HttpByteSource {
    async fn open(&self, location: &Url) -> Result<Box<dyn ByteReader>, SourceError> {
        ensure_http_url(location)?;
        let body = HttpBody::open(self.http.get(location.clone())).await?;
        let status = body.response.status();
        if !status.is_success() {
            let code = status.as_u16();
            let message = extract_message(body.response).await;
            return Err(rejection(code, message));
        }
        Ok(Box::new(body))
    }
}

/// 上游响应体里可读的错误说明，最多取 [`MESSAGE_LIMIT`] 字节
///
/// 上游常以纯文本回一句原因（如 Fabric 的 `Unable to find valid version for
/// loader_version`），比只剩状态码有用得多；读不出来时返回空串。
const MESSAGE_LIMIT: usize = 512;

async fn extract_message(response: reqwest::Response) -> Option<String> {
    let text = read_text_prefix(response, MESSAGE_LIMIT * 4).await;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(trimmed.chars().take(MESSAGE_LIMIT).collect())
}

/// 非 2xx 的归类：有可读说明时用 [`SourceError::Upstream`] 保留原文，
/// 否则退回 [`SourceError::Status`]
fn rejection(status: u16, message: Option<String>) -> SourceError {
    message.map_or(SourceError::Status { status }, |message| {
        SourceError::Upstream { status, message }
    })
}

struct HttpBody {
    response: reqwest::Response,
    /// 在途连接名额：响应体读完、读者被丢弃时才归还
    _permit: OwnedSemaphorePermit,
}

impl HttpBody {
    /// 领取在途名额并发出请求
    ///
    /// 名额在发请求**之前**领取：排队中的任务不能先把套接字建起来再等。
    /// 等待名额同样可被上层取消（[`tokio::select`] 丢弃本 future 时名额一并归还）。
    async fn open(request: reqwest::RequestBuilder) -> Result<Self, SourceError> {
        Self::open_with(inflight_gate(), request).await
    }

    /// 用指定闸门发请求
    ///
    /// 生产走进程级 [`inflight_gate`]；测试传入私有闸门，断言不受同进程其它
    /// 测试占用的名额干扰。
    async fn open_with(
        gate: Arc<Semaphore>,
        request: reqwest::RequestBuilder,
    ) -> Result<Self, SourceError> {
        let permit = gate.acquire_owned().await.map_err(|_| {
            SourceError::Init(Box::new(std::io::Error::other("inflight gate closed")))
        })?;
        let response = request.send().await.map_err(map_transport)?;
        Ok(Self {
            response,
            _permit: permit,
        })
    }
}

#[async_trait]
impl ByteReader for HttpBody {
    async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, SourceError> {
        match self.response.chunk().await.map_err(map_transport)? {
            Some(bytes) => Ok(Some(bytes.to_vec())),
            None => Ok(None),
        }
    }
}

pub(crate) fn map_transport(err: reqwest::Error) -> SourceError {
    SourceError::Network(Box::new(err))
}

/// GET 并反序列化 JSON，各元数据源共用的唯一入口
///
/// - 非 2xx：`not_found_id` 非空且状态码为 404 时归为 [`SourceError::NotFound`]，
///   其余一律 [`SourceError::Status`]
/// - body 传输 / 解析错误：解析失败归 [`SourceError::Decode`]，其余归
///   [`SourceError::Network`]（与 `ByteSource` 侧分类保持一致）
///
/// # Errors
///
/// 网络失败、非成功状态码或 body 非法时返回 [`SourceError`]
pub(crate) async fn get_json<T>(
    client: &Client,
    url: &str,
    not_found_id: Option<VersionId>,
) -> Result<T, SourceError>
where
    T: DeserializeOwned,
{
    get_json_with(client, url, not_found_id, None).await
}

/// 带一个可选请求头的 [`get_json`]
///
/// 只用于需要鉴权的来源（CurseForge 的 `x-api-key`）。头值是密钥，日志与错误
/// 里**不得**出现：这里除拼接请求外不记录任何内容。
pub(crate) async fn get_json_with<T>(
    client: &Client,
    url: &str,
    not_found_id: Option<VersionId>,
    api_key: Option<&str>,
) -> Result<T, SourceError>
where
    T: DeserializeOwned,
{
    parse_http_url(url)?;
    let build = || match api_key {
        Some(key) => client.get(url).header("x-api-key", key),
        None => client.get(url),
    };
    let response = send_with_retry(build, url).await?;
    let status = response.status();
    if !status.is_success() {
        let code = status.as_u16();
        // 目标版本已判定不存在时不读 body：`NotFound` 比上游文案更贴合调用方语义
        if code == 404
            && let Some(id) = not_found_id
        {
            return Err(SourceError::NotFound(id));
        }
        return Err(rejection(code, extract_message(response).await));
    }
    let body = read_body_limited(response).await?;
    serde_json::from_slice(&body).map_err(|err| SourceError::Decode(Box::new(err)))
}

/// POST 一段 JSON body 并反序列化 JSON 响应
///
/// 供 Modrinth 的批量端点使用（`POST /version_files`）。错误归类与 [`get_json`]
/// 一致。`body` 是调用方已序列化好的 JSON 文本，而不是任意 `Serialize`
/// 值：`reqwest` 的 `.json()` 要求启用它的 `serde` feature，而本 crate 的
/// `reqwest` 只开了 `json`（响应侧），手工 `serde_json::to_string` 再以
/// `application/json` 发送既不依赖那层 feature，也让「本地序列化失败」在
/// 调用方就能处理。
///
/// # Errors
///
/// 网络失败、非成功状态码或响应非法时返回 [`SourceError`]
pub(crate) async fn post_json<T>(client: &Client, url: &str, body: &str) -> Result<T, SourceError>
where
    T: DeserializeOwned,
{
    parse_http_url(url)?;
    let response = client
        .post(url)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(body.to_owned())
        .send()
        .await
        .map_err(map_transport)?;
    let status = response.status();
    if !status.is_success() {
        return Err(rejection(status.as_u16(), extract_message(response).await));
    }
    let body = read_body_limited(response).await?;
    serde_json::from_slice(&body).map_err(|err| SourceError::Decode(Box::new(err)))
}

/// GET 并读取为纯文本，用于非 JSON 的小文件（如 Forge 的 `.sha1` 侧车）
///
/// 与 [`get_json`] 共用同一套错误归类：`not_found_id` 非空且状态码为 404 时归
/// 为 [`SourceError::NotFound`]，其余非 2xx 走 [`rejection`]。body 读取失败归
/// [`SourceError::Network`]。
///
/// # Errors
///
/// 网络失败、非成功状态码或 body 读取失败时返回 [`SourceError`]
pub(crate) async fn get_text(
    client: &Client,
    url: &str,
    not_found_id: Option<VersionId>,
) -> Result<String, SourceError> {
    parse_http_url(url)?;
    let response = send_with_retry(|| client.get(url), url).await?;
    let status = response.status();
    if !status.is_success() {
        let code = status.as_u16();
        if code == 404
            && let Some(id) = not_found_id
        {
            return Err(SourceError::NotFound(id));
        }
        return Err(rejection(code, extract_message(response).await));
    }
    let body = read_body_limited(response).await?;
    Ok(String::from_utf8_lossy(&body).into_owned())
}

/// 用 `HEAD` 取资源大小（字节）
///
/// 部分上游只给哈希、不给大小（如 Forge 的 `.sha1` 侧车），而下载器需要大小
/// 才能做长度校验与进度。取不到时返回 `None`——调用方应把大小当作「未声明」，
/// 而不是当成 0 做严格比对。
///
/// # Errors
///
/// 网络失败或非成功状态码时返回 [`SourceError`]；仅在「服务器不返回
/// `Content-Length`」时返回 `Ok(None)`
pub(crate) async fn head_size(client: &Client, url: &str) -> Result<Option<u64>, SourceError> {
    parse_http_url(url)?;
    let response = send_with_retry(|| client.head(url), url).await?;
    let status = response.status();
    if !status.is_success() {
        return Err(SourceError::Status {
            status: status.as_u16(),
        });
    }
    Ok(response
        .headers()
        .get(reqwest::header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|size| *size > 0))
}

#[async_trait]
impl RangeSource for HttpByteSource {
    async fn stat(&self, location: &Url) -> Result<RemoteStat, SourceError> {
        ensure_http_url(location)?;
        let response = self
            .http
            .head(location.clone())
            .send()
            .await
            .map_err(map_transport)?;
        let status = response.status();
        if !status.is_success() {
            return Err(SourceError::Status {
                status: status.as_u16(),
            });
        }
        // HEAD 已跟随重定向：这里拿到的是真实落点。记住它，分段请求才不会
        // 在只认普通请求的入口主机上被 Range 挡掉。
        self.remember_redirect(location, response.url());
        let supports_range = response
            .headers()
            .get(reqwest::header::ACCEPT_RANGES)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.contains("bytes"));
        let size = response
            .headers()
            .get(reqwest::header::CONTENT_LENGTH)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<u64>().ok())
            .ok_or_else(|| {
                SourceError::Decode(Box::new(std::io::Error::other("missing content-length")))
            })?;
        Ok(RemoteStat {
            size,
            supports_range,
        })
    }

    async fn open_range(
        &self,
        location: &Url,
        range: RangeInclusive<u64>,
    ) -> Result<Box<dyn ByteReader>, SourceError> {
        ensure_http_url(location)?;
        // `stat` 通常刚探测过同一地址，落点已在缓存里：直接对落点发 Range，
        // 不必每次分段都先撞一次入口主机的 404。
        if let Some(target) = self.cached_redirect(location) {
            let response = self.request_range(&target, &range).await?;
            return Self::finish_range(response, &range);
        }
        match self.request_range(location, &range).await {
            Ok(response) => Self::finish_range(response, &range),
            // 入口主机对带 Range 的请求回 404、对普通请求回 302 是 CDN 的常见
            // 形态。未经过 `stat` 记录落点时，用 HEAD 探一次落点再重试。
            Err(SourceError::Status { status: 404 }) => {
                let Some(target) = self.redirect_target(location).await else {
                    return Err(SourceError::Status { status: 404 });
                };
                self.remember_redirect(location, &target);
                let response = self.request_range(&target, &range).await?;
                Self::finish_range(response, &range)
            }
            Err(err) => Err(err),
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::expect_used,
        clippy::unwrap_used,
        reason = "测试夹具，失败直接 panic 才有用"
    )]

    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    /// 读掉一个请求头，再按给定状态码与 body 回应并关闭连接
    async fn respond(stream: &mut TcpStream, status: u16, body: &str) {
        let mut buf = [0_u8; 1024];
        let _ = stream.read(&mut buf).await;
        let response = format!(
            "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = stream.write_all(response.as_bytes()).await;
        let _ = stream.flush().await;
    }

    /// 只回响应头，声明一个超大的 `Content-Length`
    async fn respond_with_length(stream: &mut TcpStream, length: usize) {
        let mut buf = [0_u8; 1024];
        let _ = stream.read(&mut buf).await;
        let response =
            format!("HTTP/1.1 200 OK\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n");
        let _ = stream.write_all(response.as_bytes()).await;
        let _ = stream.flush().await;
    }

    /// 429 / 5xx 是瞬时失败：GET 应重试一次并拿到第二次的结果
    #[tokio::test]
    async fn get_retries_once_on_server_error() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let server = tokio::spawn(async move {
            let (mut first, _) = listener.accept().await.expect("first");
            respond(&mut first, 503, "busy").await;
            let (mut second, _) = listener.accept().await.expect("second");
            respond(&mut second, 200, "ok").await;
        });

        let client = build_client().expect("client");
        let text = get_text(&client, &format!("http://{addr}/x"), None)
            .await
            .expect("重试后应当成功");
        assert_eq!(text, "ok");
        server.await.expect("server");
    }

    /// 读请求行（`GET /x HTTP/1.1`）；读到空行或 EOF 为止
    async fn request_line(stream: &mut TcpStream) -> String {
        let mut buf = Vec::new();
        let mut chunk = [0_u8; 1024];
        while let Ok(read) = stream.read(&mut chunk).await {
            if read == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..read]);
            if buf.windows(4).any(|window| window == b"\r\n\r\n") {
                break;
            }
        }
        String::from_utf8_lossy(&buf)
            .lines()
            .next()
            .unwrap_or_default()
            .to_owned()
    }

    async fn send_text(stream: &mut TcpStream, response: &str) {
        let _ = stream.write_all(response.as_bytes()).await;
        let _ = stream.flush().await;
    }

    /// 入口主机：HEAD 回 302 指向 `target`，带 Range 的请求一律 404
    async fn serve_entry(stream: &mut TcpStream, target: &str) {
        let line = request_line(stream).await;
        if line.starts_with("HEAD ") {
            send_text(
                stream,
                &format!(
                    "HTTP/1.1 302 Found\r\nLocation: {target}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                ),
            )
            .await;
        } else {
            send_text(
                stream,
                "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )
            .await;
        }
    }

    /// 落点主机：HEAD 声明长度与范围支持，GET 按给定区间回 206
    async fn serve_target(stream: &mut TcpStream, payload: &[u8], range: (u64, u64)) {
        let line = request_line(stream).await;
        if line.starts_with("HEAD ") {
            send_text(
                stream,
                &format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n",
                    payload.len()
                ),
            )
            .await;
            return;
        }
        let (start, end) = range;
        let start = usize::try_from(start).expect("range start fits usize");
        let end = usize::try_from(end).expect("range end fits usize");
        let body = &payload[start..=end];
        let mut response = format!(
            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            payload.len(),
            body.len()
        )
        .into_bytes();
        response.extend_from_slice(body);
        let _ = stream.write_all(&response).await;
        let _ = stream.flush().await;
    }

    /// HEAD 跟随重定向拿到的落点被记住后，分段请求直接发往落点，
    /// 不再撞入口主机的 Range 404
    #[tokio::test]
    async fn stat_records_redirect_so_range_skips_entry() {
        let payload = b"redirected-range-payload";
        let end = payload.len() as u64 - 1;

        let target_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind target");
        let target_addr = target_listener.local_addr().expect("target addr");
        let target = format!("http://{target_addr}/file");
        let target_task = tokio::spawn({
            let payload = payload.to_vec();
            async move {
                for _ in 0..2 {
                    let (mut stream, _) = target_listener.accept().await.expect("target accept");
                    serve_target(&mut stream, &payload, (0, end)).await;
                }
            }
        });

        let entry_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind entry");
        let entry_addr = entry_listener.local_addr().expect("entry addr");
        let entry_task = tokio::spawn({
            let target = target.clone();
            async move {
                let (mut stream, _) = entry_listener.accept().await.expect("entry accept");
                serve_entry(&mut stream, &target).await;
                // 只接一个连接：stat 之后再发往入口会直接建连失败
            }
        });

        let source = HttpByteSource::new().expect("source");
        let location = Url::parse(&format!("http://{entry_addr}/file")).expect("url");
        let stat = source.stat(&location).await.expect("stat");
        assert_eq!(stat.size, payload.len() as u64);
        assert!(stat.supports_range);
        // 等入口监听关闭：此后分段请求若仍走入口必然失败
        entry_task.await.expect("entry");

        let mut reader = source
            .open_range(&location, 0..=end)
            .await
            .expect("落点应能返回区间");
        let mut body = Vec::new();
        while let Some(chunk) = reader.next_chunk().await.expect("chunk") {
            body.extend_from_slice(&chunk);
        }
        assert_eq!(body, payload);
        target_task.await.expect("target");
    }

    /// 没经过 `stat` 时，区间 404 应通过 HEAD 探出落点并重试一次
    #[tokio::test]
    async fn open_range_resolves_redirect_when_stat_skipped() {
        let payload = b"self-healing-range-payload";
        let end = payload.len() as u64 - 1;

        let target_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind target");
        let target_addr = target_listener.local_addr().expect("target addr");
        let target = format!("http://{target_addr}/file");
        let target_task = tokio::spawn({
            let payload = payload.to_vec();
            async move {
                // HEAD（跟随 302）与随后的区间 GET 会各占一条连接
                while let Ok((mut stream, _)) = target_listener.accept().await {
                    serve_target(&mut stream, &payload, (0, end)).await;
                }
            }
        });

        let entry_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind entry");
        let entry_addr = entry_listener.local_addr().expect("entry addr");
        let entry_task = tokio::spawn({
            let target = target.clone();
            async move {
                // 先收到带 Range 的 GET（404），再收到探测用的 HEAD（302）
                while let Ok((mut stream, _)) = entry_listener.accept().await {
                    serve_entry(&mut stream, &target).await;
                }
            }
        });

        let source = HttpByteSource::new().expect("source");
        let location = Url::parse(&format!("http://{entry_addr}/file")).expect("url");
        let mut reader = source
            .open_range(&location, 0..=end)
            .await
            .expect("应探测落点后成功");
        let mut body = Vec::new();
        while let Some(chunk) = reader.next_chunk().await.expect("chunk") {
            body.extend_from_slice(&chunk);
        }
        assert_eq!(body, payload);
        entry_task.abort();
        target_task.abort();
    }

    /// 在途连接闸门：未归还的读者占着名额，后续读者必须排队
    ///
    /// 这是 `Too many open files` 的直接对策：同时打开的响应体数量被闸门卡住，
    /// 而不是随批量并发 × 分段并发无限增长。
    ///
    /// 用私有闸门而不是进程级那份：后者被同进程所有 HTTP 测试共享，任何并发
    /// 用例借还名额都会让这里的精确断言变成随机失败。
    #[tokio::test]
    async fn inflight_gate_caps_open_readers() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let server = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    respond(&mut stream, 200, "x").await;
                });
            }
        });

        let gate = Arc::new(Semaphore::new(2));
        let client = Client::new();
        let location = Url::parse(&format!("http://{addr}/file")).expect("url");
        let open = || HttpBody::open_with(Arc::clone(&gate), client.get(location.clone()));

        // 把两个名额都占住：新读者只能排队
        let first = gate.clone().acquire_owned().await.expect("acquire");
        let second = gate.clone().acquire_owned().await.expect("acquire");
        let pending = tokio::time::timeout(Duration::from_millis(100), open()).await;
        assert!(pending.is_err(), "名额被占满时不应建连");

        // 归还一个名额：排队的读者立刻拿到
        drop(second);
        let body = tokio::time::timeout(Duration::from_secs(5), open())
            .await
            .expect("名额归还后应能建连")
            .expect("open");
        assert_eq!(
            gate.available_permits(),
            0,
            "第三个读者仍被最后一个名额挡住"
        );

        // 读者读完并丢弃：名额归还
        let mut body = body;
        while body.next_chunk().await.expect("chunk").is_some() {}
        drop(body);
        let released = tokio::time::timeout(Duration::from_secs(5), async {
            while gate.available_permits() == 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        assert!(released.is_ok(), "读者丢弃后名额应归还");
        drop(first);
        assert_eq!(gate.available_permits(), 2);
        server.abort();
    }

    /// 声明超大的响应体在读取前就被拒绝，不按 Content-Length 预分配内存
    #[tokio::test]
    async fn rejects_oversized_response_body() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.expect("accept");
            respond_with_length(&mut stream, RESPONSE_LIMIT + 1).await;
        });

        let client = build_client().expect("client");
        let err = get_text(&client, &format!("http://{addr}/x"), None)
            .await
            .expect_err("超限响应应报错");
        assert!(matches!(err, SourceError::Decode(_)), "{err:?}");
        server.await.expect("server");
    }
}
