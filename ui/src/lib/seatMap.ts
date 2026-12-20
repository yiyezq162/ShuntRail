import type {
  SeatAvailability,
  SeatInventory,
  SeatType,
  TrainTicket,
} from "../bindings";

export interface SeatMeta {
  zh: string;
  shortZh: string;
  field: keyof SeatInventory;
}

export const SEAT_META: Record<SeatType, SeatMeta> = {
  BusinessClass: { zh: "商务座", shortZh: "商务", field: "business_class" },
  PremierClass: { zh: "特等座", shortZh: "特等", field: "premier_class" },
  FirstClass: { zh: "一等座", shortZh: "一等", field: "first_class" },
  SecondClass: { zh: "二等座", shortZh: "二等", field: "second_class" },
  DeluxeSoftSleeper: {
    zh: "高级软卧",
    shortZh: "高软",
    field: "deluxe_soft_sleeper",
  },
  SoftSleeper: { zh: "软卧", shortZh: "软卧", field: "soft_sleeper" },
  FirstClassSleeper: {
    zh: "一等卧",
    shortZh: "一等卧",
    field: "first_class_sleeper",
  },
  HardSleeper: { zh: "硬卧", shortZh: "硬卧", field: "hard_sleeper" },
  SecondClassSleeper: {
    zh: "二等卧",
    shortZh: "二等卧",
    field: "second_class_sleeper",
  },
  SoftSeat: { zh: "软座", shortZh: "软座", field: "soft_seat" },
  HardSeat: { zh: "硬座", shortZh: "硬座", field: "hard_seat" },
  NoSeat: { zh: "无座", shortZh: "无座", field: "no_seat" },
};

export const SEAT_TYPE_ORDER: ReadonlyArray<SeatType> = [
  "BusinessClass",
  "PremierClass",
  "FirstClass",
  "SecondClass",
  "DeluxeSoftSleeper",
  "SoftSleeper",
  "FirstClassSleeper",
  "HardSleeper",
  "SecondClassSleeper",
  "SoftSeat",
  "HardSeat",
  "NoSeat",
];

export function getSeatMeta(seatType: SeatType | string): SeatMeta | null {
  if (typeof seatType !== "string") return null;
  return (SEAT_META as Record<string, SeatMeta | undefined>)[seatType] ?? null;
}

export function getSeatLabelZh(seatType: SeatType | string): string {
  const meta = getSeatMeta(seatType);
  if (meta) return meta.zh;
  return typeof seatType === "string" && seatType.trim() ? seatType : "未知席别";
}

export function getSeatAvailability(
  seats: SeatInventory | null | undefined,
  seatType: SeatType | string,
): SeatAvailability {
  const meta = getSeatMeta(seatType);
  if (!seats || !meta) return "None";
  return seats[meta.field] ?? "None";
}

export function isSeatAvailable(avail: SeatAvailability): boolean {
  if (avail === "Many") return true;
  if (typeof avail === "object" && avail !== null && "Count" in avail) {
    return typeof avail.Count === "number" && avail.Count > 0;
  }
  return false;
}

export function isSeatWaitlist(avail: SeatAvailability): boolean {
  return avail === "Waitlist";
}

export function isSeatNotOnSale(avail: SeatAvailability): boolean {
  return avail === "NotOnSale";
}

export function trainHasAvailableSeat(train: TrainTicket): boolean {
  if (train.not_on_sale === true) return false;
  return SEAT_TYPE_ORDER.some((seatType) =>
    isSeatAvailable(getSeatAvailability(train.seats, seatType)),
  );
}

export function trainHasWaitlist(train: TrainTicket): boolean {
  if (train.not_on_sale === true) return false;
  const blocked = Array.isArray(train.waitlist_blocked_seats)
    ? train.waitlist_blocked_seats
    : [];
  const supported = Array.isArray(train.supported_seats)
    ? train.supported_seats
    : [];
  if (train.waitlist_eligible === true) {
    return SEAT_TYPE_ORDER.some(
      (seatType) =>
        !blocked.includes(seatType) &&
        (supported.includes(seatType) ||
          isSeatWaitlist(getSeatAvailability(train.seats, seatType))),
    );
  }
  return SEAT_TYPE_ORDER.some(
    (seatType) =>
      !blocked.includes(seatType) &&
      isSeatWaitlist(getSeatAvailability(train.seats, seatType)),
  );
}

export function formatSeatListZh(
  seats: ReadonlyArray<SeatType | string> | null | undefined,
): string {
  if (!Array.isArray(seats) || seats.length === 0) return "--";
  return seats.map((seat) => getSeatLabelZh(seat)).join("、");
}

export function getSeatPrice(
  train: TrainTicket,
  seat: SeatType | string,
): number | null {
  const prices = train.seat_prices;
  const meta = getSeatMeta(seat);
  if (!prices || !meta) return null;
  const value = prices[meta.field];
  return typeof value === "number" && Number.isFinite(value) ? value : null;
}

export function formatPriceYuan(price: number): string {
  if (Math.abs(price - Math.round(price)) < 0.001) {
    return `¥${Math.round(price)}`;
  }
  return `¥${Number(price.toFixed(1))}`;
}
