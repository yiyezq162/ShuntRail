import { useEffect, useMemo, useRef, useState, type CSSProperties } from "react";
import {
  flexRender,
  getCoreRowModel,
  getSortedRowModel,
  useReactTable,
  type ColumnDef,
  type SortingState,
} from "@tanstack/react-table";
import { useVirtualizer } from "@tanstack/react-virtual";
import {
  ArrowDown,
  ArrowRight,
  ArrowUp,
  ArrowUpDown,
  CalendarClock,
  Check,
  Info,
  Loader2,
  Plus,
  RotateCcw,
  Search,
  TrainFront,
} from "lucide-react";
import type { SeatAvailability, TrainTicket } from "../bindings";
import {
  formatPriceYuan,
  formatSeatListZh,
  getSeatPrice,
  trainHasAvailableSeat,
  trainHasWaitlist,
} from "../lib/seatMap";
import {
  TRAIN_TYPE_STYLE_MAP,
  classifyTrainType,
  cn,
  getTrainSelectionKey,
  isBeyondPresaleWindow,
  matchesStations,
  trainRouteLabel,
} from "../lib/utils";
import {
  getVisibleSeatColumnIds,
  useAppStore,
  type SeatColumnId,
} from "../store/useAppStore";
import { Badge } from "./ui/badge";
import { Button } from "./ui/button";

const FIXED_COLUMN_WIDTHS: Record<string, number> = {
  select: 38,
  train_code: 118,
  stations: 152,
  start_time: 142,
  duration_minutes: 82,
  min_price_yuan: 74,
};

const SEAT_COLUMN_METRICS: Record<
  SeatColumnId,
  { basis: number; min: number; max: number }
> = {
  second_class: { basis: 76, min: 72, max: 108 },
  first_class: { basis: 76, min: 72, max: 108 },
  no_seat: { basis: 76, min: 72, max: 108 },
  business_premier: { basis: 108, min: 100, max: 136 },
  soft_first_sleeper: { basis: 108, min: 100, max: 136 },
  hard_second_sleeper: { basis: 108, min: 100, max: 136 },
  hard_seat: { basis: 76, min: 72, max: 108 },
  soft_seat: { basis: 76, min: 72, max: 108 },
  deluxe_soft_sleeper: { basis: 76, min: 72, max: 108 },
};

function getColumnLayoutStyle(columnId: string): CSSProperties {
  const fixedWidth = FIXED_COLUMN_WIDTHS[columnId];
  if (fixedWidth !== undefined) {
    return {
      width: `${fixedWidth}px`,
      minWidth: `${fixedWidth}px`,
      flex: `0 0 ${fixedWidth}px`,
    };
  }
  if (columnId === "status") {
    return {
      minWidth: "156px",
      flex: "1 0 156px",
    };
  }
  const metrics = SEAT_COLUMN_METRICS[columnId as SeatColumnId] ?? {
    basis: 76,
    min: 72,
    max: 108,
  };
  return {
    minWidth: `${metrics.min}px`,
    maxWidth: `${metrics.max}px`,
    flex: `1 1 ${metrics.basis}px`,
  };
}

function SeatBadge({
  avail,
  priceText,
}: {
  avail: SeatAvailability;
  priceText: string | null;
}) {
  const titleBase =
    avail === "NotOnSale"
      ? "尚未到起售时间"
      : avail === "Waitlist"
        ? "可候补"
        : avail === "Many"
          ? "有票"
          : typeof avail === "object" && avail !== null && "Count" in avail
            ? `余票 ${avail.Count} 张`
            : "无此席别或无票";
  const tooltip = priceText ? `${titleBase} · ${priceText}` : titleBase;

  if (avail === "Many") {
    return (
      <span
        title={tooltip}
        className="inline-flex min-w-[26px] items-center justify-center rounded-md bg-emerald-500/12 px-1.5 py-0.5 text-[11px] font-semibold leading-none text-emerald-700 ring-1 ring-inset ring-emerald-500/20 tabular-nums dark:bg-emerald-400/14 dark:text-emerald-300 dark:ring-emerald-400/25"
      >
        有
      </span>
    );
  }
  if (typeof avail === "object" && avail !== null && "Count" in avail) {
    const n = avail.Count;
    const isLow = n < 5;
    return (
      <span
        title={tooltip}
        className={cn(
          "inline-flex min-w-[26px] items-center justify-center rounded-md px-1.5 py-0.5 font-mono text-[11px] font-semibold leading-none tabular-nums ring-1 ring-inset",
          isLow
            ? "bg-amber-500/14 text-amber-700 ring-amber-500/25 dark:bg-amber-400/16 dark:text-amber-300 dark:ring-amber-400/30"
            : "bg-emerald-500/12 text-emerald-700 ring-emerald-500/20 dark:bg-emerald-400/14 dark:text-emerald-300 dark:ring-emerald-400/25",
        )}
      >
        {n}
      </span>
    );
  }
  if (avail === "Waitlist") {
    return (
      <span
        title={tooltip}
        className="inline-flex items-center justify-center rounded-md bg-sky-500/12 px-1.5 py-0.5 text-[10.5px] font-medium leading-none text-sky-700 ring-1 ring-inset ring-sky-500/20 dark:bg-sky-400/14 dark:text-sky-300 dark:ring-sky-400/25"
      >
        候补
      </span>
    );
  }
  if (avail === "NotOnSale") {
    return (
      <span
        title={tooltip}
        className="inline-flex min-w-[20px] items-center justify-center rounded bg-amber-500/12 px-1 py-0.5 font-mono text-[11px] font-semibold leading-none text-amber-700 ring-1 ring-inset ring-amber-500/25 dark:bg-amber-400/14 dark:text-amber-300 dark:ring-amber-400/25 select-none"
      >
        *
      </span>
    );
  }
  return (
    <span
      title={tooltip}
      className="text-[11px] leading-none text-muted-foreground/30 select-none"
    >
      —
    </span>
  );
}

function SeatCell({
  avail,
  price,
}: {
  avail: SeatAvailability;
  price?: number | null;
}) {
  const priceText =
    typeof price === "number" && Number.isFinite(price)
      ? formatPriceYuan(price)
      : null;

  return (
    <div className="inline-flex flex-col items-center justify-center leading-none">
      <SeatBadge avail={avail} priceText={priceText} />
      {priceText ? (
        <span className="mt-0.5 font-mono text-[9.5px] leading-none text-muted-foreground/80 tabular-nums select-none">
          {priceText}
        </span>
      ) : null}
    </div>
  );
}

function cleanButtonText(raw: string): string {
  return raw
    .replace(/<[^>]*>/g, " ")
    .replace(/\s+/g, " ")
    .trim();
}

function DualSeatCell({
  primary,
  secondary,
  primaryPrice,
  secondaryPrice,
  secondaryTag,
}: {
  primary: SeatAvailability;
  secondary: SeatAvailability;
  primaryPrice?: number | null;
  secondaryPrice?: number | null;
  secondaryTag: string;
}) {
  const showPrimary = primary !== "None";
  const showSecondary = secondary !== "None";

  if (!showPrimary && !showSecondary) {
    return <SeatCell avail="None" />;
  }
  if (showPrimary && !showSecondary) {
    return <SeatCell avail={primary} price={primaryPrice} />;
  }
  if (!showPrimary && showSecondary) {
    return (
      <div className="inline-flex items-center gap-1">
        <SeatCell avail={secondary} price={secondaryPrice} />
        <span className="text-[9.5px] font-medium text-muted-foreground">
          {secondaryTag}
        </span>
      </div>
    );
  }
  return (
    <div className="inline-flex items-center gap-1">
      <SeatCell avail={primary} price={primaryPrice} />
      <span className="text-[10px] text-muted-foreground/40">/</span>
      <SeatCell avail={secondary} price={secondaryPrice} />
    </div>
  );
}

const SEAT_COLUMN_DEFS: Record<SeatColumnId, ColumnDef<TrainTicket>> = {
  second_class: {
    id: "second_class",
    size: SEAT_COLUMN_METRICS.second_class.min,
    enableSorting: false,
    header: "二等座",
    cell: ({ row }) => (
      <SeatCell
        avail={row.original.seats.second_class}
        price={getSeatPrice(row.original, "SecondClass")}
      />
    ),
  },
  first_class: {
    id: "first_class",
    size: SEAT_COLUMN_METRICS.first_class.min,
    enableSorting: false,
    header: "一等座",
    cell: ({ row }) => (
      <SeatCell
        avail={row.original.seats.first_class}
        price={getSeatPrice(row.original, "FirstClass")}
      />
    ),
  },
  no_seat: {
    id: "no_seat",
    size: SEAT_COLUMN_METRICS.no_seat.min,
    enableSorting: false,
    header: "无座",
    cell: ({ row }) => (
      <SeatCell
        avail={row.original.seats.no_seat}
        price={getSeatPrice(row.original, "NoSeat")}
      />
    ),
  },
  business_premier: {
    id: "business_premier",
    size: SEAT_COLUMN_METRICS.business_premier.min,
    enableSorting: false,
    header: "商务/特等",
    cell: ({ row }) => (
      <DualSeatCell
        primary={row.original.seats.business_class}
        secondary={row.original.seats.premier_class}
        primaryPrice={getSeatPrice(row.original, "BusinessClass")}
        secondaryPrice={getSeatPrice(row.original, "PremierClass")}
        secondaryTag="特"
      />
    ),
  },
  soft_first_sleeper: {
    id: "soft_first_sleeper",
    size: SEAT_COLUMN_METRICS.soft_first_sleeper.min,
    enableSorting: false,
    header: "软卧/一等卧",
    cell: ({ row }) => (
      <DualSeatCell
        primary={row.original.seats.soft_sleeper}
        secondary={row.original.seats.first_class_sleeper}
        primaryPrice={getSeatPrice(row.original, "SoftSleeper")}
        secondaryPrice={getSeatPrice(row.original, "FirstClassSleeper")}
        secondaryTag="一卧"
      />
    ),
  },
  hard_second_sleeper: {
    id: "hard_second_sleeper",
    size: SEAT_COLUMN_METRICS.hard_second_sleeper.min,
    enableSorting: false,
    header: "硬卧/二等卧",
    cell: ({ row }) => (
      <DualSeatCell
        primary={row.original.seats.hard_sleeper}
        secondary={row.original.seats.second_class_sleeper}
        primaryPrice={getSeatPrice(row.original, "HardSleeper")}
        secondaryPrice={getSeatPrice(row.original, "SecondClassSleeper")}
        secondaryTag="二卧"
      />
    ),
  },
  hard_seat: {
    id: "hard_seat",
    size: SEAT_COLUMN_METRICS.hard_seat.min,
    enableSorting: false,
    header: "硬座",
    cell: ({ row }) => (
      <SeatCell
        avail={row.original.seats.hard_seat}
        price={getSeatPrice(row.original, "HardSeat")}
      />
    ),
  },
  soft_seat: {
    id: "soft_seat",
    size: SEAT_COLUMN_METRICS.soft_seat.min,
    enableSorting: false,
    header: "软座",
    cell: ({ row }) => (
      <SeatCell
        avail={row.original.seats.soft_seat}
        price={getSeatPrice(row.original, "SoftSeat")}
      />
    ),
  },
  deluxe_soft_sleeper: {
    id: "deluxe_soft_sleeper",
    size: SEAT_COLUMN_METRICS.deluxe_soft_sleeper.min,
    enableSorting: false,
    header: "高软",
    cell: ({ row }) => (
      <SeatCell
        avail={row.original.seats.deluxe_soft_sleeper}
        price={getSeatPrice(row.original, "DeluxeSoftSleeper")}
      />
    ),
  },
};

export interface TicketTableProps {
  filteredTrains: TrainTicket[];
  totalCount: number;
}

export function TicketTable({ filteredTrains, totalCount }: TicketTableProps) {
  const isTauri = useAppStore((s) => s.isTauri);
  const queryLoading = useAppStore((s) => s.queryLoading);
  const trainDate = useAppStore((s) => s.trainDate);
  const referenceSourceDate = useAppStore((s) => s.referenceSourceDate);
  const selectedTrains = useAppStore((s) => s.selectedTrains);
  const trains = useAppStore((s) => s.trains);
  const showAllSeatColumns = useAppStore((s) => s.showAllSeatColumns);

  const toggleTrainSelection = useAppStore((s) => s.toggleTrainSelection);
  const setTrainsSelected = useAppStore((s) => s.setTrainsSelected);
  const clearTrainSelection = useAppStore((s) => s.clearTrainSelection);
  const queryTickets = useAppStore((s) => s.queryTickets);
  const queryReferenceTickets = useAppStore((s) => s.queryReferenceTickets);
  const openCreateTaskModal = useAppStore((s) => s.openCreateTaskModal);
  const exactStationsOnly = useAppStore((s) => s.exactStationsOnly);
  const setExactStationsOnly = useAppStore((s) => s.setExactStationsOnly);
  const from = useAppStore((s) => s.fromStation.telecode);
  const to = useAppStore((s) => s.toStation.telecode);
  const resetFilters = useAppStore((s) => s.resetFilters);

  const beyondPresale = isBeyondPresaleWindow(trainDate);

  const [sorting, setSorting] = useState<SortingState>([]);
  const scrollParentRef = useRef<HTMLDivElement>(null);

  // Reset vertical scroll position whenever a new query result arrives
  useEffect(() => {
    if (scrollParentRef.current) {
      scrollParentRef.current.scrollTop = 0;
    }
  }, [trains]);

  const visibleSeatIds = useMemo(
    () => getVisibleSeatColumnIds(trains, showAllSeatColumns),
    [trains, showAllSeatColumns],
  );

  const allFilteredSelected =
    filteredTrains.length > 0 &&
    filteredTrains.every((train) =>
      Boolean(selectedTrains[getTrainSelectionKey(train)]),
    );

  const someFilteredSelected =
    !allFilteredSelected &&
    filteredTrains.some((train) =>
      Boolean(selectedTrains[getTrainSelectionKey(train)]),
    );

  const columns = useMemo<ColumnDef<TrainTicket>[]>(() => {
    const leadingColumns: ColumnDef<TrainTicket>[] = [
      {
        id: "select",
        size: FIXED_COLUMN_WIDTHS.select,
        enableSorting: false,
        header: () => (
          <input
            type="checkbox"
            checked={allFilteredSelected}
            ref={(el) => {
              if (el) el.indeterminate = someFilteredSelected;
            }}
            onChange={(e) => setTrainsSelected(filteredTrains, e.target.checked)}
            aria-label="全选当前筛选车次"
            className="h-3.5 w-3.5 rounded border-input accent-primary cursor-pointer"
          />
        ),
        cell: ({ row }) => {
          const train = row.original;
          const key = getTrainSelectionKey(train);
          const checked = Boolean(selectedTrains[key]);
          return (
            <input
              type="checkbox"
              checked={checked}
              onChange={() => toggleTrainSelection(train)}
              onClick={(e) => e.stopPropagation()}
              aria-label={`选择车次 ${trainRouteLabel(train)}`}
              className="h-3.5 w-3.5 rounded border-input accent-primary cursor-pointer"
            />
          );
        },
      },
      {
        id: "train_code",
        accessorKey: "train_code",
        size: FIXED_COLUMN_WIDTHS.train_code,
        header: "车次",
        cell: ({ row }) => {
          const train = row.original;
          const category = classifyTrainType(train.train_code);
          const style = TRAIN_TYPE_STYLE_MAP[category];
          const blockedText =
            train.waitlist_blocked_seats.length > 0
              ? `可候补（暂不支持候补：${formatSeatListZh(train.waitlist_blocked_seats)}）`
              : "支持提交候补订单";

          return (
            <div className="flex items-center gap-2 min-w-0">
              <span
                className={cn(
                  "h-5 w-[3px] shrink-0 rounded-full",
                  style.barClass,
                )}
                aria-hidden="true"
              />
              <div className="flex flex-col items-start leading-tight min-w-0">
                <span
                  className={cn(
                    "font-mono text-[12.5px] font-bold tracking-tight tabular-nums",
                    style.textClass,
                  )}
                >
                  {train.train_code}
                </span>
                {train.waitlist_eligible ? (
                  <span
                    title={blockedText}
                    className="mt-0.5 inline-flex items-center rounded bg-sky-500/12 px-1 py-[1px] text-[9.5px] font-medium leading-none text-sky-700 ring-1 ring-inset ring-sky-500/20 dark:bg-sky-400/14 dark:text-sky-300 dark:ring-sky-400/25"
                  >
                    可候补
                  </span>
                ) : null}
              </div>
            </div>
          );
        },
      },
      {
        id: "stations",
        size: FIXED_COLUMN_WIDTHS.stations,
        enableSorting: false,
        header: "发站 / 到站",
        cell: ({ row }) => {
          const t = row.original;
          return (
            <div className="relative isolate flex flex-col justify-center gap-0.5 leading-tight min-w-0 w-full overflow-hidden">
              <span
                className="pointer-events-none absolute left-[7px] top-[11px] bottom-[11px] w-px bg-border-strong"
                aria-hidden="true"
              />
              <div className="flex items-center gap-1.5 min-w-0">
                <span
                  className={cn(
                    "relative z-[1] inline-flex h-[15px] w-[15px] shrink-0 items-center justify-center rounded text-[9px] font-semibold leading-none",
                    t.is_start_station
                      ? "bg-emerald-500/15 text-emerald-700 ring-1 ring-inset ring-emerald-500/25 dark:bg-emerald-400/15 dark:text-emerald-300"
                      : "bg-muted text-muted-foreground ring-1 ring-inset ring-border",
                  )}
                >
                  {t.is_start_station ? "始" : "过"}
                </span>
                <span className="truncate text-[11.5px] font-semibold text-foreground">
                  {t.from_station_name}
                </span>
              </div>
              <div className="flex items-center gap-1.5 min-w-0">
                <span
                  className={cn(
                    "relative z-[1] inline-flex h-[15px] w-[15px] shrink-0 items-center justify-center rounded text-[9px] font-semibold leading-none",
                    t.is_end_station
                      ? "bg-amber-500/15 text-amber-700 ring-1 ring-inset ring-amber-500/25 dark:bg-amber-400/15 dark:text-amber-300"
                      : "bg-muted text-muted-foreground ring-1 ring-inset ring-border",
                  )}
                >
                  {t.is_end_station ? "终" : "过"}
                </span>
                <span className="truncate text-[11px] text-muted-foreground">
                  {t.to_station_name}
                </span>
              </div>
            </div>
          );
        },
      },
      {
        id: "start_time",
        accessorKey: "start_time",
        size: FIXED_COLUMN_WIDTHS.start_time,
        header: "发时 → 到时",
        cell: ({ row }) => {
          const t = row.original;
          return (
            <div className="inline-flex items-center gap-1.5 font-mono tabular-nums">
              <span className="text-[12.5px] font-semibold text-foreground">
                {t.start_time}
              </span>
              <ArrowRight className="h-3 w-3 text-muted-foreground/50 shrink-0" />
              <span className="text-[11.5px] text-muted-foreground">
                {t.arrive_time}
              </span>
            </div>
          );
        },
      },
      {
        id: "duration_minutes",
        accessorKey: "duration_minutes",
        size: FIXED_COLUMN_WIDTHS.duration_minutes,
        header: "历时",
        cell: ({ row }) => (
          <span className="inline-flex items-center rounded-md bg-surface-subtle px-1.5 py-0.5 font-mono text-[10.5px] font-medium text-muted-foreground ring-1 ring-inset ring-border tabular-nums">
            {row.original.duration}
          </span>
        ),
      },
      {
        id: "min_price_yuan",
        accessorFn: (row) =>
          typeof row.min_price_yuan === "number" &&
          Number.isFinite(row.min_price_yuan)
            ? row.min_price_yuan
            : Number.POSITIVE_INFINITY,
        size: FIXED_COLUMN_WIDTHS.min_price_yuan,
        header: "票价",
        cell: ({ row }) => {
          const p = row.original.min_price_yuan;
          return typeof p === "number" && Number.isFinite(p) ? (
            <span className="font-mono text-[11.5px] font-semibold text-foreground tabular-nums">
              {formatPriceYuan(p)}
              <span className="ml-0.5 text-[10px] font-normal text-muted-foreground">
                起
              </span>
            </span>
          ) : (
            <span className="text-[11px] text-muted-foreground/35 select-none">
              —
            </span>
          );
        },
      },
    ];

    const seatColumns = visibleSeatIds.map((seatId) => SEAT_COLUMN_DEFS[seatId]);

    const trailingStatusColumn: ColumnDef<TrainTicket> = {
      id: "status",
      size: 136,
      enableSorting: false,
      header: "状态 / 快捷",
      cell: ({ row }) => {
        const t = row.original;
        const hasTicket = t.can_buy && trainHasAvailableSeat(t);
        const hasWaitlist = trainHasWaitlist(t);
        const key = getTrainSelectionKey(t);
        const isSelected = Boolean(selectedTrains[key]);

        const cleanedText = cleanButtonText(t.button_text);
        const notOnSaleLabel =
          cleanedText && cleanedText !== "预订" ? cleanedText : "待起售";
        const fallbackLabel =
          cleanedText && cleanedText !== "预订" ? cleanedText : "已售罄";

        return (
          <div className="flex items-center justify-end gap-1.5 w-full">
            {t.not_on_sale ? (
              <span
                className="inline-flex items-center rounded-md bg-amber-500/12 px-2 py-0.5 text-[10.5px] font-medium text-amber-800 ring-1 ring-inset ring-amber-500/30 dark:bg-amber-400/14 dark:text-amber-200 dark:ring-amber-400/30 max-w-[96px] truncate"
                title={notOnSaleLabel}
              >
                {notOnSaleLabel}
              </span>
            ) : hasTicket ? (
              <Badge
                variant="success"
                className="px-2 py-0.5 text-[10.5px]"
                title={cleanedText || "有票"}
              >
                有票
              </Badge>
            ) : hasWaitlist ? (
              <Badge
                variant="info"
                className="px-2 py-0.5 text-[10.5px]"
                title={cleanedText || "可提交候补"}
              >
                可候补
              </Badge>
            ) : (
              <Badge
                variant="secondary"
                className="px-2 py-0.5 text-[10.5px] max-w-[64px] truncate"
                title={fallbackLabel}
              >
                {fallbackLabel}
              </Badge>
            )}

            <button
              type="button"
              onClick={(e) => {
                e.stopPropagation();
                toggleTrainSelection(t);
              }}
              className={cn(
                "inline-flex h-6 items-center gap-0.5 rounded-md px-1.5 text-[10.5px] font-medium transition-colors cursor-pointer shrink-0",
                isSelected
                  ? "bg-primary/14 text-primary ring-1 ring-inset ring-primary/35 dark:bg-primary/20 dark:text-blue-300"
                  : "bg-surface-subtle text-muted-foreground ring-1 ring-inset ring-border hover:text-foreground hover:bg-muted/70",
              )}
              title={isSelected ? "从任务目标车次中移除" : "加入任务目标车次"}
            >
              {isSelected ? (
                <>
                  <Check className="h-2.5 w-2.5" />
                  <span>已选</span>
                </>
              ) : (
                <>
                  <Plus className="h-2.5 w-2.5" />
                  <span>选入</span>
                </>
              )}
            </button>
          </div>
        );
      },
    };

    return [...leadingColumns, ...seatColumns, trailingStatusColumn];
  }, [
    allFilteredSelected,
    someFilteredSelected,
    filteredTrains,
    selectedTrains,
    setTrainsSelected,
    toggleTrainSelection,
    visibleSeatIds,
  ]);

  const table = useReactTable({
    data: filteredTrains,
    columns,
    state: { sorting },
    onSortingChange: setSorting,
    getCoreRowModel: getCoreRowModel(),
    getSortedRowModel: getSortedRowModel(),
  });

  const rows = table.getRowModel().rows;

  const rowVirtualizer = useVirtualizer({
    count: rows.length,
    getScrollElement: () => scrollParentRef.current,
    estimateSize: () => 46,
    overscan: 12,
  });

  const virtualItems = rowVirtualizer.getVirtualItems();
  const totalSize = rowVirtualizer.getTotalSize();
  const paddingTop = virtualItems.length > 0 ? virtualItems[0]!.start : 0;
  const paddingBottom =
    virtualItems.length > 0
      ? Math.max(0, totalSize - virtualItems[virtualItems.length - 1]!.end)
      : 0;
  const minTableWidth = table.getTotalSize();
  const firstSeatColumnId = visibleSeatIds[0];
  const seatColumnIdSet = useMemo(
    () => new Set<string>(visibleSeatIds),
    [visibleSeatIds],
  );

  if (beyondPresale && !referenceSourceDate) {
    return (
      <div className="panel-surface flex-1 min-h-0 flex flex-col items-center justify-center p-8 text-center">
        <div className="flex max-w-lg flex-col items-center gap-3.5 rounded-xl border border-sky-500/25 bg-sky-500/[0.05] px-7 py-6 dark:border-sky-400/25 dark:bg-sky-500/[0.08]">
          <div className="flex h-12 w-12 items-center justify-center rounded-2xl bg-sky-500/15 text-sky-700 ring-1 ring-inset ring-sky-500/25 dark:text-sky-300">
            <CalendarClock className="h-6 w-6" />
          </div>
          <div className="space-y-1.5">
            <h2 className="text-[14px] font-semibold tracking-tight text-foreground">
              该日期尚未放票，12306 暂不提供当日车次
            </h2>
            <p className="text-xs leading-relaxed text-muted-foreground">
              提前 16 天及以上无法查到当日车次，且春运期间可能临时调图或加开临客。建议按「出发时段 + 车型」创建预抢购任务，放票后将自动匹配范围内所有符合条件的车次（含临客）。
            </p>
          </div>
          <div className="flex flex-wrap items-center justify-center gap-2 pt-1">
            <Button
              variant="default"
              size="default"
              onClick={() => {
                clearTrainSelection();
                openCreateTaskModal();
              }}
              disabled={queryLoading}
              className="px-4"
            >
              <CalendarClock className="h-3.5 w-3.5" />
              <span>按时段创建预抢购</span>
            </Button>
            <Button
              variant="outline"
              size="default"
              onClick={() => void queryReferenceTickets()}
              disabled={!isTauri || queryLoading}
              className="px-4"
            >
              {queryLoading ? (
                <Loader2 className="h-3.5 w-3.5 animate-spin" />
              ) : (
                <Search className="h-3.5 w-3.5" />
              )}
              <span>加载最近已开售日参考车次</span>
            </Button>
          </div>
        </div>
      </div>
    );
  }

  if (totalCount === 0) {
    return (
      <div className="panel-surface flex-1 min-h-0 flex flex-col items-center justify-center p-8 text-center">
        <div className="flex max-w-md flex-col items-center gap-3">
          <div className="flex h-12 w-12 items-center justify-center rounded-2xl bg-primary/10 text-primary ring-1 ring-inset ring-primary/20">
            <TrainFront className="h-6 w-6" />
          </div>
          <div className="space-y-1">
            <h2 className="text-[14px] font-semibold tracking-tight text-foreground">
              准备就绪 · 等待查询余票
            </h2>
            <p className="text-xs text-muted-foreground leading-relaxed">
              选择出发站、到达站与出行日期后，点击下方「查询余票」直连 12306
              实时获取车次与席别库存。
            </p>
          </div>
          <div className="flex items-center gap-2 pt-2">
            <Button
              variant="default"
              size="default"
              onClick={() => void queryTickets()}
              disabled={!isTauri || queryLoading}
              className="px-5"
            >
              {queryLoading ? (
                <Loader2 className="h-3.5 w-3.5 animate-spin" />
              ) : (
                <Search className="h-3.5 w-3.5" />
              )}
              <span>查询余票</span>
            </Button>
          </div>
        </div>
      </div>
    );
  }

  if (exactStationsOnly && !trains.some((t) => matchesStations(t, from, to))) {
    return (
      <div className="panel-surface flex-1 min-h-0 flex flex-col items-center justify-center gap-3 p-4 text-center text-xs">
        <span>没有完全匹配所选车站的车次，另有 {totalCount} 趟涉及其他车站。</span>
        <Button variant="outline" size="sm" onClick={() => setExactStationsOnly(false)}>
          查看其他车站的车次
        </Button>
      </div>
    );
  }

  if (rows.length === 0) {
    return (
      <div className="panel-surface flex-1 min-h-0 flex flex-col items-center justify-center gap-3 p-8 text-center">
        <div className="space-y-1">
          <div className="text-[13px] font-semibold text-foreground">
            无符合条件的车次
          </div>
          <p className="text-xs text-muted-foreground">
            当前筛选条件下无匹配结果（本次共返回 {totalCount} 趟车次）。
          </p>
        </div>
        <Button variant="outline" size="sm" onClick={resetFilters}>
          <RotateCcw className="h-3.5 w-3.5" />
          <span>重置全部筛选</span>
        </Button>
      </div>
    );
  }

  return (
    <div className="panel-surface flex-1 min-h-0 flex flex-col overflow-hidden">
      {referenceSourceDate ? (
        <div className="flex shrink-0 items-center justify-between gap-2 border-b border-sky-500/20 bg-sky-500/[0.08] px-3 py-1.5 text-[11.5px] text-sky-800 dark:border-sky-400/20 dark:bg-sky-500/12 dark:text-sky-200">
          <div className="flex items-center gap-1.5 min-w-0">
            <Info className="h-3.5 w-3.5 shrink-0 text-sky-600 dark:text-sky-400" />
            <span className="truncate">
              当前显示 <span className="font-mono font-semibold">{referenceSourceDate}</span>{" "}
              参考时刻表（您选择的 <span className="font-mono font-semibold">{trainDate}</span>{" "}
              尚未开售，勾选车次即可直接创建定时抢票任务）
            </span>
          </div>
        </div>
      ) : null}
      <div ref={scrollParentRef} className="flex-1 min-h-0 overflow-auto">
        <div
          role="table"
          aria-label="列车余票列表"
          className="w-full text-xs select-none"
          style={{ minWidth: `${minTableWidth}px` }}
        >
          {/* Sticky Header (100% opaque + isolated WKWebView compositing layer) */}
          <div
            role="rowgroup"
            className="sticky top-0 z-20 isolate bg-surface-subtle border-b border-border [transform:translateZ(0)]"
          >
            {table.getHeaderGroups().map((headerGroup) => (
              <div
                key={headerGroup.id}
                role="row"
                className="flex items-center w-full"
              >
                {headerGroup.headers.map((header) => {
                  const canSort = header.column.getCanSort();
                  const sorted = header.column.getIsSorted();
                  const isRight = header.id === "status";
                  const isCenter =
                    !isRight &&
                    header.id !== "train_code" &&
                    header.id !== "stations";
                  const isSeatCol = seatColumnIdSet.has(header.id);
                  const isFirstSeat = header.id === firstSeatColumnId;
                  return (
                    <div
                      key={header.id}
                      role="columnheader"
                      style={getColumnLayoutStyle(header.id)}
                      onClick={
                        canSort
                          ? header.column.getToggleSortingHandler()
                          : undefined
                      }
                      className={cn(
                        "h-9 px-2 text-[11px] font-medium tracking-wide text-muted-foreground flex items-center gap-1 whitespace-nowrap transition-colors duration-150",
                        isCenter && "justify-center",
                        isRight && "justify-end pr-3",
                        isFirstSeat && "border-l border-border/50",
                        isSeatCol && "border-r border-border/25",
                        canSort && "cursor-pointer hover:text-foreground",
                      )}
                    >
                      {flexRender(
                        header.column.columnDef.header,
                        header.getContext(),
                      )}
                      {canSort ? (
                        sorted === "asc" ? (
                          <ArrowUp className="h-3 w-3 text-primary" />
                        ) : sorted === "desc" ? (
                          <ArrowDown className="h-3 w-3 text-primary" />
                        ) : (
                          <ArrowUpDown className="h-3 w-3 opacity-35" />
                        )
                      ) : null}
                    </div>
                  );
                })}
              </div>
            ))}
          </div>

          {/* In-Flow Virtualized Rows with Spacer Divs (WKWebView compositing safe) */}
          <div role="rowgroup" className="relative z-0 isolate w-full">
            {paddingTop > 0 ? (
              <div style={{ height: `${paddingTop}px` }} aria-hidden="true" />
            ) : null}

            {virtualItems.map((virtualRow) => {
              const row = rows[virtualRow.index];
              if (!row) return null;
              const train = row.original;
              const key = `${row.id}-${getTrainSelectionKey(train)}`;
              const selected = Boolean(
                selectedTrains[getTrainSelectionKey(train)],
              );

              return (
                <div
                  key={key}
                  role="row"
                  data-index={virtualRow.index}
                  onClick={() => toggleTrainSelection(train)}
                  className={cn(
                    "h-[46px] w-full flex items-center overflow-hidden border-b border-border/70 transition-colors duration-100 cursor-pointer",
                    selected
                      ? "bg-primary/[0.07] hover:bg-primary/[0.11] dark:bg-primary/[0.14] dark:hover:bg-primary/[0.18] shadow-[inset_3px_0_0_var(--primary)]"
                      : virtualRow.index % 2 === 1
                        ? "bg-surface-subtle/35 hover:bg-muted/55"
                        : "bg-card hover:bg-muted/55",
                  )}
                >
                  {row.getVisibleCells().map((cell) => {
                    const isRight = cell.column.id === "status";
                    const isCenter =
                      !isRight &&
                      cell.column.id !== "train_code" &&
                      cell.column.id !== "stations";
                    const isSeatCol = seatColumnIdSet.has(cell.column.id);
                    const isFirstSeat = cell.column.id === firstSeatColumnId;
                    return (
                      <div
                        key={cell.id}
                        role="cell"
                        style={getColumnLayoutStyle(cell.column.id)}
                        className={cn(
                          "px-2 py-1 h-full flex items-center min-w-0 overflow-hidden",
                          isCenter && "justify-center",
                          isRight && "justify-end pr-3",
                          isFirstSeat && "border-l border-border/50",
                          isSeatCol && "border-r border-border/25",
                        )}
                      >
                        {flexRender(
                          cell.column.columnDef.cell,
                          cell.getContext(),
                        )}
                      </div>
                    );
                  })}
                </div>
              );
            })}

            {paddingBottom > 0 ? (
              <div
                style={{ height: `${paddingBottom}px` }}
                aria-hidden="true"
              />
            ) : null}
          </div>
        </div>
      </div>
    </div>
  );
}
