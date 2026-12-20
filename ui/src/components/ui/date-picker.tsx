import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Calendar as CalendarIcon, ChevronLeft, ChevronRight, Clock, X } from "lucide-react";
import {
  addDaysFromTodayCst,
  cn,
  getRelativeDateTag,
  isBeyondPresaleWindow,
  todayCstDate,
} from "../../lib/utils";

const WEEKDAY_LABELS = ["一", "二", "三", "四", "五", "六", "日"] as const;

interface CalendarDayCell {
  dateStr: string;
  day: number;
  inCurrentMonth: boolean;
}

function pad2(value: number): string {
  return String(value).padStart(2, "0");
}

function parseYearMonth(dateStr: string): { year: number; month: number } {
  const m = /^(\d{4})-(\d{2})-\d{2}$/.exec(dateStr.trim());
  if (m) {
    const year = Number(m[1]);
    const month = Number(m[2]);
    if (month >= 1 && month <= 12) {
      return { year, month };
    }
  }
  const fallback = todayCstDate();
  return {
    year: Number(fallback.slice(0, 4)),
    month: Number(fallback.slice(5, 7)),
  };
}

function formatDateStr(year: number, month: number, day: number): string {
  return `${year}-${pad2(month)}-${pad2(day)}`;
}

function buildMonthGrid(year: number, month: number): CalendarDayCell[] {
  // Monday-first grid of 42 cells (6 weeks)
  const firstDayUtc = new Date(Date.UTC(year, month - 1, 1));
  const jsWeekday = firstDayUtc.getUTCDay(); // 0=Sun..6=Sat
  const mondayOffset = (jsWeekday + 6) % 7;

  const prevMonth = month === 1 ? 12 : month - 1;
  const prevYear = month === 1 ? year - 1 : year;
  const daysInPrevMonth = new Date(Date.UTC(prevYear, prevMonth, 0)).getUTCDate();
  const daysInMonth = new Date(Date.UTC(year, month, 0)).getUTCDate();

  const cells: CalendarDayCell[] = [];

  for (let i = mondayOffset - 1; i >= 0; i -= 1) {
    const day = daysInPrevMonth - i;
    cells.push({
      dateStr: formatDateStr(prevYear, prevMonth, day),
      day,
      inCurrentMonth: false,
    });
  }

  for (let day = 1; day <= daysInMonth; day += 1) {
    cells.push({
      dateStr: formatDateStr(year, month, day),
      day,
      inCurrentMonth: true,
    });
  }

  const nextMonth = month === 12 ? 1 : month + 1;
  const nextYear = month === 12 ? year + 1 : year;
  let nextDay = 1;
  while (cells.length < 42) {
    cells.push({
      dateStr: formatDateStr(nextYear, nextMonth, nextDay),
      day: nextDay,
      inCurrentMonth: false,
    });
    nextDay += 1;
  }

  return cells;
}

interface FloatingPosition {
  top: number;
  left: number;
}

function useFloatingPopoverPosition(
  open: boolean,
  triggerRef: React.RefObject<HTMLButtonElement | null>,
  popoverRef: React.RefObject<HTMLDivElement | null>,
  preferredWidth: number,
  align: "left" | "right" = "left",
): FloatingPosition | null {
  const [pos, setPos] = useState<FloatingPosition | null>(null);

  useLayoutEffect(() => {
    if (!open) {
      setPos(null);
      return;
    }

    const compute = () => {
      const triggerEl = triggerRef.current;
      if (!triggerEl) return;
      const rect = triggerEl.getBoundingClientRect();
      const popHeight = popoverRef.current?.offsetHeight ?? 340;
      const popWidth = popoverRef.current?.offsetWidth ?? preferredWidth;

      const margin = 8;
      const spaceBelow = window.innerHeight - rect.bottom - margin;
      const spaceAbove = rect.top - margin;
      const openUp = spaceBelow < popHeight && spaceAbove > spaceBelow;

      let top = openUp ? rect.top - popHeight - 6 : rect.bottom + 6;
      top = Math.max(margin, Math.min(top, window.innerHeight - popHeight - margin));

      let left = align === "right" ? rect.right - popWidth : rect.left;
      left = Math.max(margin, Math.min(left, window.innerWidth - popWidth - margin));

      setPos({ top, left });
    };

    compute();
    window.addEventListener("resize", compute);
    window.addEventListener("scroll", compute, true);
    return () => {
      window.removeEventListener("resize", compute);
      window.removeEventListener("scroll", compute, true);
    };
  }, [open, triggerRef, popoverRef, preferredWidth, align]);

  return pos;
}

function useDismissOnOutsideOrEscape(
  open: boolean,
  triggerRef: React.RefObject<HTMLElement | null>,
  popoverRef: React.RefObject<HTMLElement | null>,
  onClose: () => void,
) {
  useEffect(() => {
    if (!open) return;

    const onPointerDown = (event: MouseEvent) => {
      const target = event.target as Node | null;
      if (!target) return;
      if (triggerRef.current?.contains(target)) return;
      if (popoverRef.current?.contains(target)) return;
      onClose();
    };

    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        onClose();
      }
    };

    document.addEventListener("mousedown", onPointerDown);
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("mousedown", onPointerDown);
      document.removeEventListener("keydown", onKeyDown);
    };
  }, [open, triggerRef, popoverRef, onClose]);
}

function CalendarGrid({
  selectedDate,
  minDate,
  viewYear,
  viewMonth,
  onStepMonth,
  onSelectDate,
  showPresaleBadges,
}: {
  selectedDate: string;
  minDate: string;
  viewYear: number;
  viewMonth: number;
  onStepMonth: (delta: number) => void;
  onSelectDate: (date: string) => void;
  showPresaleBadges: boolean;
}) {
  const today = todayCstDate();
  const minYm = parseYearMonth(minDate);
  const canGoPrevMonth =
    viewYear > minYm.year || (viewYear === minYm.year && viewMonth > minYm.month);
  const cells = useMemo(
    () => buildMonthGrid(viewYear, viewMonth),
    [viewYear, viewMonth],
  );

  return (
    <div>
      <div className="mb-2 flex items-center justify-between px-0.5">
        <button
          type="button"
          onClick={() => onStepMonth(-1)}
          disabled={!canGoPrevMonth}
          className="flex h-6 w-6 items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-muted hover:text-foreground disabled:cursor-not-allowed disabled:opacity-30"
          aria-label="上个月"
        >
          <ChevronLeft className="h-3.5 w-3.5" />
        </button>
        <span className="text-xs font-semibold tabular-nums text-foreground">
          {viewYear} 年 {viewMonth} 月
        </span>
        <button
          type="button"
          onClick={() => onStepMonth(1)}
          className="flex h-6 w-6 items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-muted hover:text-foreground"
          aria-label="下个月"
        >
          <ChevronRight className="h-3.5 w-3.5" />
        </button>
      </div>

      <div className="mb-1 grid grid-cols-7 gap-0.5 text-center">
        {WEEKDAY_LABELS.map((label) => (
          <div
            key={label}
            className="py-0.5 text-[10px] font-medium text-muted-foreground"
          >
            {label}
          </div>
        ))}
      </div>

      <div className="grid grid-cols-7 gap-0.5">
        {cells.map((cell) => {
          const disabled = cell.dateStr < minDate;
          const isSelected = cell.dateStr === selectedDate;
          const isToday = cell.dateStr === today;
          const beyondPresale = showPresaleBadges && isBeyondPresaleWindow(cell.dateStr);

          return (
            <button
              key={cell.dateStr}
              type="button"
              disabled={disabled}
              onClick={() => onSelectDate(cell.dateStr)}
              title={
                beyondPresale
                  ? `${cell.dateStr}（尚未开售，可先设预约/参考计划）`
                  : cell.dateStr
              }
              className={cn(
                "relative flex h-8 flex-col items-center justify-center rounded-md text-[12px] font-medium tabular-nums transition-colors",
                disabled
                  ? "cursor-not-allowed text-muted-foreground/30"
                  : isSelected
                    ? "bg-primary text-primary-foreground font-semibold shadow-sm"
                    : cell.inCurrentMonth
                      ? "text-foreground hover:bg-muted"
                      : "text-muted-foreground/65 hover:bg-muted/60",
                isToday && !isSelected && "ring-1 ring-primary/50 text-primary",
              )}
            >
              <span>{cell.day}</span>
              {beyondPresale && !disabled && (
                <span
                  className={cn(
                    "absolute right-0.5 top-0.5 text-[8px] font-semibold leading-none",
                    isSelected
                      ? "text-primary-foreground/90"
                      : "text-amber-600 dark:text-amber-400",
                  )}
                >
                  预
                </span>
              )}
            </button>
          );
        })}
      </div>
    </div>
  );
}

export interface DatePickerPopoverProps {
  value: string;
  onChange: (date: string) => void;
  minDate?: string;
  placeholder?: string;
  disabled?: boolean;
  triggerClassName?: string;
  align?: "left" | "right";
  showRelativeTag?: boolean;
  showPresaleBadges?: boolean;
}

export function DatePickerPopover({
  value,
  onChange,
  minDate,
  placeholder = "选择日期",
  disabled = false,
  triggerClassName,
  align = "left",
  showRelativeTag = true,
  showPresaleBadges = true,
}: DatePickerPopoverProps) {
  const effectiveMinDate = minDate ?? todayCstDate();
  const [open, setOpen] = useState(false);
  const initialYm = parseYearMonth(value || effectiveMinDate);
  const [viewYear, setViewYear] = useState(initialYm.year);
  const [viewMonth, setViewMonth] = useState(initialYm.month);

  const triggerRef = useRef<HTMLButtonElement | null>(null);
  const popoverRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    if (open) {
      const ym = parseYearMonth(value || effectiveMinDate);
      setViewYear(ym.year);
      setViewMonth(ym.month);
    }
  }, [open, value, effectiveMinDate]);

  useDismissOnOutsideOrEscape(open, triggerRef, popoverRef, () => setOpen(false));
  const pos = useFloatingPopoverPosition(open, triggerRef, popoverRef, 296, align);

  const shortcuts = useMemo(() => {
    const items = [
      { label: "今天", date: addDaysFromTodayCst(0) },
      { label: "明天", date: addDaysFromTodayCst(1) },
      { label: "后天", date: addDaysFromTodayCst(2) },
      { label: "第15天", date: addDaysFromTodayCst(14) },
      { label: "第16天(明开售)", date: addDaysFromTodayCst(15) },
    ];
    return items.filter((item) => item.date >= effectiveMinDate);
  }, [effectiveMinDate]);

  const relativeTag = value ? getRelativeDateTag(value) : null;

  const handleStepMonth = (delta: number) => {
    const totalMonths = viewYear * 12 + (viewMonth - 1) + delta;
    const nextYear = Math.floor(totalMonths / 12);
    const nextMonth = (totalMonths % 12) + 1;
    setViewYear(nextYear);
    setViewMonth(nextMonth);
  };

  const handlePickDate = (dateStr: string) => {
    if (dateStr < effectiveMinDate) return;
    onChange(dateStr);
    setOpen(false);
  };

  return (
    <>
      <button
        ref={triggerRef}
        type="button"
        disabled={disabled}
        onClick={() => setOpen((prev) => !prev)}
        className={cn(
          "flex h-9 items-center justify-between gap-2 rounded-md border border-input bg-card px-2.5 text-xs text-foreground transition-colors hover:border-border-strong focus:outline-none focus:ring-1 focus:ring-ring disabled:cursor-not-allowed disabled:opacity-50",
          triggerClassName,
        )}
      >
        <span className="flex items-center gap-1.5 font-mono tabular-nums">
          <CalendarIcon className="h-3.5 w-3.5 shrink-0 text-muted-foreground" />
          <span className={cn(!value && "font-sans text-muted-foreground")}>
            {value || placeholder}
          </span>
        </span>
        {showRelativeTag && relativeTag && (
          <span
            className={cn(
              "rounded px-1 py-0.5 text-[10px] font-medium leading-none",
              relativeTag === "未开售"
                ? "bg-sky-500/12 text-sky-700 dark:text-sky-300"
                : "bg-muted text-muted-foreground",
            )}
          >
            {relativeTag}
          </span>
        )}
      </button>

      {open &&
        typeof document !== "undefined" &&
        createPortal(
          <div
            ref={popoverRef}
            style={{
              position: "fixed",
              top: pos?.top ?? -9999,
              left: pos?.left ?? -9999,
              visibility: pos ? "visible" : "hidden",
            }}
            className="popover-surface z-50 w-[296px] border border-border-strong bg-card p-3"
          >
            {shortcuts.length > 0 && (
              <div className="mb-2.5 flex flex-wrap gap-1 border-b border-border pb-2">
                {shortcuts.map((item) => {
                  const active = item.date === value;
                  return (
                    <button
                      key={item.label}
                      type="button"
                      onClick={() => handlePickDate(item.date)}
                      className={cn(
                        "rounded px-1.5 py-0.5 text-[11px] font-medium transition-colors",
                        active
                          ? "bg-primary text-primary-foreground"
                          : "bg-muted text-muted-foreground hover:bg-muted/80 hover:text-foreground",
                      )}
                    >
                      {item.label}
                    </button>
                  );
                })}
              </div>
            )}

            <CalendarGrid
              selectedDate={value}
              minDate={effectiveMinDate}
              viewYear={viewYear}
              viewMonth={viewMonth}
              onStepMonth={handleStepMonth}
              onSelectDate={handlePickDate}
              showPresaleBadges={showPresaleBadges}
            />

            {showPresaleBadges && (
              <div className="mt-2 flex items-center justify-between border-t border-border pt-2 text-[10px] text-muted-foreground">
                <span>12306 预售期 15 天（北京时间）</span>
                <span className="flex items-center gap-1">
                  <span className="font-semibold text-amber-600 dark:text-amber-400">预</span>
                  <span>未开售预约</span>
                </span>
              </div>
            )}
          </div>,
          document.body,
        )}
    </>
  );
}

function parseDateTimeParts(value: string, fallbackDate: string): {
  date: string;
  hour: number;
  minute: number;
  second: number;
} {
  const m = /^(\d{4}-\d{2}-\d{2})[T ](\d{2}):(\d{2})(?::(\d{2}))?/.exec(
    value.trim(),
  );
  if (m) {
    return {
      date: m[1],
      hour: Math.min(23, Math.max(0, Number(m[2]))),
      minute: Math.min(59, Math.max(0, Number(m[3]))),
      second: Math.min(59, Math.max(0, Number(m[4] ?? "0"))),
    };
  }
  return {
    date: fallbackDate,
    hour: 8,
    minute: 0,
    second: 0,
  };
}

function parseEditableTimePart(raw: string, max: number, fallback: number): number {
  const trimmed = raw.trim();
  if (!trimmed) return 0;
  if (!/^\d{1,2}$/.test(trimmed)) return fallback;
  const parsed = Number.parseInt(trimmed, 10);
  if (!Number.isFinite(parsed)) return fallback;
  return Math.min(max, Math.max(0, parsed));
}

function sanitizeTimeDigits(raw: string): string {
  return raw.replace(/\D/g, "").slice(0, 2);
}

export interface DateTimePickerPopoverProps {
  value: string;
  onChange: (value: string) => void;
  minDate?: string;
  placeholder?: string;
  disabled?: boolean;
  triggerClassName?: string;
  align?: "left" | "right";
  clearable?: boolean;
}

export function DateTimePickerPopover({
  value,
  onChange,
  minDate,
  placeholder = "点击选择起售日期与时刻 (HH:MM:SS)",
  disabled = false,
  triggerClassName,
  align = "left",
  clearable = true,
}: DateTimePickerPopoverProps) {
  const effectiveMinDate = minDate ?? todayCstDate();
  const [open, setOpen] = useState(false);

  const initialParts = useMemo(
    () => parseDateTimeParts(value, addDaysFromTodayCst(1)),
    [value],
  );
  const [draftDate, setDraftDate] = useState(initialParts.date);
  const [draftHour, setDraftHour] = useState(initialParts.hour);
  const [draftMinute, setDraftMinute] = useState(initialParts.minute);
  const [draftSecond, setDraftSecond] = useState(initialParts.second);
  const [hourText, setHourText] = useState(() => pad2(initialParts.hour));
  const [minuteText, setMinuteText] = useState(() => pad2(initialParts.minute));
  const [secondText, setSecondText] = useState(() => pad2(initialParts.second));

  const initialYm = parseYearMonth(initialParts.date);
  const [viewYear, setViewYear] = useState(initialYm.year);
  const [viewMonth, setViewMonth] = useState(initialYm.month);

  const triggerRef = useRef<HTMLButtonElement | null>(null);
  const popoverRef = useRef<HTMLDivElement | null>(null);
  const wasOpenRef = useRef(false);

  useEffect(() => {
    const justOpened = open && !wasOpenRef.current;
    wasOpenRef.current = open;
    if (justOpened) {
      const parts = parseDateTimeParts(value, addDaysFromTodayCst(1));
      const clampedDate =
        parts.date < effectiveMinDate ? effectiveMinDate : parts.date;
      setDraftDate(clampedDate);
      setDraftHour(parts.hour);
      setDraftMinute(parts.minute);
      setDraftSecond(parts.second);
      setHourText(pad2(parts.hour));
      setMinuteText(pad2(parts.minute));
      setSecondText(pad2(parts.second));
      const ym = parseYearMonth(clampedDate);
      setViewYear(ym.year);
      setViewMonth(ym.month);
    }
  }, [open, value, effectiveMinDate]);

  useDismissOnOutsideOrEscape(open, triggerRef, popoverRef, () => setOpen(false));
  const pos = useFloatingPopoverPosition(open, triggerRef, popoverRef, 316, align);

  const handleStepMonth = (delta: number) => {
    const totalMonths = viewYear * 12 + (viewMonth - 1) + delta;
    setViewYear(Math.floor(totalMonths / 12));
    setViewMonth((totalMonths % 12) + 1);
  };

  const commitValue = (date: string, hour: number, minute: number, second: number) => {
    onChange(`${date}T${pad2(hour)}:${pad2(minute)}:${pad2(second)}`);
  };

  const resolveDraftTime = (overrides?: {
    hourText?: string;
    minuteText?: string;
    secondText?: string;
  }) => {
    const h = parseEditableTimePart(
      overrides?.hourText ?? hourText,
      23,
      draftHour,
    );
    const m = parseEditableTimePart(
      overrides?.minuteText ?? minuteText,
      59,
      draftMinute,
    );
    const s = parseEditableTimePart(
      overrides?.secondText ?? secondText,
      59,
      draftSecond,
    );
    return { h, m, s };
  };

  const commitDraftInputs = (
    dateOverride?: string,
    overrides?: { hourText?: string; minuteText?: string; secondText?: string },
  ) => {
    const targetDate = dateOverride ?? draftDate;
    const { h, m, s } = resolveDraftTime(overrides);
    setDraftDate(targetDate);
    setDraftHour(h);
    setDraftMinute(m);
    setDraftSecond(s);
    setHourText(pad2(h));
    setMinuteText(pad2(m));
    setSecondText(pad2(s));
    commitValue(targetDate, h, m, s);
  };

  const stepTimePart = (
    part: "hour" | "minute" | "second",
    delta: number,
  ) => {
    const { h, m, s } = resolveDraftTime();
    const nextH = part === "hour" ? (h + delta + 24) % 24 : h;
    const nextM = part === "minute" ? (m + delta + 60) % 60 : m;
    const nextS = part === "second" ? (s + delta + 60) % 60 : s;
    setDraftHour(nextH);
    setDraftMinute(nextM);
    setDraftSecond(nextS);
    setHourText(pad2(nextH));
    setMinuteText(pad2(nextM));
    setSecondText(pad2(nextS));
    commitValue(draftDate, nextH, nextM, nextS);
  };

  const applyPreset = (date: string, hour: number, minute = 0, second = 0) => {
    const targetDate = date < effectiveMinDate ? effectiveMinDate : date;
    setDraftDate(targetDate);
    setDraftHour(hour);
    setDraftMinute(minute);
    setDraftSecond(second);
    setHourText(pad2(hour));
    setMinuteText(pad2(minute));
    setSecondText(pad2(second));
    const ym = parseYearMonth(targetDate);
    setViewYear(ym.year);
    setViewMonth(ym.month);
    commitValue(targetDate, hour, minute, second);
    setOpen(false);
  };

  const displayText = value
    ? value.replace("T", " ").slice(0, 19)
    : "";

  const tomorrow = addDaysFromTodayCst(1);

  return (
    <>
      <button
        ref={triggerRef}
        type="button"
        disabled={disabled}
        onClick={() => setOpen((prev) => !prev)}
        className={cn(
          "flex h-9 w-full items-center justify-between gap-2 rounded-md border border-input bg-card px-2.5 text-xs text-foreground transition-colors hover:border-border-strong focus:outline-none focus:ring-1 focus:ring-ring disabled:cursor-not-allowed disabled:opacity-50",
          triggerClassName,
        )}
      >
        <span className="flex min-w-0 items-center gap-1.5 truncate font-mono tabular-nums">
          <Clock className="h-3.5 w-3.5 shrink-0 text-muted-foreground" />
          <span className={cn(!displayText && "font-sans text-muted-foreground")}>
            {displayText || placeholder}
          </span>
        </span>
        {clearable && value && !disabled && (
          <span
            role="button"
            tabIndex={-1}
            aria-label="清除时间"
            onClick={(e) => {
              e.stopPropagation();
              onChange("");
            }}
            className="rounded p-0.5 text-muted-foreground hover:bg-muted hover:text-foreground"
          >
            <X className="h-3 w-3" />
          </span>
        )}
      </button>

      {open &&
        typeof document !== "undefined" &&
        createPortal(
          <div
            ref={popoverRef}
            style={{
              position: "fixed",
              top: pos?.top ?? -9999,
              left: pos?.left ?? -9999,
              visibility: pos ? "visible" : "hidden",
            }}
            className="popover-surface z-50 w-[316px] border border-border-strong bg-card p-3"
          >
            <div className="mb-2.5 flex flex-wrap gap-1 border-b border-border pb-2">
              {[8, 10, 12, 14].map((hr) => (
                <button
                  key={hr}
                  type="button"
                  onClick={() => applyPreset(tomorrow, hr, 0, 0)}
                  className="rounded bg-muted px-1.5 py-0.5 text-[11px] font-medium text-muted-foreground transition-colors hover:bg-muted/80 hover:text-foreground"
                >
                  明天 {pad2(hr)}:00
                </button>
              ))}
            </div>

            <CalendarGrid
              selectedDate={draftDate}
              minDate={effectiveMinDate}
              viewYear={viewYear}
              viewMonth={viewMonth}
              onStepMonth={handleStepMonth}
              onSelectDate={(dateStr) => {
                commitDraftInputs(dateStr);
              }}
              showPresaleBadges={false}
            />

            <div className="mt-2.5 flex items-center justify-between gap-2 border-t border-border pt-2.5">
              <span className="text-[11px] font-medium text-muted-foreground">
                起售时刻
              </span>
              <div className="flex items-center gap-1 font-mono text-xs tabular-nums">
                <input
                  type="text"
                  inputMode="numeric"
                  maxLength={2}
                  value={hourText}
                  onFocus={(e) => e.currentTarget.select()}
                  onChange={(e) => {
                    const digits = sanitizeTimeDigits(e.target.value);
                    setHourText(digits);
                    if (digits.length > 0) {
                      const clamped = parseEditableTimePart(digits, 23, draftHour);
                      setDraftHour(clamped);
                    }
                  }}
                  onBlur={() => commitDraftInputs()}
                  onKeyDown={(e) => {
                    if (e.key === "ArrowUp") {
                      e.preventDefault();
                      stepTimePart("hour", 1);
                    } else if (e.key === "ArrowDown") {
                      e.preventDefault();
                      stepTimePart("hour", -1);
                    } else if (e.key === "Enter") {
                      e.preventDefault();
                      commitDraftInputs();
                      setOpen(false);
                    }
                  }}
                  aria-label="小时"
                  className="h-7 w-9 rounded border border-input bg-surface-subtle text-center text-xs text-foreground focus:outline-none focus:ring-1 focus:ring-ring"
                />
                <span className="text-muted-foreground">:</span>
                <input
                  type="text"
                  inputMode="numeric"
                  maxLength={2}
                  value={minuteText}
                  onFocus={(e) => e.currentTarget.select()}
                  onChange={(e) => {
                    const digits = sanitizeTimeDigits(e.target.value);
                    setMinuteText(digits);
                    if (digits.length > 0) {
                      const clamped = parseEditableTimePart(digits, 59, draftMinute);
                      setDraftMinute(clamped);
                    }
                  }}
                  onBlur={() => commitDraftInputs()}
                  onKeyDown={(e) => {
                    if (e.key === "ArrowUp") {
                      e.preventDefault();
                      stepTimePart("minute", 1);
                    } else if (e.key === "ArrowDown") {
                      e.preventDefault();
                      stepTimePart("minute", -1);
                    } else if (e.key === "Enter") {
                      e.preventDefault();
                      commitDraftInputs();
                      setOpen(false);
                    }
                  }}
                  aria-label="分钟"
                  className="h-7 w-9 rounded border border-input bg-surface-subtle text-center text-xs text-foreground focus:outline-none focus:ring-1 focus:ring-ring"
                />
                <span className="text-muted-foreground">:</span>
                <input
                  type="text"
                  inputMode="numeric"
                  maxLength={2}
                  value={secondText}
                  onFocus={(e) => e.currentTarget.select()}
                  onChange={(e) => {
                    const digits = sanitizeTimeDigits(e.target.value);
                    setSecondText(digits);
                    if (digits.length > 0) {
                      const clamped = parseEditableTimePart(digits, 59, draftSecond);
                      setDraftSecond(clamped);
                    }
                  }}
                  onBlur={() => commitDraftInputs()}
                  onKeyDown={(e) => {
                    if (e.key === "ArrowUp") {
                      e.preventDefault();
                      stepTimePart("second", 1);
                    } else if (e.key === "ArrowDown") {
                      e.preventDefault();
                      stepTimePart("second", -1);
                    } else if (e.key === "Enter") {
                      e.preventDefault();
                      commitDraftInputs();
                      setOpen(false);
                    }
                  }}
                  aria-label="秒"
                  className="h-7 w-9 rounded border border-input bg-surface-subtle text-center text-xs text-foreground focus:outline-none focus:ring-1 focus:ring-ring"
                />
              </div>
            </div>

            <div className="mt-2.5 flex items-center justify-between gap-2 border-t border-border pt-2">
              {clearable ? (
                <button
                  type="button"
                  onClick={() => {
                    onChange("");
                    setOpen(false);
                  }}
                  className="rounded px-2 py-1 text-[11px] font-medium text-muted-foreground transition-colors hover:bg-muted hover:text-foreground"
                >
                  清空
                </button>
              ) : (
                <span />
              )}
              <button
                type="button"
                onClick={() => {
                  commitDraftInputs();
                  setOpen(false);
                }}
                className="btn-rail-primary rounded-md px-3 py-1 text-[11px] font-medium"
              >
                确定
              </button>
            </div>
          </div>,
          document.body,
        )}
    </>
  );
}
