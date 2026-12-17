import * as React from "react";
import { cn } from "../../lib/utils";

export type ButtonVariant =
  | "default"
  | "secondary"
  | "outline"
  | "ghost"
  | "destructive";

export type ButtonSize = "xs" | "sm" | "default" | "icon";

export interface ButtonProps
  extends React.ButtonHTMLAttributes<HTMLButtonElement> {
  variant?: ButtonVariant;
  size?: ButtonSize;
}

const VARIANT_CLASSES: Record<ButtonVariant, string> = {
  default: "btn-rail-primary",
  secondary:
    "bg-secondary text-secondary-foreground border border-border hover:bg-muted/90 active:bg-muted",
  outline:
    "border border-border-strong bg-card text-foreground shadow-2xs hover:bg-muted/70 active:bg-muted",
  ghost:
    "text-foreground/85 hover:bg-muted/80 hover:text-foreground active:bg-muted",
  destructive:
    "bg-destructive text-destructive-foreground shadow-xs hover:bg-destructive/90 active:bg-destructive/85",
};

const SIZE_CLASSES: Record<ButtonSize, string> = {
  xs: "h-6.5 px-2 text-[11px] gap-1 rounded-md",
  sm: "h-7.5 px-2.5 text-xs gap-1.5 rounded-lg",
  default: "h-8 px-3 text-xs gap-1.5 rounded-lg",
  icon: "h-7 w-7 p-0 rounded-lg",
};

export const Button = React.forwardRef<HTMLButtonElement, ButtonProps>(
  (
    {
      className,
      variant = "default",
      size = "default",
      type = "button",
      disabled,
      ...props
    },
    ref,
  ) => {
    return (
      <button
        ref={ref}
        type={type}
        disabled={disabled}
        className={cn(
          "inline-flex items-center justify-center whitespace-nowrap font-medium transition-all duration-150 cursor-pointer select-none",
          "focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50 focus-visible:ring-offset-1 focus-visible:ring-offset-card",
          "disabled:pointer-events-none disabled:opacity-45",
          VARIANT_CLASSES[variant],
          SIZE_CLASSES[size],
          className,
        )}
        {...props}
      />
    );
  },
);
Button.displayName = "Button";
