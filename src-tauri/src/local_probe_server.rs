use std::{io, net::Ipv4Addr, time::Duration};

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

pub const PREFERRED_PORT: u16 = 18421;
pub const REHEARSAL_ORDER: &str = "MOCK20261202";
pub const REHEARSAL_ORDER_LIST: &str = "/mock-cashier/rehearsal/order-list";
const REHEARSAL_CONFIRM: &str = "/mock-cashier/rehearsal/pay-confirm";
const REHEARSAL_GATEWAY: &str = "/mock-cashier/rehearsal/epay";
const CASHIER_CSP: &str = "Content-Security-Policy: default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; form-action 'none'; frame-ancestors 'none'\r\n";
const REHEARSAL_CSP: &str = "Content-Security-Policy: default-src 'none'; script-src 'unsafe-inline'; form-action 'self'; frame-ancestors 'none'\r\n";
const MAX_REQUEST: usize = 8192;

pub fn start() -> io::Result<u16> {
    let socket = match std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, PREFERRED_PORT)) {
        Ok(socket) => socket,
        Err(error) if error.kind() == io::ErrorKind::AddrInUse => {
            std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?
        }
        Err(error) => return Err(error),
    };
    socket.set_nonblocking(true)?;
    let port = socket.local_addr()?.port();
    tauri::async_runtime::spawn(async move {
        match TcpListener::from_std(socket) {
            Ok(listener) => serve(listener).await,
            Err(_) => tracing::error!("Could not start the loopback probe server"),
        }
    });
    Ok(port)
}

async fn serve(listener: TcpListener) {
    while let Ok((stream, _)) = listener.accept().await {
        tokio::spawn(async move {
            let _ = tokio::time::timeout(Duration::from_secs(3), respond(stream)).await;
        });
    }
}

async fn respond(mut stream: TcpStream) -> io::Result<()> {
    let mut buffer = [0; MAX_REQUEST];
    let mut len = 0;
    let headers_end = loop {
        if len == buffer.len() {
            return Ok(());
        }
        let read = stream.read(&mut buffer[len..]).await?;
        if read == 0 {
            return Ok(());
        }
        len += read;
        if let Some(end) = buffer[..len]
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
        {
            break end;
        }
    };

    let Ok(request) = std::str::from_utf8(&buffer[..headers_end]) else {
        return Ok(());
    };
    let mut lines = request.lines();
    let mut request_line = lines.next().unwrap_or_default().split_ascii_whitespace();
    let method = request_line.next();
    let target = request_line.next().unwrap_or_default();
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let mut sms = false;
    let mut rehearsal_cashier = false;
    for (name, value) in url::form_urlencoded::parse(query.as_bytes()) {
        sms |= name == "risk" && value == "sms";
        rehearsal_cashier |= name == "rehearsal" && value == "1";
    }
    let scenario_query = if sms { "?risk=sms" } else { "" };
    let (status, headers, body) = match (method, path) {
        (Some("GET"), REHEARSAL_ORDER_LIST | REHEARSAL_CONFIRM) => {
            let fixture = if path == REHEARSAL_ORDER_LIST {
                include_str!("fixtures/rehearsal-order-list.html")
            } else {
                include_str!("fixtures/rehearsal-pay-confirm.html")
            };
            ("200 OK", REHEARSAL_CSP, fixture.replace("__SCENARIO_QUERY__", scenario_query))
        }
        (Some("POST"), REHEARSAL_GATEWAY) => {
            let body_start = headers_end + 4;
            let content_length = lines.find_map(|line| {
                let (name, value) = line.split_once(':')?;
                if name.eq_ignore_ascii_case("content-length") {
                    value.trim().parse::<usize>().ok()
                } else {
                    None
                }
            });
            let valid = if let Some(length) = content_length.filter(|length| *length <= MAX_REQUEST - body_start) {
                let body_end = body_start + length;
                if len < body_end {
                    stream.read_exact(&mut buffer[len..body_end]).await?;
                }
                let mut fields = url::form_urlencoded::parse(&buffer[body_start..body_end]);
                fields.next().is_some_and(|(name, value)| name == "order" && value == REHEARSAL_ORDER)
                    && fields.next().is_none()
            } else {
                false
            };
            if valid {
                let scenario_input = if sms { r#"<input type="hidden" name="risk" value="sms">"# } else { "" };
                ("200 OK", REHEARSAL_CSP, include_str!("fixtures/rehearsal-epay.html")
                    .replace("__SCENARIO_INPUT__", scenario_input))
            } else {
                ("400 Bad Request", REHEARSAL_CSP, "模拟网关缺少正确的订单表单".to_owned())
            }
        }
        (Some("GET"), REHEARSAL_GATEWAY) => ("405 Method Not Allowed", "Allow: POST\r\n", String::new()),
        (Some("GET"), "/login-mock") => (
            "200 OK",
            "Set-Cookie: shuntrail_httponly=phase0_secret_ok; Path=/; HttpOnly\r\n\
             Set-Cookie: shuntrail_visible=yes; Path=/\r\n",
            "<!doctype html><meta charset=utf-8><title>Login fixture</title>\
             <h1>Local login fixture</h1><p>Two fixture cookies set. Extract them in the control panel.</p>"
                .to_owned(),
        ),
        (Some("GET"), "/profile-check") => (
            "200 OK",
            "Set-Cookie: pay_profile_marker=persisted_v1; Path=/; Max-Age=2592000; HttpOnly\r\n",
            include_str!("fixtures/profile-check.html").replace("{{COOKIE_NAMES}}", &cookie_names(lines)),
        ),
        (Some("GET"), "/risk-demo") => (
            "200 OK",
            "",
            include_str!("fixtures/risk-demo.html").to_owned(),
        ),
        (Some("GET"), "/pay-start") => (
            "200 OK", "", "<!doctype html><meta charset=utf-8><title>准备支付</title>".to_owned(),
        ),
        (Some("GET"), "/mock-cashier/stage1" | "/mock-cashier/stage2" | "/mock-cashier/done") => (
            "200 OK",
            CASHIER_CSP,
            mock_cashier(path, rehearsal_cashier),
        ),
        (Some("GET"), _) => ("404 Not Found", "", "<h1>Not found</h1>".to_owned()),
        _ => ("405 Method Not Allowed", "Allow: GET\r\n", String::new()),
    };

    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\n\
         Cache-Control: no-store\r\nConnection: close\r\nContent-Length: {}\r\n{headers}\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes()).await?;
    stream.write_all(body.as_bytes()).await?;
    stream.shutdown().await
}

fn mock_cashier(path: &str, rehearsal: bool) -> String {
    let content = match path {
        "/mock-cashier/stage1" => {
            r#"<form method="post"><label>支付宝账号
            <input data-pay-account autocomplete="username" required></label>
            <label>支付密码 <input type="password" data-pay-password maxlength="6" inputmode="numeric" required></label>
            <button type="submit">下一步</button></form>"#
        }
        "/mock-cashier/stage2" if rehearsal => include_str!("fixtures/rehearsal-cashier.html"),
        "/mock-cashier/stage2" => {
            r#"<form method="post"><p>付款金额 <strong data-pay-amount>¥553.00</strong></p>
            <fieldset><legend>付款方式</legend>
              <label data-pay-safe-method><input type="radio" name="method">余额宝</label>
              <label data-pay-safe-method><input type="radio" name="method" checked>余额</label>
              <label data-pay-safe-method><input type="radio" name="method">花呗</label>
              <label><input type="radio" name="method">信用卡</label>
            </fieldset>
            <label>支付密码 <input type="password" data-pay-password maxlength="6" inputmode="numeric" required></label>
            <button type="submit">确认付款</button></form>"#
        }
        _ => r#"<h2 data-pay-done>模拟支付成功</h2>"#,
    };
    include_str!("fixtures/mock-cashier.html").replace("__CASHIER_CONTENT__", content)
}

fn cookie_names(lines: std::str::Lines<'_>) -> String {
    let names = lines
        .filter_map(|line| line.split_once(':'))
        .filter(|(name, _)| name.eq_ignore_ascii_case("cookie"))
        .flat_map(|(_, pairs)| pairs.split(';'))
        .filter_map(|pair| pair.split_once('='))
        .map(|(name, _)| name.trim())
        .filter(|name| !name.is_empty())
        .collect::<Vec<_>>();
    if names.is_empty() {
        return "(none)".to_owned();
    }
    names
        .join(", ")
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn client_and_origin() -> (reqwest::Client, String) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(serve(listener));
        (
            reqwest::Client::builder().no_proxy().build().unwrap(),
            origin,
        )
    }

    #[tokio::test]
    async fn login_mock_sets_http_only_and_visible_cookies() {
        let (client, origin) = client_and_origin().await;
        let response = client
            .get(format!("{origin}/login-mock"))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        let cookies = response.cookies().collect::<Vec<_>>();
        assert_eq!(cookies.len(), 2);
        assert_eq!(cookies[0].name(), "shuntrail_httponly");
        assert!(cookies[0].http_only());
        assert_eq!(cookies[0].path(), Some("/"));
        assert_eq!(cookies[1].name(), "shuntrail_visible");
        assert!(!cookies[1].http_only());
    }

    #[tokio::test]
    async fn profile_check_sets_a_persistent_marker_and_renders_only_names() {
        let (client, origin) = client_and_origin().await;
        let response = client
            .get(format!("{origin}/profile-check"))
            .header(
                "Cookie",
                "pay_profile_marker=first-fixture-value; <test>=other-fixture-value",
            )
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        let marker = response.cookies().next().unwrap();
        assert_eq!(marker.name(), "pay_profile_marker");
        assert!(marker.http_only());
        assert_eq!(marker.max_age(), Some(Duration::from_secs(2_592_000)));
        let html = response.text().await.unwrap();
        assert!(html.contains("pay_profile_marker, &lt;test&gt;"));
        assert!(html.contains("localStorage.getItem"));
        assert!(html.contains("localStorage.setItem"));
        assert!(!html.contains("first-fixture-value"));
        assert!(!html.contains("other-fixture-value"));
    }

    #[tokio::test]
    async fn risk_demo_exposes_fixture_controls_and_remote_acl_test() {
        let (client, origin) = client_and_origin().await;
        let response = client
            .get(format!("{origin}/risk-demo"))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        let html = response.text().await.unwrap();
        for marker in [
            "Normal Cashier",
            "Trigger SMS Risk",
            "Trigger Captcha Risk",
            "Trigger Unknown DOM",
            "Test Remote IPC Blocked",
            "invoke('test_keychain_roundtrip')",
        ] {
            assert!(html.contains(marker));
        }
    }
    #[tokio::test]
    async fn mock_cashier_has_two_distinct_stages_and_a_completion_page() {
        let (client, origin) = client_and_origin().await;
        for (path, marker) in [
            ("stage1", "data-pay-account autocomplete"),
            ("stage2", "¥553.00"),
            ("done", "data-pay-done"),
        ] {
            let response = client
                .get(format!("{origin}/mock-cashier/{path}"))
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), 200);
            assert!(
                response.headers()["content-security-policy"]
                    .to_str()
                    .unwrap()
                    .contains("form-action 'none'")
            );
            let html = response.text().await.unwrap();
            assert!(html.contains(marker));
            if path == "stage2" {
                for method in ["余额宝", "余额", "花呗", "信用卡"] {
                    assert!(html.contains(method));
                }
            }
            assert!(!html.contains("mock@shuntrail.test"));
        }
    }

    #[tokio::test]
    async fn rehearsal_serves_both_flows_and_requires_the_preserved_gateway_post() {
        let (client, origin) = client_and_origin().await;
        for query in ["", "?risk=sms"] {
            let order_list = client
                .get(format!("{origin}{REHEARSAL_ORDER_LIST}{query}"))
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .text()
                .await
                .unwrap();
            assert!(order_list.contains(&format!(r#"data-sequence="{REHEARSAL_ORDER}""#)));
            assert!(order_list.contains(&format!("{REHEARSAL_CONFIRM}{query}")));
            let confirmation = client
                .get(format!("{origin}{REHEARSAL_CONFIRM}{query}"))
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .text()
                .await
                .unwrap();
            assert!(confirmation.contains("网上支付"));
            assert!(confirmation.contains("暂不购买"));
            assert!(confirmation.contains(&format!(
                r#"method="post" target="_blank" action="{REHEARSAL_GATEWAY}{query}""#
            )));

            let gateway_url = format!("{origin}{REHEARSAL_GATEWAY}{query}");
            assert_eq!(client.get(&gateway_url).send().await.unwrap().status(), 405);
            assert_eq!(
                client
                    .post(&gateway_url)
                    .body("order=other")
                    .send()
                    .await
                    .unwrap()
                    .status(),
                400
            );
            let gateway = client
                .post(&gateway_url)
                .form(&[("order", REHEARSAL_ORDER)])
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap();
            assert!(
                gateway.headers()["content-security-policy"]
                    .to_str()
                    .unwrap()
                    .contains("form-action 'self'")
            );
            let gateway = gateway.text().await.unwrap();
            assert!(gateway.contains("支付宝") && gateway.contains("/mock-cashier/stage2"));
            assert_eq!(
                gateway.contains(r#"name="risk" value="sms""#),
                !query.is_empty()
            );

            let stage2 = format!(
                "{origin}/mock-cashier/stage2?rehearsal=1{}",
                if query.is_empty() { "" } else { "&risk=sms" }
            );
            let cashier = client
                .get(stage2)
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .text()
                .await
                .unwrap();
            assert!(cashier.contains("支付宝 我的收银台") && cashier.contains("支付 9.00 元"));
            assert!(cashier.contains("确认付款") && cashier.contains("无需短信校验"));
        }
    }

    #[tokio::test]
    async fn mock_cashier_supports_all_risk_query_parameters() {
        let (client, origin) = client_and_origin().await;
        for mode in [
            "sms",
            "captcha",
            "qr",
            "unknown",
            "method",
            "amount",
            "timeout",
            "post_submit_sms",
            "segmented",
        ] {
            let response = client
                .get(format!("{origin}/mock-cashier/stage2?risk={mode}"))
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), 200);
            let body = response.text().await.unwrap();
            assert!(body.contains(mode));
            assert!(body.contains("URLSearchParams(location.search)"));
        }
        assert_eq!(
            client
                .post(format!("{origin}/mock-cashier/stage2"))
                .send()
                .await
                .unwrap()
                .status(),
            405
        );
    }
}
