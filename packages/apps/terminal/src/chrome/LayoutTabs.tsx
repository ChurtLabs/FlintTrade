import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import { Plus, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { cn } from "@/lib/utils";

export const MAX_OPEN_LAYOUTS = 5;
export const LAYOUT_CAP_TITLE = "5 of 5 layouts open. Close one to open another.";

export interface LayoutTabsProps {
  tabs: readonly string[];
  selected: string;
  presets: readonly { id: string; name: string }[];
  saved: readonly string[];
  onSelect: (name: string) => void;
  onClose: (name: string) => void;
  onRename: (name: string, next: string) => void;
  onDuplicate: (name: string) => void;
  onOpenPreset: (id: string) => void;
  onOpenSaved: (name: string) => void;
  onSaveAs: (name: string) => void;
  onResetToPreset: () => void;
  onImport: () => void;
  onExport: () => void;
  onAddWidgets: () => void;
}

const focusRing = "focus-visible:outline focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-accent";

/** Open layouts as tabs, the "+" layout menu and Add widgets, portalled into the shell bar. */
export default function LayoutTabs(props: LayoutTabsProps) {
  const { tabs, selected } = props;
  const [focused, setFocused] = useState(selected);
  const [renaming, setRenaming] = useState<string | null>(null);
  const [draft, setDraft] = useState("");
  const [menuFor, setMenuFor] = useState<string | null>(null);
  const [saveAsOpen, setSaveAsOpen] = useState(false);
  const [saveAsName, setSaveAsName] = useState("");
  const tabRefs = useRef(new Map<string, HTMLDivElement>());
  const full = tabs.length >= MAX_OPEN_LAYOUTS;

  useEffect(() => {
    tabRefs.current.get(selected)?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
  }, [selected, tabs]);
  const current = tabs.includes(focused) ? focused : selected;

  function focusTab(name: string) {
    setFocused(name);
    tabRefs.current.get(name)?.focus();
  }

  function startRename(name: string) {
    setDraft(name);
    setRenaming(name);
  }

  function commitRename() {
    if (renaming && draft.trim() && draft.trim() !== renaming) props.onRename(renaming, draft.trim());
    const name = renaming;
    setRenaming(null);
    if (name) queueMicrotask(() => tabRefs.current.get(draft.trim() || name)?.focus());
  }

  function onTabKeyDown(event: KeyboardEvent<HTMLDivElement>, name: string) {
    const index = tabs.indexOf(name);
    const keys: Record<string, () => void> = {
      ArrowRight: () => focusTab(tabs[(index + 1) % tabs.length]),
      ArrowLeft: () => focusTab(tabs[(index - 1 + tabs.length) % tabs.length]),
      Home: () => focusTab(tabs[0]),
      End: () => focusTab(tabs[tabs.length - 1]),
      Enter: () => props.onSelect(name),
      " ": () => props.onSelect(name),
      F2: () => startRename(name),
      ContextMenu: () => setMenuFor(name),
    };
    const action = event.key === "F10" && event.shiftKey ? () => setMenuFor(name) : keys[event.key];
    if (!action) return;
    event.preventDefault();
    action();
  }

  return (
    <div className="flex h-full min-w-0 flex-1 items-stretch gap-3" data-testid="layout-tabs">
      <div role="tablist" aria-label="Layouts" className="flex h-full w-0 min-w-[140px] flex-1 items-stretch overflow-hidden">
        {tabs.map((name) => {
          const isSelected = name === selected;
          if (renaming === name) {
            return (
              <span key={name} className="flex h-full items-center px-1">
                <Input
                  aria-label="Layout name"
                  autoFocus
                  value={draft}
                  onChange={(event) => setDraft(event.target.value)}
                  onKeyDown={(event) => {
                    if (event.key === "Enter") { event.preventDefault(); commitRename(); }
                    if (event.key === "Escape") { event.preventDefault(); setRenaming(null); queueMicrotask(() => tabRefs.current.get(name)?.focus()); }
                  }}
                  onBlur={commitRename}
                  className="h-7 w-36 text-xs md:text-xs"
                />
              </span>
            );
          }
          return (
            <div
              key={name}
              className={cn(
                "group relative flex h-full min-w-16 items-center",
                "max-w-[160px] max-[1440px]:max-w-[120px] max-[1280px]:max-w-[96px]",
                isSelected && "shadow-[inset_0_-2px_0_var(--color-accent)] max-[1280px]:max-w-none",
              )}
            >
              <DropdownMenu open={menuFor === name} onOpenChange={(open) => setMenuFor(open ? name : null)}>
                <DropdownMenuTrigger asChild>
                  <div
                    ref={(node) => { if (node) tabRefs.current.set(name, node); else tabRefs.current.delete(name); }}
                    role="tab"
                    aria-selected={isSelected}
                    tabIndex={name === current ? 0 : -1}
                    title={name}
                    data-state={isSelected ? "active" : "inactive"}
                    onPointerDown={(event) => event.preventDefault()}
                    onClick={() => { setFocused(name); props.onSelect(name); }}
                    onKeyDown={(event) => onTabKeyDown(event, name)}
                    onFocus={() => setFocused(name)}
                    onContextMenu={(event) => { event.preventDefault(); setMenuFor(name); }}
                    className={cn(
                      "flex h-full min-w-0 flex-1 cursor-pointer select-none items-center px-3 text-[13px] font-medium",
                      tabs.length > 1 && "pr-7",
                      isSelected ? "text-text-primary" : "text-text-secondary hover:text-text-primary",
                      focusRing,
                    )}
                  >
                    <span className="min-w-0 truncate">{name}</span>
                  </div>
                </DropdownMenuTrigger>
                <DropdownMenuContent align="start" aria-label={`${name} layout`}>
                  <DropdownMenuItem onSelect={() => startRename(name)}>Rename</DropdownMenuItem>
                  <DropdownMenuItem disabled={full} onSelect={() => props.onDuplicate(name)}>Duplicate</DropdownMenuItem>
                  <DropdownMenuItem disabled={tabs.length <= 1} onSelect={() => props.onClose(name)}>Close</DropdownMenuItem>
                </DropdownMenuContent>
              </DropdownMenu>
              {tabs.length > 1 ? (
                <button
                  type="button"
                  tabIndex={-1}
                  aria-label={`Close ${name}`}
                  onClick={() => props.onClose(name)}
                  className={cn(
                    "absolute right-1.5 top-1/2 grid size-5 -translate-y-1/2 place-items-center rounded-sm text-text-muted hover:bg-surface-hover hover:text-text-primary",
                    isSelected ? "visible" : "invisible group-hover:visible group-has-[[role=tab]:focus-visible]:visible",
                  )}
                >
                  <X aria-hidden="true" className="size-3" />
                </button>
              ) : null}
            </div>
          );
        })}
      </div>
      <DropdownMenu>
        <DropdownMenuTrigger asChild>
          <button
            type="button"
            aria-label={`Layouts ${tabs.length}/${MAX_OPEN_LAYOUTS}`}
            aria-disabled={full ? true : undefined}
            title={full ? LAYOUT_CAP_TITLE : undefined}
            data-testid="layout-add"
            className={cn("flex h-6 shrink-0 items-center gap-1 self-center rounded-sm px-1.5 text-text-secondary hover:text-text-primary", focusRing)}
          >
            <Plus aria-hidden="true" className="size-3.5" />
            <span className="font-mono text-xs text-text-muted">{tabs.length}/{MAX_OPEN_LAYOUTS}</span>
          </button>
        </DropdownMenuTrigger>
        <DropdownMenuContent align="start" aria-label="Layout" className="w-60">
          <DropdownMenuLabel className="text-xs text-text-muted">Presets</DropdownMenuLabel>
          {props.presets.map((preset) => (
            <DropdownMenuItem key={preset.id} disabled={full} onSelect={() => props.onOpenPreset(preset.id)}>{preset.name}</DropdownMenuItem>
          ))}
          {props.saved.length ? (
            <>
              <DropdownMenuSeparator />
              <DropdownMenuLabel className="text-xs text-text-muted">Saved layouts</DropdownMenuLabel>
              {props.saved.map((name) => (
                <DropdownMenuItem key={name} disabled={full} onSelect={() => props.onOpenSaved(name)}>{name}</DropdownMenuItem>
              ))}
            </>
          ) : null}
          <DropdownMenuSeparator />
          <DropdownMenuItem onSelect={() => { setSaveAsName(selected); setSaveAsOpen(true); }}>Save layout as…</DropdownMenuItem>
          <DropdownMenuItem onSelect={() => startRename(selected)}>Rename</DropdownMenuItem>
          <DropdownMenuItem disabled={full} onSelect={() => props.onDuplicate(selected)}>Duplicate</DropdownMenuItem>
          <DropdownMenuItem onSelect={props.onResetToPreset}>Reset to preset</DropdownMenuItem>
          <DropdownMenuItem onSelect={props.onImport}>Import…</DropdownMenuItem>
          <DropdownMenuItem onSelect={props.onExport}>Export</DropdownMenuItem>
        </DropdownMenuContent>
      </DropdownMenu>
      <Button
        type="button"
        variant="outline"
        size="sm"
        className={cn("h-6 shrink-0 gap-1 self-center px-2 text-xs max-[1280px]:px-1.5", focusRing)}
        aria-label="Add widgets (Shift+W)"
        onClick={props.onAddWidgets}
        data-testid="add-widgets"
      >
        <Plus aria-hidden="true" className="size-3.5" />
        <span className="max-[1280px]:hidden">Widgets</span>
        <kbd aria-hidden="true" data-keys="⇧W" className="font-mono text-xs text-text-muted after:content-[attr(data-keys)] max-[1440px]:hidden" />
      </Button>
      <Dialog open={saveAsOpen} onOpenChange={setSaveAsOpen}>
        <DialogContent className="sm:max-w-sm">
          <DialogTitle>Save layout as</DialogTitle>
          <form
            className="flex items-center gap-2"
            onSubmit={(event) => {
              event.preventDefault();
              if (!saveAsName.trim()) return;
              props.onSaveAs(saveAsName.trim());
              setSaveAsOpen(false);
            }}
          >
            <Input aria-label="Layout name" value={saveAsName} onChange={(event) => setSaveAsName(event.target.value)} className="h-8 text-xs md:text-xs" />
            <Button type="submit" size="sm">Save</Button>
          </form>
        </DialogContent>
      </Dialog>
    </div>
  );
}

