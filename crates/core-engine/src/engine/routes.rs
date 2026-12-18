use core_model::{Station, UnpaidWaitlistOrder, VerifiedExtensionBase, WaitlistOrderRoute};

use super::*;

fn telecode(value: &str) -> bool {
    value.len() == 3
        && value
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
}

pub(super) fn validate(config: &TaskConfig) -> Result<()> {
    let mut names = HashMap::new();
    let mut codes = HashMap::new();
    let mut station = |code, name: &str| {
        telecode(code)
            && !name.trim().is_empty()
            && names
                .insert(code, name.to_owned())
                .is_none_or(|previous| previous == name)
            && codes
                .insert(name.to_owned(), code)
                .is_none_or(|previous| previous == code)
    };
    if !station(&config.from_station, &config.from_station_name)
        || !station(&config.to_station, &config.to_station_name)
        || config.from_station == config.to_station
    {
        return Err(StorageError::Conflict("请选择两个不同的有效车站"));
    }
    if config.multi_station.enabled
        && config.multi_station.extensions.iter().any(|extension| {
            !station(&extension.from_station, &extension.from_station_name)
                || !station(&extension.to_station, &extension.to_station_name)
                || extension.from_station == extension.to_station
        })
    {
        return Err(StorageError::Conflict("延伸区间无效或车站名称不一致"));
    }
    let mut selected = HashSet::new();
    if config.train_codes.iter().any(|code| {
        code.is_empty()
            || code.chars().any(char::is_whitespace)
            || !selected.insert(code.to_ascii_uppercase())
    }) {
        return Err(StorageError::Conflict("车次不能为空、包含空白或重复"));
    }
    let mut covered = HashSet::new();
    let mut pairs = HashSet::new();
    for route in &config.train_routes {
        let code = route.train_code.to_ascii_uppercase();
        if !selected.contains(&code)
            || !station(&route.from_station, &route.from_station_name)
            || !station(&route.to_station, &route.to_station_name)
            || route.from_station == route.to_station
            || !pairs.insert((code.clone(), &route.from_station, &route.to_station))
        {
            return Err(StorageError::Conflict(
                "所选车次与乘车区间不一致，或区间无效、重复",
            ));
        }
        covered.insert(code);
    }
    if !pairs.is_empty() && selected != covered {
        return Err(StorageError::Conflict("每个所选车次都须提供乘车区间"));
    }
    Ok(())
}

pub(super) fn selected(config: &TaskConfig, code: &str) -> bool {
    config
        .train_codes
        .iter()
        .any(|c| c.eq_ignore_ascii_case(code))
}

// Selected codes never fall through to a broader policy, even when fallback is enabled.
fn base_names<'a>(
    config: &'a TaskConfig,
    code: &str,
    date: &str,
    from: &str,
    to: &str,
) -> Option<(&'a str, &'a str)> {
    if code.trim().is_empty() || !config.train_dates.iter().any(|d| d == date) {
        return None;
    }
    if selected(config, code) {
        if !config.train_routes.is_empty() {
            let route = config.train_routes.iter().find(|route| {
                route.train_code.eq_ignore_ascii_case(code)
                    && route.from_station == from
                    && route.to_station == to
            })?;
            return Some((&route.from_station_name, &route.to_station_name));
        }
    } else if !(config.train_codes.is_empty()
        || config.fallback_to_time_window
        || (config.watch_new_trains && config.auto_enroll_new_trains))
    {
        return None;
    }
    (config.from_station == from && config.to_station == to)
        .then_some((&config.from_station_name, &config.to_station_name))
}

pub(super) fn base_matches(config: &TaskConfig, train: &TrainTicket) -> bool {
    base_names(
        config,
        &train.train_code,
        &train.query_date,
        &train.from_station_code,
        &train.to_station_code,
    )
    .is_some()
}

pub(super) fn booking_names<'a>(
    config: &'a TaskConfig,
    code: &str,
    date: &str,
    from: &str,
    to: &str,
    extension_base: Option<&VerifiedExtensionBase>,
) -> Option<(&'a str, &'a str)> {
    let Some(base) = extension_base else {
        return base_names(config, code, date, from, to);
    };
    // Only the stop-order, date and fare verified path records a base. A configured
    // extension alone does not prove a legacy intent actually passed those checks.
    base_names(
        config,
        code,
        &base.train_date,
        &base.from_station,
        &base.to_station,
    )?;
    if !config.multi_station.enabled
        || date.is_empty()
        || date > base.train_date.as_str()
        || (from == base.from_station && to == base.to_station)
    {
        return None;
    }
    let route = config
        .multi_station
        .extensions
        .iter()
        .find(|route| route.from_station == from && route.to_station == to)?;
    Some((&route.from_station_name, &route.to_station_name))
}

pub(super) fn intent_allowed(config: &TaskConfig, intent: &OrderIntent) -> bool {
    if config.account_id != intent.account_id || validate(config).is_err() {
        return false;
    }
    if intent.intent_type == WAITLIST_INTENT {
        return config.waitlist.enabled
            && intent.verified_extension_base.is_none()
            && base_names(
                config,
                &intent.train_code,
                &intent.train_date,
                &intent.from_station,
                &intent.to_station,
            )
            .is_some()
            && intent.waitlist_candidates.iter().all(|choice| {
                choice
                    .from_station
                    .as_deref()
                    .zip(choice.to_station.as_deref())
                    .is_some_and(|(from, to)| {
                        base_names(config, &choice.train_code, &choice.train_date, from, to)
                            .is_some()
                    })
            });
    }
    intent.intent_type == "normal_booking"
        && booking_names(
            config,
            &intent.train_code,
            &intent.train_date,
            &intent.from_station,
            &intent.to_station,
            intent.verified_extension_base.as_ref(),
        )
        .is_some()
}

fn station_matches(stations: &[Station], code: &str, name: &str, actual: &str) -> bool {
    if actual == code {
        return true;
    }
    if actual.trim().is_empty() || (name != code && name != actual) {
        return false;
    }
    let mut known = stations
        .iter()
        .filter(|station| station.name == actual)
        .peekable();
    if known.peek().is_some() {
        known.all(|station| station.telecode == code)
    } else {
        name == actual
    }
}

pub(super) fn normal_matches(
    config: &TaskConfig,
    intent: &OrderIntent,
    order: &UnpaidOrder,
    stations: &[Station],
) -> bool {
    let Some((from, to)) = booking_names(
        config,
        &intent.train_code,
        &intent.train_date,
        &intent.from_station,
        &intent.to_station,
        intent.verified_extension_base.as_ref(),
    ) else {
        return false;
    };
    let matches =
        |expected: &str, name: &str, saved: Option<&str>, code: Option<&str>, actual: &str| {
            code.is_none_or(|code| code == expected)
                && station_matches(stations, expected, name, actual)
                && saved
                    .is_none_or(|saved| saved == expected || actual == expected || saved == actual)
        };
    intent
        .order_no
        .as_deref()
        .is_none_or(|number| number == order.order_no)
        && same_service(
            &intent.train_code,
            &intent.train_date,
            &order.train_code,
            &order.train_date,
        )
        && matches(
            &intent.from_station,
            from,
            intent.from_station_name.as_deref(),
            order.from_station_code.as_deref(),
            &order.from_station_name,
        )
        && matches(
            &intent.to_station,
            to,
            intent.to_station_name.as_deref(),
            order.to_station_code.as_deref(),
            &order.to_station_name,
        )
        && order.seat_type_name == intent.seat_type.display_name_zh()
        && same_passengers(&intent.passenger_names, &order.passenger_names)
}

fn waitlist_pairs_for_service<'a>(
    intent: &'a OrderIntent,
    route: &'a WaitlistOrderRoute,
) -> impl Iterator<Item = (&'a str, &'a str)> {
    let matches = move |code: &str, date: &str| {
        same_service(code, date, &route.train_code, &route.train_date)
    };
    let legacy = (intent.waitlist_candidates.is_empty()
        && matches(&intent.train_code, &intent.train_date))
    .then_some((intent.from_station.as_str(), intent.to_station.as_str()));
    legacy.into_iter().chain(
        intent
            .waitlist_candidates
            .iter()
            .filter(move |choice| matches(&choice.train_code, &choice.train_date))
            .filter_map(|choice| {
                choice
                    .from_station
                    .as_deref()
                    .zip(choice.to_station.as_deref())
            }),
    )
}

pub(super) fn plausible_waitlist_match(intent: &OrderIntent, order: &UnpaidWaitlistOrder) -> bool {
    if let Some(number) = &intent.order_no {
        return !order.routes.is_empty() && number == &order.reserve_no;
    }
    order
        .routes
        .iter()
        .any(|route| waitlist_pairs_for_service(intent, route).next().is_some())
}

pub(super) fn exact_waitlist_match(
    config: &TaskConfig,
    intent: &OrderIntent,
    order: &UnpaidWaitlistOrder,
    stations: &[Station],
) -> bool {
    if order.routes.is_empty()
        || intent
            .order_no
            .as_deref()
            .is_some_and(|number| number != order.reserve_no)
    {
        return false;
    }
    order.routes.iter().all(|route| {
        waitlist_pairs_for_service(intent, route).any(|(from, to)| {
            base_names(config, &route.train_code, &route.train_date, from, to).is_some_and(
                |(a, b)| {
                    route
                        .from_station
                        .as_deref()
                        .is_some_and(|name| station_matches(stations, from, a, name))
                        && route
                            .to_station
                            .as_deref()
                            .is_some_and(|name| station_matches(stations, to, b, name))
                },
            )
        })
    }) && same_passengers(&intent.passenger_names, &order.passenger_names)
}
