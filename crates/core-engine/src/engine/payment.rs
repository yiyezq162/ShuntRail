use core_model::{AutoPaySettings, PayOrderTarget, PostPayCheckOutcome, TaskRecord, TaskState};
use tokio::sync::OwnedMutexGuard;

use super::{BookingEngine, required_task, routes};
use crate::{
    PayAuthorizationContext, PayAuthorizationGuard, Result, StorageError, payment::minor_units,
};

const VERIFIED: &str = "铁路已支付订单列表已确认此订单";
const CANCELLED: &str = "订单已在 12306 取消";
const USER_CANCELLED: &str = "用户已确认该订单在 12306 取消";
const UNLOCKED: &str = "已确认订单取消，可重新监控或删除任务";
const SESSION_CHANGED: &str = "核对期间铁路登录态已变化，请重新核对";

pub struct AuthorizedPayment {
    _account_guard: OwnedMutexGuard<()>,
    session_revision: u64,
    settings: AutoPaySettings,
    order: PayOrderTarget,
}

impl AuthorizedPayment {
    pub fn settings(&self) -> &AutoPaySettings {
        &self.settings
    }

    pub fn order(&self) -> &PayOrderTarget {
        &self.order
    }
}

impl BookingEngine {
    pub fn auto_pay_settings(&self) -> Result<AutoPaySettings> {
        self.storage
            .lock()
            .expect("storage lock")
            .get_auto_pay_settings()
    }

    pub fn save_auto_pay_settings(&self, settings: &AutoPaySettings) -> Result<()> {
        if [
            settings.max_single_amount_yuan,
            settings.max_task_total_yuan,
        ]
        .into_iter()
        .any(|value| minor_units(value).is_none_or(|cents| cents <= 0))
            || !(1..=120).contains(&settings.selector_timeout_secs)
            || settings
                .allowed_payment_methods
                .iter()
                .any(|method| method.trim().is_empty())
        {
            return Err(StorageError::Conflict(
                "支付上限须为正数且精确到分，页面超时须为 1–120 秒，付款方式不能为空白",
            ));
        }
        self.storage
            .lock()
            .expect("storage lock")
            .save_auto_pay_settings(settings)
    }

    pub async fn authorize_payment(
        &self,
        mut target: PayOrderTarget,
        credentials_ready: bool,
        automatic: bool,
    ) -> std::result::Result<AuthorizedPayment, String> {
        let session = self.session();
        let account = session
            .active_account()
            .map_err(|error| error.to_string())?
            .to_owned();
        if target.account_id != account || target.order_no.trim().is_empty() {
            return Err("订单账号与当前登录账号不一致，或订单号为空".into());
        }
        session
            .require_account(&account)
            .map_err(|error| error.to_string())?;
        let orders = session
            .client
            .query_unpaid_orders()
            .await
            .map_err(|_| "无法获取铁路未支付订单，请确认登录态")?;
        // Do not hold the account mutex over the railway request. Re-check the
        // session after taking it so an account switch during the request fails
        // closed before the local payment reservation is written.
        let account_guard = self.account_lock(&account).lock_owned().await;
        let mut matching = orders
            .iter()
            .filter(|order| order.order_no == target.order_no);
        let unpaid = matching.next().ok_or("铁路未支付订单列表中没有此订单")?;
        if matching.next().is_some() {
            return Err("铁路未支付订单号重复，无法确认乘车区间".into());
        }
        let settings = {
            let current = self.session.lock().expect("engine session lock");
            if current.revision != session.revision || current.require_account(&account).is_err() {
                return Err("铁路登录态已变化，请重新发起支付".into());
            }
            let storage = self.storage.lock().expect("storage lock");
            let settings = storage
                .get_auto_pay_settings()
                .map_err(|error| error.to_string())?;
            if automatic && !(settings.enabled && settings.auto_trigger_on_lock) {
                return Err("未开启锁单后自动支付".into());
            }
            let owned = storage
                .confirmed_normal_order(&account, &target.order_no)
                .map_err(|error| error.to_string())?;
            if let Some(intent) = &owned {
                let task =
                    required_task(&storage, &intent.task_id).map_err(|error| error.to_string())?;
                if task.state == TaskState::Completed
                    && task.last_order_no.as_deref() == Some(&target.order_no)
                {
                    return Err("此订单已核对完成".into());
                }
                if task.state != TaskState::LockedPendingPay
                    || task.last_order_no.as_deref() != Some(&target.order_no)
                    || !routes::intent_allowed(&task.config, intent)
                    || !routes::normal_matches(
                        &task.config,
                        intent,
                        unpaid,
                        &storage.load_stations().map_err(|error| error.to_string())?,
                    )
                {
                    return Err(
                        "铁路未支付订单与任务或下单记录的行程、席别或乘车人不一致，已阻止支付"
                            .into(),
                    );
                }
            } else if automatic
                || storage
                    .list_tasks()
                    .map_err(|error| error.to_string())?
                    .iter()
                    .any(|task| {
                        task.config.account_id == account
                            && task.last_order_no.as_deref() == Some(&target.order_no)
                    })
            {
                return Err("缺少本机任务的下单记录，无法核对乘车区间".into());
            }
            target.task_id = owned.as_ref().map(|intent| intent.task_id.clone());
            target.seat_type = owned.as_ref().map(|intent| intent.seat_type);
            target.seat_label.clone_from(&unpaid.seat_type_name);
            target.amount_yuan = unpaid
                .total_price
                .as_deref()
                .and_then(|total| total.parse().ok());
            let already_paid = match target.task_id.as_deref() {
                Some(task) => storage
                    .payment_spent_minor(&account, task)
                    .map_err(|error| error.to_string())?,
                None => 0,
            };
            let verdict = PayAuthorizationGuard::evaluate(
                &settings,
                &target,
                PayAuthorizationContext {
                    active_account_id: &account,
                    owns_order: owned.is_some(),
                    account_write_blocked: storage
                        .has_active_intents(&account)
                        .map_err(|error| error.to_string())?,
                    already_paid_for_task: already_paid as f64 / 100.0,
                    credentials_ready,
                },
            );
            if !verdict.allowed {
                return Err(verdict.reasons.join("；"));
            }
            if settings.reject_no_seat_pay
                && target.seat_type.is_none()
                && target.seat_label.is_empty()
            {
                return Err("铁路订单未提供席别，无法执行「无座不支付」校验".into());
            }
            let amount = target
                .amount_yuan
                .and_then(minor_units)
                .ok_or("缺少有效的订单金额")?;
            storage
                .observe_payment(
                    &account,
                    &target.order_no,
                    target.task_id.as_deref(),
                    amount,
                )
                .map_err(|error| error.to_string())?;
            settings
        };
        Ok(AuthorizedPayment {
            _account_guard: account_guard,
            session_revision: session.revision,
            settings,
            order: target,
        })
    }

    pub fn reserve_payment_submission(&self, payment: &AuthorizedPayment) -> Result<()> {
        let current = self.session.lock().expect("engine session lock");
        if current.revision != payment.session_revision
            || current.require_account(&payment.order.account_id).is_err()
        {
            return Err(StorageError::Conflict("铁路登录态已变化，请重新发起支付"));
        }
        self.storage
            .lock()
            .expect("storage lock")
            .reserve_payment(&payment.order, &payment.settings)
    }

    pub async fn verify_post_pay_order(
        &self,
        order_no: &str,
    ) -> std::result::Result<PostPayCheckOutcome, String> {
        if order_no.trim().is_empty() {
            return Err("订单号为空，无法核对支付结果".into());
        }
        let session = self.session();
        let account = session
            .active_account()
            .map_err(|error| error.to_string())?
            .to_owned();
        {
            let storage = self.storage.lock().expect("storage lock");
            if storage
                .confirmed_normal_order(&account, order_no)
                .map_err(|error| error.to_string())?
                .is_none()
                && storage
                    .payment_status(&account, order_no)
                    .map_err(|error| error.to_string())?
                    .is_none()
            {
                return Err("未找到可核对的本机订单记录".into());
            }
        }

        // The account mutex protects the final local transition. It must not
        // be held while waiting for either railway query.
        let unpaid = session
            .client
            .query_unpaid_orders()
            .await
            .map_err(|_| "未能确认铁路订单状态，请前往官方渠道核对")?;
        let still_unpaid = unpaid.iter().any(|order| order.order_no == order_no);
        let history = if still_unpaid {
            None
        } else {
            match session.client.query_reconciliation_order_history().await {
                Ok(history) => Some(history),
                Err(_) => {
                    let _account_guard = self.account_lock(&account).lock_owned().await;
                    let current = self.session.lock().expect("engine session lock");
                    if current.revision != session.revision
                        || current.require_account(&account).is_err()
                    {
                        return Err(SESSION_CHANGED.into());
                    }
                    return Ok(PostPayCheckOutcome {
                        order_no: order_no.to_owned(),
                        status: "needs_review".into(),
                        confirmed_paid: false,
                        still_unpaid: false,
                        message: "铁路历史订单核对失败，订单结果未知，请人工核对".into(),
                    });
                }
            }
        };

        let _account_guard = self.account_lock(&account).lock_owned().await;
        let (status, message, task) = {
            let current = self.session.lock().expect("engine session lock");
            if current.revision != session.revision || current.require_account(&account).is_err() {
                return Err(SESSION_CHANGED.into());
            }
            let mut storage = self.storage.lock().expect("storage lock");
            let intent = storage
                .confirmed_normal_order(&account, order_no)
                .map_err(|error| error.to_string())?;
            if still_unpaid {
                ("still_unpaid", "订单仍在铁路未支付列表中", None)
            } else if history.as_ref().is_some_and(|history| {
                history.complete
                    && history.paid.iter().any(|order| {
                        order.order_no == order_no
                            && intent.as_ref().is_none_or(|intent| {
                                order.seat_type_name == intent.seat_type.display_name_zh()
                            })
                    })
            }) {
                let task = storage
                    .complete_payment(&account, order_no, intent, VERIFIED)
                    .map_err(|error| error.to_string())?;
                ("paid_confirmed", VERIFIED, task)
            } else if history.as_ref().is_some_and(|history| {
                history.complete
                    && history.cancelled.iter().any(|order| {
                        order.order_no == order_no
                            && intent.as_ref().is_none_or(|intent| {
                                order.seat_type_name == intent.seat_type.display_name_zh()
                            })
                    })
            }) {
                let task = intent
                    .map(|intent| storage.cancel_normal_order(intent, CANCELLED, CANCELLED))
                    .transpose()
                    .map_err(|error| error.to_string())?
                    .flatten();
                (
                    "cancelled_on_12306",
                    "已确认该订单在 12306 取消，已解除任务锁单状态",
                    task,
                )
            } else if history.as_ref().is_some_and(|history| !history.complete) {
                (
                    "needs_review",
                    "铁路历史订单核对范围不完整，订单结果未知，请人工核对",
                    None,
                )
            } else {
                (
                    "absent_from_unpaid_needs_verify",
                    "订单已移出未支付列表，铁路已支付状态仍需核对",
                    None,
                )
            }
        };
        if let Some(task) = task {
            self.task_event(&task, message);
        }
        Ok(PostPayCheckOutcome {
            order_no: order_no.to_owned(),
            status: status.into(),
            confirmed_paid: status == "paid_confirmed",
            still_unpaid,
            message: message.into(),
        })
    }

    pub async fn dismiss_cancelled_order(
        &self,
        task_id: &str,
        order_no: &str,
    ) -> Result<TaskRecord> {
        const UNMATCHED: StorageError = StorageError::Conflict("此订单与当前任务的锁单记录不匹配");
        const PAID: &str = "该订单在 12306 已显示支付成功，已更新为已完成";

        if task_id.trim().is_empty() || order_no.trim().is_empty() {
            return Err(UNMATCHED);
        }
        let session = self.session();
        let account = session.active_account()?.to_owned();
        {
            let storage = self.storage.lock().expect("storage lock");
            let task = required_task(&storage, task_id)?;
            if task.config.account_id != account
                || task.state != TaskState::LockedPendingPay
                || task.last_order_no.as_deref() != Some(order_no)
            {
                return Err(UNMATCHED);
            }
            storage
                .confirmed_normal_order(&account, order_no)?
                .filter(|intent| intent.task_id == task_id)
                .ok_or(UNMATCHED)?;
        }

        // Do not hold session_update/account locks over the railway requests.
        let unpaid =
            session.client.query_unpaid_orders().await.map_err(|_| {
                StorageError::Conflict("无法核对 12306 未支付订单，请确认登录态后重试")
            })?;
        if unpaid.iter().any(|order| order.order_no == order_no) {
            return Err(StorageError::Conflict(
                "该订单仍在 12306 未支付列表中，请先在 12306 取消后再关闭",
            ));
        }
        let history = session
            .client
            .query_reconciliation_order_history()
            .await
            .map_err(|_| StorageError::Conflict("无法核对 12306 历史订单，结果未知，请人工核对"))?;
        if !history.complete {
            return Err(StorageError::Conflict(
                "铁路历史订单核对范围不完整，结果未知，请人工核对",
            ));
        }

        let _account_guard = self.account_lock(&account).lock_owned().await;
        let (already_paid, task) = {
            let current = self.session.lock().expect("engine session lock");
            if current.revision != session.revision || current.require_account(&account).is_err() {
                return Err(StorageError::Conflict(SESSION_CHANGED));
            }
            let mut storage = self.storage.lock().expect("storage lock");
            let intent = storage
                .confirmed_normal_order(&account, order_no)?
                .filter(|intent| intent.task_id == task_id)
                .ok_or(UNMATCHED)?;
            let positively_paid = history.paid.iter().any(|order| {
                order.order_no == order_no
                    && order.seat_type_name == intent.seat_type.display_name_zh()
            });
            let positively_cancelled = history.cancelled.iter().any(|order| {
                order.order_no == order_no
                    && order.seat_type_name == intent.seat_type.display_name_zh()
            });
            if !positively_paid && !positively_cancelled {
                return Err(StorageError::Conflict(
                    "铁路历史订单未明确显示已取消，结果未知，请人工核对",
                ));
            }
            if positively_paid
                || storage.payment_status(&account, order_no)?.as_deref() == Some("Verified")
            {
                (
                    true,
                    storage.complete_payment(&account, order_no, Some(intent), PAID)?,
                )
            } else {
                (
                    false,
                    storage.cancel_normal_order(intent, USER_CANCELLED, UNLOCKED)?,
                )
            }
        };
        if let Some(task) = &task {
            self.task_event(task, if already_paid { PAID } else { UNLOCKED });
        }
        if already_paid {
            return Err(StorageError::Conflict(PAID));
        }
        task.ok_or(UNMATCHED)
    }
}
