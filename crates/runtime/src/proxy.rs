//! JVM 代理参数
//!
//! mcsup 自身的 HTTP 走 reqwest 的 `system-proxy`，能读取操作系统代理；但由
//! mcsup 拉起的 `java` 子进程不会自动继承这套设置。三处缺口：
//!
//! - Linux 上 JDK 不实现系统代理，`java.net.useSystemProxies` 无效
//! - Windows 上 JDK 默认不读系统代理，必须显式打开该属性
//! - 环境变量里的 `HTTP(S)_PROXY` 不会被 JVM 自动读取
//!
//! 这里把系统代理开关与环境变量翻译成 JVM 的 `-D` 参数，注入安装器与服务端
//! 命令行，让所有外部下载尽量复用同一套代理。命令行参数优先于
//! `JAVA_TOOL_OPTIONS`，用户仍可用后者覆盖。
//!
//! 代理 URL 里的 userinfo 会被丢弃：JVM 代理参数不接受凭据，写进命令行还会
//! 让密钥出现在进程列表里。

use std::env;

/// 传给 JVM 的代理参数
#[must_use]
pub(crate) fn jvm_args() -> Vec<String> {
    jvm_args_from(|name| env::var(name).ok())
}

/// 代理协议：HTTP 代理或 SOCKS 代理
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Http,
    Socks,
}

/// 解析后的代理端点
#[derive(Debug, Clone, PartialEq, Eq)]
struct Endpoint {
    host: String,
    port: u16,
}

/// 从给定的环境变量读取并生成 JVM 参数（测试注入用）
fn jvm_args_from<F>(var: F) -> Vec<String>
where
    F: Fn(&str) -> Option<String>,
{
    // 先让 JVM 打开系统代理：macOS / Windows 由 JDK 自己读取系统设置。
    // 显式的 `-Dhttp.proxyHost` 等属性优先级更高，环境变量仍能覆盖。
    let mut args = vec!["-Djava.net.useSystemProxies=true".to_owned()];

    let all = parse_value(&var, &["ALL_PROXY", "all_proxy"]);
    let http = parse_value(&var, &["HTTP_PROXY", "http_proxy"]).or_else(|| all.clone());
    let https = parse_value(&var, &["HTTPS_PROXY", "https_proxy"]).or_else(|| all.clone());

    let mut socks = None;
    if let Some((kind, endpoint)) = http {
        match kind {
            Kind::Http => push_http(&mut args, "http", &endpoint),
            Kind::Socks => socks = Some(endpoint),
        }
    }
    if let Some((kind, endpoint)) = https {
        match kind {
            Kind::Http => push_http(&mut args, "https", &endpoint),
            Kind::Socks => socks = Some(endpoint),
        }
    }
    if let Some(endpoint) = socks {
        args.push(format!("-DsocksProxyHost={}", endpoint.host));
        args.push(format!("-DsocksProxyPort={}", endpoint.port));
    }

    if let Some(raw) = first_value(&var, &["NO_PROXY", "no_proxy"]) {
        let hosts = non_proxy_hosts(&raw);
        if !hosts.is_empty() {
            args.push(format!("-Dhttp.nonProxyHosts={}", hosts.join("|")));
        }
    }

    args
}

/// 按顺序取第一个非空环境变量并解析
fn parse_value<F>(var: &F, names: &[&str]) -> Option<(Kind, Endpoint)>
where
    F: Fn(&str) -> Option<String>,
{
    first_value(var, names).and_then(|raw| parse_proxy(&raw))
}

/// 按顺序取第一个非空环境变量
fn first_value<F>(var: &F, names: &[&str]) -> Option<String>
where
    F: Fn(&str) -> Option<String>,
{
    names
        .iter()
        .find_map(|name| var(name))
        .map(|raw| raw.trim().to_owned())
        .filter(|raw| !raw.is_empty())
}

/// 解析代理 URL，接受 `scheme://host:port`、`host:port`、`host` 三种形态
fn parse_proxy(raw: &str) -> Option<(Kind, Endpoint)> {
    let (scheme, rest) = match raw.split_once("://") {
        Some((scheme, rest)) => (scheme.to_ascii_lowercase(), rest),
        None => ("http".to_owned(), raw),
    };
    let kind = match scheme.as_str() {
        "socks" | "socks4" | "socks4a" | "socks5" | "socks5h" => Kind::Socks,
        "http" | "https" => Kind::Http,
        // 不认识的协议不猜，避免把 `unix://` 之类塞给 JVM
        _ => return None,
    };
    // 代理只取 authority：路径、查询、片段都不参与
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    // 丢弃 userinfo：凭据不进命令行
    let authority = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    let (host, port) = split_host_port(authority, kind)?;
    Some((kind, Endpoint { host, port }))
}

/// 拆出 host 与端口；未写端口时用协议默认值
fn split_host_port(authority: &str, kind: Kind) -> Option<(String, u16)> {
    if authority.is_empty() {
        return None;
    }
    let default_port = match kind {
        Kind::Http => 80,
        Kind::Socks => 1080,
    };
    // 带方括号的 IPv6：`[::1]:7890`
    if let Some(rest) = authority.strip_prefix('[') {
        let (host, after) = rest.split_once(']')?;
        if host.is_empty() {
            return None;
        }
        let port = match after.strip_prefix(':') {
            Some(raw) => parse_port(raw)?,
            None if after.is_empty() => default_port,
            None => return None,
        };
        return Some((host.to_owned(), port));
    }
    // 无方括号的 IPv6 无法区分 host 与端口，直接跳过
    if authority.matches(':').count() > 1 {
        return None;
    }
    match authority.rsplit_once(':') {
        Some((host, raw)) if !host.is_empty() => Some((host.to_owned(), parse_port(raw)?)),
        Some(_) => None,
        None => Some((authority.to_owned(), default_port)),
    }
}

/// 端口必须是 1-65535
fn parse_port(raw: &str) -> Option<u16> {
    raw.parse::<u16>().ok().filter(|port| *port != 0)
}

/// 把 HTTP 代理端点写成两条 JVM 属性
fn push_http(args: &mut Vec<String>, scheme: &str, endpoint: &Endpoint) {
    args.push(format!("-D{scheme}.proxyHost={}", endpoint.host));
    args.push(format!("-D{scheme}.proxyPort={}", endpoint.port));
}

/// `NO_PROXY` 转成 JVM 的 `http.nonProxyHosts` 格式
///
/// JVM 用 `|` 分隔、只认 `*` 通配；CIDR 与 `*` 整体例外无法表达，跳过即可
/// ——漏掉一条例外最多是多走一次代理，不会让下载失败。
fn non_proxy_hosts(raw: &str) -> Vec<String> {
    raw.split([',', ' ', '\t', '\n'])
        .filter_map(|entry| {
            let entry = entry.trim();
            if entry.is_empty() || entry == "*" || entry.contains('/') {
                return None;
            }
            // `.example.com` 在 curl 里是后缀匹配，JVM 需要写成 `*.example.com`
            entry
                .strip_prefix('.')
                .map_or_else(|| Some(entry.to_owned()), |rest| Some(format!("*.{rest}")))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn args_from(pairs: &[(&str, &str)]) -> Vec<String> {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect();
        jvm_args_from(|name| map.get(name).cloned())
    }

    #[test]
    fn no_env_keeps_system_proxies_only() {
        assert_eq!(
            args_from(&[]),
            vec!["-Djava.net.useSystemProxies=true".to_owned()]
        );
    }

    #[test]
    fn http_and_https_env_become_jvm_properties() {
        let args = args_from(&[
            ("HTTP_PROXY", "http://10.0.0.2:8080"),
            ("HTTPS_PROXY", "http://10.0.0.3:8443"),
        ]);
        assert_eq!(
            args,
            vec![
                "-Djava.net.useSystemProxies=true".to_owned(),
                "-Dhttp.proxyHost=10.0.0.2".to_owned(),
                "-Dhttp.proxyPort=8080".to_owned(),
                "-Dhttps.proxyHost=10.0.0.3".to_owned(),
                "-Dhttps.proxyPort=8443".to_owned(),
            ]
        );
    }

    #[test]
    fn lowercase_env_and_default_port_are_accepted() {
        let args = args_from(&[("https_proxy", "proxy.local")]);
        assert!(args.contains(&"-Dhttps.proxyHost=proxy.local".to_owned()));
        assert!(args.contains(&"-Dhttps.proxyPort=80".to_owned()));
    }

    #[test]
    fn all_proxy_socks_is_translated() {
        let args = args_from(&[("ALL_PROXY", "socks5://127.0.0.1:7890")]);
        assert_eq!(
            args,
            vec![
                "-Djava.net.useSystemProxies=true".to_owned(),
                "-DsocksProxyHost=127.0.0.1".to_owned(),
                "-DsocksProxyPort=7890".to_owned(),
            ]
        );
    }

    #[test]
    fn userinfo_is_dropped_from_command_line() {
        let args = args_from(&[("HTTPS_PROXY", "http://user:secret@127.0.0.1:7890")]);
        assert!(args.contains(&"-Dhttps.proxyHost=127.0.0.1".to_owned()));
        assert!(!args.iter().any(|arg| arg.contains("secret")), "{args:?}");
    }

    #[test]
    fn no_proxy_becomes_non_proxy_hosts() {
        let args = args_from(&[
            ("HTTPS_PROXY", "http://127.0.0.1:7890"),
            ("NO_PROXY", "localhost, .example.com, 10.0.0.0/8"),
        ]);
        assert!(
            args.contains(&"-Dhttp.nonProxyHosts=localhost|*.example.com".to_owned()),
            "{args:?}"
        );
    }

    #[test]
    fn invalid_proxy_is_ignored() {
        let args = args_from(&[
            ("HTTP_PROXY", "http://[::1"),
            ("HTTPS_PROXY", "http://host:notaport"),
        ]);
        assert_eq!(args, vec!["-Djava.net.useSystemProxies=true".to_owned()]);
    }

    #[test]
    fn ipv6_proxy_is_supported_with_brackets() {
        let args = args_from(&[("HTTPS_PROXY", "http://[::1]:7890")]);
        assert!(args.contains(&"-Dhttps.proxyHost=::1".to_owned()));
        assert!(args.contains(&"-Dhttps.proxyPort=7890".to_owned()));
    }
}
