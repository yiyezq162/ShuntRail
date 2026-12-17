use std::{
    collections::{HashMap, HashSet, VecDeque},
    io,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    time::Duration,
};

use core_model::{CdnDiscoveryReport, CdnNodeSource};
use hickory_proto::{
    op::{Edns, Message, MessageType, Query, ResponseCode},
    rr::{
        Name, RData, RecordType,
        rdata::opt::{ClientSubnet, EdnsOption},
    },
};
use reqwest::{Client, header::ACCEPT};
use serde_json::Value;
use tokio::{net::UdpSocket, task::JoinSet, time::timeout};
use url::Url;

pub const ECS_RESOLVERS: [SocketAddr; 2] = [
    SocketAddr::new(IpAddr::V4(Ipv4Addr::new(223, 5, 5, 5)), 53),
    SocketAddr::new(IpAddr::V4(Ipv4Addr::new(119, 29, 29, 29)), 53),
];

// Representative ISP routing hints, not the user's network or a geolocation database.
pub const CHINA_ECS_SUBNETS: [Ipv4Addr; 16] = [
    Ipv4Addr::new(202, 96, 199, 0),  // Beijing, Telecom
    Ipv4Addr::new(202, 106, 0, 0),   // Beijing, Unicom
    Ipv4Addr::new(211, 136, 25, 0),  // Beijing, Mobile
    Ipv4Addr::new(202, 96, 209, 0),  // Shanghai, Telecom
    Ipv4Addr::new(210, 22, 70, 0),   // Shanghai, Unicom
    Ipv4Addr::new(211, 136, 112, 0), // Shanghai, Mobile
    Ipv4Addr::new(202, 96, 128, 0),  // Guangzhou, Telecom
    Ipv4Addr::new(221, 5, 88, 0),    // Guangzhou, Unicom
    Ipv4Addr::new(202, 96, 134, 0),  // Shenzhen, Telecom
    Ipv4Addr::new(202, 96, 104, 0),  // Hangzhou, Telecom
    Ipv4Addr::new(218, 108, 248, 0), // Hangzhou, Unicom
    Ipv4Addr::new(61, 139, 2, 0),    // Chengdu, Telecom
    Ipv4Addr::new(202, 103, 24, 0),  // Wuhan, Telecom
    Ipv4Addr::new(218, 2, 2, 0),     // Nanjing, Telecom
    Ipv4Addr::new(218, 30, 19, 0),   // Xi'an, Telecom
    Ipv4Addr::new(202, 96, 69, 0),   // Shenyang, Unicom
];

const DOH_ECS_RESOLVERS: [&str; 1] = ["https://223.5.5.5/resolve"];
const DISCOVERY_CONCURRENCY: usize = 8;

pub fn is_history_candidate(ip: Ipv4Addr) -> bool {
    // Ignore retired seed rows left by the previous version. New DNS answers
    // are filtered separately and can independently rediscover either IP.
    is_public_ipv4(ip) && !matches!(ip.octets(), [61, 180, 32, 192] | [171, 109, 111, 155])
}

pub fn build_ecs_a_query(domain: &str, subnet: Ipv4Addr, prefix_len: u8) -> io::Result<Vec<u8>> {
    if prefix_len > 32 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid IPv4 ECS prefix",
        ));
    }
    let name =
        Name::from_ascii(format!("{}.", domain.trim_end_matches('.'))).map_err(io::Error::other)?;
    let mask = u32::MAX
        .checked_shl(u32::from(32 - prefix_len))
        .unwrap_or(0);
    let network = Ipv4Addr::from(u32::from(subnet) & mask);
    let mut query = Message::query();
    query.metadata.recursion_desired = true;
    query.add_query(Query::query(name, RecordType::A));
    let mut edns = Edns::new();
    edns.set_max_payload(1232);
    edns.options_mut()
        .insert(EdnsOption::Subnet(ClientSubnet::new(
            network.into(),
            prefix_len,
            0,
        )));
    query.set_edns(edns);
    query.to_vec().map_err(io::Error::other)
}

pub fn is_public_ipv4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_documentation()
        || ip.is_multicast()
        || a == 0
        || a >= 240
        || (a == 100 && (64..=127).contains(&b))
        || (a == 198 && (18..=19).contains(&b))
        || (a == 192 && b == 0 && c == 0))
}

pub fn parse_a_records(packet: &[u8]) -> io::Result<Vec<Ipv4Addr>> {
    parse_a_records_with_filter(packet, is_public_ipv4)
}

pub fn parse_a_records_with_filter(
    packet: &[u8],
    filter: impl Fn(Ipv4Addr) -> bool,
) -> io::Result<Vec<Ipv4Addr>> {
    let message = Message::from_vec(packet).map_err(io::Error::other)?;
    Ok(answer_addresses(&message, &filter))
}

fn answer_addresses(message: &Message, filter: &impl Fn(Ipv4Addr) -> bool) -> Vec<Ipv4Addr> {
    if message.metadata.message_type != MessageType::Response
        || message.metadata.truncation
        || message.metadata.response_code != ResponseCode::NoError
    {
        return Vec::new();
    }
    message
        .answers
        .iter()
        .filter_map(|record| match &record.data {
            RData::A(address) if filter(address.0) => Some(address.0),
            _ => None,
        })
        .collect()
}

pub async fn discover_via_ecs(
    domain: &str,
    resolvers: &[SocketAddr],
    subnets: &[Ipv4Addr],
    deadline: Duration,
    filter: fn(Ipv4Addr) -> bool,
) -> Vec<Ipv4Addr> {
    let mut pending = JoinSet::new();
    let mut jobs = VecDeque::new();
    for &resolver in resolvers {
        for &subnet in subnets {
            jobs.push_back((resolver, subnet));
        }
    }
    let mut addresses = HashSet::new();
    loop {
        while pending.len() < DISCOVERY_CONCURRENCY {
            let Some((resolver, subnet)) = jobs.pop_front() else {
                break;
            };
            let Ok(packet) = build_ecs_a_query(domain, subnet, 24) else {
                continue;
            };
            pending.spawn(async move {
                timeout(deadline, query_resolver(resolver, packet, filter))
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .unwrap_or_default()
            });
        }
        let Some(result) = pending.join_next().await else {
            break;
        };
        if let Ok(found) = result {
            addresses.extend(found);
        }
    }
    let mut addresses: Vec<_> = addresses.into_iter().collect();
    addresses.sort_unstable();
    addresses
}

async fn query_resolver(
    resolver: SocketAddr,
    packet: Vec<u8>,
    filter: fn(Ipv4Addr) -> bool,
) -> io::Result<Vec<Ipv4Addr>> {
    let request = Message::from_vec(&packet).map_err(io::Error::other)?;
    let bind = if resolver.is_ipv4() {
        "0.0.0.0:0"
    } else {
        "[::]:0"
    };
    let socket = UdpSocket::bind(bind).await?;
    socket.connect(resolver).await?;
    socket.send(&packet).await?;
    let mut answer = [0; 4096];
    let len = socket.recv(&mut answer).await?;
    let response = Message::from_vec(&answer[..len]).map_err(io::Error::other)?;
    if response.metadata.id != request.metadata.id || response.queries != request.queries {
        return Ok(Vec::new());
    }
    Ok(answer_addresses(&response, &filter))
}

pub fn parse_doh_json_a_records(body: &Value) -> Vec<Ipv4Addr> {
    if body
        .get("Status")
        .is_some_and(|status| status.as_u64() != Some(0))
        || body["TC"].as_bool() == Some(true)
    {
        return Vec::new();
    }
    body["Answer"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|answer| answer["type"].as_u64() == Some(1))
        .filter_map(|answer| answer["data"].as_str()?.parse::<Ipv4Addr>().ok())
        .filter(|ip| is_public_ipv4(*ip))
        .collect()
}

pub async fn discover_via_doh_ecs(
    client: &Client,
    domain: &str,
    resolvers: &[Url],
    subnets: &[Ipv4Addr],
    deadline: Duration,
) -> Vec<Ipv4Addr> {
    let mut urls = VecDeque::new();
    for resolver in resolvers {
        for &subnet in subnets {
            let [a, b, c, _] = subnet.octets();
            let subnet = format!("{a}.{b}.{c}.0/24");
            let mut url = resolver.clone();
            url.query_pairs_mut()
                .append_pair("name", domain)
                .append_pair("type", "A")
                .append_pair("edns_client_subnet", &subnet);
            urls.push_back(url);
        }
    }

    let mut pending = JoinSet::new();
    let mut addresses = HashSet::new();
    loop {
        while pending.len() < DISCOVERY_CONCURRENCY {
            let Some(url) = urls.pop_front() else { break };
            let client = client.clone();
            pending.spawn(async move {
                let response = client
                    .get(url)
                    .header(ACCEPT, "application/dns-json")
                    .timeout(deadline)
                    .send()
                    .await?
                    .error_for_status()?;
                let body = response.json().await?;
                Ok::<_, reqwest::Error>(parse_doh_json_a_records(&body))
            });
        }
        let Some(result) = pending.join_next().await else {
            break;
        };
        if let Ok(Ok(found)) = result {
            addresses.extend(found);
        }
    }
    let mut addresses: Vec<_> = addresses.into_iter().collect();
    addresses.sort_unstable();
    addresses
}

async fn discover_doh(domain: &str) -> Vec<Ipv4Addr> {
    // Keep reqwest's default system proxy support for DNS over HTTPS.
    let Ok(client) = Client::builder()
        .use_rustls_tls()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .build()
    else {
        return Vec::new();
    };
    let resolvers = DOH_ECS_RESOLVERS.map(|url| Url::parse(url).expect("valid DoH endpoint"));
    discover_via_doh_ecs(
        &client,
        domain,
        &resolvers,
        &CHINA_ECS_SUBNETS,
        Duration::from_secs(3),
    )
    .await
}

pub async fn discover(
    domain: &str,
    history: impl IntoIterator<Item = IpAddr>,
) -> (CdnDiscoveryReport, Vec<(IpAddr, CdnNodeSource)>) {
    let deadline = Duration::from_secs(2);
    let (udp, doh, system) = tokio::join!(
        discover_via_ecs(
            domain,
            &ECS_RESOLVERS,
            &CHINA_ECS_SUBNETS,
            deadline,
            is_public_ipv4
        ),
        discover_doh(domain),
        timeout(deadline, tokio::net::lookup_host((domain, 443))),
    );
    let ecs: HashSet<_> = udp.into_iter().chain(doh).collect();
    let system = system
        .ok()
        .and_then(Result::ok)
        .into_iter()
        .flatten()
        .filter_map(|socket| match socket.ip() {
            IpAddr::V4(ip) if is_public_ipv4(ip) => Some(ip),
            _ => None,
        })
        .collect::<HashSet<_>>();
    let history: HashSet<_> = history
        .into_iter()
        .filter_map(|address| match address {
            IpAddr::V4(ip) if is_history_candidate(ip) => Some(ip),
            _ => None,
        })
        .collect();
    let mut nodes = HashMap::new();
    for (source, addresses) in [
        (CdnNodeSource::History, &history),
        (CdnNodeSource::SystemDns, &system),
        (CdnNodeSource::Ecs, &ecs),
    ] {
        nodes.extend(addresses.iter().map(|ip| (IpAddr::V4(*ip), source)));
    }
    let report = CdnDiscoveryReport {
        ecs_discovered: ecs.len() as u32,
        system_dns_discovered: system.len() as u32,
        seed_count: 0,
        history_count: history.len() as u32,
        total_unique: nodes.len() as u32,
    };
    let mut nodes: Vec<_> = nodes.into_iter().collect();
    nodes.sort_unstable_by_key(|(ip, _)| *ip);
    (report, nodes)
}
