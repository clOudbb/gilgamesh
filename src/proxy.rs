//! Resolve desktop proxies for one download. Never mutate the application's environment.
use std::{env, process::Command};
use url::Url;

#[derive(Default)]
struct Proxies {
    http: Option<String>,
    https: Option<String>,
    socks: Option<String>,
    exceptions: Vec<String>,
}

fn configured(key: &str) -> bool {
    [key.to_owned(), key.to_ascii_uppercase()]
        .iter()
        .any(|name| env::var_os(name).is_some_and(|s| !s.is_empty()))
}

#[derive(Clone, Copy)]
pub enum Client {
    CurlHttps,
    Requests,
}

impl Client {
    pub fn configure(self, command: &mut Command) {
        self.configure_with(command, configured, system);
    }

    fn configure_with(
        self,
        command: &mut Command,
        has: impl Fn(&str) -> bool,
        read: impl FnOnce() -> Proxies,
    ) {
        let http = matches!(self, Self::Requests) && !has("http_proxy");
        let https = !has("https_proxy");
        if has("all_proxy") || !(http || https) {
            return;
        }
        let settings = read();
        // Only curl includes SOCKS support in the current bundle.
        let socks = settings
            .socks
            .as_ref()
            .filter(|_| matches!(self, Self::CurlHttps));
        let mut applied = false;
        for (name, missing, proxy) in [
            ("http_proxy", http, settings.http.as_ref()),
            ("https_proxy", https, settings.https.as_ref()),
        ] {
            if missing && let Some(address) = proxy.or(socks) {
                command.env(name, address);
                applied = true;
            }
        }
        if applied && !has("no_proxy") {
            command.env("no_proxy", bypass_list(&settings.exceptions));
        }
    }
}

fn bypass_list(exceptions: &[String]) -> String {
    let mut bypass = vec![String::from("localhost"), "127.0.0.1".into(), "::1".into()];
    for item in exceptions {
        let item = item.trim();
        if item == "*" {
            return "*".into();
        }
        let host = item.strip_prefix("*.").unwrap_or(item);
        if host.is_empty()
            || host.eq_ignore_ascii_case("<local>")
            || host.contains([',', ';', '\r', '\n'])
        {
            continue;
        }
        let rule = if host.contains('*') {
            let Some(cidr) = ipv4_wildcard(item) else {
                continue;
            };
            cidr
        } else {
            host.to_owned()
        };
        if !bypass.contains(&rule) {
            bypass.push(rule);
        }
    }
    bypass.join(",")
}

// Windows accepts both 192.168.* and 192.168.*.*. curl and Requests use CIDR.
fn ipv4_wildcard(pattern: &str) -> Option<String> {
    let prefix = pattern.trim_end_matches(".*");
    if prefix == pattern || pattern.split('.').count() > 4 {
        return None;
    }
    let mut octets = [0u8; 4];
    let mut bits = 0;
    for (byte, part) in octets.iter_mut().zip(prefix.split('.')) {
        *byte = part.parse().ok()?;
        bits += 8;
    }
    Some(format!("{}/{bits}", std::net::Ipv4Addr::from(octets)))
}

fn endpoint(address: &str, default_scheme: &str) -> Option<String> {
    let address = address.trim();
    if address.is_empty()
        || address.contains(['@', '?', '#', '\\'])
        || address.chars().any(char::is_whitespace)
    {
        return None;
    }
    let url = if address.contains("://") {
        Url::parse(address)
    } else {
        Url::parse(&format!("{default_scheme}://{address}"))
    }
    .ok()?;
    if !matches!(
        url.scheme(),
        "http" | "https" | "socks4" | "socks4a" | "socks5" | "socks5h"
    ) || !matches!(url.path(), "" | "/")
    {
        return None;
    }
    let port = url.port_or_known_default().filter(|&port| port != 0)?;
    Some(format!("{}://{}:{port}", url.scheme(), url.host()?))
}

#[cfg(target_os = "macos")]
fn system() -> Proxies {
    Command::new("/usr/sbin/scutil")
        .arg("--proxy")
        .output()
        .ok()
        .filter(|out| out.status.success())
        .map(|out| mac_settings(&String::from_utf8_lossy(&out.stdout)))
        .unwrap_or_default()
}

#[cfg(any(target_os = "macos", test))]
fn mac_settings(text: &str) -> Proxies {
    let fields: std::collections::HashMap<_, _> = text
        .lines()
        .filter_map(|line| line.strip_prefix("  ")?.split_once(" : "))
        .filter(|(key, _)| !key.starts_with(' '))
        .collect();
    let read = |kind: &str, scheme| {
        let field = |suffix| fields.get(format!("{kind}{suffix}").as_str()).copied();
        if field("Enable")? != "1" {
            return None;
        }
        let host = field("Proxy")?;
        let port = field("Port")?.parse::<u16>().ok()?;
        if host.parse::<std::net::Ipv6Addr>().is_ok() {
            endpoint(&format!("[{host}]:{port}"), scheme)
        } else {
            endpoint(&format!("{host}:{port}"), scheme)
        }
    };
    let exceptions = text
        .lines()
        .skip_while(|s| !s.starts_with("  ExceptionsList : "))
        .skip(1)
        .take_while(|s| s.starts_with("    "))
        .filter_map(|s| s.split_once(" : ").map(|(_, v)| v.to_owned()))
        .collect();
    Proxies {
        http: read("HTTP", "http"),
        https: read("HTTPS", "http"),
        socks: read("SOCKS", "socks5h"),
        exceptions,
    }
}

#[cfg(windows)]
fn system() -> Proxies {
    use std::os::windows::process::CommandExt;
    let Some(root) = env::var_os("SystemRoot") else {
        return Proxies::default();
    };
    let result = Command::new(std::path::PathBuf::from(root).join("System32/reg.exe"))
        .creation_flags(0x08000000)
        .args([
            "query",
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings",
        ])
        .output();
    let Ok(out) = result else {
        return Proxies::default();
    };
    if !out.status.success() {
        return Proxies::default();
    }
    registry_settings(&String::from_utf8_lossy(&out.stdout))
}

#[cfg(any(windows, test))]
fn registry_settings(settings: &str) -> Proxies {
    let get = |key: &str| {
        settings.lines().find_map(|line| {
            let mut words = line.split_whitespace();
            if !words.next()?.eq_ignore_ascii_case(key) {
                return None;
            }
            let kind = words.next()?;
            Some(line.split_once(kind)?.1.trim())
        })
    };
    if get("ProxyEnable") != Some("0x1") {
        return Proxies::default();
    }
    windows_settings(
        get("ProxyServer").unwrap_or_default(),
        get("ProxyOverride").unwrap_or_default(),
    )
}

#[cfg(any(windows, test))]
fn windows_settings(server: &str, bypass: &str) -> Proxies {
    let mut proxy = Proxies {
        exceptions: bypass.split(';').map(String::from).collect(),
        ..Default::default()
    };
    if server.contains('=') {
        for pair in server.split(';') {
            if let Some((key, value)) = pair.split_once('=') {
                match key.trim().to_ascii_lowercase().as_str() {
                    "http" => proxy.http = endpoint(value, "http"),
                    "https" => proxy.https = endpoint(value, "http"),
                    "socks" => proxy.socks = endpoint(value, "socks5h"),
                    _ => {}
                }
            }
        }
    } else {
        proxy.http = endpoint(server, "http");
        proxy.https = proxy.http.clone();
    }
    proxy
}

#[cfg(not(any(target_os = "macos", windows)))]
fn system() -> Proxies {
    Proxies::default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn configured_env(
        client: Client,
        inherited: &[&str],
        settings: Proxies,
    ) -> std::collections::HashMap<String, String> {
        let mut cmd = Command::new("test");
        client.configure_with(&mut cmd, |name| inherited.contains(&name), || settings);
        assert_eq!(cmd.get_args().count(), 0);
        cmd.get_envs()
            .map(|(key, value)| {
                (
                    key.to_string_lossy().to_lowercase(),
                    value.unwrap().to_string_lossy().into_owned(),
                )
            })
            .collect()
    }

    const MAC: &str = "<dictionary> {
  ExceptionsList : <array> {
    0 : *.private.test
    1 : 10.0.0.0/8
  }
  HTTPEnable : 1
  HTTPPort : 80
  HTTPProxy : localhost
  HTTPSEnable : 1
  HTTPSPort : 8123
  HTTPSProxy : 127.0.0.1
  SOCKSEnable : 1
  SOCKSProxy : ::1
  SOCKSPort : 1080
}";

    #[test]
    fn desktop_https_proxy_is_a_connect_endpoint_for_both_downloaders() {
        for client in [Client::Requests, Client::CurlHttps] {
            let settings = configured_env(client, &[], mac_settings(MAC));
            assert_eq!(settings["https_proxy"], "http://127.0.0.1:8123");
            assert_eq!(
                settings["no_proxy"],
                "localhost,127.0.0.1,::1,private.test,10.0.0.0/8"
            );
        }
    }

    #[test]
    fn preserve_explicit_proxies_and_bypass_rules() {
        for (client, keys) in [
            (Client::CurlHttps, vec!["https_proxy"]),
            (Client::Requests, vec!["all_proxy"]),
            (Client::Requests, vec!["http_proxy", "https_proxy"]),
        ] {
            client.configure_with(
                &mut Command::new("test"),
                |key| keys.contains(&key),
                || panic!("no need for system config"),
            );
        }
        let settings = configured_env(
            Client::Requests,
            &["https_proxy", "no_proxy"],
            mac_settings(MAC),
        );
        assert_eq!(settings.len(), 1);
        assert_eq!(settings["http_proxy"], "http://localhost:80");
    }

    #[test]
    fn disabled_https_uses_system_socks_with_remote_dns() {
        let mac = MAC.replace("HTTPSEnable : 1", "HTTPSEnable : 0");
        let env = configured_env(Client::CurlHttps, &[], mac_settings(&mac));
        assert_eq!(env["https_proxy"], "socks5h://[::1]:1080");
        let disabled = mac.replace("SOCKSEnable : 1", "SOCKSEnable : 0");
        assert!(configured_env(Client::CurlHttps, &[], mac_settings(&disabled)).is_empty());
    }

    #[test]
    fn windows_manual_single_and_per_protocol_proxies() {
        let reg = "    ProxyEnable    REG_DWORD    0x1\r\n    ProxyServer    REG_SZ    http=proxy.test:8080;https=secure.test:8888;socks=localhost:1080\r\n    ProxyOverride    REG_SZ    *.internal.test;<local>";
        let env = configured_env(Client::Requests, &[], registry_settings(reg));
        assert_eq!(env["http_proxy"], "http://proxy.test:8080");
        assert_eq!(env["https_proxy"], "http://secure.test:8888");
        assert_eq!(env["no_proxy"], "localhost,127.0.0.1,::1,internal.test");
        assert!(
            configured_env(
                Client::Requests,
                &[],
                registry_settings(&reg.replace("0x1", "0x0"))
            )
            .is_empty()
        );
        let env = configured_env(
            Client::Requests,
            &[],
            windows_settings("localhost:8080", ""),
        );
        assert_eq!(env["http_proxy"], env["https_proxy"]);
    }

    #[test]
    fn translate_desktop_bypass_lists_without_broadening_invalid_patterns() {
        for client in [Client::CurlHttps, Client::Requests] {
            let settings = windows_settings(
                "localhost:8080",
                "10.*;192.168.*.*;172.16.1.*;10.*.3.*;*.private.test;*.*;*.private.test",
            );
            let env = configured_env(client, &[], settings);
            assert_eq!(
                env["no_proxy"],
                "localhost,127.0.0.1,::1,10.0.0.0/8,192.168.0.0/16,172.16.1.0/24,private.test"
            );
            let all = windows_settings("localhost:8080", "localhost;*");
            assert_eq!(configured_env(client, &[], all)["no_proxy"], "*");
        }
    }

    #[test]
    fn proxy_changes_apply_to_the_next_command_only() {
        let mut first = Command::new("first");
        let mut next = Command::new("next");
        for (cmd, port) in [(&mut first, 8123), (&mut next, 8456)] {
            Client::CurlHttps.configure_with(
                cmd,
                |_| false,
                || mac_settings(&MAC.replace("8123", &port.to_string())),
            );
        }
        let address = |cmd: &Command| {
            cmd.get_envs()
                .find(|(name, _)| name.eq_ignore_ascii_case("https_proxy"))
                .and_then(|(_, value)| value)
                .map(|value| value.to_string_lossy().into_owned())
        };
        assert_eq!(address(&first).as_deref(), Some("http://127.0.0.1:8123"));
        assert_eq!(address(&next).as_deref(), Some("http://127.0.0.1:8456"));
    }

    #[test]
    fn malformed_system_proxy_is_not_forwarded() {
        for server in [
            "127.0.0.1:0",
            "127.0.0.1:65536",
            "bad host:8080",
            "file:///tmp/proxy",
            "user:pass@proxy.test:8080",
        ] {
            assert!(configured_env(Client::Requests, &[], windows_settings(server, "")).is_empty());
        }
    }
}
