use std::{
    net::{IpAddr, SocketAddr},
    time::{Duration, Instant},
};

use reqwest::{Client, Response, StatusCode, Version};
use serde_json::Value;
use url::Url;

use crate::{PrewarmedNode, RequestGate};

const BROWSER_USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.6 Safari/605.1.15";

#[derive(Clone, Debug, PartialEq)]
pub enum ProbeOutcome {
    Healthy { latency_ms: u32 },
    RateLimited { status: u16 },
    DirtyResponse(&'static str),
    TransportError(&'static str),
}

#[derive(Clone)]
pub struct ProbeTarget {
    pub url: Url,
    pub referer: Url,
    pub timeout: Duration,
    pub override_port: Option<u16>,
    pub require_http2: bool,
    pub warmup_before_probe: bool,
}

impl ProbeTarget {
    fn build_client(&self, ip: IpAddr) -> Result<Client, &'static str> {
        if self.url.origin() != self.referer.origin() {
            return Err("探测地址和预热页面须同源");
        }
        let host = self.url.domain().ok_or("探测地址须保留原始主机名")?;
        let port = self
            .override_port
            .or_else(|| self.url.port_or_known_default())
            .ok_or("探测地址缺少端口")?;
        let builder = Client::builder()
            .use_rustls_tls()
            .no_proxy()
            .cookie_store(true)
            .user_agent(BROWSER_USER_AGENT)
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .timeout(self.timeout)
            .pool_max_idle_per_host(1)
            .pool_idle_timeout(Duration::from_secs(180))
            .tcp_keepalive(Duration::from_secs(30))
            .resolve(host, SocketAddr::new(ip, port));
        let builder = if self.require_http2 {
            builder.http2_prior_knowledge()
        } else {
            builder
        };
        builder.build().map_err(|_| "无法创建节点客户端")
    }
}

pub async fn probe_node(
    ip: IpAddr,
    target: &ProbeTarget,
    gate: Option<&dyn RequestGate>,
) -> (ProbeOutcome, Option<PrewarmedNode>) {
    let client = match target.build_client(ip) {
        Ok(client) => client,
        Err(reason) => return (ProbeOutcome::TransportError(reason), None),
    };
    let result = probe_ticket_query(&client, target, gate).await;
    let warm = matches!(result, ProbeOutcome::Healthy { .. })
        .then(|| PrewarmedNode::new(ip, client, target.url.origin()));
    (result, warm)
}

async fn probe_ticket_query(
    client: &Client,
    target: &ProbeTarget,
    gate: Option<&dyn RequestGate>,
) -> ProbeOutcome {
    if target.warmup_before_probe
        && let Err(outcome) = warm_session(client, target, gate).await
    {
        return outcome;
    }
    let (started, response) = match send_ticket_query(client, target, gate).await {
        Ok((_, response))
            if response.status() == StatusCode::FOUND && !target.warmup_before_probe =>
        {
            // A redirect often means the edge has not created an anonymous session yet.
            // Warm the same cookie jar and retry exactly once without following redirects.
            drop(response);
            if let Err(outcome) = warm_session(client, target, gate).await {
                return outcome;
            }
            match send_ticket_query(client, target, gate).await {
                Ok(query) => query,
                Err(outcome) => return outcome,
            }
        }
        Ok(query) => query,
        Err(outcome) => return outcome,
    };
    match response.status() {
        StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS => ProbeOutcome::RateLimited {
            status: response.status().as_u16(),
        },
        StatusCode::OK if target.require_http2 && response.version() != Version::HTTP_2 => {
            ProbeOutcome::DirtyResponse("节点未协商 HTTP/2")
        }
        StatusCode::OK => match response.json::<Value>().await {
            Ok(body)
                if body["status"].as_bool() == Some(true) && body["data"]["result"].is_array() =>
            {
                ProbeOutcome::Healthy {
                    latency_ms: u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX),
                }
            }
            Err(error) if error.is_timeout() || error.is_body() => {
                ProbeOutcome::TransportError("读取业务探测响应超时或中断")
            }
            _ => ProbeOutcome::DirtyResponse("节点业务响应无效"),
        },
        _ => ProbeOutcome::DirtyResponse("节点返回非预期 HTTP 状态"),
    }
}

async fn warm_session(
    client: &Client,
    target: &ProbeTarget,
    gate: Option<&dyn RequestGate>,
) -> Result<(), ProbeOutcome> {
    let (_, response) = send_probe(client.get(target.referer.clone()), gate).await?;
    match response.status() {
        StatusCode::OK => {
            response
                .bytes()
                .await
                .map_err(|_| ProbeOutcome::TransportError("读取预热页面超时或中断"))?;
            Ok(())
        }
        StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS => Err(ProbeOutcome::RateLimited {
            status: response.status().as_u16(),
        }),
        _ => Err(ProbeOutcome::DirtyResponse(
            "节点预热页面返回非预期 HTTP 状态",
        )),
    }
}

async fn send_ticket_query(
    client: &Client,
    target: &ProbeTarget,
    gate: Option<&dyn RequestGate>,
) -> Result<(Instant, Response), ProbeOutcome> {
    send_probe(
        client
            .get(target.url.clone())
            .header(reqwest::header::REFERER, target.referer.as_str())
            .header("X-Requested-With", "XMLHttpRequest"),
        gate,
    )
    .await
}

async fn send_probe(
    request: reqwest::RequestBuilder,
    gate: Option<&dyn RequestGate>,
) -> Result<(Instant, Response), ProbeOutcome> {
    if let Some(gate) = gate {
        gate.acquire().await;
    }
    let started = Instant::now();
    let response = request
        .send()
        .await
        .map_err(|_| ProbeOutcome::TransportError("节点连接、TLS 或请求超时"))?;
    if let Some(gate) = gate {
        gate.observe(response.status().as_u16());
    }
    Ok((started, response))
}
