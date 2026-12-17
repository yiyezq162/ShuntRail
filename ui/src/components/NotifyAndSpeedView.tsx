import { useEffect, useMemo, useRef } from "react";
import { ChevronRight, Loader2, RefreshCw, Zap } from "lucide-react";
import {
  cn,
  getCdnNodeHealthMeta,
  getCdnNodeSourceLabel,
} from "../lib/utils";
import { useAppStore } from "../store/useAppStore";
import { NotifySettingsTab } from "./NotifySettingsTab";
import { Button } from "./ui/button";
import { Switch } from "./ui/switch";

export function NotifyAndSpeedView() {
  const isTauri = useAppStore((s) => s.isTauri);
  const cdnStatus = useAppStore((s) => s.cdnStatus);
  const cdnBusy = useAppStore((s) => s.cdnBusy);
  const notifySecretsStatus = useAppStore((s) => s.notifySecretsStatus);
  const setCdnEnabled = useAppStore((s) => s.setCdnEnabled);
  const refreshCdnPool = useAppStore((s) => s.refreshCdnPool);
  const refreshNotifySecretsStatus = useAppStore(
    (s) => s.refreshNotifySecretsStatus,
  );

  const didLazyLoadSecretsRef = useRef(false);

  useEffect(() => {
    if (
      isTauri &&
      notifySecretsStatus === null &&
      !didLazyLoadSecretsRef.current
    ) {
      didLazyLoadSecretsRef.current = true;
      void refreshNotifySecretsStatus();
    }
  }, [isTauri, notifySecretsStatus, refreshNotifySecretsStatus]);

  const nodes = cdnStatus?.nodes ?? [];
  const enabled = cdnStatus?.enabled ?? false;

  const fastestLatencyMs = useMemo(() => {
    let best: number | null = null;
    for (const node of nodes) {
      if (
        (node.health === "Prewarmed" || node.health === "Healthy") &&
        node.ewma_ms !== null
      ) {
        if (best === null || node.ewma_ms < best) {
          best = node.ewma_ms;
        }
      }
    }
    return best;
  }, [nodes]);

  const statusLine = useMemo(() => {
    if (!enabled) {
      return "网络加速已关闭（当前全部请求直接连接 12306）";
    }
    if (!cdnStatus || cdnStatus.total_candidates === 0) {
      return "正在后台发现并测速可用节点...";
    }
    if (cdnStatus.prewarmed_count > 0) {
      const speedPart =
        fastestLatencyMs !== null
          ? ` · 最快 ${Math.round(fastestLatencyMs)} ms`
          : "";
      return `后台已自动预热 ${cdnStatus.prewarmed_count} 个高速节点${speedPart}`;
    }
    if (cdnStatus.healthy_count > 0) {
      return `已发现 ${cdnStatus.healthy_count} 个健康节点，准备预热连接`;
    }
    return `已收集 ${cdnStatus.total_candidates} 个候选节点，可点击右侧「重新测速」刷新`;
  }, [enabled, cdnStatus, fastestLatencyMs]);

  return (
    <div className="flex-1 min-h-0 flex flex-col gap-3 overflow-y-auto pr-0.5 pb-2">
      {/* Card 1: Simplified Query Network Acceleration */}
      <section className="panel-surface shrink-0 p-4 flex flex-col gap-3">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="flex flex-col gap-1">
            <div className="flex flex-wrap items-center gap-3">
              <div className="flex items-center gap-2">
                <Zap
                  className={cn(
                    "h-4 w-4",
                    enabled ? "text-emerald-500" : "text-muted-foreground",
                  )}
                />
                <h2 className="text-[13.5px] font-semibold text-foreground">
                  查票网络加速（自动分流）
                </h2>
              </div>
              <Switch
                checked={enabled}
                onCheckedChange={(next) => void setCdnEnabled(next)}
                disabled={!isTauri || cdnBusy}
                label="启用查票网络加速"
              />
            </div>

            <div className="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
              <span>仅加速余票查询 · 登录与下单始终直连粘性更稳定</span>
              <span className="text-border-strong">•</span>
              <span className="font-medium text-foreground/90 font-mono text-[11.5px] tabular-nums">
                {statusLine}
              </span>
            </div>
          </div>

          <Button
            variant="outline"
            size="sm"
            onClick={() => void refreshCdnPool()}
            disabled={!isTauri || cdnBusy}
          >
            {cdnBusy ? (
              <Loader2 className="h-3.5 w-3.5 animate-spin" />
            ) : (
              <RefreshCw className="h-3.5 w-3.5 text-primary" />
            )}
            <span>重新测速</span>
          </Button>
        </div>

        {/* Collapsed Acceleration Nodes Details */}
        <details className="group rounded-lg bg-surface-subtle/60 ring-1 ring-inset ring-border px-3 py-2">
          <summary className="flex items-center gap-1.5 text-xs font-medium text-muted-foreground hover:text-foreground cursor-pointer list-none">
            <ChevronRight className="h-3.5 w-3.5 transition-transform group-open:rotate-90" />
            <span>查看加速节点明细（共 {cdnStatus?.total_candidates ?? 0} 个候选）</span>
          </summary>

          <div className="mt-2.5 max-h-56 overflow-y-auto rounded-md bg-card ring-1 ring-inset ring-border">
            {nodes.length === 0 ? (
              <div className="p-4 text-center text-xs text-muted-foreground">
                暂无候选节点记录，点击右上角「重新测速」将自动发现并探测可用节点。
              </div>
            ) : (
              <table className="w-full border-collapse text-[11px] select-text">
                <thead className="sticky top-0 bg-muted/85 text-[10.5px] text-muted-foreground border-b border-border">
                  <tr>
                    <th className="px-2.5 py-1.5 text-left font-medium">IP 地址</th>
                    <th className="px-2.5 py-1.5 text-left font-medium">来源</th>
                    <th className="px-2.5 py-1.5 text-left font-medium">状态</th>
                    <th className="px-2.5 py-1.5 text-right font-medium">EWMA 延迟</th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-border/60">
                  {nodes.map((node) => {
                    const healthMeta = getCdnNodeHealthMeta(node.health);
                    return (
                      <tr key={node.ip} className="hover:bg-muted/40">
                        <td className="px-2.5 py-1 font-mono font-semibold text-foreground">
                          {node.ip}
                        </td>
                        <td className="px-2.5 py-1">
                          <span className="rounded bg-surface-subtle px-1.5 py-0.5 text-[10px] text-muted-foreground ring-1 ring-inset ring-border">
                            {getCdnNodeSourceLabel(node.source)}
                          </span>
                        </td>
                        <td className="px-2.5 py-1">
                          <span
                            className={cn(
                              "inline-flex items-center rounded px-1.5 py-0.5 text-[10px] font-medium",
                              healthMeta.badgeClass,
                            )}
                          >
                            {healthMeta.label}
                          </span>
                        </td>
                        <td className="px-2.5 py-1 text-right font-mono tabular-nums">
                          {node.ewma_ms !== null
                            ? `${node.ewma_ms.toFixed(1)} ms`
                            : "--"}
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            )}
          </div>
        </details>
      </section>

      {/* Card 2: Spacious 6-Channel Notifications */}
      <section className="panel-surface p-1">
        <NotifySettingsTab />
      </section>
    </div>
  );
}
