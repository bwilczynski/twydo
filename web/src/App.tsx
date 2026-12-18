import { useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";
import { viewKey, type DataSource, type FormOpen, type ViewRef, type Visible } from "./data";
import { committed, navigate } from "./navigate";
import type { Push } from "./push";
import { TODAY_HASH } from "./route";
import { useTaskStack } from "./taskStack";
import type { BasedOn, FamilyFacts, FormValues, ViewRow, ViewsGetResult, ViewsListItem, ViewsListResult } from "./gen/protocol";
import { Banner, type BannerState } from "./components/Banner";
import { ConfirmSheet } from "./components/ConfirmSheet";
import { CalendarDayIcon, ChevronLeftIcon, GearIcon, ListIcon, MailboxIcon, PlusIcon, SpinnerIcon } from "./components/Icons";
import { Offline } from "./components/Offline";
import { Pairing } from "./components/Pairing";
import { RemindersWarning } from "./components/RemindersWarning";
import { SettingsScreen } from "./components/SettingsScreen";
import { SyncWarning } from "./components/SyncWarning";
import { dayOf, TabBar, type Tab } from "./components/TabBar";
import { TaskList } from "./components/TaskList";
import { TaskForm } from "./components/TaskForm";
import { TaskScreen } from "./components/TaskScreen";
import { ViewsScreen } from "./components/ViewsScreen";

const TAB_KEY = "twydo.tab";
const OPEN_KEY = "twydo.open";
const VIEWS: string[] = ["inbox", "today", "all", "done", "next_days", "list"];

function loadTab(): Tab {
  // A notification's cold open: the digest names no task (spec §8.2).
  if (location.hash === TODAY_HASH) {
    history.replaceState(null, "", location.pathname + location.search);
    return "today";
  }
  try {
    const t = localStorage.getItem(TAB_KEY);
    return t === "today" || t === "views" ? t : "inbox";
  } catch {
    return "inbox";
  }
}

/** What the Views tab pushes over its list: a view, or the Settings screen. */
type Opened = ViewRef | "settings";

/** The view open in the Views tab; malformed or missing storage means none. */
function loadOpen(): Opened | undefined {
  try {
    const raw = localStorage.getItem(OPEN_KEY);
    const v = raw ? JSON.parse(raw) : undefined;
    if (v === "settings") return v;
    if (v?.view === "scheduled") {
      const today = { view: "today" } as const;
      saveOpen(today);
      return today;
    }
    if (v?.view === "next_3_days") {
      const week = { view: "next_days", days: 7 } as const;
      saveOpen(week);
      return week;
    }
    if (!v || typeof v !== "object" || typeof v.view !== "string" || !VIEWS.includes(v.view)) return undefined;
    // A list names its collection and Next N Days its day count; no other view has either key.
    const hasList = Object.hasOwn(v, "list");
    const hasDays = Object.hasOwn(v, "days");
    if (hasList !== (v.view === "list") || hasDays !== (v.view === "next_days")) return undefined;
    if (hasList && typeof v.list !== "string") return undefined;
    if (hasDays && !(Number.isInteger(v.days) && v.days >= 1 && v.days <= 365)) return undefined;
    return v;
  } catch {
    return undefined;
  }
}

function saveOpen(ref: Opened | undefined) {
  try {
    if (ref) localStorage.setItem(OPEN_KEY, JSON.stringify(ref));
    else localStorage.removeItem(OPEN_KEY);
  } catch {
    // storage unavailable: the open view just is not remembered
  }
}

/** Which empty-state art a view gets. */
function emptyKind(ref: ViewRef | undefined): "inbox" | "today" | "other" {
  return ref?.view === "today" || ref?.view === "inbox" ? ref.view : "other";
}

/** The heading: the view's own title, else its Views-list name, else a blank that keeps the height. */
function titleOf(ref: ViewRef | undefined, view: ViewsGetResult | undefined, list: ViewsListResult | undefined) {
  if (view) return view.title;
  if (ref?.view === "today") return "Today";
  if (ref?.view === "inbox") return "Inbox";
  const entry = ref && list?.entries.find((e): e is ViewsListItem => "view" in e && viewKey(e.view) === viewKey(ref));
  return entry?.name ?? "\u00a0";
}

type Tick = { target: boolean; rev: number | null };
const without = (m: Map<string, Tick>, uid: string) => {
  if (!m.has(uid)) return m;
  const n = new Map(m);
  n.delete(uid);
  return n;
};

interface Editing {
  /** Tells one opened form from the next, so a new one never inherits the last one's state. */
  id: number;
  open: FormOpen;
  heading: string;
  saveLabel: string;
  saved: (title: string, values: FormValues) => string;
}

/** The form a refused add or save reopens with. */
const reopened = (form: FormOpen): Editing =>
  form.uid
    ? { id: ++formSeq, open: form, heading: "Edit", saveLabel: "Save", saved: (t) => `Saved "${t}"` }
    : {
        id: ++formSeq,
        open: form,
        heading: form.new?.parent ? "New item" : "New task",
        saveLabel: "Add",
        saved: (t) => `Added "${t}"`,
      };

let bannerSeq = 0;
let formSeq = 0;
const message = (e: unknown) => (e instanceof Error ? e.message : String(e));

export function App({ ds, push }: { ds: DataSource; push?: Push }) {
  const [tab, setTab] = useState<Tab>(loadTab);
  // The view pushed inside the Views tab; none on the list screen.
  const [open, setOpen] = useState<Opened | undefined>(loadOpen);
  const openRef = useRef(open);
  openRef.current = open;
  // The view the last openView asked for, which a slide renders once its snapshot is taken.
  const wantOpen = useRef(open);
  // What is on screen once every task screen is popped.
  const rootRef = useRef<Visible>("views");
  // Rows and tasks ticked locally: the state asked for, and the revision of the write's answer
  // (null while in flight). Once a result that new arrives, the item's own state is trusted.
  const [ticks, setTicks] = useState<Map<string, Tick>>(new Map());
  const [busy, setBusy] = useState<Set<string>>(new Set());
  const [writes, setWrites] = useState(0);
  const [banner, setBanner] = useState<BannerState>();
  const tasks = useTaskStack();
  const top = tasks.stack.at(-1);
  // The task form, open or not; `saved` words the banner once the daemon has taken the write.
  const [editing, setEditing] = useState<Editing>();
  const editingRef = useRef(editing);
  editingRef.current = editing;
  // A delete awaiting its confirmation.
  // A completion of a task with open subtasks awaiting its confirmation, with the revision it saw.
  const [completing, setCompleting] = useState<{ uid: string; title: string; open: number; basis: BasedOn }>();
  const [deleting, setDeleting] = useState<{ uid: string; title: string; items: number; basis?: BasedOn }>();

  // Re-register the browser's subscription with the server on every start.
  useEffect(() => void push?.resync(), []);

  // A tapped notification reaches a window that is already open as a message from the worker.
  const selectRef = useRef<(t: Tab) => void>(() => {});
  useEffect(() => {
    const sw = navigator.serviceWorker;
    if (!sw) return;
    const onMessage = (e: Event) => {
      const data = (e as MessageEvent).data as { type?: string; uid?: string } | undefined;
      if (data?.type !== "open") return;
      // An open form keeps its typed text: the window is only brought forward.
      if (editingRef.current) return;
      if (data.uid) {
        if (tasks.current().at(-1) !== data.uid) tasks.open(data.uid);
      } else {
        selectRef.current("today");
      }
    };
    sw.addEventListener("message", onMessage);
    return () => sw.removeEventListener("message", onMessage);
  }, []);

  // A pushed or popped screen is in the DOM: the slide can take its snapshot.
  useLayoutEffect(committed);

  const connection = ds.connection.value;
  // The view on screen: a tab's own, or the one opened in the Views tab (none on the list).
  const onSettings = tab === "views" && open === "settings";
  const ref: ViewRef | undefined = tab === "views" ? (open === "settings" ? undefined : open) : { view: tab };
  rootRef.current = onSettings ? "settings" : (ref ?? "views");
  const visible: Visible = top ? { task: top } : rootRef.current;
  const view = ref ? ds.view(ref).value : undefined;
  const viewsList = ds.viewsList.value;
  // Any fetch will do for the date; prefer what is on screen: the view, or the list screen.
  const today =
    (tab === "views" && !open ? viewsList?.today : view?.today) ??
    ds.view({ view: "inbox" }).value?.today ??
    ds.view({ view: "today" }).value?.today ??
    viewsList?.today;

  // A list that is gone: back to the list screen, with a word about it. Subscribed before the
  // refresh below, so a remembered list that is gone is caught on the first fetch.
  useEffect(
    () =>
      ds.onGone((gone) => {
        const o = openRef.current;
        if (!o || o === "settings" || viewKey(o) !== viewKey(gone)) return;
        openRef.current = undefined;
        wantOpen.current = undefined;
        setOpen(undefined);
        saveOpen(undefined);
        setBanner({ id: ++bannerSeq, text: "That list is gone", undo: false });
      }),
    [ds],
  );

  // A task that is gone: one screen back, with a word about it. The visible target stays on that
  // task until it is popped, so pop and retarget here, not on the next render.
  useEffect(
    () =>
      ds.onTaskGone((uid) => {
        const s = tasks.current();
        if (s.at(-1) !== uid) return;
        tasks.pop();
        const prev = s.at(-2);
        ds.refresh(prev ? { task: prev } : rootRef.current).catch(() => {});
        setBanner({ id: ++bannerSeq, text: "That task is gone", undo: false });
      }),
    [ds],
  );

  const visibleKey = typeof visible === "string" ? visible : "task" in visible ? `task:${visible.task}` : viewKey(visible);
  useEffect(() => {
    ds.refresh(visible).catch(() => {});
  }, [visibleKey]);

  // Ticks the result on screen has caught up with are dropped; so are rows a view no longer has.
  const shown = top ? ds.task(top).value : undefined;
  useEffect(() => {
    const seen = top ? shown : view;
    if (!seen) return;
    const live = top ? undefined : new Set(view!.sections.flatMap((s) => s.rows.map((r) => r.uid)));
    setTicks((m) => {
      const next = new Map(
        [...m].filter(([u, t]) => (!live || live.has(u)) && (t.rev === null || seen.revision < t.rev)),
      );
      return next.size === m.size ? m : next;
    });
  }, [view, shown, top]);

  // A queued write the daemon later refused: untick the row and say why.
  useEffect(
    () =>
      ds.onRefusal((r) => {
        if (r.kind === "complete") {
          setTicks((t) => without(t, r.uid));
          setBanner({ id: ++bannerSeq, text: r.message, undo: false });
        } else if (r.kind === "add" || r.kind === "save") {
          const form = r.form;
          const verb = r.kind === "add" ? "add" : "save";
          setBanner({
            id: ++bannerSeq,
            text: `Could not ${verb} "${r.title}": ${r.message}`,
            undo: false,
            action: { label: "Edit", run: () => { setEditing(reopened(form)); setBanner(undefined); } },
          });
        } else if (r.kind === "delete") {
          setBanner({ id: ++bannerSeq, text: `Could not delete "${r.title}": ${r.message}`, undo: false });
        } else if (r.kind === "reopen") {
          setTicks((t) => without(t, r.uid));
          setBanner({ id: ++bannerSeq, text: `Could not reopen: ${r.message}`, undo: false });
        } else {
          setBanner({ id: ++bannerSeq, text: `Could not undo: ${r.message}`, undo: false });
        }
      }),
    [ds],
  );

  if (connection === "unpaired") return <Pairing />;
  if (connection === "updated") {
    return (
      <div class="app">
        <main class="screen">
          <p role="alert">Twydo was updated. Reload.</p>
          <button type="button" onClick={() => location.reload()}>
            Reload
          </button>
        </main>
      </div>
    );
  }

  const show = (text: string, undo: boolean) => setBanner({ id: ++bannerSeq, text, undo });
  const track = async <T,>(f: () => Promise<T>): Promise<T> => {
    setWrites((n) => n + 1);
    try {
      return await f();
    } finally {
      setWrites((n) => n - 1);
    }
  };

  /** Push a view in the Views tab, or pop back to the list; a tab re-tap passes no `slide`. */
  const openView = (r: Opened | undefined, slide = true) => {
    saveOpen(r);
    wantOpen.current = r;
    if (slide) navigate(r ? "forward" : "back", () => setOpen(wantOpen.current));
    else setOpen(r);
  };

  selectRef.current = (t) => select(t);
  const select = (t: Tab) => {
    // Tapping the Views tab again pops back to the list (iOS convention).
    // Any tab tap leaves the task screens; the active tab's own root shows.
    if (tasks.current().length > 0) tasks.clear();
    if (t === "views" && tab === "views") openView(undefined, false);
    setTab(t);
    try {
      localStorage.setItem(TAB_KEY, t);
    } catch {
      // storage unavailable: the tab just is not remembered
    }
  };

  /** Tick or untick: complete when `target` is true, else reopen. */
  async function toggle(uid: string, title: string, target: boolean, basis?: BasedOn) {
    setTicks((m) => new Map(m).set(uid, { target, rev: null }));
    setBusy((b) => new Set(b).add(uid));
    try {
      const r = await track(() => (target ? (basis ? ds.complete(uid, basis) : ds.complete(uid)) : ds.reopen(uid)));
      const t = tasks.current().at(-1);
      const now = t ? ds.task(t).value : ref ? ds.view(ref).value : undefined;
      setTicks((m) => {
        if (!m.has(uid)) return m;
        // The answer's result may already have arrived.
        if (now && now.revision >= r.revision) return without(m, uid);
        return new Map(m).set(uid, { target, rev: r.revision });
      });
      show(`${target ? "Completed" : "Reopened"} "${title}"`, true);
    } catch (e) {
      setTicks((m) => without(m, uid));
      show(message(e), false);
    } finally {
      setBusy((b) => {
        const n = new Set(b);
        n.delete(uid);
        return n;
      });
    }
  }

  /** Complete asks first when it would also complete open subtasks (new format). */
  function request(uid: string, title: string, target: boolean, family?: FamilyFacts | null) {
    const open = family?.open_subtasks ?? 0;
    const seen = top ? shown : view;
    if (!target || open === 0 || !seen) return toggle(uid, title, target);
    setCompleting({ uid, title, open, basis: { epoch: seen.epoch, revision: seen.revision } });
  }

  /** Open the form; the list picker needs the views list, which a task tab may not have fetched. */
  function openForm(e: Omit<Editing, "id">) {
    setEditing({ ...e, id: ++formSeq });
    if (!ds.viewsList.value) ds.loadViewsList().catch(() => {});
  }

  const refetch = () => ds.refresh(top ? { task: top } : rootRef.current).catch(() => {});

  function saved(e: Editing, title: string, values: FormValues, notices: string[] = []) {
    // Only this form closes: another may have been opened while its save was out.
    setEditing((cur) => (cur === e ? undefined : cur));
    // What the editor changed rides in the save's own banner, which still undoes the save.
    show([e.saved(title, values), ...notices].join(" "), true);
    refetch();
  }

  async function confirmDelete() {
    const d = deleting;
    if (!d) return;
    setDeleting(undefined);
    // Pop first: the refetch of the deleted task would otherwise raise "That task is gone".
    const prev = tasks.current().at(-2);
    tasks.pop();
    ds.refresh(prev ? { task: prev } : rootRef.current).catch(() => {});
    try {
      await track(() => (d.basis ? ds.remove(d.uid, d.title, d.basis) : ds.remove(d.uid, d.title)));
      show(`Deleted "${d.title}"`, true);
    } catch (e) {
      show(message(e), false);
    }
  }

  async function undo() {
    try {
      await track(() => ds.undo());
      setTicks(new Map());
      setBanner(undefined);
    } catch (e) {
      show(message(e), false);
    }
  }

  const offline = connection === "closed";
  // Offline, a task never fetched has nothing to show: opening it would be a bare back button.
  const openTask = (uid: string) => {
    if (offline && !ds.task(uid).value) return;
    tasks.open(uid);
  };
  const updated = view?.now.slice(11, 16);
  const canAdd = !offline && !!view?.capture;
  const onList = tab === "views" && !open && !top;
  const empty = emptyKind(ref);

  const viewTitle = titleOf(ref, view, viewsList).trim() || "Views";
  const prevTitle = tasks.stack.length > 1 ? ds.task(tasks.stack.at(-2)!).value?.task.title : undefined;
  const backLabel = prevTitle ?? viewTitle;

  return (
    <div class="app">
      {/* A cached view shows at once and refreshes in place; only offline dims it (spec §9.4). */}
      <main class={offline ? "screen is-offline" : "screen"}>
        {top && shown && (
          <TaskScreen
            key={top}
            result={shown}
            ticked={new Map([...ticks].map(([u, t]) => [u, t.target]))}
            // A tick stays locked until a result as new as its write arrives: a second write
            // would be planned against the displayed result, where it has not happened yet.
            busy={new Set([...busy, ...ticks.keys()])}
            disabled={offline}
            backLabel={backLabel}
            onBack={tasks.pop}
            onToggle={(uid, title, done) =>
              request(uid, title, done, uid === top ? shown.task.family : undefined)
            }
            onOpen={openTask}
            onEdit={() =>
              openForm({
                open: { uid: top, initial: shown.form.values, values: shown.form.values, opened: shown.form.basis },
                heading: "Edit",
                saveLabel: "Save",
                saved: (t) => `Saved "${t}"`,
              })
            }
            onAddItem={() =>
              openForm({
                open: { new: { collection: shown.task.list.id, parent: top } },
                heading: "New item",
                saveLabel: "Add",
                saved: (t) => `Added "${t}"`,
              })
            }
            onDelete={() =>
              setDeleting({
                uid: top,
                title: shown.task.title,
                items: shown.children.length,
                // New format only: the delete is checked against the family the sheet showed.
                basis: shown.task.family ? { epoch: shown.epoch, revision: shown.revision } : undefined,
              })
            }
          />
        )}
        {top && !shown && (
          <button type="button" class="back" onClick={tasks.pop}>
            <ChevronLeftIcon />
            {backLabel}
          </button>
        )}
        {!top && tab === "views" && open && (
          <button type="button" class="back" onClick={() => openView(undefined)}>
            <ChevronLeftIcon />
            Views
          </button>
        )}
        {!top && (
          <header class="large-title">
            <h1>{onList ? "Views" : onSettings ? "Settings" : titleOf(ref, view, viewsList)}</h1>
            {view && <span class="count">{view.open_count}</span>}
            {onList && (
              <button type="button" class="icon-button" aria-label="Settings" onClick={() => openView("settings")}>
                <GearIcon />
              </button>
            )}
          </header>
        )}
        {!top && onList && viewsList && <ViewsScreen list={viewsList} day={dayOf(today)} onOpen={(r) => openView(r)} />}
        {!top && onSettings && <SettingsScreen settings={ds.settings.value} push={push} />}
        {!top && !onList && view?.sync?.attention && <SyncWarning sync={view.sync} />}
        {!top && !onList && view?.reminders && <RemindersWarning reminders={view.reminders} />}
        {offline && <Offline updated={updated} onRetry={() => location.reload()} />}
        {(top ? !shown : onList ? !viewsList : onSettings ? ds.settings.value === undefined : !view) && !offline && (
          <div class="loading" role="status" aria-label="Loading">
            <SpinnerIcon />
          </div>
        )}
        {!top && view && (
          <TaskList
            key={visibleKey}
            view={view}
            done={new Set([...ticks].filter(([, t]) => t.target).map(([u]) => u))}
            busy={busy}
            disabled={offline}
            empty={<EmptyList kind={empty} day={dayOf(today)} canAdd={canAdd} />}
            onToggle={(row) => request(row.uid, row.title, true, row.family)}
            onOpen={(row) => openTask(row.uid)}
          />
        )}
      </main>
      {banner && (
        <Banner
          banner={banner}
          undoDisabled={writes > 0}
          onUndo={undo}
          onDismiss={() => setBanner((b) => (b?.id !== banner.id ? b : undefined))}
        />
      )}
      {!offline && !onList && !onSettings && !top && (
        <button
          type="button"
          class="fab"
          aria-label="New task"
          disabled={!view?.capture}
          onClick={() => {
            const c = view!.capture!;
            openForm({
              open: { new: { collection: c.collection, due: c.due } },
              heading: "New task",
              saveLabel: "Add",
              saved: (t, v) => (v.list === c.collection ? `Added "${t}" to ${c.name}` : `Added "${t}"`),
            });
          }}>
          <PlusIcon />
        </button>
      )}
      <TabBar tab={tab} day={dayOf(today)} onSelect={select} />
      {editing && (
        <TaskForm
          key={editing.id}
          ds={ds}
          open={editing.open}
          lists={viewsList}
          heading={editing.heading}
          saveLabel={editing.saveLabel}
          onSaved={(t, v, n) => saved(editing, t, v, n)}
          onCancel={() => setEditing(undefined)}
        />
      )}
      {completing && (
        <ConfirmSheet
          title={`Complete "${completing.title}" and its ${completing.open} open ${completing.open === 1 ? "subtask" : "subtasks"}?`}
          confirmLabel="Complete"
          onConfirm={() => {
            const c = completing;
            setCompleting(undefined);
            void toggle(c.uid, c.title, true, c.basis);
          }}
          onCancel={() => setCompleting(undefined)}
        />
      )}
      {deleting && (
        <ConfirmSheet
          title={deleting.items > 0 ? `Delete "${deleting.title}" and its ${deleting.items} items?` : `Delete "${deleting.title}"?`}
          confirmLabel="Delete"
          destructive
          onConfirm={confirmDelete}
          onCancel={() => setDeleting(undefined)}
        />
      )}
    </div>
  );
}

function EmptyList({ kind, day, canAdd }: { kind: "inbox" | "today" | "other"; day: string; canAdd: boolean }) {
  return (
    <div class="empty">
      <span class="empty-icon">
        {kind === "today" ? (
          <CalendarDayIcon day={day} size={72} />
        ) : kind === "inbox" ? (
          <MailboxIcon size={72} />
        ) : (
          <ListIcon size={72} />
        )}
      </span>
      <p class="empty-title">Nothing here</p>
      {canAdd && <p class="empty-hint">Tap + to add a new task</p>}
    </div>
  );
}
