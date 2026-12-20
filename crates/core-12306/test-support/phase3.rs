use axum::{
    Form, Json, Router,
    extract::{Query, State},
    routing::{get, post},
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
    },
    time::Duration,
};

type FormData = HashMap<String, String>;
type Segment = (String, String, String);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Route {
    pub from: &'static str,
    pub to: &'static str,
    pub date: &'static str,
    pub seats: u32,
    pub waiting: bool,
}

pub struct RailMock {
    pub routes: Vec<Route>,
    pub station_pairs: Mutex<Vec<(&'static str, &'static str)>>,
    pub selected_pair: Mutex<Option<(&'static str, &'static str)>>,
    pub waitlist_submits: AtomicUsize,
    pub normal_confirms: AtomicUsize,
    pub unpaid_queries: AtomicUsize,
    pub unpaid: Mutex<Vec<Value>>,
    pub queries: Mutex<Vec<Segment>>,
    pub submits: Mutex<Vec<Segment>>,
    pub fares: Mutex<Vec<Segment>>,
    pub stop_queries: AtomicUsize,
    pub selected_passengers: Mutex<Vec<String>>,
    pub waitlist_preparations: AtomicUsize,
    pub waitlist_confirms: AtomicUsize,
    pub waitlist_timeout: AtomicBool,
    pub multi_waitlist: AtomicBool,
    pub waitlist_recovery: AtomicBool,
    pub malformed_unpaid: AtomicBool,
    pub missing_waitlist_rate: AtomicBool,
    pub database: PathBuf,
    current: Mutex<Option<Segment>>,
}

impl RailMock {
    pub fn new(routes: Vec<Route>, database: PathBuf) -> Self {
        Self {
            routes,
            station_pairs: Mutex::default(),
            selected_pair: Mutex::default(),
            waitlist_submits: AtomicUsize::new(0),
            normal_confirms: AtomicUsize::new(0),
            unpaid_queries: AtomicUsize::new(0),
            unpaid: Mutex::default(),
            database,
            queries: Mutex::new(Vec::new()),
            submits: Mutex::new(Vec::new()),
            fares: Mutex::new(Vec::new()),
            stop_queries: AtomicUsize::new(0),
            selected_passengers: Mutex::new(Vec::new()),
            waitlist_preparations: AtomicUsize::new(0),
            waitlist_confirms: AtomicUsize::new(0),
            waitlist_timeout: AtomicBool::new(false),
            multi_waitlist: AtomicBool::new(false),
            waitlist_recovery: AtomicBool::new(false),
            malformed_unpaid: AtomicBool::new(false),
            missing_waitlist_rate: AtomicBool::new(false),
            current: Mutex::new(None),
        }
    }
}

pub async fn serve(mock: Arc<RailMock>) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let app = Router::new()
        .route(
            "/otn/leftTicket/init",
            get(|| async { "var CLeftTicketUrl = 'leftTicket/query';" }),
        )
        .route("/otn/leftTicket/query", get(query))
        .route("/otn/czxx/queryByTrainNo", get(stops))
        .route("/otn/leftTicket/queryTicketPrice", get(fare))
        .route("/otn/confirmPassenger/getPassengerDTOs", post(passengers))
        .route("/otn/leftTicket/submitOrderRequest", post(submit))
        .route("/otn/confirmPassenger/initDc", post(init))
        .route("/otn/confirmPassenger/checkOrderInfo", post(check))
        .route("/otn/confirmPassenger/getQueueCount", post(count))
        .route("/otn/confirmPassenger/confirmSingleForQueue", post(confirm))
        .route(
            "/otn/confirmPassenger/queryOrderWaitTime",
            get(|| async {
                Json(json!({"status":true,"data":{"orderId":"E-PHASE3","waitTime":-1}}))
            }),
        )
        .route(
            "/otn/queryOrder/queryMyOrderNoComplete",
            post(|State(mock): State<Arc<RailMock>>| async move {
                mock.unpaid_queries.fetch_add(1, SeqCst);
                Json(json!({"status":true,"data":{"orderDBList":*mock.unpaid.lock().unwrap()}}))
            }),
        )
        .route("/otn/afterNate/chechFace", post(face))
        .route("/otn/afterNate/getSuccessRate", post(rate))
        .route("/otn/afterNate/submitOrderRequest", post(waitlist_submit))
        .route("/otn/afterNate/passengerInitApi", post(waitlist_init))
        .route("/otn/afterNate/confirmHB", post(waitlist_confirm))
        .route("/otn/afterNate/queryQueue", post(waitlist_queue))
        .route("/otn/afterNate/queryUnpaidOrder", post(waitlist_unpaid))
        .with_state(mock);
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (format!("http://{address}"), server)
}

async fn stops(State(mock): State<Arc<RailMock>>, Query(query): Query<FormData>) -> Json<Value> {
    mock.stop_queries.fetch_add(1, SeqCst);
    assert_eq!(query["depart_date"], "2026-12-01");
    let rows: Vec<_> = [
        ("01", "JNK", "22:00"), ("02", "NJH", "01:00"), ("03", "BJP", "23:50"),
        ("04", "VNP", "01:00"), ("05", "TSH", "09:00"), ("06", "AOH", "12:00"),
    ].into_iter().map(|(number, station, time)| json!({"station_no":number,"station_name":station,
        "station_telecode":station,"arrive_time":time,"start_time":time,"stopover_time":"2","isEnabled":true})).collect();
    Json(json!({"status":true,"data":{"data":rows}}))
}

async fn fare(State(mock): State<Arc<RailMock>>, Query(query): Query<FormData>) -> Json<Value> {
    assert_eq!(query["seat_types"], "O");
    assert_eq!(query["to_station_no"], "06");
    let from = &query["from_station_no"];
    mock.fares.lock().unwrap().push((
        from.clone(),
        query["to_station_no"].clone(),
        query["train_date"].clone(),
    ));
    let amount = match from.as_str() {
        "02" => "¥180.01",
        "03" => "¥150.00",
        "04" => "¥100.00",
        _ => "not verified",
    };
    Json(json!({
        "status": true,
        "httpstatus": 200,
        "data": {
            "train_no": query["train_no"],
            "from_station_no": query["from_station_no"],
            "to_station_no": query["to_station_no"],
            "train_date": query["train_date"],
            "station_train_code": "G1",
            "O": amount
        }
    }))
}

async fn query(State(mock): State<Arc<RailMock>>, Query(query): Query<FormData>) -> Json<Value> {
    let (from, to, date) = (
        &query["leftTicketDTO.from_station"],
        &query["leftTicketDTO.to_station"],
        &query["leftTicketDTO.train_date"],
    );
    mock.queries
        .lock()
        .unwrap()
        .push((from.clone(), to.clone(), date.clone()));
    let mut rows: Vec<_> = mock.routes.iter().filter(|route| (route.from,route.to,route.date)==(from,to,date))
        .map(|route| {
            let (button, buy, stock) = if route.seats > 0 {
                ("预订", "Y", route.seats.to_string())
            } else if route.waiting {
                ("候补", "N", "候补".to_owned())
            } else {
                ("售完", "N", "无".to_owned())
            };
            let flag = if route.waiting { "1" } else { "0" };
            format!("sample%2Ffixture%2B|{button}|24000G00010A|G1|JNK|AOH|{from}|{to}|08:05|12:39|04:34|{buy}|fixture|20261201||P2|||||||||||||||{stock}|||||O||{flag}|")
        }).collect();
    let pairs = mock.station_pairs.lock().unwrap();
    if !pairs.is_empty() {
        rows = rows
            .iter()
            .flat_map(|row| {
                pairs.iter().map(|(start, end)| {
                    let row =
                        row.replace(&format!("|{from}|{to}|08:"), &format!("|{start}|{end}|08:"));
                    if pairs.len() > 1 {
                        row.replace("sample%2Ffixture%2B", &format!("fixture-{start}-{end}"))
                    } else {
                        row
                    }
                })
            })
            .collect();
    }
    if mock.multi_waitlist.load(SeqCst)
        && let Some(row) = rows.first()
    {
        let second = row
            .replace("sample%2Ffixture%2B", "second%2Ffixture%2B")
            .replace("24000G00010A|G1", "24000G00020A|G2")
            .replace("|O||1|", "|MO||1|");
        rows.push(second);
    }
    Json(
        json!({"status":true,"data":{"result":rows,"map":{"BJP":"北京","NJH":"南京","VNP":"北京南","AOH":"上海虹桥","SHH":"上海"}}}),
    )
}

fn passenger_entries() -> Vec<Value> {
    ["第一优先", "第二优先", "第三优先"].into_iter().enumerate().map(|(index,name)| {
        json!({
            "passenger_name":name, "passenger_id_type_code":"1", "passenger_id_type_name":"身份证",
            "passenger_id_no":format!("FIXTURE-PERSON-{index:04}"), "passenger_type":"1",
            "allEncStr":"synthetic", "born_date":"1990-01-01 00:00:00"
        })
    }).collect()
}

async fn passengers(Form(form): Form<FormData>) -> Json<Value> {
    assert_eq!(form["_json_att"], "");
    Json(json!({"status":true,"data":{"normal_passengers":passenger_entries()}}))
}

async fn submit(State(mock): State<Arc<RailMock>>, Form(form): Form<FormData>) -> Json<Value> {
    let from = match form["query_from_station_name"].as_str() {
        "北京" => "BJP",
        "北京南" => "VNP",
        "南京" => "NJH",
        _ => panic!("unexpected boarding station"),
    };
    let to = match form["query_to_station_name"].as_str() {
        "上海虹桥" => "AOH",
        "上海" => "SHH",
        _ => panic!("unexpected arrival station"),
    };
    if let Some((start, end)) = *mock.selected_pair.lock().unwrap() {
        assert!(form["secretStr"] == format!("fixture-{start}-{end}"));
    }
    assert_eq!(form["train_date"], form["back_train_date"]);
    let segment = (from.to_owned(), to.to_owned(), form["train_date"].clone());
    mock.submits.lock().unwrap().push(segment.clone());
    *mock.current.lock().unwrap() = Some(segment);
    Json(json!({"status":true}))
}

async fn init(State(mock): State<Arc<RailMock>>, Form(form): Form<FormData>) -> String {
    assert_eq!(form["_json_att"], "");
    let (from, to, date) = mock.current.lock().unwrap().clone().unwrap();
    format!("<script>var globalRepeatSubmitToken='token';
      var ticketInfoForPassengerForm={{key_check_isChange:'synthetic',leftTicketStr:'synthetic',train_location:'P2',
      orderRequestDTO:{{train_date:'{date}'}},queryLeftTicketRequestDTO:{{train_no:'24000G00010A',
      station_train_code:'G1',from_station_telecode:'{from}',to_station_telecode:'{to}'}}}};</script>")
}

async fn check(Form(form): Form<FormData>) -> Json<Value> {
    assert!(form["REPEAT_SUBMIT_TOKEN"] == "token");
    Json(
        json!({"status":true,"data":{"submitStatus":true,"canChooseSeats":"Y","choose_Seats":"O"}}),
    )
}

async fn count(State(mock): State<Arc<RailMock>>, Form(form): Form<FormData>) -> Json<Value> {
    let (from, to, date) = mock.current.lock().unwrap().clone().unwrap();
    assert_eq!(form["fromStationTelecode"], from);
    assert_eq!(form["toStationTelecode"], to);
    let expected = if date == "2026-12-02" {
        "Wed Dec 02 2026"
    } else {
        "Thu Dec 03 2026"
    };
    assert!(form["train_date"].starts_with(expected));
    Json(json!({"status":true,"data":{"ticket":"synthetic"}}))
}

fn assert_intent(mock: &RailMock, kind: &str) {
    let connection = rusqlite::Connection::open(&mock.database).unwrap();
    let count: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM order_intents WHERE status='ConfirmSent' AND intent_type=?1",
            [kind],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(count, 1);
}

async fn confirm(State(mock): State<Arc<RailMock>>, Form(form): Form<FormData>) -> Json<Value> {
    mock.normal_confirms.fetch_add(1, SeqCst);
    assert_intent(&mock, "normal_booking");
    let names = form["passengerTicketStr"]
        .split('_')
        .map(|record| record.split(',').nth(3).unwrap().to_owned())
        .collect();
    *mock.selected_passengers.lock().unwrap() = names;
    Json(json!({"status":true,"data":{"submitStatus":true}}))
}

fn expected_waitlist_secrets(mock: &RailMock) -> String {
    if let Some((from, to)) = *mock.selected_pair.lock().unwrap() {
        format!("fixture-{from}-{to}#O|")
    } else if mock.multi_waitlist.load(SeqCst) {
        "sample/fixture+#O|second/fixture+#O|second/fixture+#M|".into()
    } else {
        "sample/fixture+#O|".into()
    }
}

async fn face(State(mock): State<Arc<RailMock>>, Form(form): Form<FormData>) -> Json<Value> {
    assert_eq!(form["secretList"], expected_waitlist_secrets(&mock));
    Json(json!({"status":true,"data":{"login_flag":true,"face_flag":true}}))
}

async fn rate(State(mock): State<Arc<RailMock>>, Form(form): Form<FormData>) -> Json<Value> {
    assert_eq!(
        form["successSecret"],
        expected_waitlist_secrets(&mock).trim_end_matches('|')
    );
    let rates = if mock.missing_waitlist_rate.load(SeqCst) {
        json!([])
    } else if mock.multi_waitlist.load(SeqCst) {
        json!([{"info":"成功率较高","seatType":"O"},{"level":"2","seatType":"M"}])
    } else {
        json!([{"level":"2","seatType":"O"}])
    };
    Json(json!({"status":true,"data":{"flag":rates}}))
}

async fn waitlist_submit(
    State(mock): State<Arc<RailMock>>,
    Form(form): Form<FormData>,
) -> Json<Value> {
    mock.waitlist_submits.fetch_add(1, SeqCst);
    assert_eq!(form["secretList"], expected_waitlist_secrets(&mock));
    Json(json!({"status":true,"data":{"flag":true}}))
}

async fn waitlist_init(State(mock): State<Arc<RailMock>>) -> Json<Value> {
    mock.waitlist_preparations.fetch_add(1, SeqCst);
    Json(
        json!({"status":true,"data":{"estimatedPrepayYuan":350,"maxPassengers":5,"normal_passengers":passenger_entries()}}),
    )
}

async fn waitlist_confirm(
    State(mock): State<Arc<RailMock>>,
    Form(form): Form<FormData>,
) -> Json<Value> {
    assert_intent(&mock, "waitlist");
    assert!(form["passengerInfo"].starts_with("1#第一优先#1#"));
    assert!(form["passengerInfo"].ends_with("#synthetic#0;"));
    let (train, deadline) = if mock.multi_waitlist.load(SeqCst) {
        ("24000G00010A,O#24000G00020A,O#24000G00020A,M#", "20")
    } else {
        ("24000G00010A,O#", "120")
    };
    assert_eq!(form["hbTrain"], train);
    assert_eq!(form["realize_limit_time_diff"], deadline);
    assert_eq!(form["if_receive_wseat"], "N");
    mock.waitlist_confirms.fetch_add(1, SeqCst);
    if mock.waitlist_timeout.load(SeqCst) {
        tokio::time::sleep(Duration::from_millis(900)).await;
    }
    Json(json!({"status":true,"data":{"flag":true,"isAsync":true}}))
}

async fn waitlist_queue() -> Json<Value> {
    Json(
        json!({"status":true,"data":{"flag":true,"isAsync":true,"status":1,"reserve_no":"W-FIXTURE"}}),
    )
}

async fn waitlist_unpaid(State(mock): State<Arc<RailMock>>) -> Json<Value> {
    if mock.malformed_unpaid.load(SeqCst) {
        return Json(json!({"status":true,"data":{}}));
    }
    if mock.waitlist_recovery.load(SeqCst) {
        let train = if mock.multi_waitlist.load(SeqCst) {
            "G2"
        } else {
            "G1"
        };
        let row = |code| {
            json!({
                "reserve_no":"W-RECOVERED","trainCode":code,"trainDate":"2026-12-02",
                "fromStationTelecode":"VNP","toStationTelecode":"AOH",
                "passengerNames":["第一优先"],"prepayYuan":350,"orderState":"PENDING_PREPAY"
            })
        };
        let mut rows = vec![row(train)];
        if mock.multi_waitlist.load(SeqCst) {
            rows.push(row("G1"));
        }
        Json(json!({"status":true,"data":{"orderList":rows}}))
    } else {
        Json(json!({"status":true,"data":{"orderList":[]}}))
    }
}
