import {
  ArrowLeftRight,
  ChevronLeft,
  ChevronRight,
  Columns3,
  Filter,
  Loader2,
  RotateCcw,
  Search,
  X,
} from "lucide-react";
import type { PurposeCode } from "../bindings";
import {
  TIME_WINDOW_OPTIONS,
  TRAIN_TYPE_OPTIONS,
  cn,
  isBeyondPresaleWindow,
  todayCstDate,
} from "../lib/utils";
import {
  SEAT_COLUMN_SPECS,
  getVisibleSeatColumnIds,
  useAppStore,
} from "../store/useAppStore";
import { StationAutocomplete } from "./StationAutocomplete";
import { Button } from "./ui/button";
import { DatePickerPopover } from "./ui/date-picker";

export interface QueryFilterToolbarProps {
  filteredCount: number;
  totalCount: number;
}

const PURPOSE_OPTIONS: ReadonlyArray<{
  code: PurposeCode;
  label: string;
}> = [
  { code: "Adult", label: "成人" },
  { code: "Student", label: "学生" },
];

export function QueryFilterToolbar({
  filteredCount,
  totalCount,
}: QueryFilterToolbarProps) {
  const isTauri = useAppStore((s) => s.isTauri);
  const fromStation = useAppStore((s) => s.fromStation);
  const toStation = useAppStore((s) => s.toStation);
  const trainDate = useAppStore((s) => s.trainDate);
  const purposeCode = useAppStore((s) => s.purposeCode);
  const queryLoading = useAppStore((s) => s.queryLoading);
  const lastElapsedMs = useAppStore((s) => s.lastElapsedMs);
  const lastIsSample = useAppStore((s) => s.lastIsSample);

  const trainTypes = useAppStore((s) => s.trainTypes);
  const trainCodeFilter = useAppStore((s) => s.trainCodeFilter);
  const timeWindow = useAppStore((s) => s.timeWindow);
  const onlyAvailable = useAppStore((s) => s.onlyAvailable);
  const onlyWaitlist = useAppStore((s) => s.onlyWaitlist);
  const exactStationsOnly = useAppStore((s) => s.exactStationsOnly);
  const showAllSeatColumns = useAppStore((s) => s.showAllSeatColumns);
  const trains = useAppStore((s) => s.trains);

  const setFromStation = useAppStore((s) => s.setFromStation);
  const setToStation = useAppStore((s) => s.setToStation);
  const swapStations = useAppStore((s) => s.swapStations);
  const setTrainDate = useAppStore((s) => s.setTrainDate);
  const stepTrainDate = useAppStore((s) => s.stepTrainDate);
  const setPurposeCode = useAppStore((s) => s.setPurposeCode);
  const queryTickets = useAppStore((s) => s.queryTickets);
  const queryReferenceTickets = useAppStore((s) => s.queryReferenceTickets);

  const toggleTrainType = useAppStore((s) => s.toggleTrainType);
  const setTrainCodeFilter = useAppStore((s) => s.setTrainCodeFilter);
  const setTimeWindow = useAppStore((s) => s.setTimeWindow);
  const setOnlyAvailable = useAppStore((s) => s.setOnlyAvailable);
  const setOnlyWaitlist = useAppStore((s) => s.setOnlyWaitlist);
  const setExactStationsOnly = useAppStore((s) => s.setExactStationsOnly);
  const toggleShowAllSeatColumns = useAppStore(
    (s) => s.toggleShowAllSeatColumns,
  );
  const resetFilters = useAppStore((s) => s.resetFilters);

  const minDate = todayCstDate();
  const isAtMinDate = trainDate <= minDate;
  const beyondPresale = isBeyondPresaleWindow(trainDate);
  const visibleSeatCount = getVisibleSeatColumnIds(
    trains,
    showAllSeatColumns,
  ).length;
  const totalSeatColumnCount = SEAT_COLUMN_SPECS.length;
  const hasAutoHiddenSeats =
    !showAllSeatColumns &&
    trains.length > 0 &&
    visibleSeatCount < totalSeatColumnCount;

  const hasActiveFilters =
    trainTypes.length > 0 ||
    trainCodeFilter.trim().length > 0 ||
    timeWindow !== "ALL" ||
    onlyAvailable ||
    onlyWaitlist ||
    !exactStationsOnly;

  return (
    <section className="shrink-0">
      <div className="panel-surface">
        {/* Row 1: Route Selector, Date Stepper, Purpose, Primary Dispatch Actions */}
        <div className="flex flex-wrap items-center gap-2 px-3 py-2">
          {/* Unified Route Selector */}
          <div className="flex items-center gap-1.5">
            <StationAutocomplete
              label="出发"
              value={fromStation}
              onChange={setFromStation}
            />

            <button
              type="button"
              onClick={swapStations}
              title="互换出发站与到达站"
              aria-label="互换出发站与到达站"
              className={cn(
                "group flex h-7 w-7 shrink-0 items-center justify-center rounded-full border border-border-strong bg-surface-subtle text-muted-foreground shadow-2xs transition-all duration-150 cursor-pointer",
                "hover:border-primary/40 hover:bg-accent hover:text-primary active:scale-95",
                "focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50",
              )}
            >
              <ArrowLeftRight className="h-3.5 w-3.5 transition-transform duration-200 group-hover:rotate-180" />
            </button>

            <StationAutocomplete
              label="到达"
              value={toStation}
              onChange={setToStation}
            />
          </div>

          {/* Date Picker + Quick Steppers */}
          <div className="flex h-8 items-center rounded-lg border border-input bg-card overflow-hidden transition-colors duration-150 hover:border-border-strong focus-within:border-ring focus-within:ring-2 focus-within:ring-ring/25">
            <button
              type="button"
              disabled={isAtMinDate}
              onClick={() => stepTrainDate(-1)}
              title={isAtMinDate ? "不可早于今天 (UTC+8)" : "前一天"}
              aria-label="前一天"
              className="flex h-full w-6.5 items-center justify-center border-r border-border text-muted-foreground hover:bg-muted/70 hover:text-foreground transition-colors cursor-pointer disabled:pointer-events-none disabled:opacity-35"
            >
              <ChevronLeft className="h-3.5 w-3.5" />
            </button>

            <DatePickerPopover
              value={trainDate}
              onChange={setTrainDate}
              minDate={minDate}
              triggerClassName="h-full border-0 rounded-none bg-transparent px-2 text-[12px] font-medium hover:border-0 focus:ring-0"
            />

            <button
              type="button"
              onClick={() => stepTrainDate(1)}
              title="后一天"
              aria-label="后一天"
              className="flex h-full w-6.5 items-center justify-center border-l border-border text-muted-foreground hover:bg-muted/70 hover:text-foreground transition-colors cursor-pointer"
            >
              <ChevronRight className="h-3.5 w-3.5" />
            </button>
          </div>

          {/* Ticket Type Segmented Pill */}
          <div
            className="inline-flex h-8 items-center rounded-lg border border-border bg-surface-subtle p-0.5"
            role="group"
            aria-label="票种"
          >
            {PURPOSE_OPTIONS.map((item) => {
              const active = purposeCode === item.code;
              return (
                <button
                  key={item.code}
                  type="button"
                  onClick={() => setPurposeCode(item.code)}
                  className={cn(
                    "h-6.5 rounded-md px-2.5 text-[11.5px] font-medium transition-all duration-150 cursor-pointer whitespace-nowrap",
                    active
                      ? "bg-card text-foreground shadow-2xs ring-1 ring-border"
                      : "text-muted-foreground hover:text-foreground",
                  )}
                >
                  {item.label}
                </button>
              );
            })}
          </div>

          {/* Primary Actions Cluster */}
          <div className="flex items-center gap-1.5 ml-auto">
            <Button
              variant="default"
              size="default"
              onClick={() =>
                void (beyondPresale ? queryReferenceTickets() : queryTickets())
              }
              disabled={!isTauri || queryLoading}
              className="px-4 font-semibold"
            >
              {queryLoading ? (
                <Loader2 className="h-3.5 w-3.5 animate-spin" />
              ) : (
                <Search className="h-3.5 w-3.5" />
              )}
              <span>{beyondPresale ? "加载参考车次" : "查询余票"}</span>
            </Button>
          </div>
        </div>

        {/* Crisp Internal Divider */}
        <div className="h-px bg-border" />

        {/* Row 2: Instant Client-Side Filter Strip */}
        <div className="flex flex-wrap items-center gap-1.5 bg-surface-subtle/45 px-3 py-1.5 rounded-b-[10px]">
          {/* Train-Type Filter Chips */}
          <div className="flex items-center gap-1">
            {TRAIN_TYPE_OPTIONS.map((opt) => {
              const active = trainTypes.includes(opt.id);
              return (
                <button
                  key={opt.id}
                  type="button"
                  onClick={() => toggleTrainType(opt.id)}
                  className={cn(
                    "inline-flex h-6.5 items-center gap-1 rounded-md px-1.5 text-[10.5px] font-medium transition-all duration-150 cursor-pointer whitespace-nowrap",
                    active
                      ? "bg-primary/12 text-primary ring-1 ring-inset ring-primary/35 dark:bg-primary/20 dark:text-blue-300"
                      : "bg-card text-muted-foreground ring-1 ring-inset ring-border hover:text-foreground hover:bg-muted/60",
                  )}
                >
                  <span
                    className={cn(
                      "h-1.5 w-1.5 rounded-full shrink-0",
                      opt.dotClass,
                    )}
                  />
                  <span>{opt.label}</span>
                </button>
              );
            })}
          </div>

          <div className="h-3.5 w-px bg-border hidden xl:block" />

          {/* Compact Train Code Search */}
          <div className="relative flex items-center w-28 xl:w-36">
            <Filter className="pointer-events-none absolute left-2 h-3 w-3 text-muted-foreground/70" />
            <input
              type="text"
              value={trainCodeFilter}
              onChange={(e) => setTrainCodeFilter(e.target.value)}
              placeholder="车次 G1 / D301"
              aria-label="筛选车次"
              className={cn(
                "h-6.5 w-full rounded-md border border-input bg-card pl-6 pr-5 font-mono text-[11px] text-foreground transition-all duration-150 select-text",
                "placeholder:font-sans placeholder:text-muted-foreground/60",
                "focus-visible:outline-none focus-visible:border-ring focus-visible:ring-2 focus-visible:ring-ring/25",
              )}
            />
            {trainCodeFilter ? (
              <button
                type="button"
                onClick={() => setTrainCodeFilter("")}
                className="absolute right-1.5 text-muted-foreground hover:text-foreground cursor-pointer"
                aria-label="清空车次筛选"
              >
                <X className="h-3 w-3" />
              </button>
            ) : null}
          </div>

          {/* Departure Time Segmented Strip */}
          <div
            className="inline-flex h-6.5 items-center rounded-md border border-border bg-muted/60 p-0.5"
            role="group"
            aria-label="出发时段"
          >
            {TIME_WINDOW_OPTIONS.map((win) => {
              const active = timeWindow === win.id;
              return (
                <button
                  key={win.id}
                  type="button"
                  onClick={() => setTimeWindow(win.id)}
                  className={cn(
                    "h-5 rounded px-1.5 text-[10px] font-mono tabular-nums transition-all duration-150 cursor-pointer whitespace-nowrap",
                    active
                      ? "bg-card text-foreground font-semibold shadow-2xs ring-1 ring-border/80"
                      : "text-muted-foreground hover:text-foreground",
                  )}
                >
                  {win.label}
                </button>
              );
            })}
          </div>

          {/* Clean Toggle Pills */}
          <button
            type="button"
            role="switch"
            aria-checked={onlyAvailable}
            onClick={() => setOnlyAvailable(!onlyAvailable)}
            className={cn(
              "inline-flex h-6.5 items-center gap-1 rounded-md px-2 text-[10.5px] font-medium transition-all duration-150 cursor-pointer whitespace-nowrap",
              onlyAvailable
                ? "bg-emerald-500/12 text-emerald-700 ring-1 ring-inset ring-emerald-500/35 dark:bg-emerald-400/15 dark:text-emerald-300"
                : "bg-card text-muted-foreground ring-1 ring-inset ring-border hover:text-foreground hover:bg-muted/60",
            )}
          >
            <span
              className={cn(
                "h-1.5 w-1.5 rounded-full transition-colors",
                onlyAvailable
                  ? "bg-emerald-500"
                  : "bg-muted-foreground/40",
              )}
            />
            <span>仅看有票</span>
          </button>

          <button
            type="button"
            role="switch"
            aria-checked={onlyWaitlist}
            onClick={() => setOnlyWaitlist(!onlyWaitlist)}
            className={cn(
              "inline-flex h-6.5 items-center gap-1 rounded-md px-2 text-[10.5px] font-medium transition-all duration-150 cursor-pointer whitespace-nowrap",
              onlyWaitlist
                ? "bg-sky-500/12 text-sky-700 ring-1 ring-inset ring-sky-500/35 dark:bg-sky-400/15 dark:text-sky-300"
                : "bg-card text-muted-foreground ring-1 ring-inset ring-border hover:text-foreground hover:bg-muted/60",
            )}
          >
            <span
              className={cn(
                "h-1.5 w-1.5 rounded-full transition-colors",
                onlyWaitlist ? "bg-sky-500" : "bg-muted-foreground/40",
              )}
            />
            <span>仅看可候补</span>
          </button>

          <button
            type="button"
            role="switch"
            aria-checked={exactStationsOnly}
            onClick={() => setExactStationsOnly(!exactStationsOnly)}
            title="仅显示与所选出发站、到达站完全一致的车次（开启后移除其他车站的选择）"
            className={cn(
              "inline-flex h-6.5 items-center gap-1 rounded-md px-2 text-[10.5px] font-medium transition-all duration-150 cursor-pointer whitespace-nowrap",
              exactStationsOnly
                ? "bg-indigo-500/12 text-indigo-700 ring-1 ring-inset ring-indigo-500/35 dark:bg-indigo-400/15 dark:text-indigo-300"
                : "bg-card text-muted-foreground ring-1 ring-inset ring-border hover:text-foreground hover:bg-muted/60",
            )}
          >
            <span
              className={cn(
                "h-1.5 w-1.5 rounded-full transition-colors",
                exactStationsOnly
                  ? "bg-indigo-500"
                  : "bg-muted-foreground/40",
              )}
            />
            <span>仅看所选车站</span>
          </button>

          <button
            type="button"
            role="switch"
            aria-checked={showAllSeatColumns}
            onClick={toggleShowAllSeatColumns}
            title={
              showAllSeatColumns
                ? "当前显示全部 9 个席别列，点击恢复智能隐藏空席别"
                : "当前已自动隐藏全空席别列，点击展开全部 9 个席别"
            }
            className={cn(
              "inline-flex h-6.5 items-center gap-1 rounded-md px-2 text-[10.5px] font-medium transition-all duration-150 cursor-pointer whitespace-nowrap",
              showAllSeatColumns
                ? "bg-primary/12 text-primary ring-1 ring-inset ring-primary/35 dark:bg-primary/20 dark:text-blue-300"
                : "bg-card text-muted-foreground ring-1 ring-inset ring-border hover:text-foreground hover:bg-muted/60",
            )}
          >
            <Columns3 className="h-3 w-3 shrink-0 opacity-80" />
            <span>全部席别</span>
            {trains.length > 0 && (hasAutoHiddenSeats || showAllSeatColumns) ? (
              <span className="font-mono text-[9.5px] tabular-nums opacity-80">
                ({visibleSeatCount}/{totalSeatColumnCount})
              </span>
            ) : null}
          </button>

          {hasActiveFilters ? (
            <button
              type="button"
              onClick={resetFilters}
              className="inline-flex h-6.5 items-center gap-1 rounded-md px-1.5 text-[10.5px] font-medium text-muted-foreground hover:bg-muted hover:text-foreground transition-colors cursor-pointer whitespace-nowrap"
            >
              <RotateCcw className="h-3 w-3" />
              <span>重置</span>
            </button>
          ) : null}

          {/* Right-Aligned Live Counter */}
          <div className="flex items-center gap-1.5 text-[11px] font-mono tabular-nums text-muted-foreground ml-auto whitespace-nowrap">
            {totalCount > 0 ? (
              <span className="inline-flex items-center gap-1 rounded-md bg-card px-2 py-0.5 ring-1 ring-border">
                <span
                  className={cn(
                    "h-1.5 w-1.5 rounded-full",
                    lastIsSample ? "bg-amber-500" : "bg-emerald-500",
                  )}
                />
                <span>
                  显示{" "}
                  <strong className="font-semibold text-foreground">
                    {filteredCount}
                  </strong>{" "}
                  / {totalCount} 趟
                </span>
                {lastElapsedMs !== null ? (
                  <span className="text-muted-foreground/80">
                    · {lastElapsedMs} ms
                  </span>
                ) : null}
              </span>
            ) : (
              <span className="text-muted-foreground/75 font-sans text-[10.5px]">
                显示 0 / 0 趟
              </span>
            )}
          </div>
        </div>
      </div>
    </section>
  );
}
