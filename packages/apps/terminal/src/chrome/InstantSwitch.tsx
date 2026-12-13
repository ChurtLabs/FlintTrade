import { useState } from "react";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { cn } from "@/lib/utils";
import { useModeStore } from "@/stores/modeStore";
import { useInstantOrders } from "@/stores/instantOrderStore";
import { scalperOneClickTitle, scalperOrdersArmed } from "@/widgets/trading/Scalper/exploreGate";

const ON_COLOUR = {
  practice: "var(--color-mode-practice)",
  live: "var(--color-mode-live)",
} as const;

/** Shell control for the one-click state Scalper reads. */
export default function InstantSwitch() {
  const mode = useModeStore((s) => s.mode);
  const { on, setOn } = useInstantOrders(mode);
  const [confirmOpen, setConfirmOpen] = useState(false);
  const armed = scalperOrdersArmed(mode);
  const active = armed && on;
  const colour = active && (mode === "practice" || mode === "live") ? ON_COLOUR[mode] : undefined;

  function toggle() {
    if (!armed) return;
    if (on) { setOn(false); return; }
    if (mode === "live") { setConfirmOpen(true); return; }
    setOn(true);
  }

  return (
    <>
      <button
        type="button"
        role="switch"
        aria-checked={active}
        aria-label="Instant"
        aria-disabled={armed ? undefined : true}
        title={armed ? undefined : scalperOneClickTitle(mode)}
        onClick={toggle}
        data-testid="instant-switch"
        className={cn(
          "flex h-6 shrink-0 items-center gap-1.5 rounded-sm px-1 text-xs text-text-secondary",
          !armed && "cursor-not-allowed opacity-60",
        )}
      >
        <span aria-hidden="true">Instant</span>
        <span
          aria-hidden="true"
          className="relative h-3 w-[22px] shrink-0 rounded-full border border-border-default bg-surface-hover"
          style={colour ? { backgroundColor: colour, borderColor: colour } : undefined}
        >
          <span className={cn("absolute top-px size-2 rounded-full bg-text-primary", active ? "left-[11px]" : "left-px")} />
        </span>
        <span aria-hidden="true" className="font-semibold" style={colour ? { color: colour } : undefined}>
          {active ? "On" : "Off"}
        </span>
      </button>
      <AlertDialog open={confirmOpen} onOpenChange={setConfirmOpen}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>Turn on Instant orders?</AlertDialogTitle>
            <AlertDialogDescription>
              Orders place on click, without Confirm. Applies to Scalper and Quick trade.
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>Cancel</AlertDialogCancel>
            <AlertDialogAction onClick={() => setOn(true)}>
              Turn on
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </>
  );
}
