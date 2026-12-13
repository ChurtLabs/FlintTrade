/**
 * The shell bar: one 36px row above every app.
 *
 *   [Mark · app menu] [Mode] [Market strip · freshness] [Layout tabs · + · Widgets]
 *   [Tools] [Instant] [Notifications] [Profile]
 *
 * The app owns its layouts and portals them into the workspace chrome slot.
 * Broker, Laya and LLM detail lives in the status bar's System view.
 */

import { useCallback, useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { useLocation, useNavigate } from "react-router";
import { ChevronDown, Wrench } from "lucide-react";
import { AnimatePresence } from "framer-motion";
import { LogoIcon } from "@/components/brand/Logo";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuCheckboxItem,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuShortcut,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { useConnectionStore } from "@/stores/connectionStore";
import { useSettingsStore } from "@/stores/settingsStore";
import { useModeStore } from "@/stores/modeStore";
import { useSkillStore } from "@/stores/skillStore";
import { useBrokerStore } from "@/stores/brokerStore";
import { useAuthStore } from "@/stores/authStore";
import { useDirectBrokerConnected } from "@/hooks/useBrokerConnected";
import { useOperatorIncident } from "@/hooks/useOperatorIncident";
import { useDeskDensityChrome } from "@/hooks/useDeskDensityChrome";
import { brokerSessionDarkened } from "@/lib/operatorIncident";
import { isPublicDemoBuild } from "@/lib/demoSession";
import { logoutSession } from "@/services/sessionLogout";
import { cn } from "@/lib/utils";
import { APPS, appForPath } from "@/layout/appCatalog";
import { TOGGLE_AI_TUTOR_EVENT } from "@/lib/aiTutorEvents";
import NotificationBell from "@/components/NotificationCentre/NotificationCentre";
import {
  OPTIONAL_SETUP_CARDS,
  loadOptionalSetupState,
  optionalSetupDoneCount,
  optionalSetupSkippedCount,
  practiceLaterPending,
} from "@/routes/optionalSetupTray";
import { AccountMenuItems } from "./AccountSwitcher";
import ModeIndicator from "./ModeIndicator";
import InstantSwitch from "./InstantSwitch";
import MarketStrip from "./MarketStrip";
import QuickAccessPanel from "./QuickAccessPanel";

const focusRing = "focus-visible:outline focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-accent";
const isMac = typeof navigator !== "undefined" && /Mac|iPhone|iPad/.test(navigator.platform);

function emit(name: string) {
  window.dispatchEvent(new CustomEvent(name));
}

function AppMenu() {
  const location = useLocation();
  const navigate = useNavigate();
  const current = APPS.find((app) => app.id === appForPath(location.pathname));
  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <button type="button" aria-label={current ? `FlintTrade ${current.name}, app menu` : "FlintTrade app menu"} className={cn("flex h-7 shrink-0 items-center gap-2 rounded-sm px-1", focusRing)} data-testid="app-menu">
          <LogoIcon size={18} aria-hidden />
          <span className="text-[13px] font-semibold text-text-primary">FlintTrade</span>{" "}
          {current ? <span className="text-[13px] font-medium text-text-secondary max-[1440px]:hidden">{current.name}</span> : null}
          <ChevronDown aria-hidden="true" className="size-3 text-text-muted" />
        </button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="start" aria-label="Apps" className="w-56">
        {APPS.map((app) => (
          <DropdownMenuCheckboxItem key={app.id} checked={app.id === current?.id} onSelect={() => navigate(app.path)} title={app.description}>
            {app.name}
          </DropdownMenuCheckboxItem>
        ))}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

function ToolsMenu({ onQuickSettings, triggerRef }: { onQuickSettings: () => void; triggerRef: React.RefObject<HTMLButtonElement | null> }) {
  const aiTutorEnabled = useSkillStore((s) => s.helpPrefs.aiTutor);
  const { setToolsExpanded } = useDeskDensityChrome();
  const paletteOpening = useRef(false);
  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <Button ref={triggerRef} type="button" variant="ghost" size="sm" aria-label="Tools" className={cn("h-6 shrink-0 gap-1 px-2 text-xs text-text-secondary hover:text-text-primary", focusRing)} data-testid="tools-btn">
          <Wrench aria-hidden="true" className="size-3.5 min-[1281px]:hidden" />
          <span className="max-[1280px]:hidden">Tools</span>
          <ChevronDown aria-hidden="true" className="size-3 max-[1280px]:hidden" />
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end" aria-label="Tools" className="w-60" onCloseAutoFocus={(event) => { if (paletteOpening.current) { paletteOpening.current = false; event.preventDefault(); } }}>
        <DropdownMenuItem onSelect={() => { paletteOpening.current = true; emit("flinttrade:open-command-palette"); }}>Search<DropdownMenuShortcut>{isMac ? "⌘K" : "Ctrl+K"}</DropdownMenuShortcut></DropdownMenuItem>
        {aiTutorEnabled ? <DropdownMenuItem onSelect={() => emit(TOGGLE_AI_TUTOR_EVENT)}>Ask AI</DropdownMenuItem> : null}
        <DropdownMenuItem onSelect={() => setToolsExpanded(true)}>Watchlist and desk tools</DropdownMenuItem>
        <DropdownMenuItem onSelect={() => emit("flinttrade:open-linking")}>Linking</DropdownMenuItem>
        <DropdownMenuItem onSelect={onQuickSettings}>Quick settings<DropdownMenuShortcut>{isMac ? "⌘," : "Ctrl+,"}</DropdownMenuShortcut></DropdownMenuItem>
        <DropdownMenuItem onSelect={() => emit("flinttrade:show-shortcuts")}>Keyboard shortcuts<DropdownMenuShortcut>?</DropdownMenuShortcut></DropdownMenuItem>
        <DropdownMenuItem onSelect={() => emit("flinttrade:toggle-fullscreen")}>Fullscreen<DropdownMenuShortcut>F11</DropdownMenuShortcut></DropdownMenuItem>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

function setupLeft(): number {
  if (!practiceLaterPending()) return 0;
  const state = loadOptionalSetupState();
  if (state.dismissed) return 0;
  return Math.max(0, OPTIONAL_SETUP_CARDS.length - optionalSetupDoneCount(state) - optionalSetupSkippedCount(state));
}

function ProfileMenu() {
  const navigate = useNavigate();
  const name = useSettingsStore((s) => s.name);
  const loggedIn = useAuthStore((s) => s.status === "logged-in");
  const hasAccounts = useBrokerStore((s) => s.accounts.length > 0);
  const [left, setLeft] = useState(setupLeft);
  const initial = (name.trim()[0] ?? "T").toUpperCase();
  return (
    <DropdownMenu onOpenChange={(open) => { if (open) setLeft(setupLeft()); }}>
      <DropdownMenuTrigger asChild>
        <button type="button" aria-label="Profile" title="Profile" data-testid="avatar-btn" className={cn("flex size-6 shrink-0 items-center justify-center rounded-full border border-accent/30 bg-accent/15 text-xs font-bold text-accent hover:bg-accent/25", focusRing)}>
          {initial}
        </button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end" aria-label="Profile" className="w-60">
        {hasAccounts ? <><AccountMenuItems /><DropdownMenuSeparator /></> : null}
        {left > 0 ? <DropdownMenuItem onSelect={() => navigate("/settings")}>Finish setup · {left} left</DropdownMenuItem> : null}
        <DropdownMenuItem onSelect={() => navigate("/settings#profile")}>Settings</DropdownMenuItem>
        {loggedIn ? <DropdownMenuItem onSelect={() => { void logoutSession(); }}>Sign out</DropdownMenuItem> : null}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

export interface TopBarV2Props {
  /** The shell's slot for the visible app's layout tabs and Add widgets. */
  chromeTarget?: (node: HTMLDivElement | null) => void;
}

export default function TopBarV2({ chromeTarget }: TopBarV2Props) {
  const setStatus = useConnectionStore((s) => s.setStatus);
  const mode = useModeStore((s) => s.mode);
  const directBrokerConnected = useDirectBrokerConnected();
  const moneyPathClosed = brokerSessionDarkened(useOperatorIncident());
  const publicBuild = isPublicDemoBuild();
  const [quickSettingsOpen, setQuickSettingsOpen] = useState(false);
  const toolsRef = useRef<HTMLButtonElement | null>(null);

  const openQuickSettings = useCallback(() => setQuickSettingsOpen(true), []);

  useEffect(() => {
    const handleQuickSettings = (event: KeyboardEvent) => {
      if (!(event.ctrlKey || event.metaKey) || event.key !== "," || event.altKey) return;
      event.preventDefault();
      if (event.repeat) return;
      openQuickSettings();
    };
    window.addEventListener("keydown", handleQuickSettings);
    return () => window.removeEventListener("keydown", handleQuickSettings);
  }, [openQuickSettings]);

  // The connected indicator follows confirmed native sessions. Explore and a
  // money-path incident stay dark even when a broker session remains.
  useEffect(() => {
    setStatus(mode === "explore" || moneyPathClosed || !directBrokerConnected ? "disconnected" : "connected");
  }, [mode, directBrokerConnected, moneyPathClosed, setStatus]);

  return (
    <div
      className="ft-shell relative z-100 flex h-[var(--ft-shell-h)] shrink-0 select-none flex-nowrap items-center gap-3 border-b border-border-default bg-[var(--ft-chrome,var(--glass-chrome-bg))] px-2"
      style={mode === "live" ? { boxShadow: "inset 0 2px 0 var(--color-mode-live)" } : undefined}
      data-testid="topbar-v2"
      data-mode={mode}
    >
      <AppMenu />
      <ModeIndicator />
      <MarketStrip />
      <div ref={chromeTarget} className="ft-workspace-chrome flex h-full min-w-0 flex-[1_0_auto] items-stretch" />
      <ToolsMenu onQuickSettings={openQuickSettings} triggerRef={toolsRef} />
      <InstantSwitch />
      {publicBuild ? null : <NotificationBell />}
      {publicBuild ? null : <ProfileMenu />}
      {createPortal(
        <AnimatePresence>
          {quickSettingsOpen ? (
            <QuickAccessPanel
              key="quick-settings"
              onClose={() => setQuickSettingsOpen(false)}
              triggerRef={toolsRef}
              anchorRect={toolsRef.current?.getBoundingClientRect()}
            />
          ) : null}
        </AnimatePresence>,
        document.body,
      )}
    </div>
  );
}

