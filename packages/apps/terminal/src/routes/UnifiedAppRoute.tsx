import { Activity, useCallback, useEffect, useRef, useState, type KeyboardEvent } from "react";
import { LayoutGrid, Search, X } from "lucide-react";
import { useLocation, useNavigate } from "react-router";
import { Actions, Layout, Model, type TabNode, type IJsonModel } from "flexlayout-react";
import "flexlayout-react/style/combined.css";
import { APPS, APP_WIDGETS, widgetAllowed, widgetsForApp, type AppId } from "@/layout/appCatalog";
import { APP_PRESETS, buildAppPreset, readAppLayouts, removeAppLayout, saveAppLayout, validateAppLayout } from "@/layout/appLayouts";
import { appWidgetFactory } from "@/layout/appWidgetFactory";
import { createWorkspaceApi, renderWorkspaceTabExtras, renderWorkspaceTabSetExtras } from "@/layout/flexLayoutAdapter";
import { useThemeStore } from "@/stores/themeStore";
import { useLayoutStatusStore } from "@/stores/layoutStatusStore";
import { useCanonicalScopeKey } from "@/services/canonicalData";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Dialog, DialogContent, DialogTitle } from "@/components/ui/dialog";
import { NativeSelect } from "@/components/ui/native-select";
import { EmptyState } from "@/components/ui/states";
import { KillSwitchPill } from "./TerminalRoute";
import { TicketCloseWatcher, ticketOpenerFrom } from "@/lib/ticketClosed";
import { InstrumentLinks } from "@/chrome/InstrumentLinks";
import { WorkspaceChrome } from "@/chrome/WorkspaceChrome";
import LayoutTabs, { MAX_OPEN_LAYOUTS } from "@/chrome/LayoutTabs";

interface WidgetRequest { widgetId?: string; props?: Record<string, unknown>; title?: string }
function wideJson(model: Model): IJsonModel {
  const json = model.toJson();
  function strip(node: { children?: unknown[]; maximized?: boolean }) {
    delete node.maximized;
    node.children?.forEach(child => strip(child as typeof node));
  }
  strip(json.layout);
  return json;
}
function panels(model: Model): TabNode[] {
  const tabs: TabNode[] = [];
  model.visitNodes(node => { if (node.getType() === "tab") tabs.push(node as TabNode); });
  return tabs;
}

const OPEN_LAYOUTS_NAMESPACE = "flinttrade:open-layouts:v1";
const FIRST_LAYOUT = "Default";
interface OpenLayouts { tabs: string[]; selected: string }
function readOpenLayouts(app: AppId): OpenLayouts {
  try {
    const value = JSON.parse(localStorage.getItem(`${OPEN_LAYOUTS_NAMESPACE}:${app}`) ?? "null") as Partial<OpenLayouts> | null;
    const tabs = Array.isArray(value?.tabs) ? value.tabs.filter((name): name is string => typeof name === "string" && name.trim() !== "" && name !== "Current").slice(0, MAX_OPEN_LAYOUTS) : [];
    if (!tabs.length) return { tabs: [FIRST_LAYOUT], selected: FIRST_LAYOUT };
    return { tabs, selected: typeof value?.selected === "string" && tabs.includes(value.selected) ? value.selected : tabs[0] };
  } catch { return { tabs: [FIRST_LAYOUT], selected: FIRST_LAYOUT }; }
}
function uniqueName(name: string, taken: readonly string[]): string {
  if (!taken.includes(name)) return name;
  let n = 2;
  while (taken.includes(`${name} ${n}`)) n += 1;
  return `${name} ${n}`;
}
function sameLayout(a: IJsonModel | undefined, b: IJsonModel): boolean {
  if (!a) return false;
  try { return JSON.stringify(wideJson(Model.fromJson(a))) === JSON.stringify(b); } catch { return false; }
}
function typingTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  return target.isContentEditable || ["INPUT", "TEXTAREA", "SELECT"].includes(target.tagName);
}

/** One composition implementation for every app. Auth, feeds, queries and
 * execution owners remain above this presentation in AppLayout/QueryProvider. */
export default function UnifiedAppRoute({ app, active = true }: { app: AppId; active?: boolean }) {
  // Activity disconnects the contents' store subscriptions while hidden. Keep
  // scope notifications live here so each view's own key can retire private
  // state, including observed A→B→A, without rekeying the docking tree.
  useCanonicalScopeKey();
  const meta = APPS.find(item => item.id === app)!;
  const location = useLocation();
  const navigate = useNavigate();
  const theme = useThemeStore(s => s.getResolvedMode());
  const [initial] = useState(() => {
    try { return { model: Model.fromJson(readAppLayouts(app)["Current"] ?? buildAppPreset(app, "default")), error: "" }; }
    catch (error) { return { model: Model.fromJson(buildAppPreset(app, "default")), error: String(error) }; }
  });
  const [model, setModel] = useState(initial.model);
  const modelRef = useRef(model);
  modelRef.current = model;
  const [ticketWatcher] = useState(() => new TicketCloseWatcher());
  useEffect(() => {
    const stopWatching = ticketWatcher.observe(model);
    return () => {
      stopWatching();
    };
  }, [model, ticketWatcher]);
  const [error, setError] = useState(initial.error);
  const [picker, setPicker] = useState(false);
  const [search, setSearch] = useState("");
  const [savedNames, setSavedNames] = useState(() => { try { return Object.keys(readAppLayouts(app)).filter(name => name !== "Current"); } catch { return []; } });
  const [notice, setNotice] = useState("");
  const [compact, setCompact] = useState(false);
  const [openLayouts, setOpenLayouts] = useState(() => readOpenLayouts(app));
  const [linksOpen, setLinksOpen] = useState(false);
  const drafts = useRef(new Map<string, IJsonModel>());
  // Width is the only compact trigger. A 1280x720 desk must keep every
  // docked book visible; height must not flip a wide desk into one panel.
  const importInput = useRef<HTMLInputElement>(null);
  const [revision, setRevision] = useState(0);
  const host = useRef<HTMLDivElement>(null);
  // Search + Enter closes the catalogue. Focus must not return to "+ Widget"
  // while that Enter is still down, or the trigger opens the dialog again.
  const closeFromSearchRef = useRef(false);

  const persist = useCallback((current: Model) => {
    try { saveAppLayout(app, "Current", wideJson(current)); setError(""); }
    catch (problem) { setError(String(problem)); }
  }, [app]);
  useEffect(() => {
    if (!active) setPicker(false);
  }, [active]);
  useEffect(() => {
    if (!active) return;
    // Replacing/restoring a model is itself a presentation change. The old
    // effect's cleanup flushes its model; publish the replacement afterwards
    // even when the user performs no subsequent docking action before reload.
    persist(model);
    const listener = () => { persist(model); setRevision(v => v + 1); };
    model.addChangeListener(listener);
    return () => { model.removeChangeListener(listener); persist(model); };
  }, [active, model, persist]);
  useEffect(() => {
    if (!active || !host.current) return;
    const observer = new ResizeObserver(([entry]) => setCompact(entry.contentRect.width < 760));
    observer.observe(host.current);
    return () => observer.disconnect();
  }, [active]);
  // Maximisation is a projection on the SAME model, retaining mounted drafts
  // and widget identity. It is stripped from the persisted wide composition.
  useEffect(() => {
    if (!active) return;
    const maximized = model.getMaximizedTabset();
    if (compact && !maximized) {
      const target = model.getActiveTabset() ?? panels(model)[0]?.getParent();
      if (target) model.doAction(Actions.maximizeToggle(target.getId()));
    } else if (!compact && maximized) model.doAction(Actions.maximizeToggle(maximized.getId()));
  }, [active, compact, model, revision]);

  const add = useCallback((request: WidgetRequest) => {
    const id = request.widgetId;
    if (!id || !widgetAllowed(app, id)) { setError("This widget belongs to a different app. No account or mode was changed."); return; }
    setPicker(false);
    const current = modelRef.current;
    const api = createWorkspaceApi(() => current, setModel);
    const meta = APP_WIDGETS.find(w => w.id === id)!;
    if (id === "orderpad" && api.retargetOrderPad(request.props ?? {}, request.title)) {
      ticketWatcher.opened(ticketOpenerFrom(request), current);
      return;
    }
    // Protect configuration/security and complete route forms from duplicate owners.
    const existing = panels(current).find(tab => tab.getComponent() === id);
    if (existing && ["preferences", "research", "investments", "learning", "run-control", "broker-roles", "ai-centre"].includes(id)) {
      current.doAction(Actions.selectTab(existing.getId()));
      return;
    }
    api.addPanel({ id: `${app}:${id}:${crypto.randomUUID()}`, component: id, title: request.title ?? meta.name, params: { channel: "none", ...request.props } });
    if (id === "orderpad") ticketWatcher.opened(ticketOpenerFrom(request), current);
  }, [app, ticketWatcher]);
  useEffect(() => {
    if (!active) return;
    const request = (location.state as { openWidget?: WidgetRequest } | null)?.openWidget;
    if (request) { add(request); navigate(location.pathname + location.search + location.hash, { replace: true, state: null }); }
  }, [active, location, add, navigate]);
  useEffect(() => {
    if (!active) return;
    const widget = (event: Event) => add((event as CustomEvent<WidgetRequest>).detail);
    const preset = (event: Event) => {
      const id = (event as CustomEvent<{ presetId?: string }>).detail?.presetId;
      if (id && APP_PRESETS[app].some(p => p.id === id)) setModel(Model.fromJson(buildAppPreset(app, id)));
      else setError("This preset is not compatible with the current app.");
    };
    const reset = () => setModel(Model.fromJson(buildAppPreset(app, "default")));
    const escape = () => setPicker(false);
    window.addEventListener("flinttrade:app-widget", widget);
    window.addEventListener("flinttrade:apply-layout", preset);
    window.addEventListener("flinttrade:reset-layout", reset);
    window.addEventListener("flinttrade:escape", escape);
    return () => {
      window.removeEventListener("flinttrade:app-widget", widget);
      window.removeEventListener("flinttrade:apply-layout", preset);
      window.removeEventListener("flinttrade:reset-layout", reset);
      window.removeEventListener("flinttrade:escape", escape);
    };
  }, [active, app, add]);
  const exportLayout = useCallback(() => {
    const blob = new Blob([JSON.stringify({ version: 1, app, layout: wideJson(modelRef.current) }, null, 2)], { type: "application/json" });
    const url = URL.createObjectURL(blob); const anchor = document.createElement("a");
    anchor.href = url; anchor.download = `flinttrade-${app}-layout.json`; anchor.click(); URL.revokeObjectURL(url);
  }, [app]);
  useEffect(() => { if (!active) return; window.addEventListener("flinttrade:export-layout", exportLayout); return () => window.removeEventListener("flinttrade:export-layout", exportLayout); }, [active, exportLayout]);
  async function importLayout(file?: File) {
    if (!file) return;
    try {
      if (file.size > 1_000_000) throw new Error("Layout file is too large.");
      const document: unknown = JSON.parse(await file.text());
      const envelope = document as { version?: unknown; app?: unknown; layout?: unknown };
      if (envelope?.version !== 1 || envelope.app !== app || !validateAppLayout(app, envelope.layout)) throw new Error("Not a compatible fresh app layout. Authority and legacy layouts cannot be imported.");
      setModel(Model.fromJson(envelope.layout));
      setError("");
      setNotice("Layout imported.");
    } catch (e) {
      setNotice("");
      setError(String(e));
    }
  }
  // Activity belongs INSIDE the ref-dependent docking tree. Hiding Layout
  // itself detaches its ref and makes its next render unmount every widget.
  const factory = useCallback((node: TabNode) => <Activity mode={active ? "visible" : "hidden"}>{appWidgetFactory(app, node)}</Activity>, [active, app]);
  const tabs = panels(model);
  function selectPanel(id: string) {
    const previous = model.getMaximizedTabset();
    if (previous) model.doAction(Actions.maximizeToggle(previous.getId()));
    model.doAction(Actions.selectTab(id));
    const parent = model.getNodeById(id)?.getParent();
    if (compact && parent) model.doAction(Actions.maximizeToggle(parent.getId()));
  }
  const catalogue = widgetsForApp(app).filter((widget) =>
    `${widget.name} ${widget.description}`.toLowerCase().includes(search.trim().toLowerCase()),
  );
  function addFromSearch(event: KeyboardEvent<HTMLInputElement>) {
    if (event.key !== "Enter" || search.trim().length === 0 || catalogue.length === 0) return;
    event.preventDefault();
    event.stopPropagation();
    closeFromSearchRef.current = true;
    add({ widgetId: catalogue[0].id });
  }
  function keepFocusOffTrigger(event: Event) {
    if (!closeFromSearchRef.current) return;
    closeFromSearchRef.current = false;
    event.preventDefault();
  }
  const selectedPanel = model.getActiveTabset()?.getSelectedNode()?.getId() ?? tabs[0]?.getId() ?? "";
  const refreshSaved = useCallback(() => {
    try { setSavedNames(Object.keys(readAppLayouts(app)).filter(n => n !== "Current")); } catch (e) { setError(String(e)); }
  }, [app]);
  useEffect(() => {
    try { localStorage.setItem(`${OPEN_LAYOUTS_NAMESPACE}:${app}`, JSON.stringify(openLayouts)); } catch { /* storage blocked; tabs reset on reload */ }
  }, [app, openLayouts]);
  useEffect(() => {
    if (!active) return;
    try {
      if (!(openLayouts.selected in readAppLayouts(app))) { saveAppLayout(app, openLayouts.selected, wideJson(modelRef.current)); refreshSaved(); }
    } catch (e) { setError(String(e)); }
  }, [active, app, openLayouts.selected, refreshSaved]);
  useEffect(() => {
    if (!active) { useLayoutStatusStore.setState({ saved: null }); return; }
    let saved: IJsonModel | undefined;
    try { saved = readAppLayouts(app)[openLayouts.selected]; } catch { saved = undefined; }
    useLayoutStatusStore.setState({ saved: sameLayout(saved, wideJson(model)) });
  }, [active, app, model, revision, openLayouts.selected, savedNames]);
  useEffect(() => () => useLayoutStatusStore.setState({ saved: null }), []);
  useEffect(() => {
    if (!active) return;
    const openPicker = (event: globalThis.KeyboardEvent) => {
      if (!event.shiftKey || event.ctrlKey || event.altKey || event.metaKey || event.key.toLowerCase() !== "w" || event.repeat) return;
      if (typingTarget(event.target) || document.querySelector("[role='dialog'], [role='alertdialog']")) return;
      event.preventDefault();
      setPicker(true);
    };
    const openLinks = () => setLinksOpen(true);
    window.addEventListener("keydown", openPicker);
    window.addEventListener("flinttrade:open-linking", openLinks);
    return () => { window.removeEventListener("keydown", openPicker); window.removeEventListener("flinttrade:open-linking", openLinks); };
  }, [active]);
  function layoutFor(name: string): IJsonModel {
    const draft = drafts.current.get(name);
    if (draft) return draft;
    const saved = readAppLayouts(app)[name];
    return saved && validateAppLayout(app, saved) ? saved : buildAppPreset(app, "default");
  }
  function openTab(name: string, layout: IJsonModel, save: boolean) {
    try {
      if (save) saveAppLayout(app, name, layout);
      drafts.current.set(openLayouts.selected, wideJson(model));
      drafts.current.delete(name);
      setOpenLayouts(current => ({ tabs: current.tabs.includes(name) ? current.tabs : [...current.tabs, name], selected: name }));
      setModel(Model.fromJson(layout));
      refreshSaved();
    } catch (e) { setError(String(e)); }
  }
  function selectLayout(name: string) {
    if (name === openLayouts.selected) return;
    try {
      drafts.current.set(openLayouts.selected, wideJson(model));
      const next = layoutFor(name);
      drafts.current.delete(name);
      setOpenLayouts(current => ({ ...current, selected: name }));
      setModel(Model.fromJson(next));
    } catch (e) { setError(String(e)); }
  }
  function closeLayout(name: string) {
    if (openLayouts.tabs.length <= 1) return;
    const index = openLayouts.tabs.indexOf(name);
    const remaining = openLayouts.tabs.filter(tab => tab !== name);
    drafts.current.delete(name);
    if (name !== openLayouts.selected) { setOpenLayouts(current => ({ ...current, tabs: remaining })); return; }
    const next = remaining[Math.min(index, remaining.length - 1)];
    try {
      const layout = layoutFor(next);
      drafts.current.delete(next);
      setOpenLayouts({ tabs: remaining, selected: next });
      setModel(Model.fromJson(layout));
    } catch (e) { setError(String(e)); }
  }
  function renameLayout(name: string, next: string) {
    if (openLayouts.tabs.includes(next) || next === "Current") { setError("A layout with that name is already open."); return; }
    try {
      const saved = readAppLayouts(app)[name];
      if (saved) { saveAppLayout(app, next, saved); removeAppLayout(app, name); }
      const draft = drafts.current.get(name);
      if (draft) { drafts.current.set(next, draft); drafts.current.delete(name); }
      setOpenLayouts(current => ({ tabs: current.tabs.map(tab => tab === name ? next : tab), selected: current.selected === name ? next : current.selected }));
      refreshSaved();
    } catch (e) { setError(String(e)); }
  }
  function duplicateLayout(name: string) {
    if (openLayouts.tabs.length >= MAX_OPEN_LAYOUTS) return;
    const copy = uniqueName(`${name} copy`, [...openLayouts.tabs, ...savedNames]);
    openTab(copy, name === openLayouts.selected ? wideJson(model) : layoutFor(name), true);
  }
  function openPreset(id: string) {
    if (openLayouts.tabs.length >= MAX_OPEN_LAYOUTS) return;
    const preset = APP_PRESETS[app].find(p => p.id === id);
    if (!preset) return;
    openTab(uniqueName(preset.name, [...openLayouts.tabs, ...savedNames]), buildAppPreset(app, id), true);
  }
  function openSaved(name: string) {
    if (openLayouts.tabs.length >= MAX_OPEN_LAYOUTS) return;
    try {
      const saved = readAppLayouts(app)[name];
      if (validateAppLayout(app, saved)) openTab(name, saved, false);
    } catch (e) { setError(String(e)); }
  }
  function saveLayoutAs(name: string) {
    if (name !== openLayouts.selected && openLayouts.tabs.includes(name)) { setError("A layout with that name is already open."); return; }
    try {
      saveAppLayout(app, name, wideJson(model));
      setOpenLayouts(current => ({ tabs: current.tabs.map(tab => tab === current.selected ? name : tab), selected: name }));
      refreshSaved();
      setNotice(`Saved ${name}`);
    } catch (e) { setError(String(e)); }
  }
  return <section className="flex h-full min-h-0 flex-col" aria-label={`${meta.name} app`} data-testid="unified-app" data-app-chrome={app}>
    <Activity mode={active ? "visible" : "hidden"}>
    <h1 className="sr-only">{meta.name}</h1>
    {active ? <WorkspaceChrome>
      <LayoutTabs
        tabs={openLayouts.tabs}
        selected={openLayouts.selected}
        presets={APP_PRESETS[app]}
        saved={savedNames.filter(name => !openLayouts.tabs.includes(name))}
        onSelect={selectLayout}
        onClose={closeLayout}
        onRename={renameLayout}
        onDuplicate={duplicateLayout}
        onOpenPreset={openPreset}
        onOpenSaved={openSaved}
        onSaveAs={saveLayoutAs}
        onResetToPreset={() => setModel(Model.fromJson(buildAppPreset(app, "default")))}
        onImport={() => importInput.current?.click()}
        onExport={exportLayout}
        onAddWidgets={() => setPicker(true)}
      />
    </WorkspaceChrome> : null}
    <input ref={importInput} aria-label="Import app layout" type="file" accept="application/json,.json" className="sr-only" tabIndex={-1} onChange={event => { void importLayout(event.target.files?.[0]); event.target.value = ""; }} />
    {compact && <div className="flex shrink-0 items-center border-b border-border-default bg-surface-base px-2 py-1" data-testid="compact-panel-row">
      <NativeSelect aria-label="Compact panel" controlSize="sm" wrapperClassName="min-w-0 flex-1" onChange={e => selectPanel(e.target.value)} value={selectedPanel}>{tabs.map(tab => <option key={tab.getId()} value={tab.getId()}>{tab.getName()}</option>)}</NativeSelect>
    </div>}
    {error && <p role="alert" className="flex shrink-0 items-start gap-2 border-b border-warning/30 bg-warning/[0.08] px-3 py-1.5 text-xs text-[var(--color-warning-text,var(--color-warning))]"><span className="min-w-0 flex-1 break-words">{error}</span><Button variant="ghost" size="icon-xs" aria-label="Dismiss message" onClick={() => setError("")}><X aria-hidden="true" /></Button></p>}
    {notice && <p role="status" className="flex shrink-0 items-center gap-2 border-b border-border-default bg-surface-card px-3 py-1 text-xs text-text-secondary"><span className="min-w-0 flex-1 truncate">{notice}</span><Button variant="ghost" size="icon-xs" aria-label="Dismiss notice" onClick={() => setNotice("")}><X aria-hidden="true" /></Button></p>}
    </Activity>
    <div ref={host} className={`relative min-h-0 flex-1 overflow-hidden flexlayout__theme_${theme === "light" ? "light" : "dark"}`} data-testid="app-layout">
      <Layout model={model} factory={factory} onRenderTab={renderWorkspaceTabExtras} onRenderTabSet={renderWorkspaceTabSetExtras} realtimeResize />
      <div hidden={!linksOpen} className="absolute right-2 top-2 z-30 flex w-[min(640px,calc(100%-1rem))] items-start gap-2 rounded-md border border-border-default bg-surface-card p-2 shadow-lg">
        <div className="min-w-0 flex-1"><InstrumentLinks app={app} open={linksOpen} hideTrigger /></div>
        <Button variant="ghost" size="icon-xs" aria-label="Close instrument links" onClick={() => setLinksOpen(false)}><X aria-hidden="true" /></Button>
      </div>
      {!tabs.length && <div className="absolute inset-0 grid place-items-center bg-surface-base"><EmptyState icon={LayoutGrid} title={`${meta.name} has no panels`} description="Add a widget, or choose a preset from the layout menu, to fill this page." action={<Button onClick={() => setPicker(true)}>Add your first widget</Button>} /></div>}
    </div>
    <Activity mode={active ? "visible" : "hidden"}>
    {app === "terminal" && <KillSwitchPill />}
    </Activity>
    {active && picker ? <Dialog open onOpenChange={next => { if (!next) setPicker(false); }}><DialogContent className="flex max-h-[80dvh] flex-col gap-3 sm:max-w-2xl" onCloseAutoFocus={keepFocusOffTrigger}><DialogTitle>{meta.name} widgets</DialogTitle>
      <div className="relative shrink-0">
        <Search aria-hidden="true" className="pointer-events-none absolute left-3 top-1/2 size-4 -translate-y-1/2 text-text-muted" />
        <Input aria-label="Search widgets" placeholder="Search widgets" className="pl-9" value={search} onChange={e => setSearch(e.target.value)} onKeyDown={addFromSearch} />
      </div>
      <p className="shrink-0 text-xs text-text-muted">Tools for this app. Availability still depends on source, account and qualification.</p>
      <div className="-mx-1 min-h-0 flex-1 overflow-y-auto px-1">
        {catalogue.length ? <div className="grid gap-2 sm:grid-cols-2">{catalogue.map(w => <Button key={w.id} type="button" variant="outline" className="h-auto items-start justify-start whitespace-normal p-3 text-left" aria-label={`Add ${w.name}`} onClick={() => add({ widgetId: w.id })}><span className="min-w-0"><strong className="block text-sm font-medium text-text-primary">{w.name}</strong><span className="text-xs font-normal text-text-secondary">{w.description}</span></span></Button>)}</div>
          : <EmptyState size="sm" icon={Search} title="No widgets match" description="Try a shorter search, or clear it to see every widget for this app." />}
      </div>
      <Button type="button" variant="ghost" className="shrink-0 self-end" onClick={() => setPicker(false)} aria-label="Close widget catalogue">Close</Button>
    </DialogContent></Dialog> : null}
  </section>;
}
