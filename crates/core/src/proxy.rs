//! Proxy settings: checking the form and describing TDLib's list.

use std::fmt;

use serde_json::{Value, json};

/// A proxy to add, checked and ready for `addProxy`.
#[derive(Clone, PartialEq, Eq)]
pub struct ProxySpec {
    server: String,
    port: i32,
    kind: Kind,
}

#[derive(Clone, PartialEq, Eq)]
enum Kind {
    Socks5 { login: String, password: String },
    Mtproto { secret: String },
}

// Secrets and passwords must not reach the log.
impl fmt::Debug for ProxySpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ProxySpec")
    }
}

impl ProxySpec {
    /// Checks the form. An empty secret means a SOCKS5 proxy (login and
    /// password optional); a secret means an MTProto proxy.
    pub fn from_form(
        server: &str,
        port: &str,
        secret: &str,
        login: &str,
        password: &str,
    ) -> Result<Self, String> {
        let server = server.trim();
        if server.is_empty() || server.len() > 253 || server.chars().any(char::is_whitespace) {
            return Err("Укажите адрес сервера без пробелов.".to_owned());
        }
        let port: i32 = port
            .trim()
            .parse()
            .ok()
            .filter(|port| (1..=65_535).contains(port))
            .ok_or_else(|| "Порт — число от 1 до 65535.".to_owned())?;
        let secret = secret.trim();
        let kind = if secret.is_empty() {
            Kind::Socks5 {
                login: login.trim().to_owned(),
                password: password.to_owned(),
            }
        } else if secret.len().is_multiple_of(2) && secret.chars().all(|c| c.is_ascii_hexdigit()) {
            Kind::Mtproto {
                secret: secret.to_ascii_lowercase(),
            }
        } else {
            return Err(
                "Секрет — строка из hex-символов (0-9, a-f). Если у вас ссылка, вставьте её целиком."
                    .to_owned(),
            );
        };
        Ok(Self {
            server: server.to_owned(),
            port,
            kind,
        })
    }

    /// The `proxy` object for `addProxy`.
    pub fn to_json(&self) -> Value {
        let kind = match &self.kind {
            Kind::Socks5 { login, password } => json!({
                "@type": "proxyTypeSocks5", "username": login, "password": password,
            }),
            Kind::Mtproto { secret } => json!({"@type": "proxyTypeMtproto", "secret": secret}),
        };
        json!({
            "@type": "proxy",
            "server": self.server,
            "port": self.port,
            "type": kind,
        })
    }
}

/// A row of the proxy list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProxyRow {
    pub id: i32,
    pub title: String,
    pub kind: String,
    pub enabled: bool,
}

/// Reads the `addedProxies` answer. Proxies without an id are skipped.
pub fn proxy_rows(reply: &Value) -> Vec<ProxyRow> {
    reply["proxies"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|added| {
            let id = i32::try_from(added["id"].as_i64()?).ok()?;
            let proxy = &added["proxy"];
            let kind = match proxy["type"]["@type"].as_str().unwrap_or_default() {
                "proxyTypeMtproto" => "MTProto",
                "proxyTypeSocks5" => "SOCKS5",
                "proxyTypeHttp" => "HTTP",
                _ => "Прокси",
            };
            Some(ProxyRow {
                id,
                title: format!(
                    "{}:{}",
                    proxy["server"].as_str().unwrap_or_default(),
                    proxy["port"].as_i64().unwrap_or_default()
                ),
                kind: kind.to_owned(),
                enabled: added["is_enabled"].as_bool().unwrap_or(false),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_secret_makes_socks5() {
        let spec =
            ProxySpec::from_form(" proxy.example.com ", "1080", "", " user ", "pa ss").unwrap();
        let json = spec.to_json();
        assert_eq!(json["server"], "proxy.example.com");
        assert_eq!(json["port"], 1080);
        assert_eq!(json["type"]["@type"], "proxyTypeSocks5");
        assert_eq!(json["type"]["username"], "user");
        assert_eq!(
            json["type"]["password"], "pa ss",
            "passwords are kept as typed"
        );
    }

    #[test]
    fn secret_makes_mtproto() {
        let spec = ProxySpec::from_form("1.2.3.4", "443", "DDab12cd", "", "").unwrap();
        let json = spec.to_json();
        assert_eq!(json["type"]["@type"], "proxyTypeMtproto");
        assert_eq!(json["type"]["secret"], "ddab12cd");
    }

    #[test]
    fn bad_forms_are_rejected() {
        assert!(ProxySpec::from_form("", "443", "", "", "").is_err());
        assert!(ProxySpec::from_form("a b", "443", "", "", "").is_err());
        assert!(ProxySpec::from_form("host", "0", "", "", "").is_err());
        assert!(ProxySpec::from_form("host", "65536", "", "", "").is_err());
        assert!(ProxySpec::from_form("host", "abc", "", "", "").is_err());
        assert!(ProxySpec::from_form("host", "443", "xyz1", "", "").is_err());
        assert!(
            ProxySpec::from_form("host", "443", "abc", "", "").is_err(),
            "odd length"
        );
    }

    #[test]
    fn debug_hides_secrets() {
        let spec = ProxySpec::from_form("host", "443", "abcd", "", "").unwrap();
        assert_eq!(format!("{spec:?}"), "ProxySpec");
    }

    #[test]
    fn list_is_read_from_the_reply() {
        let reply = json!({"@type": "addedProxies", "proxies": [
            {"id": 3, "is_enabled": true, "proxy": {
                "server": "a.b", "port": 443, "type": {"@type": "proxyTypeMtproto", "secret": "00"}}},
            {"id": 4, "is_enabled": false, "proxy": {
                "server": "c.d", "port": 1080, "type": {"@type": "proxyTypeSocks5"}}},
            {"is_enabled": false, "proxy": {}},
        ]});
        let rows = proxy_rows(&reply);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].title, "a.b:443");
        assert_eq!(rows[0].kind, "MTProto");
        assert!(rows[0].enabled && !rows[1].enabled);
        assert!(proxy_rows(&json!({})).is_empty());
    }
}
