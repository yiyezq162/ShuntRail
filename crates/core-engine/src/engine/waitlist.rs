use core_12306::{WaitlistConfirmOutcome, WaitlistQueueOutcome, WaitlistSuccessRate};
use core_model::WaitlistOrderCandidate;

use super::{strategies::cost_allowed, *};
use crate::storage::WAITLIST_INTENT;

impl BookingEngine {
    pub(super) async fn attempt_waitlist(
        &self,
        task: &TaskRecord,
        cancel: &CancellationToken,
        session: &Session,
        candidates: &[(&TrainTicket, SeatType)],
    ) -> Result<bool> {
        let Some(&(train, seat)) = candidates.first() else {
            return Ok(false);
        };
        if candidates
            .iter()
            .any(|(train, _)| !routes::base_matches(&task.config, train))
        {
            return Ok(false);
        }
        let Some(_guards) = self.lock_submission(task, cancel).await else {
            return Ok(true);
        };
        if !self.is_current(task)? {
            return Ok(true);
        }
        if self.session().revision != session.revision {
            return Ok(false);
        }
        let account = &task.config.account_id;
        if self.pause_if_account_locked(account)? {
            return Ok(true);
        }
        let blocked = self
            .storage
            .lock()
            .expect("storage lock")
            .has_active_intents(account)?;
        if blocked {
            self.block_task(task, "账号有待核对订单，已阻止新的候补提交")?;
            return Ok(true);
        }
        if self.group_satisfied(task, true)? {
            self.block_task(task, "替代组已取得结果，已停止本任务")?;
            return Ok(true);
        }
        if !self
            .guard_passenger_credentials(task, cancel, session)
            .await?
        {
            return Ok(false);
        }
        if !self.waitlist_progress(task, WaitlistState::Preparing, "正在准备候补")? {
            return Ok(true);
        }

        let client = &session.client;
        let config = &task.config;
        let preparation = async {
            let check = client.check_waitlist_face(candidates).await;
            let verified = check
                .as_ref()
                .is_ok_and(|check| check.logged_in && check.face_verified);
            let rates = if verified {
                client
                    .get_waitlist_success_rate(candidates)
                    .await
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            self.save_waitlist_success_rate(task, &rates)
                .map_err(|_| CoreError::InvalidData("无法保存候补成功率"))?;
            check?;
            if !verified {
                return Err(CoreError::InvalidInput(
                    "候补需要在铁路官方渠道完成登录及人脸核验",
                ));
            }
            client.submit_waitlist_order_request(candidates).await?;
            let info = client.init_waitlist_passenger_api().await?;
            if !cost_allowed(info.estimated_prepay_yuan, config.waitlist.max_prepay_yuan) {
                return Err(CoreError::Rejected(
                    "候补预付款超过上限或未提供有效报价，已跳过",
                ));
            }
            if info
                .max_passengers
                .is_some_and(|limit| config.passengers.len() > limit as usize)
                || (!info.passengers.is_empty()
                    && config.passengers.iter().any(|selected| {
                        !info
                            .passengers
                            .iter()
                            .any(|available| selected.id_key == available.id_key)
                    }))
            {
                return Err(CoreError::Rejected("候补可用乘车人不满足任务配置"));
            }
            client
                .prepare_waitlist_confirmation(
                    candidates,
                    &config.passengers,
                    &config.waitlist,
                    !config.reject_no_seat,
                )
                .await
        };
        let Some(prepared) = cancellable(cancel, preparation).await else {
            return Ok(true);
        };
        let prepared = match prepared {
            Ok(prepared) => prepared,
            Err(CoreError::InvalidInput(reason)) => {
                self.needs_takeover(task, reason);
                return Ok(true);
            }
            Err(CoreError::InvalidData(_)) => {
                self.needs_takeover(task, "无法验证铁路候补准备响应，请人工核对");
                return Ok(true);
            }
            Err(CoreError::Rejected(reason)) => {
                self.waitlist_progress(task, WaitlistState::Failed, reason)?;
                return Ok(false);
            }
            Err(_) => {
                self.waitlist_progress(
                    task,
                    WaitlistState::Failed,
                    "候补准备请求失败，将继续监控",
                )?;
                return Ok(false);
            }
        };

        let at = now();
        let mut intent = OrderIntent {
            id: Uuid::new_v4().to_string(),
            task_id: task.id.clone(),
            account_id: account.clone(),
            intent_type: WAITLIST_INTENT.to_owned(),
            status: OrderIntentStatus::ConfirmSent,
            order_no: None,
            train_code: train.train_code.clone(),
            train_date: train.query_date.clone(),
            from_station: train.from_station_code.clone(),
            to_station: train.to_station_code.clone(),
            from_station_name: Some(train.from_station_name.clone()),
            to_station_name: Some(train.to_station_name.clone()),
            seat_type: seat,
            verified_extension_base: None,
            waitlist_candidates: candidates
                .iter()
                .map(|(train, seat)| WaitlistOrderCandidate {
                    train_code: train.train_code.clone(),
                    train_date: train.query_date.clone(),
                    seat_type: *seat,
                    from_station: Some(train.from_station_code.clone()),
                    to_station: Some(train.to_station_code.clone()),
                })
                .collect(),
            passenger_names: config
                .passengers
                .iter()
                .map(|passenger| passenger.name.clone())
                .collect(),
            reason: None,
            created_at_ms: at,
            updated_at_ms: at,
        };
        let boundary = {
            let current = self.session.lock().expect("engine session lock");
            if cancel.is_cancelled() || current.revision != session.revision {
                return Ok(cancel.is_cancelled());
            }
            self.storage
                .lock()
                .expect("storage lock")
                .begin_confirm(task.generation, &intent)?
        };
        match boundary {
            BeginConfirm::Ready => (),
            BeginConfirm::StaleTask => return Ok(true),
            BeginConfirm::AccountLocked => {
                self.pause_if_account_locked(account)?;
                return Ok(true);
            }
            BeginConfirm::AccountBlocked => {
                self.block_task(task, "账号有待核对订单，已阻止新的候补提交")?;
                return Ok(true);
            }
        }

        self.report(LogLevel::Info, "已保存候补下单记录，正在提交候补", None);
        match cancellable(cancel, client.confirm_waitlist(&prepared)).await {
            Some(Ok(WaitlistConfirmOutcome::Accepted)) => {
                if self
                    .settle(task, &mut intent, OrderIntentStatus::Queued, None, None)?
                    .is_none()
                {
                    return Ok(true);
                }
            }
            Some(Ok(WaitlistConfirmOutcome::ExplicitlyRejected(reason))) => {
                return self.terminal_rejection(
                    task,
                    &mut intent,
                    reason,
                    "铁路接口明确拒绝候补提交，将继续监控",
                );
            }
            Some(Ok(WaitlistConfirmOutcome::Ambiguous(reason))) => {
                return self.mark_unknown(task, &mut intent, &reason);
            }
            _ => return self.mark_unknown(task, &mut intent, "候补提交结果仍需核对"),
        }

        for index in 0..self.options.wait_attempts {
            if index > 0
                && cancellable(cancel, tokio::time::sleep(self.options.wait_interval))
                    .await
                    .is_none()
            {
                break;
            }
            match cancellable(cancel, client.query_waitlist_queue()).await {
                Some(Ok(WaitlistQueueOutcome::Submitted { reserve_no })) => {
                    if let Some(updated) = self.settle(
                        task,
                        &mut intent,
                        OrderIntentStatus::ConfirmedOrder,
                        Some(reserve_no),
                        None,
                    )? {
                        self.waitlist_result(&updated)?;
                    }
                    return Ok(true);
                }
                Some(Ok(WaitlistQueueOutcome::TerminalFailure(reason))) => {
                    return self.terminal_rejection(
                        task,
                        &mut intent,
                        reason,
                        "铁路接口确认候补排队失败，将继续监控",
                    );
                }
                Some(Ok(WaitlistQueueOutcome::Ambiguous(reason))) => {
                    return self.mark_unknown(task, &mut intent, &reason);
                }
                Some(Ok(WaitlistQueueOutcome::Pending { .. })) => (),
                _ => break,
            }
        }
        self.mark_unknown(
            task,
            &mut intent,
            "候补排队未取得明确结果，需核对未预付订单",
        )
    }

    fn waitlist_progress(
        &self,
        task: &TaskRecord,
        state: WaitlistState,
        message: &str,
    ) -> Result<bool> {
        let changed = self
            .storage
            .lock()
            .expect("storage lock")
            .set_waitlist_state(&task.id, task.generation, state, Some(message))?;
        if changed.is_some() {
            let level = if state == WaitlistState::Failed {
                LogLevel::Warn
            } else {
                LogLevel::Info
            };
            self.report(
                level,
                message,
                Some(EngineEvent::WaitlistStateChanged {
                    task_id: task.id.clone(),
                    state,
                    reserve_no: None,
                }),
            );
        }
        Ok(changed.is_some())
    }

    fn save_waitlist_success_rate(
        &self,
        task: &TaskRecord,
        rates: &[WaitlistSuccessRate],
    ) -> Result<()> {
        let mut labels = Vec::new();
        for label in rates.iter().filter_map(WaitlistSuccessRate::label) {
            if !labels.contains(&label) {
                labels.push(label);
                if labels.len() == 3 {
                    break;
                }
            }
        }
        let label = (!labels.is_empty()).then(|| labels.join(" / "));
        let updated = self
            .storage
            .lock()
            .expect("storage lock")
            .set_waitlist_success_rate(&task.id, task.generation, label.as_deref())?;
        if let Some(updated) = updated {
            self.task_event(&updated, "已更新铁路候补成功率参考");
        }
        Ok(())
    }

    pub(super) fn waitlist_result(&self, task: &TaskRecord) -> Result<()> {
        let message = match task.waitlist_state {
            WaitlistState::SubmittedPendingPrepay => "候补已提交，请在铁路官方渠道预付",
            WaitlistState::Active => "候补订单已生效",
            WaitlistState::Fulfilled => "候补订单已兑现",
            _ => return Ok(()),
        };
        self.report(
            LogLevel::Success,
            message,
            Some(EngineEvent::WaitlistStateChanged {
                task_id: task.id.clone(),
                state: task.waitlist_state,
                reserve_no: task.last_waitlist_no.clone(),
            }),
        );
        if matches!(
            task.waitlist_state,
            WaitlistState::SubmittedPendingPrepay | WaitlistState::Active
        ) {
            self.stop_siblings(task, true)?;
        }
        Ok(())
    }
}
