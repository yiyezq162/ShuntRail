use std::{
    collections::BTreeSet,
    net::IpAddr,
    sync::{Arc, Mutex},
    time::Duration,
};

use cookie::Cookie;
use serde::{Serialize, de::DeserializeOwned};
use tauri::WebviewWindow;
use tokio::sync::oneshot;
use url::Url;

use super::RedactedCookieSummary;
use crate::{ProbeError, Result};

const PROFILE_MARKER: &str = "pay_profile_marker";
const LOGIN_FIXTURE_NAMES: &[&str] = &["shuntrail_httponly", "shuntrail_visible"];

pub fn is_domain_match(cookie_domain: &str, target_root: &str) -> bool {
    let domain = cookie_domain.strip_prefix('.').unwrap_or(cookie_domain);
    let root = target_root.strip_prefix('.').unwrap_or(target_root);
    if [domain, root]
        .iter()
        .any(|name| name.split('.').any(str::is_empty))
    {
        return false;
    }

    domain.eq_ignore_ascii_case(root)
        || (root.parse::<IpAddr>().is_err()
            && domain
                .to_ascii_lowercase()
                .strip_suffix(&root.to_ascii_lowercase())
                .is_some_and(|prefix| prefix.ends_with('.')))
}

// The synchronous cookie APIs are private to this module. Call them only inside
// spawn_blocking: WKWebView has to service cookie callbacks on its main thread.
// Enumerate the whole store so parent-domain cookies survive wry #1749.
fn extract_all_cookies(window: &WebviewWindow) -> Result<Vec<Cookie<'static>>> {
    window
        .cookies()
        .map_err(|_| ProbeError("Could not read the WebView cookie store."))
}

pub async fn read_cookies(window: WebviewWindow) -> Result<Vec<Cookie<'static>>> {
    tokio::task::spawn_blocking(move || extract_all_cookies(&window))
        .await
        .map_err(|_| ProbeError("Cookie worker did not complete."))?
}

pub fn filter_cookies_for_roots(
    cookies: Vec<Cookie<'static>>,
    roots: &[&str],
) -> Vec<Cookie<'static>> {
    cookies
        .into_iter()
        .filter(|cookie| {
            cookie
                .domain()
                .is_some_and(|domain| roots.iter().any(|root| is_domain_match(domain, root)))
        })
        .collect()
}

pub fn redact_cookies(cookies: &[Cookie<'static>]) -> Vec<RedactedCookieSummary> {
    cookies
        .iter()
        .map(|cookie| RedactedCookieSummary {
            name: cookie.name().to_owned(),
            domain: cookie.domain().map(str::to_owned),
            path: cookie.path().map(str::to_owned),
            http_only: cookie.http_only().unwrap_or_default(),
            secure: cookie.secure().unwrap_or_default(),
            same_site: cookie.same_site().map(|value| value.to_string()),
            has_expiry: cookie.expires_datetime().is_some() || cookie.max_age().is_some(),
        })
        .collect()
}

#[derive(Serialize)]
pub struct CookieHandoffReport {
    pub passed: bool,
    attempted: usize,
    verified: usize,
    missing_names: BTreeSet<String>,
    profile_marker_preserved: Option<bool>,
}

fn same_cookie(left: &Cookie<'_>, right: &Cookie<'_>) -> bool {
    left.name() == right.name()
        && left.path() == right.path()
        && left
            .domain()
            .unwrap_or_default()
            .eq_ignore_ascii_case(right.domain().unwrap_or_default())
        && left.value() == right.value()
        && left.http_only().unwrap_or_default() == right.http_only().unwrap_or_default()
        && left.secure().unwrap_or_default() == right.secure().unwrap_or_default()
}

fn stage_cookies_with_verify(
    target: &WebviewWindow,
    cookies: &[Cookie<'static>],
    verify_names: &[&str],
) -> Result<CookieHandoffReport> {
    let mut missing_names = BTreeSet::new();
    for cookie in cookies {
        let mut staged = cookie.clone();
        // Foundation treats the presence of either property as true, even
        // when Wry supplies the string "FALSE".
        if cfg!(target_os = "macos") {
            if staged.http_only() == Some(false) {
                staged.set_http_only(None);
            }
            if staged.secure() == Some(false) {
                staged.set_secure(None);
            }
        }
        if target.set_cookie(staged).is_err() {
            missing_names.insert(cookie.name().to_owned());
        }
    }

    // Tauri queues set_cookie and cannot report the native write result. A
    // readback must match the cookie identity, its value, and the security flags.
    let mut verified = 0;
    let mut absent = BTreeSet::new();
    for attempt in 0..10 {
        let stored = extract_all_cookies(target)?;
        verified = 0;
        absent.clear();
        for cookie in cookies {
            if stored
                .iter()
                .any(|candidate| same_cookie(cookie, candidate))
            {
                verified += 1;
            } else {
                absent.insert(cookie.name().to_owned());
            }
        }

        if absent.is_empty() || attempt == 9 {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }

    missing_names.append(&mut absent);
    missing_names.extend(
        verify_names
            .iter()
            .filter(|name| !cookies.iter().any(|cookie| cookie.name() == **name))
            .map(|name| (*name).to_owned()),
    );

    Ok(CookieHandoffReport {
        passed: !cookies.is_empty() && missing_names.is_empty(),
        attempted: cookies.len(),
        verified,
        missing_names,
        profile_marker_preserved: None,
    })
}

pub async fn handoff_cookies(
    target: WebviewWindow,
    mut cookies: Vec<Cookie<'static>>,
    local: bool,
) -> Result<CookieHandoffReport> {
    tokio::task::spawn_blocking(move || {
        let marker = if local {
            cookies.retain(|cookie| cookie.name() != PROFILE_MARKER);
            let mut marker = None;
            for attempt in 0..20 {
                marker = extract_all_cookies(&target)?.into_iter().find(|cookie| {
                    cookie.name() == PROFILE_MARKER
                        && cookie.domain() == Some("127.0.0.1")
                        && cookie.path() == Some("/")
                });
                if marker.is_some() || attempt == 19 {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Some(marker.ok_or(ProbeError(
                "Open Pay profile check to seed its persistent marker.",
            ))?)
        } else {
            None
        };

        let verify_names = if local { LOGIN_FIXTURE_NAMES } else { &[] };
        let mut report = stage_cookies_with_verify(&target, &cookies, verify_names)?;

        if let Some(marker) = marker {
            let preserved = extract_all_cookies(&target)?.iter().any(|cookie| {
                same_cookie(&marker, cookie)
                    && marker.expires_datetime() == cookie.expires_datetime()
            });
            report.profile_marker_preserved = Some(preserved);
            report.passed &= preserved;
        }
        Ok(report)
    })
    .await
    .map_err(|_| ProbeError("Cookie handoff worker did not complete."))?
}

fn build_reqwest_cookie_jar(cookies: &[Cookie<'static>]) -> Result<reqwest::cookie::Jar> {
    let jar = reqwest::cookie::Jar::default();
    for cookie in cookies {
        let Some(domain) = cookie.domain() else {
            continue;
        };
        let mut origin = Url::parse(
            if domain.parse::<IpAddr>().is_ok() && !cookie.secure().unwrap_or_default() {
                "http://localhost/"
            } else {
                "https://localhost/"
            },
        )
        .expect("valid cookie origin template");
        origin
            .set_host(Some(domain))
            .map_err(|_| ProbeError("A WebView cookie had an invalid domain."))?;

        let mut scoped = cookie.clone();
        let path = cookie
            .path()
            .filter(|path| path.starts_with('/'))
            .unwrap_or("/");
        origin.set_path(path);
        scoped.set_path(path);
        if domain.parse::<IpAddr>().is_ok() {
            scoped.unset_domain();
        }
        jar.add_cookie_str(&scoped.to_string(), &origin);
    }

    Ok(jar)
}

pub fn build_reqwest_client_from_cookies(
    cookies: &[Cookie<'static>],
    user_agent: &str,
) -> Result<reqwest::Client> {
    let jar = build_reqwest_cookie_jar(cookies)?;
    reqwest::Client::builder()
        .cookie_provider(Arc::new(jar))
        .user_agent(user_agent)
        .tls_backend_rustls()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|_| ProbeError("Could not build the Rust HTTP client."))
}

pub async fn eval_json<T: DeserializeOwned>(window: WebviewWindow, js: &'static str) -> Result<T> {
    let (sender, receiver) = oneshot::channel();
    let sender = Mutex::new(Some(sender));
    let dispatch = tokio::task::spawn_blocking(move || {
        window
            .eval_with_callback(js, move |result| {
                if let Some(sender) = sender.lock().expect("eval callback lock").take() {
                    let _ = sender.send(result);
                }
            })
            .map_err(|_| ProbeError("Could not evaluate JavaScript in the WebView."))
    });
    dispatch
        .await
        .map_err(|_| ProbeError("WebView evaluation worker did not complete."))??;

    let json = tokio::time::timeout(Duration::from_secs(2), receiver)
        .await
        .map_err(|_| ProbeError("WebView JavaScript callback timed out."))?
        .map_err(|_| ProbeError("WebView closed before its JavaScript callback."))?;

    serde_json::from_str(&json).map_err(|_| ProbeError("WebView returned an invalid probe result."))
}

pub async fn read_real_user_agent(window: WebviewWindow) -> Result<String> {
    eval_json(window, "navigator.userAgent").await
}

pub async fn replace_railway_cookies(
    target: WebviewWindow,
    cookies: Vec<Cookie<'static>>,
) -> Result<()> {
    tokio::task::spawn_blocking(move || {
        let existing = filter_cookies_for_roots(extract_all_cookies(&target)?, &["12306.cn"]);
        let mut stale = false;
        for cookie in existing {
            if !cookies
                .iter()
                .any(|new_cookie| same_cookie(&cookie, new_cookie))
            {
                stale = true;
                target
                    .delete_cookie(cookie)
                    .map_err(|_| ProbeError("无法清除支付窗口中的旧铁路会话"))?;
            }
        }
        if stale {
            let mut cleared = false;
            for _ in 0..10 {
                let present =
                    filter_cookies_for_roots(extract_all_cookies(&target)?, &["12306.cn"]);
                if present
                    .iter()
                    .all(|cookie| cookies.iter().any(|wanted| same_cookie(cookie, wanted)))
                {
                    cleared = true;
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            if !cleared {
                return Err(ProbeError("无法确认支付窗口已清除旧铁路会话"));
            }
        }
        if !stage_cookies_with_verify(&target, &cookies, &[])?.passed {
            return Err(ProbeError("无法确认铁路会话已传入支付窗口"));
        }
        Ok(())
    })
    .await
    .map_err(|_| ProbeError("铁路会话移交未完成"))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc6265_domain_matching_uses_label_boundaries() {
        for (domain, root) in [
            ("12306.cn", "12306.cn"),
            (".KYFW.12306.CN", "12306.cn"),
            ("a.b.12306.cn", ".12306.cn"),
            ("127.0.0.1", "127.0.0.1"),
        ] {
            assert!(is_domain_match(domain, root));
        }
        for (domain, root) in [
            ("evil12306.cn", "12306.cn"),
            ("12306.cn.evil.test", "12306.cn"),
            ("12306.cn.", "12306.cn"),
            ("a..12306.cn", "12306.cn"),
            ("..12306.cn", "12306.cn"),
            ("", ""),
            ("x.127.0.0.1", "127.0.0.1"),
            ("12306.cn", "kyfw.12306.cn"),
        ] {
            assert!(!is_domain_match(domain, root));
        }
    }

    #[test]
    fn reqwest_jar_respects_domain_path_and_secure_attributes() {
        use reqwest::cookie::CookieStore;

        let jar = build_reqwest_cookie_jar(&[
            Cookie::build(("parent", "fixture"))
                .domain(".12306.cn")
                .path("/rail")
                .secure(true)
                .http_only(true)
                .build(),
            Cookie::build(("loopback", "fixture"))
                .domain("127.0.0.1")
                .path("/probe")
                .build(),
        ])
        .unwrap();

        for url in [
            "https://kyfw.12306.cn/rail/fixture",
            "http://127.0.0.1:18421/probe",
        ] {
            assert!(jar.cookies(&Url::parse(url).unwrap()).is_some(), "{url}");
        }
        for url in [
            "https://evil12306.cn/rail/fixture",
            "https://kyfw.12306.cn/rail-other/fixture",
            "http://kyfw.12306.cn/rail/fixture",
            "http://127.0.0.1:18421/outside",
        ] {
            assert!(jar.cookies(&Url::parse(url).unwrap()).is_none(), "{url}");
        }
    }

    #[test]
    fn redaction_omits_cookie_values_from_debug_and_json() {
        let secret = "redaction-fixture-value";
        let cookies = [Cookie::build(("sid", secret))
            .domain(".12306.cn")
            .path("/rail")
            .http_only(true)
            .secure(true)
            .same_site(cookie::SameSite::Lax)
            .max_age(cookie::time::Duration::hours(1))
            .build()];
        let summaries = redact_cookies(&cookies);
        let json = serde_json::to_value(&summaries).unwrap();
        assert!(!format!("{summaries:?}").contains(secret));
        assert!(!json.to_string().contains(secret));
        assert!(json[0].get("value").is_none());
        assert_eq!(json[0]["name"], "sid");
        assert_eq!(json[0]["domain"], "12306.cn");
        assert_eq!(json[0]["path"], "/rail");
        assert_eq!(json[0]["http_only"], true);
        assert_eq!(json[0]["secure"], true);
        assert_eq!(json[0]["same_site"], "Lax");
        assert_eq!(json[0]["has_expiry"], true);
    }
}
