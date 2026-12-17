use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU16, Ordering},
    },
    time::Duration,
};

use axum::{
    Json, Router,
    extract::{ConnectInfo, State},
    http::{HeaderMap, StatusCode, Uri, Version},
    response::IntoResponse,
    routing::get,
};
use core_cdn::{CdnPool, PoolOptions, ProbeOutcome, ProbeTarget, RouteKind, probe_node};
use core_model::{CdnNodeHealth, CdnNodeSource};
use serde_json::json;
use url::Url;

const LOCAL: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);
struct Fixture {
    status: AtomicU16,
    peers: Mutex<Vec<SocketAddr>>,
}

async fn server() -> (Arc<Fixture>, ProbeTarget) {
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let port = listener.local_addr().unwrap().port();
    let fixture = Arc::new(Fixture {
        status: AtomicU16::new(200),
        peers: Mutex::new(Vec::new()),
    });
    let routes = Router::new()
        .route(
            "/tickets",
            get(
                |State(fixture): State<Arc<Fixture>>,
                 ConnectInfo(peer): ConnectInfo<SocketAddr>,
                 headers: HeaderMap,
                 uri: Uri,
                 version: Version| async move {
                    assert_eq!(version, Version::HTTP_2);
                    assert_eq!(uri.authority().map(|host| host.as_str()), Some("rail.test"));
                    assert_eq!(headers["referer"], "http://rail.test/init");
                    assert_eq!(headers["x-requested-with"], "XMLHttpRequest");
                    fixture.peers.lock().unwrap().push(peer);
                    match fixture.status.load(Ordering::SeqCst) {
                        200 => Json(json!({"status":true,"data":{"result":[]}})).into_response(),
                        201 => "<html>Captive portal</html>".into_response(),
                        202 => Json(json!({"status":true,"data":{}})).into_response(),
                        203 => {
                            tokio::time::sleep(Duration::from_secs(1)).await;
                            "late".into_response()
                        }
                        status => StatusCode::from_u16(status).unwrap().into_response(),
                    }
                },
            ),
        )
        .with_state(fixture.clone());
    tokio::spawn(async move {
        axum::serve(
            listener,
            routes.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap();
    });
    (
        fixture,
        ProbeTarget {
            url: Url::parse("http://rail.test/tickets").unwrap(),
            referer: Url::parse("http://rail.test/init").unwrap(),
            timeout: Duration::from_millis(250),
            override_port: Some(port),
            require_http2: true,
            warmup_before_probe: false,
        },
    )
}

#[tokio::test]
async fn probes_validate_real_application_responses_and_preserve_the_warmed_connection() {
    let (fixture, target) = server().await;
    let (healthy, node) = probe_node(LOCAL, &target, None).await;
    assert!(matches!(healthy, ProbeOutcome::Healthy { .. }));
    let node = node.unwrap();
    let same_origin = node.client_for(&target.url).unwrap();
    let response = same_origin
        .get(target.url.clone())
        .header("referer", target.referer.as_str())
        .header("x-requested-with", "XMLHttpRequest")
        .send()
        .await
        .unwrap();
    assert_eq!(response.version(), Version::HTTP_2);
    response.bytes().await.unwrap();
    let peers = fixture.peers.lock().unwrap().clone();
    assert_eq!(peers.len(), 2);
    assert_eq!(peers[0], peers[1]);
    assert!(
        node.client_for(&Url::parse("http://other.test/").unwrap())
            .is_none()
    );

    for status in [403, 429, 201, 202, 203] {
        fixture.status.store(status, Ordering::SeqCst);
        let (outcome, client) = probe_node(LOCAL, &target, None).await;
        assert!(client.is_none());
        match status {
            403 | 429 => assert_eq!(outcome, ProbeOutcome::RateLimited { status }),
            201 | 202 => assert!(matches!(outcome, ProbeOutcome::DirtyResponse(_))),
            _ => assert!(matches!(outcome, ProbeOutcome::TransportError(_))),
        }
    }
}

#[tokio::test]
async fn pool_evicts_rate_limited_nodes_and_revalidates_after_cooldown() {
    let (fixture, target) = server().await;
    let pool = CdnPool::new(PoolOptions {
        top_n: 1,
        cooldowns: [80, 160, 240, 300].map(Duration::from_millis),
    });
    pool.add_candidates([(LOCAL, CdnNodeSource::Seed)]);
    pool.set_enabled(true);
    fixture.status.store(403, Ordering::SeqCst);
    assert_eq!(pool.probe_all(&target, None).await.rate_limited, 1);
    assert!(pool.select_read_node().is_none());
    assert_eq!(pool.status().nodes[0].health, CdnNodeHealth::CoolingDown);
    assert_eq!(pool.probe_due_nodes(&target, None).await.probed, 0);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(pool.has_due_nodes());
    fixture.status.store(200, Ordering::SeqCst);
    assert_eq!(pool.probe_due_nodes(&target, None).await.prewarmed, 1);
    assert_eq!(pool.select_read_node().unwrap().ip, LOCAL);
    assert!(pool.select_node(RouteKind::StickyWrite).is_none());

    pool.report_query_result(LOCAL, ProbeOutcome::TransportError("fixture"));
    assert!(pool.select_read_node().is_some());
    pool.report_query_result(LOCAL, ProbeOutcome::TransportError("fixture"));
    assert!(pool.select_read_node().is_none());
    pool.report_query_result(LOCAL, ProbeOutcome::Healthy { latency_ms: 4 });
    assert!(pool.select_read_node().is_none());
}

async fn cookie_edge(warmup_before_probe: bool) -> (Arc<Mutex<Vec<&'static str>>>, ProbeTarget) {
    use axum::http::header::{COOKIE, LOCATION, SET_COOKIE, USER_AGENT};

    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let port = listener.local_addr().unwrap().port();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let router = Router::new()
        .route("/otn/leftTicket/init", get(
            |State(requests): State<Arc<Mutex<Vec<&'static str>>>>, headers: HeaderMap| async move {
                assert!(headers[USER_AGENT].to_str().unwrap().contains("Safari"));
                requests.lock().unwrap().push("init");
                ([(SET_COOKIE, "JSESSIONID=loopback-fixture; Path=/otn/leftTicket; HttpOnly")], "anonymous init")
            }
        ))
        .route("/otn/leftTicket/query", get(
            |State(requests): State<Arc<Mutex<Vec<&'static str>>>>, headers: HeaderMap, version: Version| async move {
                assert_eq!(version, Version::HTTP_11);
                assert!(headers[USER_AGENT].to_str().unwrap().contains("Safari"));
                if headers.get(COOKIE).and_then(|value| value.to_str().ok()) != Some("JSESSIONID=loopback-fixture") {
                    requests.lock().unwrap().push("redirect");
                    return (StatusCode::FOUND, [(LOCATION, "/error.html")]).into_response();
                }
                requests.lock().unwrap().push("query");
                Json(json!({"status":true,"data":{"result":[]}})).into_response()
            }
        ))
        .route("/error.html", get(|State(requests): State<Arc<Mutex<Vec<&'static str>>>>| async move {
            requests.lock().unwrap().push("error");
            StatusCode::OK
        }))
        .with_state(requests.clone());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (
        requests,
        ProbeTarget {
            url: Url::parse("http://rail.test/otn/leftTicket/query").unwrap(),
            referer: Url::parse("http://rail.test/otn/leftTicket/init").unwrap(),
            timeout: Duration::from_secs(1),
            override_port: Some(port),
            require_http2: false,
            warmup_before_probe,
        },
    )
}

#[tokio::test]
async fn redirects_trigger_one_warmup_then_the_returned_client_reuses_the_cookie() {
    let (requests, target) = cookie_edge(false).await;
    let (outcome, node) = probe_node(LOCAL, &target, None).await;
    assert!(matches!(outcome, ProbeOutcome::Healthy { .. }));
    assert_eq!(*requests.lock().unwrap(), ["redirect", "init", "query"]);
    let node = node.unwrap();
    let response = node
        .client_for(&target.url)
        .unwrap()
        .get(target.url.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.version(), Version::HTTP_11);
    assert_eq!(
        *requests.lock().unwrap(),
        ["redirect", "init", "query", "query"]
    );
}

#[tokio::test]
async fn configured_warmup_opens_an_anonymous_session_before_the_first_ticket_query() {
    let (requests, target) = cookie_edge(true).await;
    let (outcome, node) = probe_node(LOCAL, &target, None).await;
    assert!(matches!(outcome, ProbeOutcome::Healthy { .. }));
    assert!(node.is_some());
    assert_eq!(*requests.lock().unwrap(), ["init", "query"]);
}
