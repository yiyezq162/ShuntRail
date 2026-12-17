import { useEffect, useState } from "react";
import {
  Bell,
  CheckCircle2,
  KeyRound,
  Loader2,
  Mail,
  MessageSquare,
  Save,
  Send,
  Smartphone,
  Trash2,
  Webhook,
  XCircle,
} from "lucide-react";
import type {
  NotifySettings_Serialize,
  WeChatPushProvider,
  WebhookProvider,
} from "../bindings";
import { cn } from "../lib/utils";
import { useAppStore } from "../store/useAppStore";
import { Badge } from "./ui/badge";
import { Button } from "./ui/button";
import { Input } from "./ui/input";
import { Switch } from "./ui/switch";

const DEFAULT_NOTIFY_DRAFT: NotifySettings_Serialize = {
  sound_enabled: true,
  os_native_enabled: true,
  dedup_window_secs: 30,
  timeout_secs: 5,
  bark: {
    enabled: false,
    server_url: "https://api.day.app",
    device_key: "",
    group: "ShuntRail",
    sound: null,
  },
  webhook: {
    enabled: false,
    provider: "WeCom",
    url: "",
  },
  wechat_push: {
    enabled: false,
    provider: "ServerChan",
    token: "",
  },
  smtp: {
    enabled: false,
    host: "",
    port: 465,
    username: "",
    password: "",
    from: "",
    to: "",
    use_tls: true,
  },
};

export function NotifySettingsTab() {
  const isTauri = useAppStore((s) => s.isTauri);
  const notifySettings = useAppStore((s) => s.notifySettings);
  const notifySecretsStatus = useAppStore((s) => s.notifySecretsStatus);
  const notifySecretClearing = useAppStore((s) => s.notifySecretClearing);
  const notifySaving = useAppStore((s) => s.notifySaving);
  const notifyTesting = useAppStore((s) => s.notifyTesting);
  const lastNotifyReport = useAppStore((s) => s.lastNotifyReport);

  const saveNotifySettings = useAppStore((s) => s.saveNotifySettings);
  const clearNotifySecret = useAppStore((s) => s.clearNotifySecret);
  const testNotifyChannels = useAppStore((s) => s.testNotifyChannels);

  const [draft, setDraft] = useState<NotifySettings_Serialize>(
    notifySettings ?? DEFAULT_NOTIFY_DRAFT,
  );

  useEffect(() => {
    if (notifySettings) {
      setDraft({
        ...notifySettings,
        bark: { ...notifySettings.bark, device_key: "" },
        webhook: { ...notifySettings.webhook, url: "" },
        wechat_push: { ...notifySettings.wechat_push, token: "" },
        smtp: { ...notifySettings.smtp, password: "" },
      });
    }
  }, [notifySettings]);

  async function handleSave() {
    const ok = await saveNotifySettings(draft);
    if (ok) {
      setDraft((prev) => ({
        ...prev,
        bark: { ...prev.bark, device_key: "" },
        webhook: { ...prev.webhook, url: "" },
        wechat_push: { ...prev.wechat_push, token: "" },
        smtp: { ...prev.smtp, password: "" },
      }));
    }
  }

  const savedPlaceholder = "已安全保存于系统钥匙串（留空保存将保留原值）";

  return (
    <div className="flex flex-col p-3.5 gap-3">
      {/* Top Global Controls + Action Bar */}
      <div className="flex flex-wrap items-center justify-between gap-2.5 rounded-lg bg-surface-subtle/70 ring-1 ring-inset ring-border px-3 py-2">
        <div className="flex flex-wrap items-center gap-x-4 gap-y-2">
          <div className="flex items-center gap-2 mr-1">
            <Bell className="h-4 w-4 text-amber-500 shrink-0" />
            <span className="text-[13px] font-semibold text-foreground">
              多渠道抢票提醒
            </span>
          </div>
          <Switch
            checked={draft.sound_enabled}
            onCheckedChange={(sound_enabled) =>
              setDraft((prev) => ({ ...prev, sound_enabled }))
            }
            label="系统提示音"
          />
          <Switch
            checked={draft.os_native_enabled}
            onCheckedChange={(os_native_enabled) =>
              setDraft((prev) => ({ ...prev, os_native_enabled }))
            }
            label="OS 原生通知"
          />

          <div className="flex items-center gap-1 text-[10.5px]">
            <span className="text-muted-foreground">去重窗口(秒)</span>
            <Input
              type="number"
              min={0}
              value={String(draft.dedup_window_secs)}
              onChange={(e) => {
                const n = Number.parseInt(e.target.value, 10);
                setDraft((prev) => ({
                  ...prev,
                  dedup_window_secs: Number.isFinite(n) ? Math.max(0, n) : 30,
                }));
              }}
              className="h-5.5 w-14 px-1.5 font-mono text-[10.5px] tabular-nums"
              aria-label="通知去重窗口秒数"
            />
          </div>

          <div className="flex items-center gap-1 text-[10.5px]">
            <span className="text-muted-foreground">通道超时(秒)</span>
            <Input
              type="number"
              min={1}
              value={String(draft.timeout_secs)}
              onChange={(e) => {
                const n = Number.parseInt(e.target.value, 10);
                setDraft((prev) => ({
                  ...prev,
                  timeout_secs: Number.isFinite(n) ? Math.max(1, n) : 5,
                }));
              }}
              className="h-5.5 w-12 px-1.5 font-mono text-[10.5px] tabular-nums"
              aria-label="通知通道超时秒数"
            />
          </div>
        </div>

        <div className="flex items-center gap-1.5 shrink-0">
          <Button
            variant="outline"
            size="xs"
            onClick={() => void testNotifyChannels(draft)}
            disabled={!isTauri || notifyTesting}
          >
            {notifyTesting ? (
              <Loader2 className="h-3 w-3 animate-spin" />
            ) : (
              <Send className="h-3 w-3 text-primary" />
            )}
            <span>一键测试已启用通道</span>
          </Button>
          <Button
            variant="default"
            size="xs"
            onClick={() => void handleSave()}
            disabled={!isTauri || notifySaving}
          >
            {notifySaving ? (
              <Loader2 className="h-3 w-3 animate-spin" />
            ) : (
              <Save className="h-3 w-3" />
            )}
            <span>保存通知配置</span>
          </Button>
        </div>
      </div>

      {/* Channels + Dispatch Report */}
      <div className="flex flex-col gap-2.5">
        <div className="grid grid-cols-1 md:grid-cols-2 gap-2.5">
          {/* Channel 1: Bark */}
          <div className="rounded-lg bg-surface-subtle/70 ring-1 ring-inset ring-border p-2 flex flex-col gap-1.5">
            <div className="flex items-center justify-between gap-2">
              <div className="flex items-center gap-1.5 text-[11px] font-semibold text-foreground min-w-0">
                <Smartphone className="h-3.5 w-3.5 text-rose-500 shrink-0" />
                <span>Bark 推送</span>
                {notifySecretsStatus?.bark_key_saved ? (
                  <span className="inline-flex items-center gap-1">
                    <Badge variant="success" className="px-1.5 py-0 text-[9.5px]">
                      <KeyRound className="h-2.5 w-2.5" />
                      <span>已存入系统钥匙串</span>
                    </Badge>
                    <Button
                      variant="ghost"
                      size="xs"
                      onClick={() => void clearNotifySecret("bark")}
                      disabled={!isTauri || notifySecretClearing !== null}
                      className="h-4.5 px-1 text-[9.5px] text-muted-foreground hover:text-destructive"
                    >
                      <Trash2 className="h-2.5 w-2.5" />
                      <span>清除</span>
                    </Button>
                  </span>
                ) : null}
              </div>
              <Switch
                checked={draft.bark.enabled}
                onCheckedChange={(enabled) =>
                  setDraft((prev) => ({
                    ...prev,
                    bark: { ...prev.bark, enabled },
                  }))
                }
              />
            </div>

            <div className="grid grid-cols-2 gap-1.5 text-[10.5px]">
              <Input
                value={draft.bark.server_url}
                onChange={(e) =>
                  setDraft((prev) => ({
                    ...prev,
                    bark: { ...prev.bark, server_url: e.target.value },
                  }))
                }
                placeholder="服务器地址 https://api.day.app"
                className="h-6 text-[10.5px] font-mono"
                aria-label="Bark 服务器地址"
              />
              <Input
                type="password"
                value={draft.bark.device_key}
                onChange={(e) =>
                  setDraft((prev) => ({
                    ...prev,
                    bark: { ...prev.bark, device_key: e.target.value },
                  }))
                }
                placeholder={
                  notifySecretsStatus?.bark_key_saved
                    ? savedPlaceholder
                    : "Device Key"
                }
                className="h-6 text-[10.5px] font-mono"
                aria-label="Bark Device Key"
              />
              <Input
                value={draft.bark.group}
                onChange={(e) =>
                  setDraft((prev) => ({
                    ...prev,
                    bark: { ...prev.bark, group: e.target.value },
                  }))
                }
                placeholder="分组 (如 ShuntRail)"
                className="h-6 text-[10.5px]"
                aria-label="Bark 分组"
              />
              <Input
                value={draft.bark.sound ?? ""}
                onChange={(e) =>
                  setDraft((prev) => ({
                    ...prev,
                    bark: {
                      ...prev.bark,
                      sound: e.target.value.trim() ? e.target.value : null,
                    },
                  }))
                }
                placeholder="铃声 (可选)"
                className="h-6 text-[10.5px]"
                aria-label="Bark 铃声"
              />
            </div>
          </div>

          {/* Channel 2: WeCom / Custom Webhook */}
          <div className="rounded-lg bg-surface-subtle/70 ring-1 ring-inset ring-border p-2 flex flex-col gap-1.5">
            <div className="flex items-center justify-between gap-2">
              <div className="flex items-center gap-1.5 text-[11px] font-semibold text-foreground min-w-0">
                <Webhook className="h-3.5 w-3.5 text-sky-500 shrink-0" />
                <span>企业微信 / Webhook</span>
                {notifySecretsStatus?.webhook_url_saved ? (
                  <span className="inline-flex items-center gap-1">
                    <Badge variant="success" className="px-1.5 py-0 text-[9.5px]">
                      <KeyRound className="h-2.5 w-2.5" />
                      <span>已存入系统钥匙串</span>
                    </Badge>
                    <Button
                      variant="ghost"
                      size="xs"
                      onClick={() => void clearNotifySecret("webhook")}
                      disabled={!isTauri || notifySecretClearing !== null}
                      className="h-4.5 px-1 text-[9.5px] text-muted-foreground hover:text-destructive"
                    >
                      <Trash2 className="h-2.5 w-2.5" />
                      <span>清除</span>
                    </Button>
                  </span>
                ) : null}
              </div>
              <Switch
                checked={draft.webhook.enabled}
                onCheckedChange={(enabled) =>
                  setDraft((prev) => ({
                    ...prev,
                    webhook: { ...prev.webhook, enabled },
                  }))
                }
              />
            </div>

            <div className="grid grid-cols-[120px_1fr] gap-1.5">
              <select
                value={draft.webhook.provider}
                onChange={(e) =>
                  setDraft((prev) => ({
                    ...prev,
                    webhook: {
                      ...prev.webhook,
                      provider: e.target.value as WebhookProvider,
                    },
                  }))
                }
                aria-label="Webhook 提供商"
                className="h-6 rounded border border-input bg-card px-1.5 text-[10.5px] text-foreground outline-none"
              >
                <option value="WeCom">企业微信机器人</option>
                <option value="CustomJson">自定义 JSON</option>
              </select>
              <Input
                type="password"
                value={draft.webhook.url}
                onChange={(e) =>
                  setDraft((prev) => ({
                    ...prev,
                    webhook: { ...prev.webhook, url: e.target.value },
                  }))
                }
                placeholder={
                  notifySecretsStatus?.webhook_url_saved
                    ? savedPlaceholder
                    : "Webhook URL"
                }
                className="h-6 text-[10.5px] font-mono"
                aria-label="Webhook URL"
              />
            </div>
          </div>

          {/* Channel 3: WeChat Push (ServerChan / PushPlus) */}
          <div className="rounded-lg bg-surface-subtle/70 ring-1 ring-inset ring-border p-2 flex flex-col gap-1.5">
            <div className="flex items-center justify-between gap-2">
              <div className="flex items-center gap-1.5 text-[11px] font-semibold text-foreground min-w-0">
                <MessageSquare className="h-3.5 w-3.5 text-emerald-500 shrink-0" />
                <span>微信推送</span>
                {notifySecretsStatus?.wechat_token_saved ? (
                  <span className="inline-flex items-center gap-1">
                    <Badge variant="success" className="px-1.5 py-0 text-[9.5px]">
                      <KeyRound className="h-2.5 w-2.5" />
                      <span>已存入系统钥匙串</span>
                    </Badge>
                    <Button
                      variant="ghost"
                      size="xs"
                      onClick={() => void clearNotifySecret("wechat_push")}
                      disabled={!isTauri || notifySecretClearing !== null}
                      className="h-4.5 px-1 text-[9.5px] text-muted-foreground hover:text-destructive"
                    >
                      <Trash2 className="h-2.5 w-2.5" />
                      <span>清除</span>
                    </Button>
                  </span>
                ) : null}
              </div>
              <Switch
                checked={draft.wechat_push.enabled}
                onCheckedChange={(enabled) =>
                  setDraft((prev) => ({
                    ...prev,
                    wechat_push: { ...prev.wechat_push, enabled },
                  }))
                }
              />
            </div>

            <div className="grid grid-cols-[110px_1fr] gap-1.5">
              <select
                value={draft.wechat_push.provider}
                onChange={(e) =>
                  setDraft((prev) => ({
                    ...prev,
                    wechat_push: {
                      ...prev.wechat_push,
                      provider: e.target.value as WeChatPushProvider,
                    },
                  }))
                }
                aria-label="微信推送通道"
                className="h-6 rounded border border-input bg-card px-1.5 text-[10.5px] text-foreground outline-none"
              >
                <option value="ServerChan">Server 酱</option>
                <option value="PushPlus">PushPlus</option>
              </select>
              <Input
                type="password"
                value={draft.wechat_push.token}
                onChange={(e) =>
                  setDraft((prev) => ({
                    ...prev,
                    wechat_push: { ...prev.wechat_push, token: e.target.value },
                  }))
                }
                placeholder={
                  notifySecretsStatus?.wechat_token_saved
                    ? savedPlaceholder
                    : "SendKey / Token"
                }
                className="h-6 text-[10.5px] font-mono"
                aria-label="微信推送 Token"
              />
            </div>
          </div>

          {/* Channel 4: SMTP Email */}
          <div className="rounded-lg bg-surface-subtle/70 ring-1 ring-inset ring-border p-2 flex flex-col gap-1.5">
            <div className="flex items-center justify-between gap-2">
              <div className="flex items-center gap-1.5 text-[11px] font-semibold text-foreground min-w-0">
                <Mail className="h-3.5 w-3.5 text-amber-500 shrink-0" />
                <span>SMTP 邮件</span>
                {notifySecretsStatus?.smtp_password_saved ? (
                  <span className="inline-flex items-center gap-1">
                    <Badge variant="success" className="px-1.5 py-0 text-[9.5px]">
                      <KeyRound className="h-2.5 w-2.5" />
                      <span>已存入系统钥匙串</span>
                    </Badge>
                    <Button
                      variant="ghost"
                      size="xs"
                      onClick={() => void clearNotifySecret("smtp")}
                      disabled={!isTauri || notifySecretClearing !== null}
                      className="h-4.5 px-1 text-[9.5px] text-muted-foreground hover:text-destructive"
                    >
                      <Trash2 className="h-2.5 w-2.5" />
                      <span>清除</span>
                    </Button>
                  </span>
                ) : null}
              </div>
              <div className="flex items-center gap-2 shrink-0">
                <Switch
                  checked={draft.smtp.use_tls}
                  onCheckedChange={(use_tls) =>
                    setDraft((prev) => ({
                      ...prev,
                      smtp: { ...prev.smtp, use_tls },
                    }))
                  }
                  label="TLS"
                />
                <Switch
                  checked={draft.smtp.enabled}
                  onCheckedChange={(enabled) =>
                    setDraft((prev) => ({
                      ...prev,
                      smtp: { ...prev.smtp, enabled },
                    }))
                  }
                />
              </div>
            </div>

            <div className="grid grid-cols-3 gap-1.5">
              <Input
                value={draft.smtp.host}
                onChange={(e) =>
                  setDraft((prev) => ({
                    ...prev,
                    smtp: { ...prev.smtp, host: e.target.value },
                  }))
                }
                placeholder="SMTP 主机"
                className="h-6 text-[10.5px] font-mono col-span-2"
                aria-label="SMTP 主机"
              />
              <Input
                type="number"
                min={1}
                value={String(draft.smtp.port)}
                onChange={(e) => {
                  const p = Number.parseInt(e.target.value, 10);
                  setDraft((prev) => ({
                    ...prev,
                    smtp: { ...prev.smtp, port: Number.isFinite(p) ? p : 465 },
                  }));
                }}
                placeholder="端口"
                className="h-6 text-[10.5px] font-mono tabular-nums"
                aria-label="SMTP 端口"
              />
              <Input
                value={draft.smtp.username}
                onChange={(e) =>
                  setDraft((prev) => ({
                    ...prev,
                    smtp: { ...prev.smtp, username: e.target.value },
                  }))
                }
                placeholder="账号"
                className="h-6 text-[10.5px] font-mono"
                aria-label="SMTP 账号"
              />
              <Input
                type="password"
                value={draft.smtp.password}
                onChange={(e) =>
                  setDraft((prev) => ({
                    ...prev,
                    smtp: { ...prev.smtp, password: e.target.value },
                  }))
                }
                placeholder={
                  notifySecretsStatus?.smtp_password_saved
                    ? savedPlaceholder
                    : "授权码/密码"
                }
                className="h-6 text-[10.5px] font-mono"
                aria-label="SMTP 密码"
              />
              <Input
                value={draft.smtp.from}
                onChange={(e) =>
                  setDraft((prev) => ({
                    ...prev,
                    smtp: { ...prev.smtp, from: e.target.value },
                  }))
                }
                placeholder="发件人"
                className="h-6 text-[10.5px] font-mono"
                aria-label="发件人邮箱"
              />
              <Input
                value={draft.smtp.to}
                onChange={(e) =>
                  setDraft((prev) => ({
                    ...prev,
                    smtp: { ...prev.smtp, to: e.target.value },
                  }))
                }
                placeholder="收件人邮箱"
                className="h-6 text-[10.5px] font-mono col-span-3"
                aria-label="收件人邮箱"
              />
            </div>
          </div>
        </div>

        {/* Inline Per-Channel Test Results */}
        {lastNotifyReport ? (
          <div className="rounded-lg bg-card ring-1 ring-inset ring-border p-2 flex flex-col gap-1.5">
            <div className="flex items-center justify-between text-[11px]">
              <div className="flex items-center gap-1.5 font-semibold text-foreground">
                <Bell className="h-3.5 w-3.5 text-primary" />
                <span>通道测试结果</span>
              </div>
              <span className="font-mono text-[10px] text-muted-foreground">
                event: {lastNotifyReport.event_key}
              </span>
            </div>

            <div className="flex flex-wrap gap-1.5">
              {lastNotifyReport.results.map((res) => (
                <div
                  key={res.channel}
                  title={res.error ?? undefined}
                  className={cn(
                    "inline-flex items-center gap-1.5 rounded-md px-2 py-1 text-[10.5px] ring-1 ring-inset select-text",
                    res.ok
                      ? "bg-emerald-500/10 text-emerald-800 ring-emerald-500/25 dark:text-emerald-200"
                      : "bg-rose-500/10 text-rose-800 ring-rose-500/25 dark:text-rose-200",
                  )}
                >
                  {res.ok ? (
                    <CheckCircle2 className="h-3 w-3 shrink-0" />
                  ) : (
                    <XCircle className="h-3 w-3 shrink-0" />
                  )}
                  <span className="font-semibold">{res.channel}</span>
                  <Badge
                    variant={
                      res.skipped_dedup
                        ? "warning"
                        : res.ok
                          ? "success"
                          : "destructive"
                    }
                    className="px-1 py-0 text-[9.5px]"
                  >
                    {res.skipped_dedup
                      ? "去重跳过"
                      : res.ok
                        ? "成功"
                        : "失败"}
                  </Badge>
                  <span className="font-mono text-[10px] tabular-nums opacity-80">
                    {res.elapsed_ms}ms
                  </span>
                  {res.error ? (
                    <span className="max-w-[180px] truncate text-[10px]">
                      · {res.error}
                    </span>
                  ) : null}
                </div>
              ))}
            </div>
          </div>
        ) : null}
      </div>
    </div>
  );
}
