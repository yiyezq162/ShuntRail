use std::{net::Ipv4Addr, time::Duration};

use core_cdn::discovery::{
    build_ecs_a_query, discover_via_ecs, is_public_ipv4, parse_a_records,
    parse_a_records_with_filter,
};
use hickory_proto::{
    op::Message,
    rr::{
        RData, Record,
        rdata::{
            A,
            opt::{EdnsCode, EdnsOption},
        },
    },
};
use tokio::net::UdpSocket;

#[tokio::test]
async fn ecs_packets_request_a_records_and_resolver_returns_subnet_specific_answers() {
    let domain = "rail.test";
    let ipv4 = Ipv4Addr::new(10, 20, 31, 41);
    let wire = build_ecs_a_query(domain, ipv4, 20).unwrap();
    let message = Message::from_vec(&wire).unwrap();
    let Some(EdnsOption::Subnet(client)) = message
        .edns
        .as_ref()
        .unwrap()
        .options()
        .get(EdnsCode::Subnet)
    else {
        panic!("missing ECS option")
    };
    assert_eq!(client.addr(), Ipv4Addr::new(10, 20, 16, 0));
    assert_eq!(client.source_prefix(), 20);
    assert_eq!(client.scope_prefix(), 0);
    assert!(message.metadata.recursion_desired);
    assert!(build_ecs_a_query(domain, ipv4, 33).is_err());

    let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let resolver = socket.local_addr().unwrap();
    let mock = tokio::spawn(async move {
        let mut bytes = [0; 4096];
        for _ in 0..2 {
            let (len, source) = socket.recv_from(&mut bytes).await.unwrap();
            let packet = Message::from_vec(&bytes[..len]).unwrap();
            let Some(EdnsOption::Subnet(client)) = packet
                .edns
                .as_ref()
                .unwrap()
                .options()
                .get(EdnsCode::Subnet)
            else {
                panic!("mock did not receive ECS")
            };
            assert_eq!(client.source_prefix(), 24);
            let octet = match client.addr().to_string().as_str() {
                "192.0.2.0" => 2,
                "198.51.100.0" => 3,
                _ => panic!("unexpected subnet"),
            };
            let name = packet.queries[0].name().clone();
            let mut response = packet.into_response();
            response.add_answer(Record::from_rdata(
                name,
                60,
                RData::A(A(Ipv4Addr::new(127, 0, 0, octet))),
            ));
            let bytes = response.to_vec().unwrap();
            assert!(parse_a_records(&bytes).unwrap().is_empty());
            assert_eq!(
                parse_a_records_with_filter(&bytes, |_| true).unwrap().len(),
                1
            );
            socket.send_to(&bytes, source).await.unwrap();
        }
    });
    let found = discover_via_ecs(
        domain,
        &[resolver],
        &[Ipv4Addr::new(192, 0, 2, 4), Ipv4Addr::new(198, 51, 100, 9)],
        Duration::from_secs(2),
        |_| true,
    )
    .await;
    tokio::time::timeout(Duration::from_secs(2), mock)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        found,
        [Ipv4Addr::new(127, 0, 0, 2), Ipv4Addr::new(127, 0, 0, 3)]
    );
    assert!(!is_public_ipv4(Ipv4Addr::new(198, 18, 30, 157)));
    assert!(!is_public_ipv4(Ipv4Addr::new(100, 64, 0, 1)));
    assert!(!is_public_ipv4(Ipv4Addr::new(224, 1, 1, 1)));
    assert!(is_public_ipv4(Ipv4Addr::new(223, 5, 5, 5)));
}

#[test]
fn doh_json_accepts_only_public_ipv4_a_records_and_successful_dns_responses() {
    use core_cdn::discovery::{is_history_candidate, parse_doh_json_a_records};
    use serde_json::json;

    let mut response = json!({"Status": 0, "Answer": [
        {"type": 5, "data": "edge.rail.test."},
        {"type": 28, "data": "2001:db8::1"},
        {"type": 1, "data": "198.18.32.1"},
        {"type": 1, "data": "127.0.0.1"},
        {"type": 1, "data": "not-an-address"},
        {"type": 1, "data": "180.163.117.194"},
        {"type": 1, "data": "180.163.117.101"},
    ]});
    assert_eq!(
        parse_doh_json_a_records(&response),
        [
            Ipv4Addr::new(180, 163, 117, 194),
            Ipv4Addr::new(180, 163, 117, 101)
        ]
    );
    response["TC"] = json!(true);
    assert!(parse_doh_json_a_records(&response).is_empty());
    response["TC"] = json!(false);
    response["Status"] = json!(3);
    assert!(parse_doh_json_a_records(&response).is_empty());
    assert!(parse_doh_json_a_records(&json!({"Status":0,"Answer":[]})).is_empty());

    assert!(!is_history_candidate(Ipv4Addr::new(61, 180, 32, 192)));
    assert!(!is_history_candidate(Ipv4Addr::new(171, 109, 111, 155)));
    assert!(is_history_candidate(Ipv4Addr::new(180, 163, 117, 101)));
}

#[tokio::test]
async fn doh_ecs_sends_subnet_hints_and_deduplicates_public_answers() {
    use axum::{
        Json, Router,
        extract::Query,
        http::{HeaderMap, StatusCode},
        response::IntoResponse,
        routing::get,
    };
    use core_cdn::discovery::discover_via_doh_ecs;
    use serde_json::json;
    use std::collections::HashMap;
    use url::Url;

    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let mocked = Router::new()
        .route(
            "/resolve",
            get(
                |Query(query): Query<HashMap<String, String>>, headers: HeaderMap| async move {
                    assert_eq!(query["name"], "rail.test");
                    assert_eq!(query["type"], "A");
                    assert_eq!(headers["accept"], "application/dns-json");
                    let answer = match query["edns_client_subnet"].as_str() {
                        "192.0.2.0/24" => "180.163.117.101",
                        "198.51.100.0/24" => "180.163.117.194",
                        _ => panic!("unexpected subnet"),
                    };
                    Json(json!({"Status":0,"Answer":[
                        {"type":1,"data":answer},
                        {"type":1,"data":"180.163.117.101"},
                        {"type":1,"data":"198.18.30.157"}
                    ]}))
                    .into_response()
                },
            ),
        )
        .route(
            "/unavailable",
            get(|| async {
                (
                    StatusCode::SERVICE_UNAVAILABLE,
                    Json(json!({"Status":0,"Answer":[{"type":1,"data":"8.8.8.8"}]})),
                )
            }),
        );
    let server = tokio::spawn(async move { axum::serve(listener, mocked).await.unwrap() });
    let resolvers =
        ["resolve", "unavailable"].map(|path| Url::parse(&format!("{origin}/{path}")).unwrap());
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    assert_eq!(
        discover_via_doh_ecs(
            &client,
            "rail.test",
            &resolvers,
            &[Ipv4Addr::new(192, 0, 2, 9), Ipv4Addr::new(198, 51, 100, 7)],
            Duration::from_secs(1)
        )
        .await,
        [
            Ipv4Addr::new(180, 163, 117, 101),
            Ipv4Addr::new(180, 163, 117, 194)
        ]
    );
    server.abort();
}
