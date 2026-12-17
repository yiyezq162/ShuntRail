import * as React from "react";
import { cn } from "../../lib/utils";

export interface SwitchProps {
  checked: boolean;
  onCheckedChange: (checked: boolean) => void;
  id?: string;
  label?: string;
  disabled?: boolean;
  className?: string;
}

export function Switch({
  checked,
  onCheckedChange,
  id,
  label,
  disabled = false,
  className,
}: SwitchProps) {
  const generatedId = React.useId();
  const inputId = id ?? generatedId;

  return (
    <label
      htmlFor={inputId}
      className={cn(
        "inline-flex items-center gap-1.5 text-[11px] font-medium select-none cursor-pointer transition-colors duration-150",
        disabled && "opacity-50 cursor-not-allowed",
        className,
      )}
    >
      <button
        id={inputId}
        type="button"
        role="switch"
        aria-checked={checked}
        disabled={disabled}
        onClick={() => onCheckedChange(!checked)}
        className={cn(
          "relative inline-flex h-4 w-7 shrink-0 items-center rounded-full border transition-colors duration-150 cursor-pointer",
          "focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50",
          checked
            ? "bg-primary border-primary"
            : "bg-muted border-border-strong",
        )}
      >
        <span
          className={cn(
            "pointer-events-none block h-2.5 w-2.5 rounded-full bg-white shadow-xs transition-transform duration-150",
            checked ? "translate-x-3.5" : "translate-x-0.5",
          )}
        />
      </button>
      {label ? (
        <span
          className={cn(
            "whitespace-nowrap transition-colors duration-150",
            checked ? "text-foreground" : "text-muted-foreground",
          )}
        >
          {label}
        </span>
      ) : null}
    </label>
  );
}
