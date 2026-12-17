import { useEffect, useRef, useState } from "react";
import { Loader2, MapPin } from "lucide-react";
import type { Station } from "../bindings";
import { ipcSearchStations, isTauriRuntime } from "../lib/ipc";
import { cn } from "../lib/utils";

export interface StationAutocompleteProps {
  label: string;
  value: Station;
  onChange: (station: Station) => void;
  className?: string;
}

export function StationAutocomplete({
  label,
  value,
  onChange,
  className,
}: StationAutocompleteProps) {
  const [inputText, setInputText] = useState<string>(value.name);
  const [open, setOpen] = useState<boolean>(false);
  const [results, setResults] = useState<Station[]>([]);
  const [activeIndex, setActiveIndex] = useState<number>(0);
  const [searching, setSearching] = useState<boolean>(false);
  const containerRef = useRef<HTMLDivElement>(null);
  const requestIdRef = useRef<number>(0);

  useEffect(() => {
    setInputText(value.name);
  }, [value.name, value.telecode]);

  useEffect(() => {
    function handleOutside(event: MouseEvent) {
      if (
        containerRef.current &&
        !containerRef.current.contains(event.target as Node)
      ) {
        setOpen(false);
        setInputText(value.name);
      }
    }
    document.addEventListener("mousedown", handleOutside);
    return () => document.removeEventListener("mousedown", handleOutside);
  }, [value.name]);

  useEffect(() => {
    if (!open) return;
    if (!isTauriRuntime()) {
      setResults([]);
      return;
    }

    const query = inputText.trim();
    const reqId = ++requestIdRef.current;
    const timer = window.setTimeout(async () => {
      setSearching(true);
      try {
        const items = await ipcSearchStations(query, 12);
        if (requestIdRef.current === reqId) {
          setResults(items);
          setActiveIndex(0);
        }
      } catch {
        if (requestIdRef.current === reqId) {
          setResults([]);
        }
      } finally {
        if (requestIdRef.current === reqId) {
          setSearching(false);
        }
      }
    }, 80);

    return () => window.clearTimeout(timer);
  }, [inputText, open]);

  function commitSelection(station: Station) {
    onChange(station);
    setInputText(station.name);
    setOpen(false);
  }

  function handleKeyDown(event: React.KeyboardEvent<HTMLInputElement>) {
    if (!open) {
      if (event.key === "ArrowDown") {
        setOpen(true);
      }
      return;
    }

    if (event.key === "ArrowDown") {
      event.preventDefault();
      setActiveIndex((idx) =>
        results.length > 0 ? (idx + 1) % results.length : 0,
      );
    } else if (event.key === "ArrowUp") {
      event.preventDefault();
      setActiveIndex((idx) =>
        results.length > 0 ? (idx - 1 + results.length) % results.length : 0,
      );
    } else if (event.key === "Enter") {
      if (results[activeIndex]) {
        event.preventDefault();
        commitSelection(results[activeIndex]);
      }
    } else if (event.key === "Escape") {
      event.preventDefault();
      setOpen(false);
      setInputText(value.name);
    }
  }

  return (
    <div ref={containerRef} className={cn("relative", className)}>
      <div
        className={cn(
          "flex h-8 items-center gap-1.5 rounded-lg border bg-card px-2.5 transition-all duration-150",
          open
            ? "border-ring ring-2 ring-ring/25"
            : "border-input hover:border-border-strong",
        )}
      >
        <span className="text-[10.5px] font-medium text-muted-foreground whitespace-nowrap select-none">
          {label}
        </span>
        <input
          type="text"
          value={inputText}
          onFocus={(e) => {
            setOpen(true);
            e.currentTarget.select();
          }}
          onChange={(e) => {
            setInputText(e.target.value);
            if (!open) setOpen(true);
          }}
          onKeyDown={handleKeyDown}
          placeholder="站名 / 拼音 / 电码"
          aria-label={label}
          className="w-[82px] bg-transparent text-[12.5px] font-semibold text-foreground outline-none placeholder:font-normal placeholder:text-muted-foreground/60 select-text"
        />
        <span className="shrink-0 rounded bg-muted/90 px-1.5 py-0.5 font-mono text-[10px] font-medium leading-none tracking-tight text-muted-foreground tabular-nums">
          {value.telecode}
        </span>
      </div>

      {open ? (
        <div className="popover-surface absolute left-0 top-full z-50 mt-1.5 w-64 overflow-hidden">
          <div className="flex items-center justify-between border-b border-border bg-surface-subtle/90 px-3 py-1.5 text-[10.5px] text-muted-foreground">
            <span>支持站名、全拼、简拼、电报码</span>
            {searching ? (
              <Loader2 className="h-3 w-3 animate-spin text-primary" />
            ) : null}
          </div>

          <div className="max-h-60 overflow-y-auto p-1">
            {results.length === 0 ? (
              <div className="flex flex-col items-center gap-1 px-3 py-5 text-center text-[11px] text-muted-foreground">
                <MapPin className="h-4 w-4 text-muted-foreground/50" />
                <span>
                  {isTauriRuntime()
                    ? searching
                      ? "正在检索车站字典..."
                      : "未找到匹配车站，请确认站点库已加载"
                    : "静态预览模式：需桌面运行时检索站点"}
                </span>
              </div>
            ) : (
              results.map((station, index) => {
                const isActive = index === activeIndex;
                return (
                  <button
                    key={`${station.telecode}-${station.code}`}
                    type="button"
                    onMouseDown={(e) => {
                      e.preventDefault();
                      commitSelection(station);
                    }}
                    onMouseEnter={() => setActiveIndex(index)}
                    className={cn(
                      "w-full rounded-md px-2.5 py-1.5 text-left text-xs flex items-center justify-between gap-2 transition-colors duration-100 cursor-pointer",
                      isActive
                        ? "bg-accent text-accent-foreground"
                        : "text-foreground hover:bg-muted/70",
                    )}
                  >
                    <div className="flex items-baseline gap-1.5 min-w-0">
                      <span className="font-semibold truncate">
                        {station.name}
                      </span>
                      <span className="text-[10.5px] text-muted-foreground truncate">
                        {station.phonetic_full}
                        {station.phonetic_initials
                          ? ` · ${station.phonetic_initials.toUpperCase()}`
                          : ""}
                      </span>
                    </div>
                    <span className="shrink-0 rounded bg-muted/90 px-1.5 py-0.5 font-mono text-[10px] font-medium text-muted-foreground tabular-nums">
                      {station.telecode}
                    </span>
                  </button>
                );
              })
            )}
          </div>
        </div>
      ) : null}
    </div>
  );
}
