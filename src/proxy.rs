//! The proxy set in the system's settings. curl reads only the environment,
//! so on Windows and macOS hasty tells it, as Handy's client does by itself.
//! A script that chooses the proxy (PAC) is not read, as in Handy.

/// What to give curl: a proxy for each kind of address, and the hosts to
/// reach without it, as in NO_PROXY.
#[derive(Debug, Default, PartialEq)]
pub struct Proxy {
    pub http: String,
    pub https: String,
    pub direct: String,
}

/// The system's proxy. None without one, or when the environment names one,
/// which goes first.
pub fn system() -> Option<Proxy> {
    let named = ["http_proxy", "https_proxy", "HTTPS_PROXY", "all_proxy", "ALL_PROXY"];
    if named.iter().any(|v| std::env::var_os(v).is_some_and(|v| !v.is_empty())) {
        return None;
    }
    let p = read();
    (!p.http.is_empty() || !p.https.is_empty()).then_some(p)
}

/// curl, with the system's proxy and no console window.
pub fn curl() -> std::process::Command {
    let mut c = crate::util::quiet_command("curl");
    if let Some(p) = system() {
        for (name, v) in [("http_proxy", p.http), ("https_proxy", p.https)] {
            if !v.is_empty() {
                c.env(name, v);
            }
        }
        if !p.direct.is_empty() && std::env::var_os("NO_PROXY").or_else(|| std::env::var_os("no_proxy")).is_none() {
            c.env("no_proxy", p.direct);
        }
    }
    c
}

#[cfg(windows)]
fn read() -> Proxy {
    use crate::util::{read_hkcu, read_hkcu_number};
    const KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings";
    if read_hkcu_number(KEY, "ProxyEnable") != Some(1) {
        return Proxy::default();
    }
    from_windows(&read_hkcu(KEY, "ProxyServer").unwrap_or_default(), &read_hkcu(KEY, "ProxyOverride").unwrap_or_default())
}

#[cfg(target_os = "macos")]
fn read() -> Proxy {
    let out = std::process::Command::new("/usr/sbin/scutil").arg("--proxy").stdin(std::process::Stdio::null()).output();
    out.map(|o| from_mac(&String::from_utf8_lossy(&o.stdout))).unwrap_or_default()
}

/// On Linux the environment is all there is, as for Handy.
#[cfg(target_os = "linux")]
fn read() -> Proxy {
    Proxy::default()
}

/// One proxy for everything, or `http=host:port;https=host:port;socks=…`.
#[cfg(any(windows, test))]
fn from_windows(server: &str, except: &str) -> Proxy {
    let mut p = Proxy { direct: direct(except.split(';')), ..Default::default() };
    if !server.contains('=') {
        (p.http, p.https) = (server.trim().into(), server.trim().into());
        return p;
    }
    let of = |kind: &str| server.split(';').filter_map(|s| s.split_once('=')).find(|(k, _)| k.trim() == kind).map(|(_, v)| v.trim().to_string());
    let socks = of("socks").map(|s| format!("socks4a://{s}")).unwrap_or_default();
    p.http = of("http").unwrap_or_else(|| socks.clone());
    p.https = of("https").unwrap_or(socks);
    p
}

/// From what `scutil --proxy` prints.
#[cfg(any(target_os = "macos", test))]
fn from_mac(text: &str) -> Proxy {
    let of = |key: &str| text.lines().filter_map(|l| l.split_once(" : ")).find(|(k, _)| k.trim() == key).map(|(_, v)| v.trim());
    let on = |kind: &str| {
        let host = of(&format!("{kind}Proxy")).filter(|_| of(&format!("{kind}Enable")) == Some("1"))?;
        Some(of(&format!("{kind}Port")).map_or(host.to_string(), |p| format!("{host}:{p}")))
    };
    let socks = on("SOCKS").map(|s| format!("socks5h://{s}")).unwrap_or_default();
    let list = text.split_once("ExceptionsList").and_then(|(_, t)| t.split_once('{')).and_then(|(_, t)| t.split_once('}')).map_or("", |(t, _)| t);
    Proxy {
        http: on("HTTP").unwrap_or_else(|| socks.clone()),
        https: on("HTTPS").unwrap_or(socks),
        direct: direct(list.lines().filter_map(|l| Some(l.split_once(" : ")?.1))),
    }
}

/// Exceptions as curl takes them: a name covers what ends with it, there are
/// no wildcards, and a range of addresses is written with its length.
#[cfg(any(windows, target_os = "macos", test))]
fn direct<'a>(list: impl Iterator<Item = &'a str>) -> String {
    let one = |s: &str| -> Option<String> {
        let s = s.trim();
        let host = s.rsplit_once("://").map_or(s, |(_, h)| h);
        // "<local>", names without a dot, is nothing curl can be told.
        if host.is_empty() || host.starts_with('<') {
            return None;
        }
        let (numbers, len) = host.split_once('/').unwrap_or((host, ""));
        let parts: Vec<&str> = numbers.split('.').take_while(|p| p.parse::<u8>().is_ok()).collect();
        let whole = parts.len() == numbers.trim_end_matches(".*").split('.').count();
        if whole && !parts.is_empty() && (parts.len() < 4 || !len.is_empty()) {
            let len = if len.is_empty() { (parts.len() * 8).to_string() } else { len.into() };
            let full = parts.iter().copied().chain(["0"; 4]).take(4).collect::<Vec<_>>().join(".");
            return Some(format!("{full}/{len}"));
        }
        let name = host.trim_start_matches('*').trim_start_matches('.');
        (!name.is_empty() && !name.contains('*')).then(|| name.to_string())
    };
    list.filter_map(one).collect::<Vec<_>>().join(",")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_windows_keeps() {
        let p = from_windows("proxy.example:8080", "*.corp.example;<local>;192.168.*;10.1.2.3");
        assert_eq!(p, Proxy { http: "proxy.example:8080".into(), https: "proxy.example:8080".into(), direct: "corp.example,192.168.0.0/16,10.1.2.3".into() });
        let p = from_windows("http=a:1;https=b:2;ftp=c:3", "");
        assert_eq!((p.http.as_str(), p.https.as_str(), p.direct.as_str()), ("a:1", "b:2", ""));
        assert_eq!(from_windows("socks=s:9", "").https, "socks4a://s:9");
    }

    #[test]
    fn reads_what_scutil_prints() {
        let text = "<dictionary> {\n  ExceptionsList : <array> {\n    0 : *.local\n    1 : 169.254/16\n  }\n  FTPPassive : 1\n  HTTPEnable : 0\n  HTTPProxy : old\n  HTTPSEnable : 1\n  HTTPSPort : 3128\n  HTTPSProxy : proxy.example\n}\n";
        assert_eq!(from_mac(text), Proxy { http: String::new(), https: "proxy.example:3128".into(), direct: "local,169.254.0.0/16".into() });
        assert_eq!(from_mac("<dictionary> {\n  FTPPassive : 1\n}\n"), Proxy::default());
    }
}
