use core_model::{AutoPaySettings, PayAuthorizationVerdict, PayOrderTarget, SeatType};

pub struct PayAuthorizationContext<'a> {
    pub active_account_id: &'a str,
    pub owns_order: bool,
    pub account_write_blocked: bool,
    pub already_paid_for_task: f64,
    pub credentials_ready: bool,
}

pub struct PayAuthorizationGuard;

pub fn minor_units(amount: f64) -> Option<i64> {
    let cents = (amount * 100.0).round();
    (amount.is_finite()
        && (0.0..=9_007_199_254_740_991.0).contains(&cents)
        && (amount - cents / 100.0).abs() <= 1e-9)
        .then_some(cents as i64)
}

impl PayAuthorizationGuard {
    pub fn evaluate(
        settings: &AutoPaySettings,
        target: &PayOrderTarget,
        context: PayAuthorizationContext<'_>,
    ) -> PayAuthorizationVerdict {
        let mut reasons = Vec::new();
        if !(settings.enabled || target.explicit_user_selected) {
            reasons.push("自动支付默认关闭，请先开启或通过「提前支付测试」显式授权");
        }
        if !(context.owns_order || target.explicit_user_selected) {
            reasons.push("此订单不属于本机任务，且未获得单笔支付授权");
        }
        if target.account_id != context.active_account_id {
            reasons.push("订单账号与当前登录账号不一致");
        }
        if context.account_write_blocked {
            reasons.push("当前账号存在待核对订单，暂不能支付");
        }
        if settings.reject_no_seat_pay
            && (target.seat_type == Some(SeatType::NoSeat) || target.seat_label.contains("无座"))
        {
            reasons.push("已启用「无座不支付」，已拦截无座订单");
        }
        let amount = target
            .amount_yuan
            .and_then(minor_units)
            .filter(|amount| *amount > 0);
        if amount.is_none() {
            reasons.push("缺少有效的订单金额");
        }
        if let Some(amount) = amount {
            if minor_units(settings.max_single_amount_yuan).is_none_or(|cap| amount > cap) {
                reasons.push("订单金额超过单笔支付上限");
            }
            let total = minor_units(context.already_paid_for_task)
                .and_then(|spent| spent.checked_add(amount));
            if total
                .zip(minor_units(settings.max_task_total_yuan))
                .is_none_or(|(total, cap)| total > cap)
            {
                reasons.push("订单金额超过任务累计支付上限");
            }
        }
        if !settings
            .allowed_payment_methods
            .iter()
            .any(|method| !method.trim().is_empty())
        {
            reasons.push("请至少配置一种允许的付款方式");
        }
        if !context.credentials_ready {
            reasons.push("请先在系统凭据库配置支付宝账号和支付密码");
        }
        PayAuthorizationVerdict {
            allowed: reasons.is_empty(),
            reasons: reasons.into_iter().map(str::to_owned).collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target() -> PayOrderTarget {
        PayOrderTarget {
            order_no: "TEST-1".into(),
            account_id: "default".into(),
            task_id: Some("task".into()),
            seat_type: Some(SeatType::SecondClass),
            seat_label: "二等座".into(),
            amount_yuan: Some(553.0),
            explicit_user_selected: false,
        }
    }

    fn context() -> PayAuthorizationContext<'static> {
        PayAuthorizationContext {
            active_account_id: "default",
            owns_order: true,
            account_write_blocked: false,
            already_paid_for_task: 1447.0,
            credentials_ready: true,
        }
    }

    #[test]
    fn exact_fen_boundaries_accept_floating_point_sums() {
        let settings = AutoPaySettings {
            enabled: true,
            max_single_amount_yuan: 0.3,
            max_task_total_yuan: 0.3,
            ..Default::default()
        };
        let verdict = |amount_yuan, already_paid_for_task| {
            PayAuthorizationGuard::evaluate(
                &settings,
                &PayOrderTarget {
                    amount_yuan: Some(amount_yuan),
                    ..target()
                },
                PayAuthorizationContext {
                    already_paid_for_task,
                    ..context()
                },
            )
        };
        assert!(verdict(0.1 + 0.2, 0.0).allowed);
        assert!(verdict(0.2, 0.1).allowed);
        assert!(!verdict(0.31, 0.0).allowed);
        assert!(!verdict(0.21, 0.1).allowed);
    }

    #[test]
    fn guard_collects_independent_policy_failures() {
        let verdict = PayAuthorizationGuard::evaluate(
            &AutoPaySettings {
                allowed_payment_methods: vec![],
                ..Default::default()
            },
            &PayOrderTarget {
                seat_type: Some(SeatType::NoSeat),
                ..target()
            },
            PayAuthorizationContext {
                active_account_id: "other",
                owns_order: false,
                account_write_blocked: true,
                already_paid_for_task: 1500.0,
                credentials_ready: false,
            },
        );
        assert!(!verdict.allowed);
        assert_eq!(verdict.reasons.len(), 8);
    }

    #[test]
    fn guard_uses_cents_and_requires_valid_amount_and_seat() {
        let settings = AutoPaySettings {
            enabled: true,
            ..Default::default()
        };
        for amount in [
            None,
            Some(0.0),
            Some(-1.0),
            Some(f64::NAN),
            Some(f64::INFINITY),
            Some(553.001),
            Some(1000.01),
        ] {
            assert!(
                !PayAuthorizationGuard::evaluate(
                    &settings,
                    &PayOrderTarget {
                        amount_yuan: amount,
                        ..target()
                    },
                    context()
                )
                .allowed
            );
        }
        assert!(
            !PayAuthorizationGuard::evaluate(
                &settings,
                &PayOrderTarget {
                    seat_type: None,
                    seat_label: "硬座（无座）".into(),
                    ..target()
                },
                context()
            )
            .allowed
        );
        assert!(PayAuthorizationGuard::evaluate(&settings, &target(), context()).allowed);
        assert!(
            PayAuthorizationGuard::evaluate(
                &AutoPaySettings::default(),
                &PayOrderTarget {
                    explicit_user_selected: true,
                    ..target()
                },
                PayAuthorizationContext {
                    owns_order: false,
                    ..context()
                },
            )
            .allowed
        );
    }
}
