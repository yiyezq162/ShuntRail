import {
  useEffect,
  useMemo,
  useRef,
  useState,
  type PointerEvent,
} from "react";
import {
  AlertTriangle,
  AppWindow,
  Check,
  CheckCircle2,
  ChevronRight,
  CreditCard,
  Flame,
  FlaskConical,
  GripVertical,
  Hand,
  KeyRound,
  Loader2,
  Pencil,
  Play,
  RefreshCw,
  Save,
  ShieldCheck,
  Trash2,
  X,
} from "lucide-react";
import type { AutoPaySettings_Serialize } from "../bindings";
import {
  cn,
  formatMonthDayTime,
  formatPostPayStatusZh,
  getPayPhaseMeta,
  isKnownPayPhase,
  isPayPhaseActive,
  parseStrictOptionalDecimal,
  parseStrictRequiredInt,
} from "../lib/utils";
import { useAppStore } from "../store/useAppStore";
import { Badge } from "./ui/badge";
import { Button } from "./ui/button";
import { Input } from "./ui/input";
import { Switch } from "./ui/switch";

const PRESET_PAYMENT_METHODS: ReadonlyArray<string> = [
  "余额宝",
  "余额",
  "花呗",
  "储蓄卡",
  "信用卡",
];

const DEFAULT_AUTOPAY_DRAFT: AutoPaySettings_Serialize = {
  enabled: false,
  reject_no_seat_pay: true,
  max_single_amount_yuan: 1500,
  max_task_total_yuan: 3000,
  allowed_payment_methods: ["余额宝", "余额", "花呗", "储蓄卡"],
  selector_timeout_secs: 15,
  auto_trigger_on_lock: false,
};

interface PaymentMethodEntry {
  name: string;
  enabled: boolean;
  isCustom: boolean;
}

function buildMethodEntries(
  activeMethods: ReadonlyArray<string>,
): PaymentMethodEntry[] {
  const seen = new Set<string>();
  const list: PaymentMethodEntry[] = [];

  for (const raw of activeMethods) {
    const trimmed = raw.trim();
    if (!trimmed || seen.has(trimmed)) continue;
    seen.add(trimmed);
    list.push({
      name: trimmed,
      enabled: true,
      isCustom: !PRESET_PAYMENT_METHODS.includes(trimmed),
    });
  }

  for (const preset of PRESET_PAYMENT_METHODS) {
    if (!seen.has(preset)) {
      seen.add(preset);
      list.push({
        name: preset,
        enabled: false,
        isCustom: false,
      });
    }
  }

  return list;
}

function StepNumber({
  step,
  done,
}: {
  step: number;
  done?: boolean;
}) {
  return (
    <span
      className={cn(
        "flex h-5 w-5 shrink-0 items-center justify-center rounded-full text-[11px] font-semibold tabular-nums",
        done
          ? "bg-emerald-500/15 text-emerald-700 ring-1 ring-inset ring-emerald-500/35 dark:text-emerald-300"
          : "bg-primary/12 text-primary ring-1 ring-inset ring-primary/30",
      )}
    >
      {done ? <Check className="h-3 w-3" /> : step}
    </span>
  );
}

export function AutoPayView() {
  const isTauri = useAppStore((s) => s.isTauri);
  const autoPaySettings = useAppStore((s) => s.autoPaySettings);
  const autoPaySaving = useAppStore((s) => s.autoPaySaving);
  const payCredentialsStatus = useAppStore((s) => s.payCredentialsStatus);
  const payCredentialsBusy = useAppStore((s) => s.payCredentialsBusy);
  const paySession = useAppStore((s) => s.paySession);
  const payWarmupStatus = useAppStore((s) => s.payWarmupStatus);
  const payActionBusy = useAppStore((s) => s.payActionBusy);
  const lastPostPayOutcome = useAppStore((s) => s.lastPostPayOutcome);
  const postPayChecking = useAppStore((s) => s.postPayChecking);

  const saveAutoPaySettings = useAppStore((s) => s.saveAutoPaySettings);
  const refreshPayCredentialsStatus = useAppStore(
    (s) => s.refreshPayCredentialsStatus,
  );
  const savePayCredentials = useAppStore((s) => s.savePayCredentials);
  const deletePayCredentials = useAppStore((s) => s.deletePayCredentials);
  const openPayWarmupWindow = useAppStore((s) => s.openPayWarmupWindow);
  const runMockCashierPayTest = useAppStore((s) => s.runMockCashierPayTest);
  const runOfflineRehearsal = useAppStore((s) => s.runOfflineRehearsal);
  const triggerManualPayTakeover = useAppStore(
    (s) => s.triggerManualPayTakeover,
  );
  const focusPayWindow = useAppStore((s) => s.focusPayWindow);
  const verifyPostPayOrder = useAppStore((s) => s.verifyPostPayOrder);

  const [draft, setDraft] = useState<AutoPaySettings_Serialize>(
    autoPaySettings ?? DEFAULT_AUTOPAY_DRAFT,
  );
  const [maxSingleStr, setMaxSingleStr] = useState<string>(() =>
    autoPaySettings?.max_single_amount_yuan !== null &&
    autoPaySettings?.max_single_amount_yuan !== undefined
      ? String(autoPaySettings.max_single_amount_yuan)
      : autoPaySettings
        ? ""
        : String(DEFAULT_AUTOPAY_DRAFT.max_single_amount_yuan ?? ""),
  );
  const [maxTaskTotalStr, setMaxTaskTotalStr] = useState<string>(() =>
    autoPaySettings?.max_task_total_yuan !== null &&
    autoPaySettings?.max_task_total_yuan !== undefined
      ? String(autoPaySettings.max_task_total_yuan)
      : autoPaySettings
        ? ""
        : String(DEFAULT_AUTOPAY_DRAFT.max_task_total_yuan ?? ""),
  );
  const [selectorTimeoutStr, setSelectorTimeoutStr] = useState<string>(() =>
    String(
      (autoPaySettings ?? DEFAULT_AUTOPAY_DRAFT).selector_timeout_secs,
    ),
  );
  const [settingsError, setSettingsError] = useState<string | null>(null);
  const [methodEntries, setMethodEntries] = useState<PaymentMethodEntry[]>(() =>
    buildMethodEntries(
      (autoPaySettings ?? DEFAULT_AUTOPAY_DRAFT).allowed_payment_methods,
    ),
  );
  const [draftDirty, setDraftDirty] = useState<boolean>(false);
  const draftDirtyRef = useRef<boolean>(false);
  draftDirtyRef.current = draftDirty;
  const rowRefs = useRef<Record<string, HTMLDivElement | null>>({});
  const dragStartYRef = useRef<number>(0);
  const dragOffsetRef = useRef<number>(0);
  const [draggingMethod, setDraggingMethod] = useState<string | null>(null);
  const [dragOffsetY, setDragOffsetY] = useState<number>(0);

  const [editingCredentials, setEditingCredentials] = useState<boolean>(false);
  // Ephemeral inputs — never persisted in Zustand/localStorage, cleared right after save
  const [alipayAccountInput, setAlipayAccountInput] = useState<string>("");
  const [payPasswordInput, setPayPasswordInput] = useState<string>("");

  const didLazyLoadCredsRef = useRef(false);

  const syncDraftFromSettings = (settings: AutoPaySettings_Serialize) => {
    setDraft(settings);
    setMaxSingleStr(
      settings.max_single_amount_yuan !== null
        ? String(settings.max_single_amount_yuan)
        : "",
    );
    setMaxTaskTotalStr(
      settings.max_task_total_yuan !== null
        ? String(settings.max_task_total_yuan)
        : "",
    );
    setSelectorTimeoutStr(String(settings.selector_timeout_secs));
    setMethodEntries(buildMethodEntries(settings.allowed_payment_methods));
    setSettingsError(null);
    setDraftDirty(false);
    draftDirtyRef.current = false;
  };

  useEffect(() => {
    if (
      isTauri &&
      payCredentialsStatus === null &&
      !didLazyLoadCredsRef.current
    ) {
      didLazyLoadCredsRef.current = true;
      void refreshPayCredentialsStatus();
    }
  }, [isTauri, payCredentialsStatus, refreshPayCredentialsStatus]);

  useEffect(() => {
    if (autoPaySettings && !draftDirtyRef.current) {
      syncDraftFromSettings(autoPaySettings);
    }
  }, [autoPaySettings]);

  const hasSavedCreds = Boolean(
    payCredentialsStatus?.has_account === true &&
      payCredentialsStatus?.has_pay_password === true,
  );
  const warmupDone = payWarmupStatus?.completed === true;
  const warmupOpen = payWarmupStatus?.window_open === true;

  const enabledMethodCount = useMemo(
    () => methodEntries.filter((item) => item.enabled).length,
    [methodEntries],
  );

  const hasUnsavedChanges = useMemo(() => {
    if (!autoPaySettings) return draftDirty;
    const activeMethods = methodEntries
      .filter((item) => item.enabled)
      .map((item) => item.name);
    const savedMethods = autoPaySettings.allowed_payment_methods;
    const methodsChanged =
      activeMethods.length !== savedMethods.length ||
      activeMethods.some((name, idx) => name !== savedMethods[idx]);
    const savedSingleStr =
      autoPaySettings.max_single_amount_yuan !== null
        ? String(autoPaySettings.max_single_amount_yuan)
        : "";
    const savedTotalStr =
      autoPaySettings.max_task_total_yuan !== null
        ? String(autoPaySettings.max_task_total_yuan)
        : "";
    return (
      draftDirty ||
      draft.enabled !== autoPaySettings.enabled ||
      draft.reject_no_seat_pay !== autoPaySettings.reject_no_seat_pay ||
      draft.auto_trigger_on_lock !== autoPaySettings.auto_trigger_on_lock ||
      maxSingleStr !== savedSingleStr ||
      maxTaskTotalStr !== savedTotalStr ||
      selectorTimeoutStr !== String(autoPaySettings.selector_timeout_secs) ||
      methodsChanged
    );
  }, [
    autoPaySettings,
    draft,
    draftDirty,
    maxSingleStr,
    maxTaskTotalStr,
    selectorTimeoutStr,
    methodEntries,
  ]);

  async function saveSettingsWithPatch(
    patch?: Partial<AutoPaySettings_Serialize>,
  ) {
    const parsedSingle = parseStrictOptionalDecimal(maxSingleStr, {
      min: 0,
      max: 100_000,
      label: "单笔上限",
    });
    if (!parsedSingle.ok) {
      setSettingsError(parsedSingle.error ?? "单笔上限格式无效");
      return;
    }
    const parsedTotal = parseStrictOptionalDecimal(maxTaskTotalStr, {
      min: 0,
      max: 500_000,
      label: "任务累计上限",
    });
    if (!parsedTotal.ok) {
      setSettingsError(parsedTotal.error ?? "任务累计上限格式无效");
      return;
    }
    const parsedTimeout = parseStrictRequiredInt(selectorTimeoutStr, {
      min: 3,
      max: 300,
      label: "页面超时秒数",
    });
    if (!parsedTimeout.ok || parsedTimeout.value === null) {
      setSettingsError(parsedTimeout.error ?? "页面超时需在 3–300 秒之间");
      return;
    }
    const activeMethods = methodEntries
      .filter((item) => item.enabled)
      .map((item) => item.name);
    const unsupportedMethods = activeMethods.filter(
      (name) => !PRESET_PAYMENT_METHODS.includes(name),
    );
    if (unsupportedMethods.length > 0) {
      setSettingsError(
        `包含收银台不支持的付款方式：${unsupportedMethods.join("、")}。当前仅支持：${PRESET_PAYMENT_METHODS.join("、")}，请移除或取消勾选后再保存。`,
      );
      return;
    }
    if (activeMethods.length === 0) {
      setSettingsError(
        `请至少勾选 1 种收银台支持的付款方式（${PRESET_PAYMENT_METHODS.join("、")}）`,
      );
      return;
    }
    setSettingsError(null);
    const nextDraft: AutoPaySettings_Serialize = {
      ...draft,
      ...(patch ?? {}),
      max_single_amount_yuan: parsedSingle.value,
      max_task_total_yuan: parsedTotal.value,
      selector_timeout_secs: parsedTimeout.value,
    };
    setDraft(nextDraft);
    setDraftDirty(false);
    draftDirtyRef.current = false;
    await saveAutoPaySettings({
      ...nextDraft,
      allowed_payment_methods: activeMethods,
    });
  }

  async function handleSaveSettings() {
    await saveSettingsWithPatch();
  }

  async function handleSaveCredentials() {
    const accountTrimmed = alipayAccountInput.trim();
    if (!accountTrimmed || !/^\d{6}$/.test(payPasswordInput)) return;
    const ok = await savePayCredentials(accountTrimmed, payPasswordInput);
    if (ok) {
      setAlipayAccountInput("");
      setPayPasswordInput("");
      setEditingCredentials(false);
    }
  }

  function handleMoveMethod(fromIdx: number, toIdx: number) {
    if (
      fromIdx === toIdx ||
      fromIdx < 0 ||
      toIdx < 0 ||
      fromIdx >= methodEntries.length ||
      toIdx >= methodEntries.length
    ) {
      return;
    }
    setDraftDirty(true);
    setMethodEntries((prev) => {
      const next = [...prev];
      const [moved] = next.splice(fromIdx, 1);
      if (!moved) return prev;
      next.splice(toIdx, 0, moved);
      return next;
    });
  }

  function handleToggleMethod(index: number) {
    const current = methodEntries[index];
    if (!current) return;
    if (current.isCustom && !current.enabled) {
      setSettingsError(
        `付款方式「${current.name}」未被收银台支持，当前仅支持：${PRESET_PAYMENT_METHODS.join("、")}`,
      );
      return;
    }
    setDraftDirty(true);
    setSettingsError(null);
    setMethodEntries((prev) => {
      const target = prev[index];
      if (!target) return prev;
      if (
        !target.isCustom &&
        target.enabled &&
        prev.filter((m) => m.enabled && !m.isCustom).length <= 1
      ) {
        return prev;
      }
      return prev.map((item, idx) =>
        idx === index ? { ...item, enabled: !item.enabled } : item,
      );
    });
  }

  function handleRemoveCustomMethod(index: number) {
    setDraftDirty(true);
    setSettingsError(null);
    setMethodEntries((prev) => {
      const target = prev[index];
      if (!target || !target.isCustom) return prev;
      const remaining = prev.filter((_, idx) => idx !== index);
      if (remaining.every((m) => !m.enabled) && remaining.length > 0) {
        const firstSupportedIdx = remaining.findIndex((m) => !m.isCustom);
        const fallbackIdx = firstSupportedIdx >= 0 ? firstSupportedIdx : 0;
        remaining[fallbackIdx] = { ...remaining[fallbackIdx]!, enabled: true };
      }
      return remaining;
    });
  }

  function handleMethodPointerDown(
    methodName: string,
    e: PointerEvent<HTMLDivElement>,
  ) {
    if (e.button !== 0) return;
    if ((e.target as HTMLElement).closest("input, button")) return;
    e.currentTarget.setPointerCapture(e.pointerId);
    dragStartYRef.current = e.clientY;
    dragOffsetRef.current = 0;
    setDraggingMethod(methodName);
    setDragOffsetY(0);
  }

  function handleMethodPointerMove(
    methodName: string,
    e: PointerEvent<HTMLDivElement>,
  ) {
    if (draggingMethod !== methodName) return;

    const currentIdx = methodEntries.findIndex((m) => m.name === methodName);
    if (currentIdx === -1) return;

    let nextOffset = e.clientY - dragStartYRef.current;
    const currentRect = rowRefs.current[methodName]?.getBoundingClientRect();

    if (currentRect) {
      const currentBaseTop = currentRect.top - dragOffsetRef.current;

      if (currentIdx < methodEntries.length - 1) {
        const nextItem = methodEntries[currentIdx + 1];
        const nextRect = nextItem
          ? rowRefs.current[nextItem.name]?.getBoundingClientRect()
          : undefined;
        if (nextRect && e.clientY > nextRect.top + nextRect.height / 2) {
          const delta = nextRect.top - currentBaseTop;
          dragStartYRef.current += delta;
          nextOffset = e.clientY - dragStartYRef.current;
          handleMoveMethod(currentIdx, currentIdx + 1);
        }
      } else if (currentIdx > 0) {
        const prevItem = methodEntries[currentIdx - 1];
        const prevRect = prevItem
          ? rowRefs.current[prevItem.name]?.getBoundingClientRect()
          : undefined;
        if (prevRect && e.clientY < prevRect.top + prevRect.height / 2) {
          const delta = currentBaseTop - prevRect.top;
          dragStartYRef.current -= delta;
          nextOffset = e.clientY - dragStartYRef.current;
          handleMoveMethod(currentIdx, currentIdx - 1);
        }
      }

      if (currentIdx > 0 && currentIdx < methodEntries.length - 1) {
        const prevItem = methodEntries[currentIdx - 1];
        const prevRect = prevItem
          ? rowRefs.current[prevItem.name]?.getBoundingClientRect()
          : undefined;
        if (prevRect && e.clientY < prevRect.top + prevRect.height / 2) {
          const delta = currentBaseTop - prevRect.top;
          dragStartYRef.current -= delta;
          nextOffset = e.clientY - dragStartYRef.current;
          handleMoveMethod(currentIdx, currentIdx - 1);
        }
      }
    }

    dragOffsetRef.current = nextOffset;
    setDragOffsetY(nextOffset);
  }

  function handleMethodPointerEnd(e: PointerEvent<HTMLDivElement>) {
    if (e.currentTarget.hasPointerCapture(e.pointerId)) {
      e.currentTarget.releasePointerCapture(e.pointerId);
    }
    dragOffsetRef.current = 0;
    setDraggingMethod(null);
    setDragOffsetY(0);
  }

  const canSaveCreds =
    isTauri &&
    !payCredentialsBusy &&
    alipayAccountInput.trim().length > 0 &&
    /^\d{6}$/.test(payPasswordInput);

  const phaseMeta = getPayPhaseMeta(paySession?.phase ?? "Idle");
  const isUnknownPhase = Boolean(
    paySession && !isKnownPayPhase(paySession.phase),
  );
  const isFlowActive = Boolean(
    paySession && (isPayPhaseActive(paySession.phase) || isUnknownPhase),
  );

  let enabledRank = 0;

  return (
    <div className="flex-1 min-h-0 overflow-y-auto pr-0.5">
      {/* Guided Flow Header Bar */}
      <div className="mb-3 panel-surface px-4 py-2.5 flex flex-wrap items-center justify-between gap-2">
        <div className="flex flex-wrap items-center gap-2 text-xs">
          <div className="flex items-center gap-1.5">
            <StepNumber step={1} done={warmupDone} />
            <span
              className={cn(
                "font-medium",
                warmupDone
                  ? "text-emerald-700 dark:text-emerald-300"
                  : "text-foreground",
              )}
            >
              设备信任预热
            </span>
          </div>
          <ChevronRight className="h-3.5 w-3.5 text-muted-foreground/60" />
          <div className="flex items-center gap-1.5">
            <StepNumber step={2} done={hasSavedCreds} />
            <span
              className={cn(
                "font-medium",
                hasSavedCreds
                  ? "text-emerald-700 dark:text-emerald-300"
                  : "text-foreground",
              )}
            >
              系统钥匙串凭据
            </span>
          </div>
          <ChevronRight className="h-3.5 w-3.5 text-muted-foreground/60" />
          <div className="flex items-center gap-1.5">
            <StepNumber step={3} done={draft.enabled} />
            <span
              className={cn(
                "font-medium",
                draft.enabled
                  ? "text-emerald-700 dark:text-emerald-300"
                  : "text-foreground",
              )}
            >
              支付策略与开启自动支付
            </span>
          </div>
        </div>

        <span className="text-[11px] text-muted-foreground">
          全程本机隔离执行 · 凭据仅写入操作系统钥匙串
        </span>
      </div>

      <div className="grid grid-cols-1 lg:grid-cols-2 gap-3 pb-2">
        {/* Left Column: Step 1 -> Step 2 -> Step 3 */}
        <div className="flex flex-col gap-3">
          {/* Step ①: Device Trust Warmup */}
          <section className="panel-surface p-4 flex flex-col gap-2.5">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="flex items-center gap-2">
                <StepNumber step={1} done={warmupDone} />
                <Flame className="h-4 w-4 text-amber-500" />
                <h2 className="text-[13px] font-semibold text-foreground">
                  本机设备信任预热
                </h2>
              </div>

              {warmupOpen ? (
                <Badge variant="info" className="gap-1">
                  <Loader2 className="h-3 w-3 animate-spin" />
                  <span>预热窗口打开中</span>
                </Badge>
              ) : warmupDone ? (
                <Badge variant="success" className="gap-1">
                  <CheckCircle2 className="h-3 w-3" />
                  <span>已完成本机设备信任</span>
                </Badge>
              ) : (
                <Badge variant="secondary">未预热</Badge>
              )}
            </div>

            <p className="text-xs text-muted-foreground leading-relaxed">
              打开支付宝个人主页建立/验证本机设备信任：已登录将直接进入主页确认有效，未登录则按提示完成登录。
            </p>

            <div className="flex flex-wrap items-center justify-between gap-2 pt-0.5">
              <Button
                variant={warmupDone ? "outline" : "default"}
                size="sm"
                onClick={() => void openPayWarmupWindow()}
                disabled={!isTauri || payActionBusy || warmupOpen}
              >
                {warmupOpen ? (
                  <Loader2 className="h-3.5 w-3.5 animate-spin" />
                ) : (
                  <Flame className="h-3.5 w-3.5" />
                )}
                <span>
                  {warmupOpen
                    ? "请在弹出的支付宝窗口完成登录…"
                    : warmupDone
                      ? "重新登录刷新信任"
                      : "登录一次支付宝（信任本设备）"}
                </span>
              </Button>

              {warmupDone && payWarmupStatus?.updated_at_ms !== null && payWarmupStatus?.updated_at_ms !== undefined ? (
                <span className="font-mono text-[11px] tabular-nums text-muted-foreground">
                  上次完成：{formatMonthDayTime(payWarmupStatus.updated_at_ms)}
                </span>
              ) : null}
            </div>
          </section>

          {/* Step ②: OS Keyring Credentials (Collapsed summary when saved) */}
          <section className="panel-surface p-4 flex flex-col gap-3">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="flex items-center gap-2">
                <StepNumber step={2} done={hasSavedCreds} />
                <KeyRound className="h-4 w-4 text-emerald-600 dark:text-emerald-400" />
                <h2 className="text-[13px] font-semibold text-foreground">
                  系统钥匙串凭据
                </h2>
                {payCredentialsStatus ? (
                  <span className="font-mono text-[10.5px] text-muted-foreground">
                    ({payCredentialsStatus.backend})
                  </span>
                ) : null}
              </div>

              {hasSavedCreds ? (
                <Badge variant="success" className="gap-1">
                  <CheckCircle2 className="h-3 w-3" />
                  <span>已加密保存</span>
                </Badge>
              ) : (
                <Badge variant="secondary">待配置</Badge>
              )}
            </div>

            {hasSavedCreds && !editingCredentials ? (
              <div className="flex flex-wrap items-center justify-between gap-3 rounded-lg bg-emerald-500/[0.06] px-3 py-2.5 ring-1 ring-inset ring-emerald-500/25 dark:bg-emerald-500/[0.09]">
                <div className="flex flex-col gap-0.5 text-xs">
                  <div className="font-medium text-emerald-800 dark:text-emerald-200">
                    ✓ 已加密保存在系统钥匙串（{payCredentialsStatus?.backend ?? "OS Keyring"}）
                  </div>
                  <div className="font-mono text-[11px] text-muted-foreground">
                    账号：{payCredentialsStatus?.account_masked ?? "已保存"} · 6 位支付密码：已脱敏加密
                  </div>
                </div>

                <div className="flex items-center gap-1.5">
                  <Button
                    variant="outline"
                    size="xs"
                    onClick={() => setEditingCredentials(true)}
                  >
                    <Pencil className="h-3 w-3" />
                    <span>修改凭据</span>
                  </Button>
                  <Button
                    variant="ghost"
                    size="xs"
                    onClick={() => void deletePayCredentials()}
                    disabled={!isTauri || payCredentialsBusy}
                    className="text-muted-foreground hover:text-destructive"
                  >
                    <Trash2 className="h-3 w-3" />
                    <span>清除</span>
                  </Button>
                </div>
              </div>
            ) : (
              <>
                <div className="grid grid-cols-1 sm:grid-cols-2 gap-2.5">
                  <label className="flex flex-col gap-1">
                    <span className="text-[11px] text-muted-foreground">
                      支付宝账号
                    </span>
                    <Input
                      value={alipayAccountInput}
                      onChange={(e) => setAlipayAccountInput(e.target.value)}
                      placeholder="手机号或邮箱"
                      autoComplete="off"
                      className="h-8 text-xs"
                    />
                  </label>

                  <label className="flex flex-col gap-1">
                    <span className="text-[11px] text-muted-foreground">
                      6 位数字支付密码（非登录密码）
                    </span>
                    <Input
                      type="password"
                      maxLength={6}
                      inputMode="numeric"
                      value={payPasswordInput}
                      onChange={(e) =>
                        setPayPasswordInput(
                          e.target.value.replace(/\D/g, "").slice(0, 6),
                        )
                      }
                      placeholder="输入 6 位数字"
                      autoComplete="off"
                      className="h-8 font-mono text-xs"
                    />
                  </label>
                </div>

                <div className="flex items-center justify-end gap-2">
                  {hasSavedCreds ? (
                    <Button
                      variant="ghost"
                      size="sm"
                      onClick={() => {
                        setAlipayAccountInput("");
                        setPayPasswordInput("");
                        setEditingCredentials(false);
                      }}
                    >
                      取消
                    </Button>
                  ) : null}
                  {payCredentialsStatus?.has_account ||
                  payCredentialsStatus?.has_pay_password ? (
                    <Button
                      variant="ghost"
                      size="sm"
                      onClick={() => void deletePayCredentials()}
                      disabled={!isTauri || payCredentialsBusy}
                      className="text-muted-foreground hover:text-destructive"
                    >
                      <Trash2 className="h-3.5 w-3.5" />
                      <span>清除凭据</span>
                    </Button>
                  ) : null}
                  <Button
                    variant="outline"
                    size="sm"
                    onClick={() => void handleSaveCredentials()}
                    disabled={!canSaveCreds}
                  >
                    <ShieldCheck className="h-3.5 w-3.5 text-emerald-600 dark:text-emerald-400" />
                    <span>安全存入钥匙串</span>
                  </Button>
                </div>
              </>
            )}
          </section>

          {/* Step ③: Payment Policy & Drag-Sortable Payment Methods */}
          <section className="panel-surface p-4 flex flex-col gap-3">
            <div className="flex flex-wrap items-start justify-between gap-2 border-b border-border pb-2.5">
              <div>
                <div className="flex items-center gap-2">
                  <StepNumber step={3} done={draft.enabled} />
                  <Switch
                    checked={draft.enabled}
                    onCheckedChange={(enabled) => {
                      setDraftDirty(true);
                      setDraft((prev) => ({
                        ...prev,
                        enabled,
                      }));
                    }}
                    label="启用本机自动支付"
                  />
                </div>
                <p className="text-[11px] text-muted-foreground mt-1 pl-7">
                  默认关闭 · 与下方「锁单自动触发」相互独立，修改后请点击右侧保存生效
                </p>
              </div>

              <Button
                variant="default"
                size="sm"
                onClick={() => void handleSaveSettings()}
                disabled={!isTauri || autoPaySaving}
                className={cn(
                  hasUnsavedChanges &&
                    "ring-2 ring-amber-400/75 ring-offset-1 ring-offset-card",
                )}
              >
                {autoPaySaving ? (
                  <Loader2 className="h-3.5 w-3.5 animate-spin" />
                ) : (
                  <Save className="h-3.5 w-3.5" />
                )}
                <span>保存支付策略</span>
                {hasUnsavedChanges ? (
                  <span className="rounded bg-white/20 px-1 py-0.5 text-[10px] font-medium leading-none">
                    未保存
                  </span>
                ) : null}
              </Button>
            </div>

            <div className="flex flex-wrap items-center gap-x-5 gap-y-2">
              <Switch
                checked={draft.reject_no_seat_pay}
                onCheckedChange={(reject_no_seat_pay) => {
                  setDraftDirty(true);
                  setDraft((prev) => ({ ...prev, reject_no_seat_pay }));
                }}
                label="无座不支付"
              />
              <Switch
                checked={draft.auto_trigger_on_lock}
                onCheckedChange={(auto_trigger_on_lock) => {
                  setDraftDirty(true);
                  setDraft((prev) => ({ ...prev, auto_trigger_on_lock }));
                }}
                label="锁单自动触发"
              />
            </div>

            {draft.enabled && !draft.auto_trigger_on_lock ? (
              <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-amber-500/35 bg-amber-500/10 px-3 py-2 text-xs text-amber-900 dark:border-amber-400/35 dark:bg-amber-500/12 dark:text-amber-200">
                <div className="flex items-start gap-2 min-w-0 flex-1">
                  <AlertTriangle className="mt-0.5 h-3.5 w-3.5 shrink-0 text-amber-600 dark:text-amber-400" />
                  <span className="leading-snug">
                    提示：已开启自动支付，但「锁单自动触发」处于关闭状态，抢到票后不会自动发起付款（需手动点击支付）。
                  </span>
                </div>
                <Button
                  type="button"
                  variant="outline"
                  size="xs"
                  disabled={!isTauri || autoPaySaving}
                  onClick={() =>
                    void saveSettingsWithPatch({ auto_trigger_on_lock: true })
                  }
                  className="h-6.5 shrink-0 border-amber-500/45 bg-card/90 text-amber-900 hover:bg-amber-500/15 dark:text-amber-100"
                >
                  立即开启并保存
                </Button>
              </div>
            ) : null}

            <div className="grid grid-cols-3 gap-2.5">
              <label className="flex flex-col gap-1">
                <span className="text-[11px] text-muted-foreground">
                  单笔上限 (元)
                </span>
                <Input
                  type="text"
                  inputMode="decimal"
                  value={maxSingleStr}
                  placeholder="不限"
                  aria-label="单笔上限 (元)"
                  onChange={(e) => {
                    setDraftDirty(true);
                    setSettingsError(null);
                    setMaxSingleStr(e.target.value);
                  }}
                  className="h-8 font-mono text-xs tabular-nums"
                />
              </label>

              <label className="flex flex-col gap-1">
                <span className="text-[11px] text-muted-foreground">
                  任务累计上限 (元)
                </span>
                <Input
                  type="text"
                  inputMode="decimal"
                  value={maxTaskTotalStr}
                  placeholder="不限"
                  aria-label="任务累计上限 (元)"
                  onChange={(e) => {
                    setDraftDirty(true);
                    setSettingsError(null);
                    setMaxTaskTotalStr(e.target.value);
                  }}
                  className="h-8 font-mono text-xs tabular-nums"
                />
              </label>

              <label className="flex flex-col gap-1">
                <span className="text-[11px] text-muted-foreground">
                  页面超时 (秒)
                </span>
                <Input
                  type="text"
                  inputMode="numeric"
                  value={selectorTimeoutStr}
                  aria-label="页面超时 (秒)"
                  onChange={(e) => {
                    setDraftDirty(true);
                    setSettingsError(null);
                    setSelectorTimeoutStr(e.target.value);
                  }}
                  className="h-8 font-mono text-xs tabular-nums"
                />
              </label>
            </div>

            {settingsError ? (
              <div
                role="alert"
                className="rounded-md border border-rose-500/35 bg-rose-500/10 px-2.5 py-1.5 text-xs text-rose-700 dark:text-rose-300"
              >
                {settingsError}
              </div>
            ) : null}

            {/* Pointer-Event Drag-Sortable Payment Method Priority List */}
            <div className="flex flex-col gap-1.5">
              <div className="flex items-center justify-between gap-2">
                <span className="text-[11px] font-medium text-foreground">
                  按住任意行上下拖动调整顺序，已勾选 {enabledMethodCount} 项（自上而下依次匹配）
                </span>
              </div>

              <div className="flex flex-col gap-1">
                {methodEntries.map((item, idx) => {
                  const rank = item.enabled ? (enabledRank += 1) : null;
                  const isDragging = draggingMethod === item.name;
                  const disableUncheck =
                    !item.isCustom &&
                    item.enabled &&
                    methodEntries.filter((m) => m.enabled && !m.isCustom).length <=
                      1;

                  return (
                    <div
                      key={item.name}
                      ref={(el) => {
                        rowRefs.current[item.name] = el;
                      }}
                      onPointerDown={(e) => handleMethodPointerDown(item.name, e)}
                      onPointerMove={(e) => handleMethodPointerMove(item.name, e)}
                      onPointerUp={handleMethodPointerEnd}
                      onPointerCancel={handleMethodPointerEnd}
                      style={
                        isDragging
                          ? { transform: `translate3d(0, ${dragOffsetY}px, 0)` }
                          : undefined
                      }
                      className={cn(
                        "flex items-center justify-between gap-2 rounded-md border px-2.5 py-1.5 text-xs touch-none select-none cursor-grab active:cursor-grabbing",
                        isDragging
                          ? "relative z-20 scale-[1.01] shadow-md ring-1 ring-primary/40 bg-card transition-none"
                          : item.enabled
                            ? "border-border bg-surface-subtle/75 transition-colors hover:border-border-strong"
                            : "border-border/60 bg-card/50 opacity-70 transition-colors hover:opacity-90",
                      )}
                    >
                      <div className="flex items-center gap-2 min-w-0">
                        <GripVertical className="h-3.5 w-3.5 shrink-0 text-muted-foreground/70" />
                        <input
                          type="checkbox"
                          checked={item.enabled}
                          disabled={disableUncheck}
                          onChange={() => handleToggleMethod(idx)}
                          aria-label={`启用付款方式 ${item.name}`}
                          className="h-3.5 w-3.5 rounded border-input accent-primary cursor-pointer disabled:cursor-not-allowed"
                        />
                        {rank !== null ? (
                          <span className="inline-flex h-4 min-w-[20px] items-center justify-center rounded bg-primary/12 px-1 font-mono text-[10px] font-semibold text-primary">
                            #{rank}
                          </span>
                        ) : (
                          <span className="inline-flex h-4 min-w-[20px] items-center justify-center rounded bg-muted px-1 font-mono text-[10px] text-muted-foreground">
                            —
                          </span>
                        )}
                        <span
                          className={cn(
                            "truncate font-medium",
                            item.enabled ? "text-foreground" : "text-muted-foreground",
                          )}
                        >
                          {item.name}
                        </span>
                        {item.isCustom ? (
                          <Badge
                            variant="destructive"
                            className="px-1.5 py-0 text-[10px]"
                          >
                            收银台不支持
                          </Badge>
                        ) : null}
                      </div>

                      {item.isCustom ? (
                        <button
                          type="button"
                          onClick={() => handleRemoveCustomMethod(idx)}
                          title="移除不支持的自定义方式"
                          aria-label={`移除 ${item.name}`}
                          className="flex h-6 w-6 shrink-0 items-center justify-center rounded text-muted-foreground transition-colors hover:bg-destructive/10 hover:text-destructive"
                        >
                          <X className="h-3 w-3" />
                        </button>
                      ) : null}
                    </div>
                  );
                })}
              </div>

              <p className="pt-0.5 text-[11px] text-muted-foreground">
                当前收银台仅支持以上 5 种预设付款方式（{PRESET_PAYMENT_METHODS.join(" / ")}），不支持任意自定义名称，避免支付时触发无可用方式拦截。
              </p>
            </div>
          </section>
        </div>

        {/* Right Column: Live Status & Collapsed Dev Tools */}
        <div className="flex flex-col gap-3">
          {/* Live Pay Session Status Card */}
          <section className="panel-surface p-4 flex flex-col gap-3 select-text">
            <div className="flex items-center justify-between gap-2 border-b border-border pb-2.5">
              <div className="flex items-center gap-2">
                <CreditCard className="h-4 w-4 text-primary" />
                <h2 className="text-[13px] font-semibold text-foreground">
                  实时支付状态
                </h2>
              </div>
              <span
                className={cn(
                  "inline-flex items-center gap-1.5 rounded-md px-2 py-0.5 text-[11px] font-medium",
                  phaseMeta.badgeClass,
                )}
              >
                {phaseMeta.pulse ? (
                  <span className="h-1.5 w-1.5 rounded-full bg-current animate-pulse" />
                ) : null}
                {phaseMeta.label}
              </span>
            </div>

            {paySession ? (
              <div className="grid grid-cols-[76px_1fr] gap-x-3 gap-y-1.5 text-xs">
                <span className="text-muted-foreground">目标单据</span>
                <span className="font-mono font-semibold text-foreground">
                  {paySession.is_mock_test
                    ? "本地模拟测试"
                    : (paySession.order_no ?? "--")}
                </span>

                <span className="text-muted-foreground">阶段详情</span>
                <span className="text-foreground">
                  {paySession.stage_detail ?? "--"}
                </span>

                <span className="text-muted-foreground">付款方式</span>
                <span className="text-foreground">
                  {paySession.selected_method ?? "--"}
                </span>

                <span className="text-muted-foreground">实测金额</span>
                <span className="font-mono tabular-nums text-foreground">
                  {paySession.observed_amount_yuan !== null
                    ? `¥${paySession.observed_amount_yuan}`
                    : "--"}
                </span>

                {paySession.takeover_reason ? (
                  <>
                    <span className="text-rose-600 dark:text-rose-400 font-medium">
                      接管原因
                    </span>
                    <span className="text-rose-700 dark:text-rose-300 font-medium">
                      {paySession.takeover_reason}
                    </span>
                  </>
                ) : null}
              </div>
            ) : (
              <p className="text-xs text-muted-foreground">
                当前暂无进行中的自动支付会话。完成左侧 ① ② ③ 配置后，锁单或从「我的任务」点击「自动支付此订单」即可触发。
              </p>
            )}

            {(isFlowActive ||
              paySession?.phase === "TakenOver" ||
              (paySession?.order_no && !paySession.is_mock_test)) ? (
              <div className="flex flex-wrap items-center gap-2 border-t border-border/60 pt-2.5">
                <Button
                  variant="outline"
                  size="xs"
                  onClick={() => void focusPayWindow()}
                  disabled={!isTauri}
                >
                  <AppWindow className="h-3 w-3" />
                  <span>置顶支付窗</span>
                </Button>

                {isFlowActive ? (
                  <Button
                    variant="destructive"
                    size="xs"
                    onClick={() =>
                      void triggerManualPayTakeover("用户手动触发接管")
                    }
                    disabled={!isTauri || payActionBusy}
                  >
                    <Hand className="h-3 w-3" />
                    <span>立即人工接管</span>
                  </Button>
                ) : null}

                {paySession?.order_no && !paySession.is_mock_test ? (
                  <Button
                    variant="outline"
                    size="xs"
                    onClick={() => void verifyPostPayOrder(paySession.order_no!)}
                    disabled={!isTauri || postPayChecking}
                  >
                    {postPayChecking ? (
                      <Loader2 className="h-3 w-3 animate-spin" />
                    ) : (
                      <RefreshCw className="h-3 w-3" />
                    )}
                    <span>回查 12306 支付结果</span>
                  </Button>
                ) : null}
              </div>
            ) : null}

            {lastPostPayOutcome ? (
              <div
                className={cn(
                  "rounded-lg p-2.5 text-xs ring-1 ring-inset",
                  lastPostPayOutcome.confirmed_paid === true
                    ? "bg-emerald-500/10 text-emerald-800 ring-emerald-500/30 dark:text-emerald-200"
                    : lastPostPayOutcome.still_unpaid === true
                      ? "bg-amber-500/10 text-amber-900 ring-amber-500/30 dark:text-amber-200"
                      : "bg-sky-500/10 text-sky-900 ring-sky-500/30 dark:text-sky-200",
                )}
              >
                <div className="font-semibold">
                  {lastPostPayOutcome.confirmed_paid === true
                    ? "回查确认：已支付"
                    : lastPostPayOutcome.still_unpaid === true
                      ? "回查结果：仍待支付"
                      : "回查提示：请核验 12306 订单页"}
                </div>
                <div className="font-mono text-[11px] opacity-85 mt-0.5">
                  {lastPostPayOutcome.order_no} ·{" "}
                  {formatPostPayStatusZh(lastPostPayOutcome.status)}
                </div>
                <div className="text-[11px] opacity-90 mt-0.5">
                  {lastPostPayOutcome.message}
                </div>
              </div>
            ) : null}
          </section>

          {/* Prominent 1-Click Offline Full-Link Rehearsal Card */}
          <section className="panel-surface p-4 flex flex-col gap-2.5">
            <div className="flex items-center justify-between gap-2">
              <div className="flex items-center gap-2">
                <FlaskConical className="h-4 w-4 text-primary" />
                <h2 className="text-[13px] font-semibold text-foreground">
                  离线全链路演练（免登录 · 不扣钱）
                </h2>
              </div>
              <Badge variant="info" className="text-[10px]">
                本地仿真
              </Badge>
            </div>

            <p className="text-[11.5px] text-muted-foreground leading-relaxed">
              无需登录 12306 或真实支付宝账号，也不会产生任何真实扣款。一键演练「选座锁单 →
              跳过买保险确认页 → 收银台选方式 → 自动输入密码或触发人工风控接管 → 支付结果回查」完整链路。
            </p>

            <div className="flex flex-wrap items-center gap-2 pt-0.5">
              <Button
                variant="default"
                size="sm"
                onClick={() => void runOfflineRehearsal("full_flow")}
                disabled={!isTauri || payActionBusy || isFlowActive}
              >
                {payActionBusy ? (
                  <Loader2 className="h-3.5 w-3.5 animate-spin" />
                ) : (
                  <Play className="h-3.5 w-3.5" />
                )}
                <span>一键演练自动付款（含跳过买保险）</span>
              </Button>
              <Button
                variant="outline"
                size="sm"
                onClick={() => void runOfflineRehearsal("sms_takeover")}
                disabled={!isTauri || payActionBusy || isFlowActive}
              >
                <Hand className="h-3.5 w-3.5 text-amber-600 dark:text-amber-400" />
                <span>演练风控弹窗人工接管</span>
              </Button>
            </div>
          </section>

          {/* Collapsed Developer Mock Cashier Diagnostics */}
          <details className="group panel-surface px-4 py-2.5">
            <summary className="flex items-center gap-1.5 text-xs font-medium text-muted-foreground hover:text-foreground cursor-pointer list-none">
              <ChevronRight className="h-3.5 w-3.5 transition-transform group-open:rotate-90" />
              <span>高级诊断与本地模拟测试（开发者）</span>
            </summary>

            <div className="mt-3 flex flex-wrap gap-1.5 border-t border-border/60 pt-3">
              <Button
                variant="default"
                size="xs"
                onClick={() => void runMockCashierPayTest(null)}
                disabled={!isTauri || payActionBusy || isFlowActive}
              >
                <Play className="h-3 w-3" />
                <span>模拟正常两段式</span>
              </Button>
              <Button
                variant="outline"
                size="xs"
                onClick={() => void runMockCashierPayTest("sms")}
                disabled={!isTauri || payActionBusy || isFlowActive}
              >
                短信风控
              </Button>
              <Button
                variant="outline"
                size="xs"
                onClick={() => void runMockCashierPayTest("captcha")}
                disabled={!isTauri || payActionBusy || isFlowActive}
              >
                验证码风控
              </Button>
              <Button
                variant="outline"
                size="xs"
                onClick={() => void runMockCashierPayTest("method")}
                disabled={!isTauri || payActionBusy || isFlowActive}
              >
                付款方式不符
              </Button>
              <Button
                variant="outline"
                size="xs"
                onClick={() => void runMockCashierPayTest("amount")}
                disabled={!isTauri || payActionBusy || isFlowActive}
              >
                金额超限
              </Button>
            </div>
          </details>
        </div>
      </div>
    </div>
  );
}
