use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering::SeqCst},
    },
    time::Duration,
};

use axum::{
    Form, Json, Router,
    extract::{Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde_json::json;

#[derive(Default)]
pub struct Mock {
    pub queries: AtomicUsize,
    pub passenger_fetches: AtomicUsize,
    pub passenger_mode: AtomicUsize,
    pub session_checks: AtomicUsize,
    pub session_mode: AtomicUsize,
    pub submits: AtomicUsize,
    pub confirms: AtomicUsize,
    pub purpose_codes: Mutex<Vec<String>>,
    pub waits: AtomicUsize,
    pub active: AtomicUsize,
    pub peak: AtomicUsize,
    pub confirm_mode: AtomicUsize,
    pub wait_mode: AtomicUsize,
    pub unpaid_mode: AtomicUsize,
    pub unpaid_checks: AtomicUsize,
    pub unpaid_tickets: Mutex<Vec<serde_json::Value>>,
    pub history_tickets: Mutex<Vec<serde_json::Value>>,
    pub completed_mode: AtomicUsize,
    pub completed_checks: AtomicUsize,
    pub no_seat_only: bool,
    pub new_train_mode: AtomicUsize,
    pub query_delay: Duration,
    pub database: Option<PathBuf>,
}

pub async fn serve(mock: Arc<Mock>) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let routes = Router::new()
        .route(
            "/otn/leftTicket/init",
            get(|| async { "var CLeftTicketUrl = 'leftTicket/query';" }).head(|| async {
                (
                    [(
                        "date",
                        httpdate::fmt_http_date(std::time::SystemTime::now()),
                    )],
                    "",
                )
            }),
        )
        .route("/otn/leftTicket/query", get(query))
        .route("/otn/czxx/queryByTrainNo", get(train_stops))
        .route("/otn/login/checkUser", post(session_check))
        .route("/otn/confirmPassenger/getPassengerDTOs", post(passengers))
        .route("/otn/leftTicket/submitOrderRequest", post(submit))
        .route("/otn/confirmPassenger/initDc", post(init))
        .route("/otn/confirmPassenger/checkOrderInfo", post(check))
        .route("/otn/confirmPassenger/getQueueCount", post(count))
        .route("/otn/confirmPassenger/confirmSingleForQueue", post(confirm))
        .route("/otn/confirmPassenger/queryOrderWaitTime", get(wait))
        .route("/otn/queryOrder/queryMyOrderNoComplete", post(unpaid))
        .route("/otn/queryOrder/queryMyOrder", post(completed))
        .with_state(mock);
    let server = tokio::spawn(async move {
        axum::serve(listener, routes).await.unwrap();
    });
    (format!("http://{addr}"), server)
}

async fn query(
    State(mock): State<Arc<Mock>>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    assert_eq!(query["leftTicketDTO.from_station"], "VNP");
    assert_eq!(query["leftTicketDTO.to_station"], "AOH");
    mock.queries.fetch_add(1, SeqCst);
    if query["leftTicketDTO.train_date"] == "2026-12-16" {
        return StatusCode::FOUND.into_response();
    }
    tokio::time::sleep(mock.query_delay).await;
    let row = if mock.no_seat_only {
        "sample%2Ffixture%2B|预订|24000G00010A|G1|VNP|AOH|VNP|AOH|08:05|12:39|04:34|Y|fixture|20261201||P2|||||||||||有|||||||||WZ||0|"
    } else {
        "sample%2Ffixture%2B|预订|24000G00010A|G1|VNP|AOH|VNP|AOH|08:05|12:39|04:34|Y|fixture|20261201||P2||||||||||2|||||有|5|1|||9PMO||0|"
    };
    let watch_mode = mock.new_train_mode.load(SeqCst);
    let rows = if watch_mode == 3 {
        vec![row.to_owned(), row.replace("|G1|", "|G4099|")]
    } else if watch_mode == 0 {
        vec![row.to_owned()]
    } else {
        let mut rows = vec![
            row.replace("|G1|", "|G101|")
                .replace("|预订|", "|售完|")
                .replace("|Y|", "|N|"),
        ];
        if watch_mode == 2 {
            rows.push(row.replace("|G1|", "|G4099|"));
        }
        rows
    };
    Json(json!({"status":true,"data":{"result":rows,"map":{"VNP":"北京南","AOH":"上海虹桥"}}}))
        .into_response()
}

async fn train_stops(Query(query): Query<HashMap<String, String>>) -> impl IntoResponse {
    for (key, expected) in [
        ("train_no", "24000G00010A"),
        ("from_station_telecode", "VNP"),
        ("to_station_telecode", "AOH"),
        ("depart_date", "2026-12-02"),
    ] {
        assert_eq!(query[key], expected);
    }
    Json(train_stops_payload())
}

pub fn train_stops_payload() -> serde_json::Value {
    json!({"status":true,"data":{"data":[
        {"station_no":"01","station_name":"北京南","arrive_time":"----","start_time":"23:50","isEnabled":true},
        {"station_no":"02","station_name":"南京南","arrive_time":"00:30","start_time":"00:31","isEnabled":true},
        {"station_no":"03","station_name":"上海虹桥","station_telecode":"AOH","arrive_time":"01:38","start_time":"----","isEnabled":true}
    ]}})
}

async fn session_check(State(mock): State<Arc<Mock>>) -> Response {
    mock.session_checks.fetch_add(1, SeqCst);
    match mock.session_mode.load(SeqCst) {
        1 => (StatusCode::INTERNAL_SERVER_ERROR, "fixture failure").into_response(),
        3 => Json(json!({"status":true,"data":{"flag":true,"username":"  Fixture-A  "}}))
            .into_response(),
        4 => {
            Json(json!({"status":true,"data":{"flag":true,"username":"Fixture-B"}})).into_response()
        }
        mode => Json(json!({"status":true,"data":{"flag":mode != 2}})).into_response(),
    }
}

async fn passengers(
    State(mock): State<Arc<Mock>>,
    Form(form): Form<HashMap<String, String>>,
) -> Response {
    assert_eq!(form["_json_att"], "");
    mock.passenger_fetches.fetch_add(1, SeqCst);
    let (id, mobile) = match mock.passenger_mode.load(SeqCst) {
        1 => return Json(json!({"status":true,"data":{"normal_passengers":[]}})).into_response(),
        2 => ("4501**********219", "134****2344"),
        3 => ("3301***********1X", ""),
        4 => return StatusCode::FOUND.into_response(),
        _ => ("DUMMY0000000000002", "00000000003"),
    };
    Json(json!({"status":true,"data":{"normal_passengers":[{
       "passenger_name":"示例乘车人","passenger_id_type_code":"1","passenger_id_type_name":"身份证",
       "passenger_id_no":id, "mobile_no":mobile,"passenger_type":"1","allEncStr":"synthetic"
    }]}}))
    .into_response()
}

async fn submit(
    State(mock): State<Arc<Mock>>,
    Form(form): Form<HashMap<String, String>>,
) -> impl IntoResponse {
    assert!(form["secretStr"] == "sample/fixture+");
    for (key, value) in [
        ("train_date", "2026-12-02"),
        ("back_train_date", "2026-12-02"),
        ("tour_flag", "dc"),
        ("query_from_station_name", "北京南"),
        ("query_to_station_name", "上海虹桥"),
        ("undefined", ""),
    ] {
        assert_eq!(form[key], value);
    }
    assert!(matches!(form["purpose_codes"].as_str(), "ADULT" | "0X00"));
    mock.purpose_codes
        .lock()
        .unwrap()
        .push(form["purpose_codes"].clone());
    mock.submits.fetch_add(1, SeqCst);
    let count = mock.active.fetch_add(1, SeqCst) + 1;
    mock.peak.fetch_max(count, SeqCst);
    Json(json!({"status":true}))
}

async fn init(State(mock): State<Arc<Mock>>, Form(form): Form<HashMap<String, String>>) -> String {
    assert_eq!(form["_json_att"], "");
    let page = "<script>/* globalRepeatSubmitToken='unused'; */ var globalRepeatSubmitToken='token';
    var ticketInfoForPassengerForm = {key_check_isChange:'secret',leftTicketStr:'original',
    train_location:'P2',orderRequestDTO:{train_date:{time:1796140800000}},
    queryLeftTicketRequestDTO:{train_no:'24000G00010A',station_train_code:'G1',
    from_station_telecode:'VNP',to_station_telecode:'AOH'},extra:undefined}; var is_jy = 'Y';</script>";
    if mock.new_train_mode.load(SeqCst) == 2
        || (mock.new_train_mode.load(SeqCst) == 3 && mock.submits.load(SeqCst) == 2)
    {
        page.replace("station_train_code:'G1'", "station_train_code:'G4099'")
    } else {
        page.to_owned()
    }
}

fn check_credentials(form: &HashMap<String, String>) {
    assert!(
        form["passengerTicketStr"]
            == "O,0,1,示例乘车人,1,DUMMY0000000000002,00000000003,N,synthetic"
    );
    assert!(form["oldPassengerStr"] == "示例乘车人,1,DUMMY0000000000002,1_");
    assert!(form["REPEAT_SUBMIT_TOKEN"] == "token");
}

async fn check(Form(form): Form<HashMap<String, String>>) -> impl IntoResponse {
    check_credentials(&form);
    for (key, value) in [
        ("cancel_flag", "2"),
        ("bed_level_order_num", "000000000000000000000000000000"),
        ("tour_flag", "dc"),
        ("randCode", ""),
        ("whatsSelect", "1"),
        ("sessionId", ""),
        ("sig", ""),
        ("scene", "nc_login"),
        ("_json_att", ""),
    ] {
        assert_eq!(form[key], value);
    }
    Json(
        json!({"status":true,"data":{"submitStatus":true,"canChooseSeats":"Y","canChooseBeds":"N","choose_Seats":"O"}}),
    )
}

async fn count(
    State(mock): State<Arc<Mock>>,
    Form(form): Form<HashMap<String, String>>,
) -> impl IntoResponse {
    let code = if mock.new_train_mode.load(SeqCst) == 2
        || (mock.new_train_mode.load(SeqCst) == 3 && mock.submits.load(SeqCst) == 2)
    {
        "G4099"
    } else {
        "G1"
    };
    for (key, value) in [
        (
            "train_date",
            "Wed Dec 02 2026 00:00:00 GMT+0800 (中国标准时间)",
        ),
        ("train_no", "24000G00010A"),
        ("stationTrainCode", code),
        ("seatType", "O"),
        ("fromStationTelecode", "VNP"),
        ("toStationTelecode", "AOH"),
        ("leftTicket", "original"),
        ("train_location", "P2"),
        ("REPEAT_SUBMIT_TOKEN", "token"),
        ("_json_att", ""),
    ] {
        assert_eq!(form[key], value);
    }
    assert!(matches!(form["purpose_codes"].as_str(), "ADULT" | "0X00"));
    mock.purpose_codes
        .lock()
        .unwrap()
        .push(form["purpose_codes"].clone());
    Json(json!({"status":true,"data":{"count":"0","ticket":"updated"}}))
}

async fn confirm(
    State(mock): State<Arc<Mock>>,
    Form(form): Form<HashMap<String, String>>,
) -> Response {
    check_credentials(&form);
    for (key, value) in [
        ("randCode", ""),
        ("key_check_isChange", "secret"),
        ("leftTicketStr", "updated"),
        ("train_location", "P2"),
        ("choose_seats", "1A"),
        ("seatDetailType", "000"),
        ("whatsSelect", "1"),
        ("roomType", "00"),
        ("dwAll", "N"),
        ("is_jy", "Y"),
        ("_json_att", ""),
    ] {
        assert_eq!(form[key], value);
    }
    assert!(matches!(form["purpose_codes"].as_str(), "ADULT" | "0X00"));
    mock.purpose_codes
        .lock()
        .unwrap()
        .push(form["purpose_codes"].clone());
    if let Some(path) = &mock.database {
        let reader = rusqlite::Connection::open(path).unwrap();
        let count: i64 = reader
            .query_row(
                "SELECT COUNT(*) FROM order_intents WHERE status='ConfirmSent'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            count, 1,
            "confirm must see a committed intent from a separate DB connection"
        );
    }
    let attempt = mock.confirms.fetch_add(1, SeqCst) + 1;
    match mock.confirm_mode.load(SeqCst) {
        1 => {
            tokio::time::sleep(Duration::from_millis(700)).await;
            Json(json!({"status":true,"data":{"submitStatus":true}})).into_response()
        }
        2 if attempt == 1 => {
            mock.active.fetch_sub(1, SeqCst);
            Json(json!({"status":true,"data":{"submitStatus":false}})).into_response()
        }
        3 => Json(json!({"status":true,"data":{"submitStatus":"false"}})).into_response(),
        _ => Json(json!({"status":true,"data":{"submitStatus":true}})).into_response(),
    }
}

async fn wait(
    State(mock): State<Arc<Mock>>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    assert_eq!(query["tourFlag"], "dc");
    assert_eq!(query["_json_att"], "");
    assert!(query["REPEAT_SUBMIT_TOKEN"] == "token");
    assert!(query["random"].parse::<i64>().is_ok());
    let call = mock.waits.fetch_add(1, SeqCst) + 1;
    match mock.wait_mode.load(SeqCst) {
        1 => Json(json!({"status":true,"data":{"waitTime":30,"waitCount":1}})).into_response(),
        2 => "bad JSON".into_response(),
        3 if call == 1 => {
            mock.active.fetch_sub(1, SeqCst);
            Json(json!({"status":true,"data":{"waitTime":-2,"msg":"余票不足"}})).into_response()
        }
        4 if call == 1 => {
            Json(json!({"status":true,"data":{"waitTime":-100,"waitCount":-1,"orderId":null}}))
                .into_response()
        }
        _ => {
            mock.active.fetch_sub(1, SeqCst);
            let id = format!("E-FIXTURE-{}", mock.confirms.load(SeqCst));
            Json(json!({"status":true,"data":{"orderId":id,"waitTime":-1}})).into_response()
        }
    }
}

async fn unpaid(
    State(mock): State<Arc<Mock>>,
    Form(form): Form<HashMap<String, String>>,
) -> Response {
    assert_eq!(form["_json_att"], "");
    mock.unpaid_checks.fetch_add(1, SeqCst);
    let tickets = mock.unpaid_tickets.lock().unwrap();
    if !tickets.is_empty() {
        return Json(json!({"status":true,"data":{"orderDBList":[{
            "sequence_no":"E-RECOVERED","ticket_price_all":55300,"tickets":*tickets
        }]}}))
        .into_response();
    }
    match mock.unpaid_mode.load(SeqCst) {
        1 => Json(json!({"status":true,"httpstatus":200,"data":{"orderDBList":[{
            "sequence_no":"E-RECOVERED","ticket_price_all":55300.0,"tickets":[{
                "stationTrainDTO":{"station_train_code":"G1","from_station_name":"北京南","to_station_name":"上海虹桥"},
                "passengerDTO":{"passenger_name":"示例乘车人"},
                "train_date":"2026-12-02 00:00:00","seat_type_name":"二等座","ticket_status_name":"待支付"
            }]
        }]}})).into_response(),
        2 => (StatusCode::INTERNAL_SERVER_ERROR,"fixture failure").into_response(),
        3 => Json(json!({"status":true,"data":{"orderDBList":{}}})).into_response(),
        4 => Json(json!({"status":false,"data":{"orderDBList":[]}})).into_response(),
        5 => "bad JSON".into_response(),
        6 => Json(json!({"status":true,"data":null})).into_response(),
        7 => Json(json!({"status":true,"data":{"orderDBList":[{
            "sequence_no":"E-PARTIAL","tickets":[order_ticket("示例乘车人","待支付","北京南")]
        }]}})).into_response(),
        _ => Json(json!({"status":true,"data":{"orderDBList":[]}})).into_response(),
    }
}

pub fn order_ticket(passenger: &str, status: &str, origin: &str) -> serde_json::Value {
    json!({
        "stationTrainDTO":{"station_train_code":"G1","from_station_name":origin,"to_station_name":"上海虹桥"},
        "passengerDTO":{"passenger_name":passenger},
        "train_date":"2026-12-02 00:00:00","seat_type_name":"二等座","ticket_status_name":status
    })
}

async fn completed(
    State(mock): State<Arc<Mock>>,
    Form(form): Form<HashMap<String, String>>,
) -> Response {
    for (field, value) in [
        ("queryType", "1"),
        ("query_where", "G"),
        ("come_from_flag", "my_order"),
        ("pageSize", "8"),
        ("pageIndex", "0"),
        ("_json_att", ""),
    ] {
        assert_eq!(form[field], value);
    }
    mock.completed_checks.fetch_add(1, SeqCst);
    let tickets = mock.history_tickets.lock().unwrap();
    if !tickets.is_empty() {
        return Json(json!({"status":true,"data":{"OrderDTODataList":[{
            "sequence_no":"E-RECOVERED","tickets":*tickets
        }]}}))
        .into_response();
    }
    let status = match mock.completed_mode.load(SeqCst) {
        1 => "已支付",
        2 => "已取消",
        3 => return (StatusCode::INTERNAL_SERVER_ERROR, "fixture failure").into_response(),
        4 => return Json(json!({"status":true,"data":null})).into_response(),
        5..=7 => {
            let wrong_segment = mock.completed_mode.load(SeqCst) == 6;
            let origin = if wrong_segment { "北京" } else { "北京南" };
            let mut tickets = vec![order_ticket("示例乘车人", "已支付", origin)];
            if mock.completed_mode.load(SeqCst) != 7 {
                tickets.insert(0, order_ticket("第二位", "已支付", origin));
            }
            return Json(json!({"status":true,"data":{"OrderDTODataList":[{
                "sequence_no":"E-RECOVERED","tickets":tickets
            }]}}))
            .into_response();
        }
        _ => return Json(json!({"status":true,"data":{"OrderDTODataList":[]}})).into_response(),
    };
    Json(json!({"status":true,"data":{"OrderDTODataList":[{
        "sequence_no":"E-RECOVERED","tickets":[{"ticket_status_name":status}]
    }]}}))
    .into_response()
}
