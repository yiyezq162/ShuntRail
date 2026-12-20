import { useEffect, useMemo, useRef, useState } from "react";
import {
  AlertCircle,
  AlertTriangle,
  CalendarPlus,
  Check,
  ChevronRight,
  Info,
  Loader2,
  Play,
  Plus,
  RefreshCw,
  Save,
  Search,
  Users,
  X,
} from "lucide-react";
import type {
  NormalWaitlistCoordination,
  Station,
  StationExtensionCandidate_Serialize,
  TaskConfig_Deserialize,
  TrainRoute,
  TrainStop_Serialize,
} from "../bindings";
import { formatIpcError, ipcQueryTrainStops } from "../lib/ipc";
import { SEAT_META, SEAT_TYPE_ORDER } from "../lib/seatMap";
import {
  TRAIN_TYPE_OPTIONS,
  cn,
  diagnoseWaitlistSelection,
  isBeyondPresaleWindow,
  parseStrictOptionalInt,
  parseStrictRequiredInt,
  todayCstDate,
  trainRouteLabel,
} from "../lib/utils";
import { useAppStore } from "../store/useAppStore";
import { StationAutocomplete } from "./StationAutocomplete";
import { Badge } from "./ui/badge";
import { Button } from "./ui/button";
import { DatePickerPopover, DateTimePickerPopover } from "./ui/date-picker";
import { Input } from "./ui/input";
import { Switch } from "./ui/switch";

const SEAT_LETTERS: ReadonlyArray<string> = ["A", "B", "C", "D", "F"];
const MAX_PASSENGERS = 5;

const PRESALE_TRAIN_TYPES = TRAIN_TYPE_OPTIONS.filter(
  (opt) => opt.id !== "OTHER",
);

const TIME_RANGE_PRESETS: ReadonlyArray<{
  label: string;
  start: string;
  end: string;
}> = [
  { label: "不限", start: "", end: "" },
  { label: "上午 06:00-12:00", start: "06:00", end: "12:00" },
  { label: "下午 12:00-18:00", start: "12:00", end: "18:00" },
  { label: "晚间 18:00-23:59", start: "18:00", end: "23:59" },
];

function parseHHMMToMinutes(raw: string): number | null {
  const m = /^(\d{1,2}):(\d{2})$/.exec(raw.trim());
  if (!m) return null;
  const hh = Number.parseInt(m[1]!, 10);
  const mm = Number.parseInt(m[2]!, 10);
  if (hh < 0 || hh > 23 || mm < 0 || mm > 59) return null;
  return hh * 60 + mm;
}

function formatMinutesToHHMM(totalMinutes: number): string {
  const clamped = Math.max(0, Math.min(23 * 60 + 59, totalMinutes));
  const hh = String(Math.floor(clamped / 60)).padStart(2, "0");
  const mm = String(clamped % 60).padStart(2, "0");
  return `${hh}:${mm}`;
}

const CST_OFFSET_MS = 8 * 60 * 60 * 1000;

function formatCstDateTimeLocal(ms: number): string {
  const d = new Date(ms + CST_OFFSET_MS);
  const year = d.getUTCFullYear();
  const month = String(d.getUTCMonth() + 1).padStart(2, "0");
  const day = String(d.getUTCDate()).padStart(2, "0");
  const hh = String(d.getUTCHours()).padStart(2, "0");
  const mm = String(d.getUTCMinutes()).padStart(2, "0");
  const ss = String(d.getUTCSeconds()).padStart(2, "0");
  return `${year}-${month}-${day}T${hh}:${mm}:${ss}`;
}

function parseCstDateTimeLocal(raw: string): number | null {
  const trimmed = raw.trim();
  if (!trimmed) return null;
  const hasTz = /[Zz]|[+-]\d{2}:?\d{2}$/.test(trimmed);
  const parsed = Date.parse(hasTz ? trimmed : `${trimmed}+08:00`);
  return Number.isFinite(parsed) ? parsed : null;
}

const POLL_PRESETS: ReadonlyArray<{ label: string; ms: number }> = [
  { label: "极速 (500ms)", ms: 500 },
  { label: "均衡 (1200ms)", ms: 1200 },
  { label: "稳健 (2500ms)", ms: 2500 },
];

const WAITLIST_DEADLINE_PRESETS: ReadonlyArray<{
  label: string;
  mins: number;
}> = [
  { label: "开车前 20 分", mins: 20 },
  { label: "1 小时", mins: 60 },
  { label: "2 小时", mins: 120 },
  { label: "6 小时", mins: 360 },
];

export function CreateTaskModal() {
  const open = useAppStore((s) => s.createTaskModalOpen);
  const closeModal = useAppStore((s) => s.closeCreateTaskModal);
  const isTauri = useAppStore((s) => s.isTauri);
  const appStatus = useAppStore((s) => s.appStatus);
  const sessionEpoch = useAppStore((s) => s.sessionEpoch);
  const fromStation = useAppStore((s) => s.fromStation);
  const toStation = useAppStore((s) => s.toStation);
  const trainDate = useAppStore((s) => s.trainDate);
  const referenceSourceDate = useAppStore((s) => s.referenceSourceDate);
  const purposeCode = useAppStore((s) => s.purposeCode);
  const selectedTrains = useAppStore((s) => s.selectedTrains);
  const selectedSeats = useAppStore((s) => s.selectedSeats);

  const passengers = useAppStore((s) => s.passengers);
  const passengersLoading = useAppStore((s) => s.passengersLoading);
  const alternativeGroups = useAppStore((s) => s.alternativeGroups);
  const groupMutationBusy = useAppStore((s) => s.groupMutationBusy);
  const taskMutationId = useAppStore((s) => s.taskMutationId);

  const removeTrainSelection = useAppStore((s) => s.removeTrainSelection);
  const toggleSeat = useAppStore((s) => s.toggleSeat);
  const fetchPassengers = useAppStore((s) => s.fetchPassengers);
  const loadCachedPassengers = useAppStore((s) => s.loadCachedPassengers);
  const createAlternativeGroup = useAppStore((s) => s.createAlternativeGroup);
  const createTask = useAppStore((s) => s.createTask);
  const updateTask = useAppStore((s) => s.updateTask);
  const startTask = useAppStore((s) => s.startTask);
  const setActiveView = useAppStore((s) => s.setActiveView);

  const [customName, setCustomName] = useState<string | null>(null);
  const [extraDates, setExtraDates] = useState<string[]>([]);
  const [pendingDateInput, setPendingDateInput] = useState<string>(trainDate);
  const [selectedPassengerKeys, setSelectedPassengerKeys] = useState<string[]>(
    [],
  );

  // Pre-sale / Spring Festival time-window & train-type scope
  const [departureTimeStart, setDepartureTimeStart] = useState<string>("");
  const [departureTimeEnd, setDepartureTimeEnd] = useState<string>("");
  const [selectedTrainTypes, setSelectedTrainTypes] = useState<string[]>([]);
  const [fallbackToTimeWindow, setFallbackToTimeWindow] =
    useState<boolean>(false);

  // Common Settings
  const [waitlistEnabled, setWaitlistEnabled] = useState<boolean>(false);
  const [waitlistCoord, setWaitlistCoord] =
    useState<NormalWaitlistCoordination>("NormalFirstFallbackWaitlist");
  const [maxPrepayStr, setMaxPrepayStr] = useState<string>("");
  const [waitlistDeadlineStr, setWaitlistDeadlineStr] = useState<string>("120");
  const [acceptNewTrain, setAcceptNewTrain] = useState<boolean>(false);
  const [watchNewTrains, setWatchNewTrains] = useState<boolean>(false);
  const [autoEnrollNewTrains, setAutoEnrollNewTrains] = useState<boolean>(true);

  const [rejectNoSeat, setRejectNoSeat] = useState<boolean>(true);
  const [pollIntervalStr, setPollIntervalStr] = useState<string>("1200");
  const [saleStartEnabled, setSaleStartEnabled] = useState<boolean>(false);
  const [saleStartLocal, setSaleStartLocal] = useState<string>("");
  const [autoFilledSaleStart, setAutoFilledSaleStart] =
    useState<boolean>(false);
  const [chooseSeats, setChooseSeats] = useState<string[]>([]);
  const [quietCarriage, setQuietCarriage] = useState<boolean>(false);

  // Advanced Settings (Collapsed by default)
  const [partialEnabled, setPartialEnabled] = useState<boolean>(false);
  const [partialMinPassengersStr, setPartialMinPassengersStr] =
    useState<string>("1");
  const [selectedGroupId, setSelectedGroupId] = useState<string>("");
  const [newGroupName, setNewGroupName] = useState<string>("");

  const [multiStationEnabled, setMultiStationEnabled] =
    useState<boolean>(false);
  const [multiMaxExtraStr, setMultiMaxExtraStr] = useState<string>("80");
  const [extensions, setExtensions] = useState<
    StationExtensionCandidate_Serialize[]
  >([]);
  const [extFrom, setExtFrom] = useState<Station>(fromStation);
  const [extTo, setExtTo] = useState<Station>(toStation);
  const [extCostStr, setExtCostStr] = useState<string>("30");
  const [extOffset, setExtOffset] = useState<number>(0);
  const [stopsLoading, setStopsLoading] = useState<boolean>(false);
  const [stopsError, setStopsError] = useState<string | null>(null);
  const [discoveredStops, setDiscoveredStops] = useState<TrainStop_Serialize[]>(
    [],
  );
  const [stopsForTrainKey, setStopsForTrainKey] = useState<string | null>(null);

  const [submitting, setSubmitting] = useState(false);
  const [formError, setFormError] = useState<string | null>(null);
  const [pendingStartTaskId, setPendingStartTaskId] = useState<string | null>(
    null,
  );

  const minDate = todayCstDate();
  const account = appStatus?.session.logged_in ? appStatus.session.account_id : null;
  const loggedIn = Boolean(account);
  const maintenanceNotice = appStatus?.maintenance_notice ?? null;
  const prevOpenRef = useRef<boolean>(false);

  const selectedEntries = Object.entries(selectedTrains);
  const earliestSelectedReleaseMs = useMemo(() => {
    let minMs: number | null = null;
    for (const [, train] of Object.entries(selectedTrains)) {
      const releaseMs = train.sale_start_at_ms;
      if (train.not_on_sale && typeof releaseMs === "number") {
        if (minMs === null || releaseMs < minMs) {
          minMs = releaseMs;
        }
      }
    }
    return minMs;
  }, [selectedTrains]);

  const activeDates = useMemo(() => {
    const combined = [trainDate, ...extraDates.filter((d) => d !== trainDate)];
    return Array.from(new Set(combined.filter((d) => d.trim().length > 0)));
  }, [trainDate, extraDates]);

  const hasBeyondPresaleDate = useMemo(
    () => activeDates.some((d) => isBeyondPresaleWindow(d)),
    [activeDates],
  );

  // Auto-load cached/online passengers and auto-fill release time when modal opens
  useEffect(() => {
    const justOpened = !prevOpenRef.current && open;
    prevOpenRef.current = open;

    if (!open) {
      setExtensions([]);
      setMultiStationEnabled(false);
      setFormError(null);
      setPendingStartTaskId(null);
      return;
    }

    if (!justOpened) return;

    if (
      !referenceSourceDate &&
      !hasBeyondPresaleDate &&
      earliestSelectedReleaseMs !== null &&
      earliestSelectedReleaseMs > Date.now()
    ) {
      setSaleStartEnabled(true);
      setSaleStartLocal(formatCstDateTimeLocal(earliestSelectedReleaseMs));
      setAutoFilledSaleStart(true);
    } else {
      setAutoFilledSaleStart(false);
      if (!hasBeyondPresaleDate && !referenceSourceDate) {
        setSaleStartEnabled(false);
        setSaleStartLocal("");
      }
    }

    if (isTauri && passengers.length === 0) {
      void loadCachedPassengers();
      if (loggedIn && !passengersLoading && !maintenanceNotice) {
        void fetchPassengers();
      }
    }
  }, [
    open,
    isTauri,
    loggedIn,
    maintenanceNotice,
    passengers.length,
    passengersLoading,
    earliestSelectedReleaseMs,
    hasBeyondPresaleDate,
    referenceSourceDate,
    loadCachedPassengers,
    fetchPassengers,
  ]);

  function dismiss() {
    if (submitting) return;
    if (pendingStartTaskId) {
      setCustomName(null);
      setActiveView("tasks");
    }
    closeModal();
  }

  useEffect(() => {
    if (!open || submitting) return;
    function onKeyDown(e: KeyboardEvent) {
      if (e.key === "Escape") dismiss();
    }
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [open, submitting, pendingStartTaskId, closeModal, setActiveView]);

  useEffect(() => {
    if (!open) return;
    if (hasBeyondPresaleDate || Boolean(referenceSourceDate)) {
      setSaleStartEnabled(true);
    }
  }, [open, hasBeyondPresaleDate, referenceSourceDate]);

  const showTimeWindowSection =
    selectedEntries.length === 0 ||
    hasBeyondPresaleDate ||
    referenceSourceDate !== null;
  const selectedPassengers = useMemo(
    () => passengers.filter((p) => selectedPassengerKeys.includes(p.id_key)),
    [passengers, selectedPassengerKeys],
  );

  const firstSelectedEntry = selectedEntries[0] ?? null;
  const firstSelectedKey = firstSelectedEntry?.[0] ?? null;
  const firstSelectedTrain = firstSelectedEntry?.[1] ?? null;

  useEffect(() => {
    if (!open || firstSelectedKey !== stopsForTrainKey) {
      setDiscoveredStops([]);
      setStopsError(null);
      setStopsForTrainKey(null);
    }
  }, [open, firstSelectedKey, stopsForTrainKey]);

  const stopMeta = useMemo(() => {
    if (!firstSelectedTrain || firstSelectedKey !== stopsForTrainKey || discoveredStops.length === 0) {
      return {
        boardingIdx: -1,
        alightingIdx: -1,
        suggestions: [] as Array<{
          label: string;
          candidate: StationExtensionCandidate_Serialize;
        }>,
      };
    }

    const boardingIdx = discoveredStops.findIndex(
      (stop) => stop.station_code === firstSelectedTrain.from_station_code,
    );
    const alightingIdx = discoveredStops.findIndex(
      (stop) => stop.station_code === firstSelectedTrain.to_station_code,
    );

    const suggestions: Array<{
      label: string;
      candidate: StationExtensionCandidate_Serialize;
    }> = [];

    if (boardingIdx < 0 || alightingIdx <= boardingIdx) {
      return { boardingIdx, alightingIdx, suggestions };
    }

    if (boardingIdx > 0) {
      const boardingStop = discoveredStops[boardingIdx]!;
      const preceding = discoveredStops.slice(
        Math.max(0, boardingIdx - 2),
        boardingIdx,
      );
      for (let i = preceding.length - 1; i >= 0; i -= 1) {
        const stop = preceding[i]!;
        if (!stop.station_code) continue;
        const step = preceding.length - i;
        suggestions.push({
          label: `前移 ${step} 站（${stop.station_name}→${firstSelectedTrain.to_station_name}）`,
          candidate: {
            from_station: stop.station_code,
            from_station_name: stop.station_name,
            to_station: firstSelectedTrain.to_station_code,
            to_station_name: firstSelectedTrain.to_station_name,
            extra_cost_yuan: 30,
            boarding_date_offset_days:
              stop.boarding_date_offset_days -
              boardingStop.boarding_date_offset_days,
          },
        });
      }
    }

    if (alightingIdx < discoveredStops.length - 1) {
      const succeeding = discoveredStops.slice(
        alightingIdx + 1,
        alightingIdx + 3,
      );
      succeeding.forEach((stop, idx) => {
        if (!stop.station_code) return;
        const step = idx + 1;
        suggestions.push({
          label: `后延 ${step} 站（${firstSelectedTrain.from_station_name}→${stop.station_name}）`,
          candidate: {
            from_station: firstSelectedTrain.from_station_code,
            from_station_name: firstSelectedTrain.from_station_name,
            to_station: stop.station_code,
            to_station_name: stop.station_name,
            extra_cost_yuan: 30,
            boarding_date_offset_days: 0,
          },
        });
      });
    }

    return { boardingIdx, alightingIdx, suggestions };
  }, [discoveredStops, firstSelectedTrain, firstSelectedKey, stopsForTrainKey]);

  const waitlistDiagnosis = useMemo(
    () =>
      diagnoseWaitlistSelection(
        Object.values(selectedTrains),
        selectedSeats,
        {
          rejectNoSeat,
          isReferenceData: Boolean(referenceSourceDate),
        },
      ),
    [selectedTrains, selectedSeats, rejectNoSeat, referenceSourceDate],
  );

  if (!open) return null;

  const pairs = new Set(selectedEntries.map(([, train]) =>
    `${train.from_station_name}→${train.to_station_name}`,
  ));
  const trip = pairs.size > 1
    ? `${pairs.size} 个乘车区间`
    : [...pairs][0] ?? `${fromStation.name}→${toStation.name}`;
  const defaultTaskName = `${trip} ${trainDate.slice(5)}`;
  const taskName = customName ?? defaultTaskName;

  function handleAddExtraDate() {
    const trimmed = pendingDateInput.trim();
    if (!trimmed || trimmed < minDate || activeDates.includes(trimmed)) return;
    setExtraDates((prev) => [...prev, trimmed]);
  }

  function handleRemoveDate(dateToRemove: string) {
    if (dateToRemove === trainDate) return;
    setExtraDates((prev) => prev.filter((d) => d !== dateToRemove));
  }

  function togglePassenger(idKey: string) {
    setSelectedPassengerKeys((prev) => {
      if (prev.includes(idKey)) {
        return prev.filter((k) => k !== idKey);
      }
      if (prev.length >= MAX_PASSENGERS) return prev;
      return [...prev, idKey];
    });
  }

  function toggleSeatLetter(letter: string) {
    setChooseSeats((prev) =>
      prev.includes(letter)
        ? prev.filter((item) => item !== letter)
        : [...prev, letter],
    );
  }

  async function handleQuickCreateGroup() {
    const trimmed = newGroupName.trim();
    if (!trimmed) return;
    const created = await createAlternativeGroup(trimmed, true, false);
    if (created) {
      setSelectedGroupId(created.id);
      setNewGroupName("");
    }
  }

  function handleAddExtension() {
    const parsed = parseStrictOptionalInt(extCostStr, {
      min: 0,
      max: 100_000,
      label: "买长乘短加价",
    });
    if (!parsed.ok) {
      setFormError(parsed.error ?? "买长乘短加价格式无效");
      return;
    }
    setFormError(null);
    setExtensions((prev) => [
      ...prev,
      {
        from_station: extFrom.telecode,
        from_station_name: extFrom.name,
        to_station: extTo.telecode,
        to_station_name: extTo.name,
        extra_cost_yuan: parsed.value,
        boarding_date_offset_days: extOffset,
      },
    ]);
  }

  function isCandidateAdded(
    candidate: StationExtensionCandidate_Serialize,
  ): boolean {
    return extensions.some(
      (ext) =>
        ext.from_station === candidate.from_station &&
        ext.to_station === candidate.to_station &&
        ext.boarding_date_offset_days === candidate.boarding_date_offset_days,
    );
  }

  function handleAddSuggestedCandidate(
    candidate: StationExtensionCandidate_Serialize,
  ) {
    if (isCandidateAdded(candidate)) return;
    setExtensions((prev) => [...prev, candidate]);
  }

  async function handleDiscoverStops() {
    if (!isTauri || !firstSelectedTrain || stopsLoading) return;
    setStopsLoading(true);
    setStopsError(null);
    try {
      const stops = await ipcQueryTrainStops(
        firstSelectedTrain.train_no,
        firstSelectedTrain.from_station_code,
        firstSelectedTrain.to_station_code,
        firstSelectedTrain.train_start_date || firstSelectedTrain.query_date,
      );
      setDiscoveredStops(stops);
      setStopsForTrainKey(firstSelectedKey);
      if (stops.length === 0) {
        setStopsError("12306 未返回该车次的经停站数据");
      }
    } catch (error) {
      setStopsError(`查询经停站失败: ${formatIpcError(error)}`);
    } finally {
      setStopsLoading(false);
    }
  }

  function toggleTaskTrainType(code: string) {
    setSelectedTrainTypes((prev) =>
      prev.includes(code)
        ? prev.filter((item) => item !== code)
        : [...prev, code],
    );
  }

  function applyReferenceTimeWindow(deltaMinutes: number) {
    const mins = selectedEntries
      .map(([, train]) => parseHHMMToMinutes(train.start_time))
      .filter((m): m is number => m !== null);
    if (mins.length === 0) return;
    const earliest = Math.min(...mins);
    const latest = Math.max(...mins);
    setDepartureTimeStart(formatMinutesToHHMM(earliest - deltaMinutes));
    setDepartureTimeEnd(formatMinutesToHHMM(latest + deltaMinutes));
  }

  function normalizeTimeField(value: string, setter: (v: string) => void) {
    const trimmed = value.trim();
    if (!trimmed) {
      setter("");
      return;
    }
    const mins = parseHHMMToMinutes(trimmed);
    if (mins !== null) {
      setter(formatMinutesToHHMM(mins));
    }
  }

  async function submitTask(startImmediately: boolean) {
    if (!account || selectedPassengers.length === 0 || selectedSeats.length === 0) return;
    setFormError(null);

    const startTrimmed = departureTimeStart.trim();
    const endTrimmed = departureTimeEnd.trim();
    let normalizedStart: string | null = null;
    let normalizedEnd: string | null = null;

    if (showTimeWindowSection) {
      if (startTrimmed) {
        const mins = parseHHMMToMinutes(startTrimmed);
        if (mins === null) {
          setFormError("出发时段开始时间格式应为 HH:MM（00:00–23:59）");
          return;
        }
        normalizedStart = formatMinutesToHHMM(mins);
      }
      if (endTrimmed) {
        const mins = parseHHMMToMinutes(endTrimmed);
        if (mins === null) {
          setFormError("出发时段结束时间格式应为 HH:MM（00:00–23:59）");
          return;
        }
        normalizedEnd = formatMinutesToHHMM(mins);
      }
      if (normalizedStart && normalizedEnd && normalizedStart > normalizedEnd) {
        setFormError("出发时段开始时间不能晚于结束时间");
        return;
      }
    }

    const parsedPoll = parseStrictRequiredInt(pollIntervalStr, {
      min: 200,
      max: 60_000,
      label: "刷票间隔（毫秒）",
    });
    if (!parsedPoll.ok || parsedPoll.value === null) {
      setFormError(parsedPoll.error ?? "请输入有效的刷票间隔（200–60000 毫秒）");
      return;
    }
    const effectivePollMs = parsedPoll.value;

    let saleStartAtMs: number | null = null;
    if (saleStartEnabled) {
      const parsedSaleStartMs =
        saleStartLocal.trim().length > 0
          ? parseCstDateTimeLocal(saleStartLocal)
          : null;
      if (parsedSaleStartMs === null) {
        setFormError("请设置有效的定时起售时间");
        return;
      }
      saleStartAtMs = parsedSaleStartMs;
    }

    let maxPrepayYuan: number | null = null;
    let waitlistDeadlineMins = 120;
    if (waitlistEnabled) {
      const parsedPrepay = parseStrictOptionalInt(maxPrepayStr, {
        min: 0,
        max: 100_000,
        label: "候补预付款上限",
      });
      if (!parsedPrepay.ok) {
        setFormError(parsedPrepay.error ?? "候补预付款上限格式无效");
        return;
      }
      maxPrepayYuan = parsedPrepay.value;

      const parsedDeadline = parseStrictRequiredInt(waitlistDeadlineStr, {
        min: 20,
        max: 1440,
        label: "候补截止兑现时间",
      });
      if (!parsedDeadline.ok || parsedDeadline.value === null) {
        setFormError(parsedDeadline.error ?? "候补截止兑现时间需在 20–1440 分钟之间");
        return;
      }
      waitlistDeadlineMins = parsedDeadline.value;
    }

    let multiMaxExtraYuan: number | null = null;
    if (multiStationEnabled) {
      const parsedMultiMax = parseStrictOptionalInt(multiMaxExtraStr, {
        min: 0,
        max: 100_000,
        label: "买长乘短最大加价上限",
      });
      if (!parsedMultiMax.ok) {
        setFormError(parsedMultiMax.error ?? "买长乘短最大加价上限格式无效");
        return;
      }
      multiMaxExtraYuan = parsedMultiMax.value;
    }

    let partialMinPassengers = 1;
    if (partialEnabled) {
      const parsedMinP = parseStrictRequiredInt(partialMinPassengersStr, {
        min: 1,
        max: MAX_PASSENGERS,
        label: "部分提交最少人数",
      });
      if (!parsedMinP.ok || parsedMinP.value === null) {
        setFormError(parsedMinP.error ?? `部分提交最少人数需在 1–${MAX_PASSENGERS} 之间`);
        return;
      }
      partialMinPassengers = Math.min(selectedPassengers.length, parsedMinP.value);
    }

    const routes = new Map<string, TrainRoute>();
    for (const [, train] of selectedEntries) {
      const key = `${train.train_code}:${train.from_station_code}:${train.to_station_code}`;
      routes.set(key, {
        train_code: train.train_code,
        from_station: train.from_station_code,
        from_station_name: train.from_station_name,
        to_station: train.to_station_code,
        to_station_name: train.to_station_name,
      });
    }

    setSubmitting(true);
    try {
      const config: TaskConfig_Deserialize = {
        account_id: account,
        name: taskName.trim() || defaultTaskName,
        train_dates: activeDates,
        from_station: fromStation.telecode,
        from_station_name: fromStation.name,
        to_station: toStation.telecode,
        to_station_name: toStation.name,
        train_codes: [...new Set(selectedEntries.map(([, train]) => train.train_code))],
        train_routes: [...routes.values()],
        departure_time_start: showTimeWindowSection ? normalizedStart : null,
        departure_time_end: showTimeWindowSection ? normalizedEnd : null,
        train_types: showTimeWindowSection ? selectedTrainTypes : [],
        fallback_to_time_window:
          showTimeWindowSection && selectedEntries.length > 0
            ? fallbackToTimeWindow
            : false,
        watch_new_trains: watchNewTrains,
        auto_enroll_new_trains: watchNewTrains && autoEnrollNewTrains,
        seat_priorities: selectedSeats,
        passengers: selectedPassengers,
        purpose_code: purposeCode,
        reject_no_seat: rejectNoSeat,
        poll_interval_ms: effectivePollMs,
        sale_start_at_ms: saleStartAtMs,
        seat_preference: {
          choose_seats: chooseSeats,
          quiet_carriage: quietCarriage,
        },
        group_id: selectedGroupId || null,
        waitlist: {
          enabled: waitlistEnabled,
          coordination: waitlistCoord,
          max_prepay_yuan: maxPrepayYuan,
          deadline_minutes_before_departure: waitlistDeadlineMins,
          accept_new_train: acceptNewTrain,
        },
        multi_station: {
          enabled: multiStationEnabled,
          max_extra_cost_yuan: multiMaxExtraYuan,
          extensions: multiStationEnabled ? extensions : [],
        },
        partial_submit: {
          enabled: partialEnabled,
          min_passengers: partialMinPassengers,
        },
      };

      let taskId = pendingStartTaskId;
      if (taskId) {
        const updated = await updateTask(taskId, config);
        if (!updated) {
          setFormError("未能保存修改，原任务未重新启动。请检查配置后重试。");
          return;
        }
      } else {
        const { task, error } = await createTask(config);
        if (!task) {
          setFormError(error ?? "创建任务失败，请检查配置参数后重试");
          return;
        }
        taskId = task.id;
      }

      if (sessionEpoch !== useAppStore.getState().sessionEpoch) return;
      if (startImmediately) {
        const startError = await startTask(taskId);
        if (sessionEpoch !== useAppStore.getState().sessionEpoch) return;
        if (startError) {
          setPendingStartTaskId(taskId);
          setFormError(`任务已保存。${startError}`);
          return;
        }
      }
      if (startImmediately || pendingStartTaskId) setActiveView("tasks");

      setPendingStartTaskId(null);
      setCustomName(null);
      closeModal();
    } finally {
      setSubmitting(false);
    }
  }

  const busy = taskMutationId !== null || submitting;
  const canSubmit =
    isTauri &&
    loggedIn &&
    !busy &&
    selectedPassengers.length > 0 &&
    selectedSeats.length > 0 &&
    activeDates.length > 0;

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/45 backdrop-blur-[2px] p-4"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) dismiss();
      }}
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-label={pendingStartTaskId ? "编辑已保存的任务" : "创建抢票任务"}
        aria-busy={submitting}
        inert={submitting}
        className="popover-surface max-w-2xl w-[92vw] max-h-[88vh] overflow-y-auto p-5 flex flex-col gap-4 select-none"
      >
        {/* Header */}
        <div className="flex items-start justify-between gap-3 border-b border-border pb-3">
          <div>
            <h2 className="text-[15px] font-semibold text-foreground">
              {pendingStartTaskId ? "编辑已保存的任务" : "新建抢票任务"}
            </h2>
            <p className="text-[11.5px] text-muted-foreground mt-0.5">
              查询区间：
              <strong className="text-foreground font-medium">
                {fromStation.name} → {toStation.name}
              </strong>{" "}
              · {purposeCode === "Adult" ? "成人票" : "学生票"}
            </p>
          </div>
          <button
            type="button"
            onClick={dismiss}
            className="rounded-lg p-1 text-muted-foreground hover:bg-muted hover:text-foreground transition-colors cursor-pointer"
            aria-label="关闭弹窗"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        {/* Section 1: Task Name, Target Trains & Dates */}
        <div className="flex flex-col gap-3">
          <div className="grid grid-cols-1 sm:grid-cols-[1fr_auto] gap-2.5 items-center">
            <label className="flex flex-col gap-1">
              <span className="text-[11.5px] font-medium text-foreground">
                任务名称
              </span>
              <Input
                value={taskName}
                onChange={(e) => setCustomName(e.target.value)}
                placeholder={defaultTaskName}
                className="h-8 text-xs"
              />
            </label>
            <div className="flex flex-col gap-1">
              <span className="text-[11.5px] font-medium text-muted-foreground">
                查询车站
              </span>
              <Badge variant="outline" className="h-8 px-3 text-xs">
                {fromStation.name} ({fromStation.telecode}) → {toStation.name} (
                {toStation.telecode})
              </Badge>
            </div>
          </div>

          {/* Target Trains */}
          <div className="flex flex-col gap-1.5">
            <div className="flex items-center gap-2">
              <span className="text-[11.5px] font-medium text-foreground">
                目标车次与乘车区间（适用于全部日期）
              </span>
              {referenceSourceDate && selectedEntries.length > 0 ? (
                <span className="inline-flex items-center gap-1 rounded bg-sky-500/12 px-1.5 py-0.5 text-[10.5px] font-medium text-sky-700 dark:text-sky-300">
                  <Info className="h-3 w-3" />
                  <span>来自 {referenceSourceDate} 参考时刻表</span>
                </span>
              ) : null}
            </div>
            <div className="flex flex-wrap items-center gap-1.5">
              {selectedEntries.length === 0 ? (
                <Badge variant="secondary" className="text-[11px] py-1 px-2.5">
                  不限车次（仅限 {fromStation.name} → {toStation.name}）
                </Badge>
              ) : (
                selectedEntries.map(([key, train]) => (
                  <span
                    key={key}
                    className="inline-flex items-center gap-1.5 rounded-md bg-primary/10 px-2 py-1 font-mono text-[11px] font-semibold text-primary ring-1 ring-inset ring-primary/25 dark:text-blue-300"
                  >
                    <span>{trainRouteLabel(train)}</span>
                    <span className="text-[10px] font-normal text-muted-foreground">
                      {train.start_time}
                    </span>
                    <button
                      type="button"
                      onClick={() => removeTrainSelection(key)}
                      className="text-muted-foreground hover:text-destructive cursor-pointer"
                      aria-label={`移除车次 ${trainRouteLabel(train)}`}
                    >
                      <X className="h-3 w-3" />
                    </button>
                  </span>
                ))
              )}
            </div>
          </div>

          {/* Travel Dates */}
          <div className="flex flex-col gap-1.5">
            <span className="text-[11.5px] font-medium text-foreground">
              出发日期（可多选备选日期）
            </span>
            <div className="flex flex-wrap items-center gap-1.5">
              {activeDates.map((d) => (
                <span
                  key={d}
                  className="inline-flex items-center gap-1.5 rounded-md bg-surface-subtle px-2.5 py-1 font-mono text-[11.5px] tabular-nums ring-1 ring-inset ring-border"
                >
                  {d}
                  {d !== trainDate ? (
                    <button
                      type="button"
                      onClick={() => handleRemoveDate(d)}
                      className="text-muted-foreground hover:text-destructive cursor-pointer"
                      aria-label={`移除日期 ${d}`}
                    >
                      <X className="h-3 w-3" />
                    </button>
                  ) : null}
                </span>
              ))}

              <div className="inline-flex items-center gap-1.5">
                <DatePickerPopover
                  value={pendingDateInput}
                  onChange={setPendingDateInput}
                  minDate={minDate}
                  triggerClassName="h-7 px-2 text-[11px]"
                />
                <Button
                  variant="outline"
                  size="xs"
                  onClick={handleAddExtraDate}
                  disabled={
                    !pendingDateInput ||
                    pendingDateInput < minDate ||
                    activeDates.includes(pendingDateInput)
                  }
                  className="h-7 px-2"
                >
                  <CalendarPlus className="h-3.5 w-3.5" />
                  <span>添加日期</span>
                </Button>
              </div>
            </div>
          </div>

          {hasBeyondPresaleDate || referenceSourceDate ? (
            <div className="flex items-start gap-2 rounded-lg border border-sky-500/25 bg-sky-500/[0.07] px-3 py-2 text-[11.5px] leading-relaxed text-sky-900 dark:border-sky-400/25 dark:bg-sky-500/12 dark:text-sky-200">
              <Info className="mt-0.5 h-3.5 w-3.5 shrink-0 text-sky-600 dark:text-sky-400" />
              <span>
                当前包含未开售日期：12306 尚无当日排班，使用「出发时段 + 车型」范围匹配可自动覆盖春运临时调图与加开临客；同一账号任意任务锁票后，其余任务将自动暂停以防重复下单。
              </span>
            </div>
          ) : null}

          {/* Departure Time Window & Train Types (Pre-booking / Spring Festival Support) */}
          {showTimeWindowSection ? (
            <div className="flex flex-col gap-2 rounded-lg bg-surface-subtle/70 p-3 ring-1 ring-inset ring-border">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <span className="text-[11.5px] font-medium text-foreground">
                  出发时段与车型范围（支持未放票预抢购 / 临客匹配）
                </span>
                <span className="text-[10.5px] text-muted-foreground">
                  留空表示全天与全车型均可
                </span>
              </div>

              <div className="flex flex-wrap items-center gap-1.5">
                {TIME_RANGE_PRESETS.map((preset) => {
                  const active =
                    departureTimeStart === preset.start &&
                    departureTimeEnd === preset.end;
                  return (
                    <button
                      key={preset.label}
                      type="button"
                      onClick={() => {
                        setDepartureTimeStart(preset.start);
                        setDepartureTimeEnd(preset.end);
                      }}
                      className={cn(
                        "rounded-md px-2 py-1 text-[11px] font-medium transition-colors cursor-pointer",
                        active
                          ? "bg-primary/12 text-primary ring-1 ring-inset ring-primary/35 dark:bg-primary/20 dark:text-blue-300"
                          : "bg-card text-muted-foreground ring-1 ring-inset ring-border hover:text-foreground",
                      )}
                    >
                      {preset.label}
                    </button>
                  );
                })}

                <div className="flex items-center gap-1 ml-auto">
                  <Input
                    type="text"
                    maxLength={5}
                    value={departureTimeStart}
                    onChange={(e) => setDepartureTimeStart(e.target.value)}
                    onBlur={() =>
                      normalizeTimeField(
                        departureTimeStart,
                        setDepartureTimeStart,
                      )
                    }
                    placeholder="00:00"
                    aria-label="出发时段开始"
                    className="h-7 w-[68px] px-2 text-center font-mono text-[11px] tabular-nums"
                  />
                  <span className="text-[11px] text-muted-foreground">–</span>
                  <Input
                    type="text"
                    maxLength={5}
                    value={departureTimeEnd}
                    onChange={(e) => setDepartureTimeEnd(e.target.value)}
                    onBlur={() =>
                      normalizeTimeField(departureTimeEnd, setDepartureTimeEnd)
                    }
                    placeholder="23:59"
                    aria-label="出发时段结束"
                    className="h-7 w-[68px] px-2 text-center font-mono text-[11px] tabular-nums"
                  />
                </div>
              </div>

              <div className="flex flex-wrap items-center gap-1.5">
                <span className="text-[11px] text-muted-foreground mr-0.5">
                  车型限制:
                </span>
                {PRESALE_TRAIN_TYPES.map((opt) => {
                  const active = selectedTrainTypes.includes(opt.id);
                  return (
                    <button
                      key={opt.id}
                      type="button"
                      onClick={() => toggleTaskTrainType(opt.id)}
                      className={cn(
                        "inline-flex h-6.5 items-center gap-1 rounded-md px-2 text-[11px] font-medium transition-colors cursor-pointer",
                        active
                          ? "bg-primary/12 text-primary ring-1 ring-inset ring-primary/35 dark:bg-primary/20 dark:text-blue-300"
                          : "bg-card text-muted-foreground ring-1 ring-inset ring-border hover:text-foreground",
                      )}
                    >
                      <span
                        className={cn("h-1.5 w-1.5 rounded-full", opt.dotClass)}
                      />
                      <span>{opt.label}</span>
                    </button>
                  );
                })}
                {selectedTrainTypes.length === 0 ? (
                  <span className="text-[10.5px] text-muted-foreground ml-1">
                    （未选 = 不限车型）
                  </span>
                ) : null}
              </div>

              {selectedEntries.length > 0 ? (
                <div className="flex flex-wrap items-center justify-between gap-2 border-t border-border/60 pt-2">
                  <div className="flex flex-wrap items-center gap-1.5">
                    <Switch
                      checked={fallbackToTimeWindow}
                      onCheckedChange={setFallbackToTimeWindow}
                      label="指定车次无票或调图时，改抢时段内其他车次"
                    />
                    <span className="text-[11px] text-muted-foreground">
                      仅限 {fromStation.name} → {toStation.name}
                    </span>
                  </div>
                  {fallbackToTimeWindow ? (
                    <div className="flex items-center gap-1.5">
                      <Button
                        type="button"
                        variant="outline"
                        size="xs"
                        onClick={() => applyReferenceTimeWindow(60)}
                        className="h-6 px-2 text-[10.5px]"
                      >
                        参考车次前后 ±1 小时
                      </Button>
                      <Button
                        type="button"
                        variant="outline"
                        size="xs"
                        onClick={() => applyReferenceTimeWindow(120)}
                        className="h-6 px-2 text-[10.5px]"
                      >
                        ±2 小时
                      </Button>
                    </div>
                  ) : null}
                </div>
              ) : null}
            </div>
          ) : null}
        </div>

        {/* Section 2: Passengers */}
        <div className="flex flex-col gap-1.5 rounded-lg bg-surface-subtle/70 p-3 ring-1 ring-inset ring-border">
          <div className="flex items-center justify-between gap-2">
            <span className="text-[11.5px] font-medium text-foreground">
              乘车人（最多 {MAX_PASSENGERS} 人 · 已选 {selectedPassengers.length}{" "}
              人）
            </span>
            <button
              type="button"
              onClick={() => void fetchPassengers()}
              disabled={!isTauri || !loggedIn || passengersLoading}
              className="inline-flex items-center gap-1 text-[11px] font-medium text-primary hover:underline cursor-pointer disabled:opacity-45"
            >
              {passengersLoading ? (
                <Loader2 className="h-3 w-3 animate-spin" />
              ) : (
                <RefreshCw className="h-3 w-3" />
              )}
              <span>刷新乘车人</span>
            </button>
          </div>

          {maintenanceNotice ? (
            <div className="flex items-start gap-2 rounded-md border border-amber-500/30 bg-amber-500/[0.08] px-2.5 py-1.5 text-[11px] leading-relaxed text-amber-900 dark:border-amber-400/30 dark:bg-amber-500/12 dark:text-amber-200">
              <AlertTriangle className="mt-0.5 h-3.5 w-3.5 shrink-0 text-amber-600 dark:text-amber-400" />
              <span>
                12306 当前夜间维护中，可使用已缓存乘车人预配置定时任务，维护结束后将自动刷新凭据
              </span>
            </div>
          ) : null}

          {passengers.length === 0 ? (
            <div className="flex items-center justify-between gap-2 py-1 text-[11.5px] text-muted-foreground">
              <span>
                {loggedIn
                  ? "暂未拉取到乘车人列表，请点击右上角「刷新乘车人」获取。"
                  : "请先在顶部栏登录 12306 账号，再拉取您的常用乘车人。"}
              </span>
              {loggedIn ? (
                <Button
                  variant="outline"
                  size="xs"
                  onClick={() => void fetchPassengers()}
                  disabled={!isTauri || !loggedIn || passengersLoading}
                >
                  <Users className="h-3 w-3" />
                  <span>立即拉取</span>
                </Button>
              ) : null}
            </div>
          ) : (
            <div className="flex flex-wrap gap-1.5">
              {passengers.map((p) => {
                const checked = selectedPassengerKeys.includes(p.id_key);
                const disabled =
                  !checked && selectedPassengerKeys.length >= MAX_PASSENGERS;
                return (
                  <button
                    key={p.id_key}
                    type="button"
                    disabled={disabled}
                    onClick={() => togglePassenger(p.id_key)}
                    className={cn(
                      "inline-flex h-7 items-center gap-1.5 rounded-md px-2.5 text-[11.5px] transition-colors cursor-pointer",
                      "disabled:opacity-40 disabled:cursor-not-allowed",
                      checked
                        ? "bg-primary/12 text-primary font-medium ring-1 ring-inset ring-primary/35 dark:bg-primary/20 dark:text-blue-300"
                        : "bg-card text-foreground ring-1 ring-inset ring-border hover:bg-muted/70",
                    )}
                  >
                    {checked ? <Check className="h-3 w-3" /> : null}
                    <span>{p.name}</span>
                    <span className="font-mono text-[10px] text-muted-foreground">
                      ({p.id_no_masked})
                    </span>
                  </button>
                );
              })}
            </div>
          )}
        </div>

        {/* Section 3: Seat Priorities */}
        <div className="flex flex-col gap-1.5">
          <span className="text-[11.5px] font-medium text-foreground">
            席别优先级（按勾选先后依次尝试）
          </span>
          <div className="flex flex-wrap gap-1.5">
            {SEAT_TYPE_ORDER.map((seatType) => {
              const meta = SEAT_META[seatType];
              const orderIdx = selectedSeats.indexOf(seatType);
              const checked = orderIdx !== -1;
              return (
                <button
                  key={seatType}
                  type="button"
                  onClick={() => toggleSeat(seatType)}
                  className={cn(
                    "inline-flex h-7 items-center gap-1.5 rounded-md px-2.5 text-[11.5px] font-medium transition-colors cursor-pointer",
                    checked
                      ? "bg-primary/12 text-primary ring-1 ring-inset ring-primary/35 dark:bg-primary/20 dark:text-blue-300"
                      : "bg-card text-muted-foreground ring-1 ring-inset ring-border hover:text-foreground",
                  )}
                >
                  {checked ? (
                    <span className="inline-flex h-4 w-4 items-center justify-center rounded-full bg-primary text-[10px] font-mono text-white">
                      {orderIdx + 1}
                    </span>
                  ) : null}
                  <span>{meta.zh}</span>
                </button>
              );
            })}
          </div>
        </div>

        {/* Section 4: Common Options */}
        <div className="flex flex-col gap-2.5 rounded-lg bg-surface-subtle/70 p-3 ring-1 ring-inset ring-border">
          <div className="text-[11.5px] font-medium text-foreground">
            常用设置
          </div>

          <div className="flex flex-wrap items-center gap-x-5 gap-y-2">
            <Switch
              checked={waitlistEnabled}
              onCheckedChange={setWaitlistEnabled}
              label="无票时自动转候补"
            />
            <Switch
              checked={watchNewTrains}
              onCheckedChange={(checked) => {
                setWatchNewTrains(checked);
                if (checked) {
                  setAutoEnrollNewTrains(true);
                }
              }}
              label="监控增开列车（临客）"
            />
            <Switch
              checked={rejectNoSeat}
              onCheckedChange={setRejectNoSeat}
              label="无座不提交"
            />
            <Switch
              checked={quietCarriage}
              onCheckedChange={setQuietCarriage}
              label="优先静音车厢"
            />
          </div>

          {watchNewTrains ? (
            <div className="flex flex-wrap items-center justify-between gap-2 rounded-md bg-card px-2.5 py-2 ring-1 ring-inset ring-border text-[11px]">
              <Switch
                checked={autoEnrollNewTrains}
                onCheckedChange={setAutoEnrollNewTrains}
                label="发现新临客自动纳入抢票"
              />
              <span className="text-[10.5px] text-muted-foreground">
                新临客仅匹配查询区间 {fromStation.name} → {toStation.name}
              </span>
            </div>
          ) : null}

          {/* Waitlist Sub-options */}
          {waitlistEnabled ? (
            <div className="flex flex-col gap-2 rounded-md bg-card p-2.5 ring-1 ring-inset ring-border text-[11px]">
              <div className="flex flex-wrap items-center gap-2.5">
                <div className="flex items-center gap-1.5">
                  <span className="text-muted-foreground">候补策略</span>
                  <select
                    value={waitlistCoord}
                    onChange={(e) =>
                      setWaitlistCoord(
                        e.target.value as NormalWaitlistCoordination,
                      )
                    }
                    className="h-6.5 rounded border border-input bg-card px-2 text-[11px] text-foreground outline-none"
                  >
                    <option value="NormalFirstFallbackWaitlist">
                      优先普通票，无票转候补
                    </option>
                    <option value="WaitlistOnly">仅候补</option>
                  </select>
                </div>

                <div className="flex items-center gap-1.5">
                  <span className="text-muted-foreground">预付款上限(元)</span>
                  <Input
                    type="text"
                    inputMode="numeric"
                    value={maxPrepayStr}
                    placeholder="不限"
                    onChange={(e) => setMaxPrepayStr(e.target.value)}
                    aria-label="候补预付款上限"
                    className="h-6.5 w-20 px-2 font-mono text-[11px] tabular-nums"
                  />
                </div>

                <Switch
                  checked={acceptNewTrain}
                  onCheckedChange={setAcceptNewTrain}
                  label="接受新增列车"
                />
              </div>

              <div className="flex flex-wrap items-center gap-2 border-t border-border/60 pt-2">
                <span className="text-muted-foreground">截止兑现时间</span>
                <div className="inline-flex items-center gap-1">
                  {WAITLIST_DEADLINE_PRESETS.map((preset) => {
                    const active = waitlistDeadlineStr.trim() === String(preset.mins);
                    return (
                      <button
                        key={preset.mins}
                        type="button"
                        onClick={() => setWaitlistDeadlineStr(String(preset.mins))}
                        className={cn(
                          "rounded px-1.5 py-0.5 text-[10.5px] font-medium transition-colors cursor-pointer",
                          active
                            ? "bg-primary/12 text-primary ring-1 ring-inset ring-primary/30"
                            : "bg-surface-subtle text-muted-foreground hover:text-foreground",
                        )}
                      >
                        {preset.label}
                      </button>
                    );
                  })}
                </div>
                <div className="inline-flex items-center gap-1 ml-auto">
                  <Input
                    type="text"
                    inputMode="numeric"
                    value={waitlistDeadlineStr}
                    onChange={(e) => setWaitlistDeadlineStr(e.target.value)}
                    aria-label="截止兑现时间（分钟）"
                    className="h-6.5 w-16 px-2 text-center font-mono text-[11px] tabular-nums"
                  />
                  <span className="text-[10.5px] text-muted-foreground">
                    分钟
                  </span>
                </div>
              </div>

              {waitlistDiagnosis.totalChecked > 0 &&
              waitlistDiagnosis.eligibleCount === 0 ? (
                <div
                  role="status"
                  className="flex items-start gap-1.5 rounded bg-amber-500/12 px-2 py-1.5 text-[10.5px] leading-relaxed text-amber-900 ring-1 ring-inset ring-amber-500/30 dark:bg-amber-500/15 dark:text-amber-200"
                >
                  <AlertTriangle className="mt-0.5 h-3 w-3 shrink-0 text-amber-600 dark:text-amber-400" />
                  <span>
                    当前所选车次/席别暂不满足 12306 候补条件，启动后会继续余票监控，待满足条件时自动转候补：
                    {waitlistDiagnosis.blockers.slice(0, 3).join("；")}
                  </span>
                </div>
              ) : null}

              <div className="flex items-start gap-1.5 rounded bg-sky-500/[0.06] px-2 py-1.5 text-[10.5px] leading-relaxed text-sky-800 dark:bg-sky-500/10 dark:text-sky-200">
                <Info className="mt-0.5 h-3 w-3 shrink-0 text-sky-600 dark:text-sky-400" />
                <span>
                  自动将本任务内满足 12306 候补资格（开放候补且席别未被限流）的日期、车次与席别打包为单笔官方候补（最多
                  60 组合 / 3 个日期）；开启「接受新增列车」可享加开临客优先配售。
                </span>
              </div>
            </div>
          ) : null}

          {/* Polling Speed Presets */}
          <div className="flex flex-wrap items-center gap-2">
            <span className="text-[11px] text-muted-foreground">刷票频率</span>
            <div className="inline-flex h-7 items-center rounded-md border border-border bg-card p-0.5">
              {POLL_PRESETS.map((preset) => {
                const active = pollIntervalStr.trim() === String(preset.ms);
                return (
                  <button
                    key={preset.ms}
                    type="button"
                    onClick={() => setPollIntervalStr(String(preset.ms))}
                    className={cn(
                      "h-5.5 rounded px-2 text-[11px] font-medium transition-colors cursor-pointer",
                      active
                        ? "bg-primary/12 text-primary"
                        : "text-muted-foreground hover:text-foreground",
                    )}
                  >
                    {preset.label}
                  </button>
                );
              })}
            </div>
            <Input
              type="text"
              inputMode="numeric"
              value={pollIntervalStr}
              onChange={(e) => setPollIntervalStr(e.target.value)}
              className="h-7 w-20 px-2 font-mono text-[11px] tabular-nums"
              aria-label="自定义刷票间隔毫秒"
            />
            <span className="text-[10.5px] text-muted-foreground">ms</span>
          </div>

          {/* Scheduled Sale Start & Seat Letters */}
          <div className="flex flex-col gap-2">
            <div
              className={cn(
                "flex flex-wrap items-center gap-x-3 gap-y-2 rounded-md transition-colors",
                hasBeyondPresaleDate &&
                  "border border-sky-500/30 bg-sky-500/[0.06] px-2.5 py-2 dark:border-sky-400/30 dark:bg-sky-500/[0.09]",
              )}
            >
              <Switch
                checked={saleStartEnabled}
                onCheckedChange={setSaleStartEnabled}
                label="定时起售"
              />
              {saleStartEnabled ? (
                <div className="min-w-[230px] flex-1 max-w-[280px]">
                  <DateTimePickerPopover
                    value={saleStartLocal}
                    onChange={(nextVal) => {
                      setSaleStartLocal(nextVal);
                      setAutoFilledSaleStart(false);
                    }}
                    minDate={minDate}
                    triggerClassName="h-7 text-[11px]"
                  />
                </div>
              ) : null}
              {autoFilledSaleStart && saleStartEnabled ? (
                <span className="text-[11px] text-sky-700 dark:text-sky-300">
                  已根据所选车次自动填入起售时间
                </span>
              ) : hasBeyondPresaleDate ? (
                <span className="text-[11px] text-sky-700 dark:text-sky-300">
                  含未开售日期，已自动开启定时起售，请设定目标日期开售时刻
                </span>
              ) : null}
            </div>

            <div className="flex items-center gap-1.5">
              <span className="text-[11px] text-muted-foreground">选座偏好</span>
              {SEAT_LETTERS.map((letter) => {
                const active = chooseSeats.includes(letter);
                return (
                  <button
                    key={letter}
                    type="button"
                    onClick={() => toggleSeatLetter(letter)}
                    className={cn(
                      "h-6 w-6 rounded-md font-mono text-[11px] font-semibold transition-colors cursor-pointer",
                      active
                        ? "bg-primary text-white"
                        : "bg-card text-muted-foreground ring-1 ring-inset ring-border hover:text-foreground",
                    )}
                  >
                    {letter}
                  </button>
                );
              })}
            </div>
          </div>
        </div>

        {/* Section 5: Collapsible Advanced Strategies (Closed by default) */}
        <details className="group rounded-lg bg-surface-subtle/50 ring-1 ring-inset ring-border px-3 py-2">
          <summary className="flex items-center gap-1.5 text-[11.5px] font-medium text-muted-foreground hover:text-foreground cursor-pointer list-none">
            <ChevronRight className="h-3.5 w-3.5 transition-transform group-open:rotate-90" />
            <span>高级策略（买长乘短 / 部分提交 / 同行程互斥分组）</span>
          </summary>

          <div className="mt-3 flex flex-col gap-3 border-t border-border/60 pt-3">
            {/* Partial Submit */}
            <div className="flex flex-wrap items-center gap-3">
              <Switch
                checked={partialEnabled}
                onCheckedChange={setPartialEnabled}
                label="余票不足时部分提交"
              />
              {partialEnabled ? (
                <div className="flex items-center gap-1.5 text-[11px]">
                  <span className="text-muted-foreground">最少提交人数</span>
                  <Input
                    type="text"
                    inputMode="numeric"
                    value={partialMinPassengersStr}
                    onChange={(e) => setPartialMinPassengersStr(e.target.value)}
                    aria-label="部分提交最少人数"
                    className="h-6.5 w-14 text-center font-mono text-[11px]"
                  />
                </div>
              ) : null}
            </div>

            {/* Same-Trip Mutex Group */}
            <div className="flex flex-wrap items-center gap-2">
              <span className="text-[11px] font-medium text-foreground">
                同行程互斥分组
              </span>
              <select
                value={selectedGroupId}
                onChange={(e) => setSelectedGroupId(e.target.value)}
                className="h-6.5 rounded border border-input bg-card px-2 text-[11px] text-foreground outline-none"
              >
                <option value="">独立行程（不分组）</option>
                {alternativeGroups.map((g) => (
                  <option key={g.id} value={g.id}>
                    {g.name}
                  </option>
                ))}
              </select>
              <div className="inline-flex items-center gap-1">
                <Input
                  value={newGroupName}
                  onChange={(e) => setNewGroupName(e.target.value)}
                  placeholder="新建分组名"
                  className="h-6.5 w-32 text-[11px]"
                />
                <Button
                  variant="outline"
                  size="xs"
                  onClick={() => void handleQuickCreateGroup()}
                  disabled={
                    !isTauri || groupMutationBusy || !newGroupName.trim()
                  }
                  className="h-6.5 px-2"
                >
                  <Plus className="h-3 w-3" />
                  <span>新建</span>
                </Button>
              </div>
            </div>

            {/* Multi-Station (Buy-Long-Ride-Short) */}
            <div className="flex flex-col gap-2">
              <div className="flex flex-wrap items-center gap-3">
                <Switch
                  checked={multiStationEnabled}
                  onCheckedChange={setMultiStationEnabled}
                  label="启用买长乘短（多站扩展）"
                />
                {multiStationEnabled ? (
                  <div className="flex items-center gap-1.5 text-[11px]">
                    <span className="text-muted-foreground">最大加价上限(元)</span>
                    <Input
                      type="text"
                      inputMode="numeric"
                      value={multiMaxExtraStr}
                      placeholder="不限"
                      onChange={(e) => setMultiMaxExtraStr(e.target.value)}
                      aria-label="买长乘短最大加价上限"
                      className="h-6.5 w-18 px-2 font-mono text-[11px]"
                    />
                  </div>
                ) : null}
              </div>

              {multiStationEnabled ? (
                <div className="flex flex-col gap-2 rounded-md bg-card p-2.5 ring-1 ring-inset ring-border">
                  {firstSelectedTrain ? (
                    <div className="flex flex-col gap-1.5 border-b border-border/60 pb-2">
                      <div className="flex flex-wrap items-center justify-between gap-2">
                        <span className="text-[11px] text-muted-foreground">
                          参考{" "}
                          <span className="font-mono font-semibold text-foreground">
                            {trainRouteLabel(firstSelectedTrain)}
                          </span>{" "}
                          经停站自动推荐相邻跨站区间
                        </span>
                        <Button
                          type="button"
                          variant="outline"
                          size="xs"
                          disabled={!isTauri || stopsLoading}
                          onClick={() => void handleDiscoverStops()}
                          className="h-6.5 px-2.5"
                        >
                          {stopsLoading ? (
                            <Loader2 className="h-3 w-3 animate-spin" />
                          ) : (
                            <Search className="h-3 w-3" />
                          )}
                          <span>查经停站 · 一键推荐跨站</span>
                        </Button>
                      </div>

                      {stopsError ? (
                        <div className="text-[11px] text-rose-600 dark:text-rose-400">
                          {stopsError}
                        </div>
                      ) : null}

                      {stopMeta.suggestions.length > 0 ? (
                        <div className="flex flex-wrap gap-1.5">
                          {stopMeta.suggestions.map((item) => {
                            const added = isCandidateAdded(item.candidate);
                            return (
                              <button
                                key={`${item.candidate.from_station}-${item.candidate.to_station}-${item.candidate.boarding_date_offset_days}`}
                                type="button"
                                disabled={added}
                                onClick={() =>
                                  handleAddSuggestedCandidate(item.candidate)
                                }
                                className={cn(
                                  "inline-flex items-center gap-1 rounded px-2 py-0.5 text-[10.5px] font-medium transition-colors",
                                  added
                                    ? "bg-emerald-500/12 text-emerald-700 ring-1 ring-inset ring-emerald-500/25 cursor-default dark:text-emerald-300"
                                    : "bg-primary/10 text-primary ring-1 ring-inset ring-primary/25 hover:bg-primary/15 cursor-pointer dark:text-blue-300",
                                )}
                              >
                                {added ? (
                                  <Check className="h-2.5 w-2.5" />
                                ) : (
                                  <Plus className="h-2.5 w-2.5" />
                                )}
                                <span>{item.label}</span>
                                {added ? (
                                  <span className="opacity-80">(已添加)</span>
                                ) : null}
                              </button>
                            );
                          })}
                        </div>
                      ) : null}

                      {discoveredStops.length > 0 && stopMeta.suggestions.length === 0 && (
                        <span className="text-[11px] text-muted-foreground">
                          未找到能确认站序的相邻扩展区间
                        </span>
                      )}
                      {discoveredStops.length > 0 ? (
                        <details className="group/stops">
                          <summary className="inline-flex items-center gap-1 text-[10.5px] text-muted-foreground hover:text-foreground cursor-pointer list-none">
                            <ChevronRight className="h-3 w-3 transition-transform group-open/stops:rotate-90" />
                            <span>
                              查看全程 {discoveredStops.length} 站经停时刻
                            </span>
                          </summary>
                          <div className="mt-1.5 flex max-h-28 flex-wrap gap-1 overflow-y-auto rounded bg-surface-subtle/80 p-1.5 text-[10px] font-mono">
                            {discoveredStops.map((stop, idx) => {
                              const isBoarding = idx === stopMeta.boardingIdx;
                              const isAlighting = idx === stopMeta.alightingIdx;
                              return (
                                <span
                                  key={`${stop.station_no}-${stop.station_name}`}
                                  className={cn(
                                    "rounded px-1.5 py-0.5 ring-1 ring-inset",
                                    isBoarding || isAlighting
                                      ? "bg-primary/12 text-primary ring-primary/35 font-semibold"
                                      : "bg-card text-muted-foreground ring-border",
                                  )}
                                >
                                  {stop.station_no}.{stop.station_name}(
                                  {stop.start_time || stop.arrive_time})
                                </span>
                              );
                            })}
                          </div>
                        </details>
                      ) : null}
                    </div>
                  ) : null}

                  <div className="flex flex-wrap items-center gap-1.5">
                    <StationAutocomplete
                      label="延伸发"
                      value={extFrom}
                      onChange={setExtFrom}
                    />
                    <StationAutocomplete
                      label="延伸到"
                      value={extTo}
                      onChange={setExtTo}
                    />
                    <div className="flex items-center gap-1 text-[10.5px]">
                      <span className="text-muted-foreground">加价</span>
                      <Input
                        type="text"
                        inputMode="numeric"
                        value={extCostStr}
                        onChange={(e) => setExtCostStr(e.target.value)}
                        aria-label="买长乘短加价"
                        className="h-6 w-14 px-1.5 font-mono text-[10.5px]"
                      />
                    </div>
                    <select
                      value={String(extOffset)}
                      onChange={(e) =>
                        setExtOffset(Number.parseInt(e.target.value, 10) || 0)
                      }
                      className="h-6 rounded border border-input bg-card px-1.5 font-mono text-[10.5px] text-foreground outline-none"
                    >
                      <option value="-1">跨夜 -1天</option>
                      <option value="0">当日 0天</option>
                      <option value="1">次日 +1天</option>
                    </select>
                    <Button
                      variant="outline"
                      size="xs"
                      onClick={handleAddExtension}
                      className="h-6 px-2 ml-auto"
                    >
                      <Plus className="h-3 w-3" />
                      <span>添加候选</span>
                    </Button>
                  </div>

                  {extensions.length > 0 ? (
                    <div className="flex flex-wrap gap-1.5">
                      {extensions.map((ext, idx) => (
                        <span
                          key={`${ext.from_station}-${ext.to_station}-${idx}`}
                          className="inline-flex items-center gap-1.5 rounded bg-surface-subtle px-2 py-0.5 text-[10.5px] ring-1 ring-inset ring-border"
                        >
                          <span>
                            {ext.from_station_name}({ext.from_station})→
                            {ext.to_station_name}({ext.to_station})
                          </span>
                          {ext.extra_cost_yuan !== null ? (
                            <span className="font-mono text-amber-700 dark:text-amber-300">
                              +¥{ext.extra_cost_yuan}
                            </span>
                          ) : null}
                          {ext.boarding_date_offset_days !== 0 ? (
                            <span className="font-mono text-indigo-600 dark:text-indigo-300">
                              {ext.boarding_date_offset_days > 0 ? "+" : ""}
                              {ext.boarding_date_offset_days}天
                            </span>
                          ) : null}
                          <button
                            type="button"
                            onClick={() =>
                              setExtensions((prev) =>
                                prev.filter((_, i) => i !== idx),
                              )
                            }
                            className="text-muted-foreground hover:text-destructive cursor-pointer"
                          >
                            <X className="h-3 w-3" />
                          </button>
                        </span>
                      ))}
                    </div>
                  ) : null}
                </div>
              ) : null}
            </div>
          </div>
        </details>

        {multiStationEnabled && extensions.length > 0 && (
          <p className="text-[11px] text-amber-700 dark:text-amber-300">
            买长乘短候选（经停站校验通过后尝试）：
            {extensions.map((ext) => `${ext.from_station_name} → ${ext.to_station_name}`).join("、")}
          </p>
        )}

        {/* Inline Error Banner */}
        {formError ? (
          <div
            role="alert"
            className="flex items-start gap-2 rounded-lg border border-rose-500/35 bg-rose-500/10 px-3 py-2 text-xs text-rose-700 dark:text-rose-300"
          >
            <AlertCircle className="mt-0.5 h-3.5 w-3.5 shrink-0" />
            <span className="min-w-0 flex-1 break-words">{formError}</span>
          </div>
        ) : null}

        {/* Footer */}
        <div className="flex flex-wrap items-center justify-between gap-2 border-t border-border pt-3">
          <span className="text-[11px] text-muted-foreground">
            {selectedPassengers.length === 0
              ? "请选择至少 1 位乘车人后创建"
              : selectedSeats.length === 0
                ? "请选择至少 1 种席别"
                : `已就绪：${selectedPassengers.length} 位乘车人 · ${selectedSeats.length} 种席别`}
          </span>

          <div className="flex flex-wrap items-center gap-2">
            <Button variant="ghost" size="sm" onClick={dismiss}>
              {pendingStartTaskId ? "放弃修改，查看任务" : "取消"}
            </Button>
            <Button
              variant="outline"
              size="sm"
              disabled={!canSubmit}
              onClick={() => void submitTask(false)}
            >
              <Save className="h-3.5 w-3.5" />
              <span>{pendingStartTaskId ? "保存修改" : "创建并保存任务"}</span>
            </Button>
            <Button
              variant="default"
              size="sm"
              disabled={!canSubmit}
              onClick={() => void submitTask(true)}
            >
              {busy ? (
                <Loader2 className="h-3.5 w-3.5 animate-spin" />
              ) : (
                <Play className="h-3.5 w-3.5" />
              )}
              <span>{pendingStartTaskId ? "保存并重试启动" : "创建并立即开抢"}</span>
            </Button>
          </div>
        </div>
      </div>
    </div>
  );
}
