import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/preact";
import { signal } from "@preact/signals";
import type { DataSource, Connection, Refusal, ViewRef } from "../data";
import type { ChildRow, SettingsGetResult, TasksGetResult, ViewsGetResult, ViewsListResult, ViewRow } from "../gen/protocol";
import { answer, vals } from "../formFixtures";
import { taskHash } from "../route";
import { App } from "../App";
import type { Push, PushState } from "../push";

const row = (uid: string, title: string, extra: Partial<ViewRow> = {}): ViewRow => ({
  uid,
  title,
  completed: false,
  conflict: false,
  depth: 0,
  due_today: false,
  overdue: false,
  pending: false,
  repeats: false,
  list: { id: "c1", name: "Inbox" },
  ...extra,
});

const mkView = (title: string, rows: ViewRow[], due: string | null = null): ViewsGetResult => ({
  epoch: "e",
  revision: 1,
  now: "2026-11-17T09:00:00+01:00",
  today: "2026-11-17",
  title,
  open_count: rows.length,
  sections: [{ group: "today", label: null, rows }],
  capture: { collection: "c1", name: "Inbox", due },
});

const viewsListResult = (): ViewsListResult => ({
  epoch: "e",
  revision: 1,
  now: "2026-11-17T09:00:00+01:00",
  today: "2026-11-17",
  entries: [
    { view: { view: "inbox" }, name: "Inbox", color: null, open_count: 3, due_count: 0 },
    { view: { view: "today" }, name: "Today", color: null, open_count: 5, due_count: 2 },
    { view: { view: "all" }, name: "All", color: null, open_count: 0, due_count: 0 },
    { heading: "Lists" },
    { view: { view: "list", list: "c9" }, name: "Bills", color: "#ff0000", open_count: 4, due_count: 0 },
  ],
});

const family = (open_subtasks: number, addable = true) => ({ open_subtasks, addable });

const settingsResult = (): SettingsGetResult => ({
  version: "0.7.1",
  protocol: 8,
  server: "dav.example.net",
  sync: { attention: false, headline: "Synced", last_success: "2026-11-17T08:42:00Z" },
});
const openSettings = () => {
  fireEvent.click(screen.getByRole("tab", { name: "Views" }));
  fireEvent.click(screen.getByRole("button", { name: "Settings" }));
};
const child = (uid: string, title: string, extra: Partial<ChildRow> = {}): ChildRow => ({
  uid,
  title,
  completed: false,
  due_today: false,
  overdue: false,
  pending: false,
  has_note: false,
  child_count: 0,
  ...extra,
});

const taskResult = (
  uid: string,
  title: string,
  extra: Partial<TasksGetResult["task"]> = {},
  children: ChildRow[] = [],
): TasksGetResult => ({
  epoch: "e",
  revision: 1,
  now: "2026-11-17T09:00:00+01:00",
  today: "2026-11-17",
  task: {
    uid,
    title,
    list: { id: "c1", name: "Inbox" },
    overdue: false,
    due_today: false,
    alerts: [],
    warnings: [],
    conflict: false,
    completed: false,
    pending: false,
    ...extra,
  },
  children,
  form: {
    fields: [],
    values: { alert: "", due: "", list: "c1", notes: "", repeat: "", start: "", title },
    previews: [],
    alert_editable: true,
    basis: { repeat: "FREQ=DAILY", alert: "none", is_subtask: false, series_due: null },
  },
});

let taskGone: (uid: string) => void = () => {};
let gone: (r: ViewRef) => void = () => {};
let refusal: (r: Refusal) => void = () => {};

function fake(over: Partial<Record<string, unknown>> = {}) {
  const inbox = signal<ViewsGetResult | undefined>(
    mkView("Inbox", [row("u1", "Buy milk", { note: "2%" }), row("u2", "Call the plumber")]),
  );
  const today = signal<ViewsGetResult | undefined>(mkView("Today", [row("u3", "Pay the invoice")], "2026-11-17"));
  const all = signal<ViewsGetResult | undefined>(mkView("All", [row("u4", "Everything else")]));
  const bills = signal<ViewsGetResult | undefined>(mkView("Bills", [row("u5", "Pay rent")]));
  const tasks = new Map<string, ReturnType<typeof signal<TasksGetResult | undefined>>>();
  const taskSignal = (uid: string) => {
    if (!tasks.has(uid)) tasks.set(uid, signal<TasksGetResult | undefined>(undefined));
    return tasks.get(uid)!;
  };
  taskSignal("u1").value = taskResult("u1", "Buy milk", { note: "2%" });
  const connection = signal<Connection>("open");
  const fresh = signal(true);
  const ds = {
    view: (n: ViewRef) =>
      n.view === "today" ? today : n.view === "all" ? all : n.view === "list" ? bills : inbox,
    task: (uid: string) => taskSignal(uid),
    onTaskGone: vi.fn((cb: (uid: string) => void) => {
      taskGone = cb;
      return () => {};
    }),
    reopen: vi.fn(async () => ({ outcome: "applied", op_id: "o", revision: 2, message: "ok" })),
    viewsList: signal(viewsListResult()),
    settings: signal<SettingsGetResult | null | undefined>(settingsResult()),
    onGone: vi.fn((cb: (r: ViewRef) => void) => {
      gone = cb;
      return () => {};
    }),
    connection,
    fresh,
    refresh: vi.fn(async () => {}),
    loadViewsList: vi.fn(async () => {}),
    complete: vi.fn(async () => ({ outcome: "applied", op_id: "o", revision: 2, message: "ok" })),
    checkForm: vi.fn(async () => answer({}, vals({ title: "Water plants" }))),
    save: vi.fn(async () => ({ outcome: "applied", op_id: "o", revision: 2, message: "ok" })),
    remove: vi.fn(async () => ({ outcome: "applied", op_id: "o", revision: 3, message: "ok" })),
    undo: vi.fn(async () => ({ outcome: "applied", op_id: "o", revision: 3, message: "ok" })),
    onRefusal: vi.fn((cb: (r: Refusal) => void) => {
      refusal = cb;
      return () => {};
    }),
    dispose: vi.fn(),
    ...over,
  } as unknown as DataSource & { complete: any; checkForm: any; save: any; remove: any; undo: any; reopen: any; refresh: any; loadViewsList: any };
  return { ds, connection, fresh, inbox, bills, taskSignal };
}

beforeEach(() => {
  localStorage.clear();
  history.replaceState(null, "", "/");
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

describe("tabs", () => {
  it("tabs are Inbox, Today then Views with aria-labels", () => {
    const { ds } = fake();
    render(<App ds={ds} />);
    const tabs = screen.getAllByRole("tab");
    expect(tabs.map((t) => t.getAttribute("aria-label"))).toEqual(["Inbox", "Today", "Views"]);
    expect(tabs[0]!.getAttribute("aria-selected")).toBe("true");
  });

  it("calendar icon shows today's day", () => {
    const { ds } = fake();
    render(<App ds={ds} />);
    expect(screen.getByLabelText("Today").textContent).toContain("17");
  });

  it("remembers last tab", () => {
    const { ds } = fake();
    const first = render(<App ds={ds} />);
    fireEvent.click(screen.getByLabelText("Today"));
    expect(localStorage.getItem("twydo.tab")).toBe("today");
    first.unmount();
    render(<App ds={ds} />);
    expect(screen.getByLabelText("Today").getAttribute("aria-selected")).toBe("true");
    expect(screen.getByRole("heading", { level: 1 }).textContent).toContain("Today");
  });
});

describe("completing", () => {
  it("completed row is checked and disabled", () => {
    const { ds } = fake({
      view: () =>
        signal(mkView("Inbox", [row("u9", "Already done", { completed: true }), row("u8", "Still open")])),
    });
    render(<App ds={ds} />);
    const box = screen.getByLabelText("Complete Already done") as HTMLButtonElement;
    expect(box.getAttribute("aria-checked")).toBe("true");
    expect(box.disabled).toBe(true);
    const open = screen.getByLabelText("Complete Still open") as HTMLButtonElement;
    expect(open.getAttribute("aria-checked")).toBe("false");
    expect(open.disabled).toBe(false);
  });

  it("tapping checkbox completes and shows undo banner", async () => {
    const { ds } = fake();
    render(<App ds={ds} />);
    fireEvent.click(screen.getByLabelText("Complete Buy milk"));
    expect(ds.complete).toHaveBeenCalledWith("u1");
    expect(await screen.findByText('Completed "Buy milk"')).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Undo" }));
    expect(ds.undo).toHaveBeenCalled();
  });

  it("a repeating row that stays in the view is open again after the newer view", async () => {
    const { ds, inbox } = fake();
    render(<App ds={ds} />);
    const box = screen.getByLabelText("Complete Buy milk") as HTMLButtonElement;
    fireEvent.click(box);
    await screen.findByText('Completed "Buy milk"');
    expect(box.getAttribute("aria-checked")).toBe("true");
    expect(box.disabled).toBe(true);
    // The next occurrence: same uid, open again, in a view at the write's revision.
    inbox.value = {
      ...mkView("Inbox", [row("u1", "Buy milk", { repeats: true }), row("u2", "Call the plumber")]),
      revision: 2,
    };
    await waitFor(() => expect(box.getAttribute("aria-checked")).toBe("false"));
    expect(box.disabled).toBe(false);
  });

  it("a queued write later refused unticks the row and shows the message", async () => {
    const { ds } = fake({
      complete: vi.fn(async () => ({ outcome: "queued", op_id: "o", revision: 2, message: "queued" })),
    });
    render(<App ds={ds} />);
    const box = screen.getByLabelText("Complete Buy milk") as HTMLButtonElement;
    fireEvent.click(box);
    await screen.findByText('Completed "Buy milk"');
    expect(box.getAttribute("aria-checked")).toBe("true");
    refusal({ kind: "complete", uid: "u1", message: "The task was deleted on the server" });
    expect(await screen.findByText("The task was deleted on the server")).toBeTruthy();
    await waitFor(() => expect(box.getAttribute("aria-checked")).toBe("false"));
  });

  it("a refused queued undo shows a banner", async () => {
    const { ds } = fake();
    render(<App ds={ds} />);
    refusal({ kind: "undo", message: "Nothing to undo" });
    expect(await screen.findByText("Could not undo: Nothing to undo")).toBeTruthy();
  });

  it("new banner replaces old", async () => {
    const { ds } = fake();
    render(<App ds={ds} />);
    fireEvent.click(screen.getByLabelText("Complete Buy milk"));
    await screen.findByText('Completed "Buy milk"');
    fireEvent.click(screen.getByLabelText("Complete Call the plumber"));
    await screen.findByText('Completed "Call the plumber"');
    expect(screen.queryByText('Completed "Buy milk"')).toBeNull();
    expect(screen.getAllByRole("status")).toHaveLength(1);
  });

  it("refusal unticks and shows message", async () => {
    const { ds } = fake({
      complete: vi.fn(async () => {
        throw new Error("The task changed on the server");
      }),
    });
    render(<App ds={ds} />);
    const box = screen.getByLabelText("Complete Buy milk") as HTMLButtonElement;
    fireEvent.click(box);
    expect(await screen.findByText("The task changed on the server")).toBeTruthy();
    await waitFor(() => expect(box.getAttribute("aria-checked")).toBe("false"));
  });

  it("banner disappears after 4 seconds", async () => {
    vi.useFakeTimers();
    const { ds } = fake();
    render(<App ds={ds} />);
    fireEvent.click(screen.getByLabelText("Complete Buy milk"));
    await vi.advanceTimersByTimeAsync(10);
    expect(screen.queryByText('Completed "Buy milk"')).not.toBeNull();
    await vi.advanceTimersByTimeAsync(4100);
    expect(screen.queryByText('Completed "Buy milk"')).toBeNull();
  });
});

describe("capture", () => {
  // (new task from the FAB is covered under "editing")
  it("New task is disabled until the view and its capture target have arrived", () => {
    const inbox = signal<ViewsGetResult | undefined>(undefined);
    const { ds } = fake({ view: () => inbox });
    render(<App ds={ds} />);
    const fab = screen.getByLabelText("New task") as HTMLButtonElement;
    expect(fab.disabled).toBe(true);
    inbox.value = mkView("Inbox", [row("u1", "Buy milk")]);
    return waitFor(() => expect(fab.disabled).toBe(false));
  });

});

describe("connection", () => {
  it("unpaired shows pairing", () => {
    const { ds, connection } = fake();
    connection.value = "unpaired";
    render(<App ds={ds} />);
    expect(screen.getByText("Add Twydo to your Home Screen first, then pair inside the app.")).toBeTruthy();
    expect(screen.getByLabelText("Pairing code")).toBeTruthy();
  });

  it("closed connection shows offline state", () => {
    const { ds, connection, fresh } = fake();
    connection.value = "closed";
    fresh.value = false;
    render(<App ds={ds} />);
    expect(screen.getByText("Can't reach Twydo")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Retry" })).toBeTruthy();
    expect(screen.getByText(/last updated/)).toBeTruthy();
    expect(screen.getByText("Buy milk")).toBeTruthy();
  });
});

describe("polish", () => {
  it("shows a cached view while it refreshes, with no label and not dimmed", () => {
    const { ds, fresh } = fake();
    fresh.value = false;
    const { container } = render(<App ds={ds} />);
    expect(screen.getByText("Buy milk")).toBeTruthy();
    expect(screen.queryByText(/Updating/)).toBeNull();
    expect(screen.queryByRole("status", { name: "Loading" })).toBeNull();
    expect(container.querySelector("main")!.className).toBe("screen");
    expect(screen.queryByText("Can't reach Twydo")).toBeNull();
  });

  it("shows a spinner on the first load, then the view", async () => {
    const { ds, inbox } = fake();
    inbox.value = undefined;
    render(<App ds={ds} />);
    expect(screen.getByRole("status", { name: "Loading" })).toBeTruthy();
    inbox.value = mkView("Inbox", [row("u1", "Buy milk")]);
    expect(await screen.findByText("Buy milk")).toBeTruthy();
    expect(screen.queryByRole("status", { name: "Loading" })).toBeNull();
  });

  it("no spinner when offline before any view", () => {
    const { ds, inbox, connection } = fake();
    inbox.value = undefined;
    connection.value = "closed";
    render(<App ds={ds} />);
    expect(screen.queryByRole("status", { name: "Loading" })).toBeNull();
    expect(screen.getByText("Can't reach Twydo")).toBeTruthy();
  });

  it("an empty list shows its icon, Nothing here and how to add", () => {
    const { ds, inbox } = fake();
    inbox.value = mkView("Inbox", []);
    const { container } = render(<App ds={ds} />);
    expect(screen.getByText("Nothing here").className).toBe("empty-title");
    expect(screen.getByText("Tap + to add a new task")).toBeTruthy();
    expect(container.querySelector(".empty svg")).toBeTruthy();
  });

  it("an empty Today shows the calendar with today's day", () => {
    localStorage.setItem("twydo.tab", "today");
    const { ds } = fake();
    (ds.view({ view: "today" }) as any).value = mkView("Today", [], "2026-11-17");
    const { container } = render(<App ds={ds} />);
    expect(container.querySelector(".empty svg")!.textContent).toBe("17");
  });

  it("an empty list offline does not suggest adding", () => {
    const { ds, inbox, connection } = fake();
    inbox.value = mkView("Inbox", []);
    connection.value = "closed";
    render(<App ds={ds} />);
    expect(screen.getByText("Nothing here")).toBeTruthy();
    expect(screen.queryByText("Tap + to add a new task")).toBeNull();
  });

  it("a row a refresh dropped animates out, then goes", async () => {
    vi.useFakeTimers();
    const { ds, inbox } = fake();
    render(<App ds={ds} />);
    inbox.value = { ...mkView("Inbox", [row("u2", "Call the plumber"), row("u4", "New one")]), revision: 2 };
    await vi.advanceTimersByTimeAsync(0);
    const gone = screen.getByText("Buy milk").closest("li")!;
    expect(gone.classList.contains("leaving")).toBe(true);
    expect(gone.getAttribute("aria-hidden")).toBe("true");
    expect(screen.getByText("New one").closest("li")!.classList.contains("entering")).toBe(true);
    expect(screen.getByText("Call the plumber").closest("li")!.className).toBe("row");
    await vi.advanceTimersByTimeAsync(400);
    expect(screen.queryByText("Buy milk")).toBeNull();
  });

  it("a completed row leaves ticked", async () => {
    vi.useFakeTimers();
    const { ds, inbox } = fake();
    render(<App ds={ds} />);
    fireEvent.click(screen.getByLabelText("Complete Buy milk"));
    await vi.advanceTimersByTimeAsync(0);
    inbox.value = { ...mkView("Inbox", [row("u2", "Call the plumber")]), revision: 2 };
    await vi.advanceTimersByTimeAsync(0);
    const li = screen.getByText("Buy milk").closest("li")!;
    expect(li.className).toContain("leaving");
    expect(li.className).toContain("done");
  });

  it("switching tabs shows the other list without animating it in", () => {
    const { ds } = fake();
    render(<App ds={ds} />);
    fireEvent.click(screen.getByLabelText("Today"));
    expect(screen.getByText("Pay the invoice").closest("li")!.className).toBe("row");
    expect(screen.queryByText("Buy milk")).toBeNull();
  });

  it("undo is disabled while a write is pending", async () => {
    let release!: () => void;
    const { ds } = fake();
    render(<App ds={ds} />);
    fireEvent.click(screen.getByLabelText("Complete Buy milk"));
    await screen.findByText('Completed "Buy milk"');
    ds.complete = vi.fn(
      () => new Promise((r) => (release = () => r({ outcome: "applied", op_id: "o", revision: 2, message: "" }))),
    ) as any;
    fireEvent.click(screen.getByLabelText("Complete Call the plumber"));
    const undo = screen.getByRole("button", { name: "Undo" }) as HTMLButtonElement;
    await waitFor(() => expect(undo.disabled).toBe(true));
    release();
    await screen.findByText('Completed "Call the plumber"');
    expect((screen.getByRole("button", { name: "Undo" }) as HTMLButtonElement).disabled).toBe(false);
  });

  it("checkboxes and + are disabled or hidden when offline", () => {
    const { ds, connection } = fake();
    connection.value = "closed";
    render(<App ds={ds} />);
    expect((screen.getByLabelText("Complete Buy milk") as HTMLButtonElement).disabled).toBe(true);
    expect(screen.queryByLabelText("New task")).toBeNull();
  });

  it("offline dims the screen without taking the offline message's styles", () => {
    const { ds, connection } = fake();
    connection.value = "closed";
    const { container } = render(<App ds={ds} />);
    // `.offline` centres the "Can't reach Twydo" box; the screen must not match it.
    expect(container.querySelector("main")!.className).toBe("screen is-offline");
  });

  it("renders markup in a title as literal text", () => {
    const evil = "<img src=x onerror=alert(1)>";
    const { ds } = fake();
    (ds.view({ view: "inbox" }) as any).value = mkView("Inbox", [row("u9", evil)]);
    const { container } = render(<App ds={ds} />);
    expect(screen.getByText(evil)).toBeTruthy();
    expect(container.querySelector("img")).toBeNull();
  });
});

describe("sync warning", () => {
  const failing = {
    attention: true,
    headline: "Sync failing",
    detail: "Cannot reach the server. Next try 14:10.",
    last_success: null,
  };

  it("shows sync warning when attention", () => {
    const { ds } = fake();
    const inbox = ds.view({ view: "inbox" }) as unknown as { value: ViewsGetResult };
    inbox.value = { ...inbox.value, sync: failing };
    render(<App ds={ds} />);
    const alert = screen.getByRole("alert");
    expect(alert.textContent).toContain("Sync failing");
    expect(alert.textContent).toContain("Cannot reach the server. Next try 14:10.");
  });

  it("no warning when all is well", () => {
    const { ds } = fake();
    const inbox = ds.view({ view: "inbox" }) as unknown as { value: ViewsGetResult };
    inbox.value = { ...inbox.value, sync: { ...failing, attention: false } };
    render(<App ds={ds} />);
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.queryByText("Sync failing")).toBeNull();
  });

  it("warning clears on refetch", async () => {
    const { ds } = fake();
    const inbox = ds.view({ view: "inbox" }) as unknown as { value: ViewsGetResult };
    inbox.value = { ...inbox.value, sync: failing };
    render(<App ds={ds} />);
    expect(screen.getByRole("alert")).toBeTruthy();
    inbox.value = { ...inbox.value, sync: { attention: false, headline: "Synced" } };
    await waitFor(() => expect(screen.queryByRole("alert")).toBeNull());
  });
});

describe("views tab", () => {
  const openViewsTab = () => fireEvent.click(screen.getByRole("tab", { name: "Views" }));
  const back = () => screen.queryByRole("button", { name: "Views" });

  it("lists headings and one button per entry with its counts", () => {
    const { ds } = fake();
    render(<App ds={ds} />);
    openViewsTab();
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Views");
    expect(screen.getByText("Lists")).toBeTruthy();
    const today = screen.getByRole("button", { name: /Today/ });
    expect(today.querySelector(".view-due")!.textContent).toBe("2");
    expect(today.querySelector(".view-due")!.getAttribute("aria-label")).toBe("2 due");
    expect(today.querySelector(".view-total")!.textContent).toBe("5");
    expect(today.textContent!.indexOf("2")).toBeLessThan(today.textContent!.indexOf("5"));
    expect(screen.getByRole("button", { name: /Bills/ })).toBeTruthy();
    expect(screen.getByRole("button", { name: /All/ }).textContent).toBe("All");
  });

  it("tapping an entry opens the view with a back button", () => {
    const { ds } = fake();
    render(<App ds={ds} />);
    openViewsTab();
    fireEvent.click(screen.getByRole("button", { name: /All/ }));
    expect(screen.getByRole("heading", { level: 1 }).textContent).toContain("All");
    expect(screen.getByText("Everything else")).toBeTruthy();
    fireEvent.click(back()!);
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Views");
    expect(back()).toBeNull();
  });

  it("the Inbox entry opens inside the Views tab", () => {
    const { ds } = fake();
    render(<App ds={ds} />);
    openViewsTab();
    fireEvent.click(screen.getByRole("button", { name: /Inbox/ }));
    expect(screen.getByRole("tab", { name: "Views" }).getAttribute("aria-selected")).toBe("true");
    expect(screen.getByText("Buy milk")).toBeTruthy();
    expect(back()).toBeTruthy();
  });

  it("tapping the Views tab again pops to the list", () => {
    const { ds } = fake();
    render(<App ds={ds} />);
    openViewsTab();
    fireEvent.click(screen.getByRole("button", { name: /All/ }));
    openViewsTab();
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Views");
  });

  it("an open view survives a tab switch and a reload", () => {
    const { ds } = fake();
    const first = render(<App ds={ds} />);
    openViewsTab();
    fireEvent.click(screen.getByRole("button", { name: /All/ }));
    fireEvent.click(screen.getByRole("tab", { name: "Today" }));
    expect(screen.getByRole("heading", { level: 1 }).textContent).toContain("Today");
    openViewsTab();
    expect(screen.getByRole("heading", { level: 1 }).textContent).toContain("All");
    first.unmount();
    render(<App ds={ds} />);
    expect(screen.getByRole("heading", { level: 1 }).textContent).toContain("All");
  });

  it("dates the tab icon from the views list on a cold reload into it", () => {
    const { ds } = fake();
    localStorage.setItem("twydo.tab", "views");
    (ds.view({ view: "inbox" }) as any).value = undefined;
    (ds.view({ view: "today" }) as any).value = undefined;
    (ds.viewsList as any).value = { ...viewsListResult(), today: "2026-11-23" };
    render(<App ds={ds} />);
    expect(screen.getByLabelText("Today").textContent).toContain("23");
  });

  it("a deleted open list pops back with a banner", async () => {
    const { ds } = fake();
    render(<App ds={ds} />);
    openViewsTab();
    fireEvent.click(screen.getByRole("button", { name: /Bills/ }));
    expect(localStorage.getItem("twydo.open")).toContain("c9");
    gone({ view: "list", list: "c9" });
    expect(await screen.findByText("That list is gone")).toBeTruthy();
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Views");
    expect(localStorage.getItem("twydo.open")).toBeNull();
  });

  it("a remembered list that is gone pops back on the first fetch", async () => {
    localStorage.setItem("twydo.tab", "views");
    localStorage.setItem("twydo.open", JSON.stringify({ view: "list", list: "c9" }));
    const { ds } = fake({
      refresh: vi.fn(async (v: unknown) => {
        if (v !== "views") gone({ view: "list", list: "c9" });
      }),
    });
    render(<App ds={ds} />);
    expect(await screen.findByText("That list is gone")).toBeTruthy();
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Views");
  });

  it("malformed remembered state counts as absent", () => {
    localStorage.setItem("twydo.tab", "views");
    localStorage.setItem("twydo.open", "{nope");
    const { ds } = fake();
    render(<App ds={ds} />);
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Views");
  });

  it("has no New task button on the list, but has one in an opened view", () => {
    const { ds } = fake();
    render(<App ds={ds} />);
    openViewsTab();
    expect(screen.queryByLabelText("New task")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: /All/ }));
    expect(screen.getByLabelText("New task")).toBeTruthy();
  });

  it("shows the spinner while the views list first loads", () => {
    const { ds } = fake({ viewsList: signal(undefined) });
    render(<App ds={ds} />);
    openViewsTab();
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Views");
    expect(screen.getByRole("status", { name: "Loading" })).toBeTruthy();
  });

  it("titles an opened view from the list until its first fetch", () => {
    localStorage.setItem("twydo.tab", "views");
    localStorage.setItem("twydo.open", JSON.stringify({ view: "list", list: "c9" }));
    const { ds, bills } = fake();
    bills.value = undefined;
    render(<App ds={ds} />);
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Bills");
  });

  it("keeps the title's height when nothing names the view yet", () => {
    localStorage.setItem("twydo.tab", "views");
    localStorage.setItem("twydo.open", JSON.stringify({ view: "list", list: "zz" }));
    const { ds, bills } = fake({ viewsList: signal(undefined) });
    (bills as any).value = undefined;
    render(<App ds={ds} />);
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("\u00a0");
  });

  it.each([
    [{ view: "bogus" }],
    [{ view: "list" }],
    [{ view: "all", list: "c9" }],
    [{ view: "list", list: 5 }],
  ])("remembered %j is treated as absent", (stored) => {
    localStorage.setItem("twydo.tab", "views");
    localStorage.setItem("twydo.open", JSON.stringify(stored));
    const { ds } = fake();
    render(<App ds={ds} />);
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Views");
    expect(screen.getByText("Lists")).toBeTruthy();
  });
});

describe("task screen", () => {
  const openU1 = () => fireEvent.click(screen.getByText("Buy milk"));

  it("tapping a row pushes the task screen", () => {
    const { ds } = fake();
    render(<App ds={ds} />);
    openU1();
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Buy milk");
    expect(location.hash).toBe("#/task/u1");
    expect(screen.getByRole("button", { name: "Inbox" })).toBeTruthy();
    expect(screen.queryByLabelText("New task")).toBeNull();
    expect(ds.refresh).toHaveBeenLastCalledWith({ task: "u1" });
  });

  it("shows every detail field", () => {
    const { ds, taskSignal } = fake();
    taskSignal("u1").value = taskResult("u1", "Buy milk", {
      due: "Today 17:00",
      repeat: "Every week",
      alerts: ["At due time", "10 minutes before"],
      start: "Yesterday",
      parent: { uid: "p1", title: "Groceries" },
      warnings: ["Unknown repeat rule"],
      blocked: "Edits are off",
      conflict: true,
      list: { id: "c1", name: "Inbox", color: "#ff0000" },
      note: "See https://example.com/milk.\nthanks",
    });
    render(<App ds={ds} />);
    openU1();
    expect(screen.getByRole("button", { name: "Inbox" })).toBeTruthy();
    for (const t of ["Due", "Repeat", "Alert", "Start", "In"]) expect(screen.getByText(t)).toBeTruthy();
    for (const t of ["Today 17:00", "Every week", "At due time", "10 minutes before", "Yesterday"]) {
      expect(screen.getByText(t)).toBeTruthy();
    }
    expect(screen.getByRole("button", { name: "Groceries" })).toBeTruthy();
    expect(screen.getByText("! Unknown repeat rule")).toBeTruthy();
    expect(screen.getByText("Read-only: Edits are off")).toBeTruthy();
    expect(screen.getByText("This task has a sync conflict. Resolve it in tdo.")).toBeTruthy();
    const link = screen.getByRole("link", { name: "https://example.com/milk" });
    expect(link.getAttribute("href")).toBe("https://example.com/milk");
    expect(link.getAttribute("rel")).toBe("noopener");
  });

  it("shows tags", () => {
    const { ds, taskSignal } = fake();
    taskSignal("u1").value = taskResult("u1", "Buy milk", { tags: ["invoice", "pay\u0007later"] });
    render(<App ds={ds} />);
    openU1();
    expect(screen.getByText("Tags")).toBeTruthy();
    expect(screen.getByText("invoice, pay later")).toBeTruthy();
    act(() => {
      taskSignal("u1").value = taskResult("u1", "Buy milk", { tags: [] });
    });
    expect(screen.queryByText("Tags")).toBeNull();
  });

  it("shows the series date of a moved occurrence", () => {
    const { ds, taskSignal } = fake();
    taskSignal("u1").value = taskResult("u1", "Buy milk", { due: "Mon 28 Dec", series_due: "31 Dec" });
    render(<App ds={ds} />);
    openU1();
    expect(screen.getByText("Mon 28 Dec (series: 31 Dec)")).toBeTruthy();
  });

  it("ticks and unticks children", async () => {
    const { ds, taskSignal } = fake();
    taskSignal("u1").value = taskResult("u1", "Buy milk", {}, [child("c1", "Skim"), child("c2", "Whole", { completed: true })]);
    render(<App ds={ds} />);
    openU1();
    expect(screen.getByText("Items \u00b7 1 open")).toBeTruthy();
    fireEvent.click(screen.getByLabelText("Complete Skim"));
    expect(ds.complete).toHaveBeenCalledWith("c1");
    expect(await screen.findByText('Completed "Skim"')).toBeTruthy();
    const done = screen.getByLabelText("Reopen Whole") as HTMLButtonElement;
    expect(done.disabled).toBe(false);
    fireEvent.click(done);
    expect(ds.reopen).toHaveBeenCalledWith("c2");
    expect(await screen.findByText('Reopened "Whole"')).toBeTruthy();
  });

  it("a toggled child stays locked until a result as new as its write arrives", async () => {
    // A second tap before the refetch would be planned against the displayed result, in which
    // the child is still in its old state, and refused ("task is already completed").
    const { ds, taskSignal } = fake();
    taskSignal("u1").value = taskResult("u1", "Buy milk", {}, [child("c2", "Whole", { completed: true })]);
    render(<App ds={ds} />);
    openU1();
    fireEvent.click(screen.getByLabelText("Reopen Whole"));
    expect(await screen.findByText('Reopened "Whole"')).toBeTruthy();
    expect((screen.getByLabelText("Complete Whole") as HTMLButtonElement).disabled).toBe(true);
    taskSignal("u1").value = { ...taskResult("u1", "Buy milk", {}, [child("c2", "Whole")]), revision: 2 };
    await waitFor(() => expect((screen.getByLabelText("Complete Whole") as HTMLButtonElement).disabled).toBe(false));
  });

  it("a refused child toggle rolls back", async () => {
    const { ds, taskSignal } = fake();
    ds.complete.mockRejectedValueOnce(new Error("Refused: stale"));
    taskSignal("u1").value = taskResult("u1", "Buy milk", {}, [child("c1", "Skim")]);
    render(<App ds={ds} />);
    openU1();
    fireEvent.click(screen.getByLabelText("Complete Skim"));
    expect(await screen.findByText("Refused: stale")).toBeTruthy();
    expect(screen.getByLabelText("Complete Skim").getAttribute("aria-checked")).toBe("false");
  });

  it("opening a child pushes its screen; back returns to the parent", async () => {
    const { ds, taskSignal } = fake();
    taskSignal("u1").value = taskResult("u1", "Buy milk", {}, [child("c1", "Skim")]);
    taskSignal("c1").value = taskResult("c1", "Skim", { parent: { uid: "u1", title: "Buy milk" } });
    render(<App ds={ds} />);
    openU1();
    fireEvent.click(screen.getByText("Skim"));
    expect(location.hash).toBe("#/task/c1");
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Skim");
    // The back button is labelled with the parent's title, as is the "In" link.
    expect(document.querySelector(".back")!.textContent).toBe("Buy milk");
    fireEvent.click(document.querySelector(".back")!);
    await waitFor(() => expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Buy milk"));
    await waitFor(() => expect(location.hash).toBe("#/task/u1"));
  });

  it("reload on a task route shows it; back goes to the tab root", async () => {
    history.replaceState(null, "", taskHash("u1"));
    const { ds } = fake();
    render(<App ds={ds} />);
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Buy milk");
    fireEvent.click(screen.getByRole("button", { name: "Inbox" }));
    await waitFor(() => expect(screen.getByRole("heading", { level: 1 }).textContent).toContain("Inbox"));
    expect(location.hash).toBe("");
  });

  it("pops a task that is gone", async () => {
    const { ds } = fake();
    render(<App ds={ds} />);
    openU1();
    taskGone("u2");
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Buy milk");
    taskGone("u1");
    expect(await screen.findByText("That task is gone")).toBeTruthy();
    expect(screen.getByRole("heading", { level: 1 }).textContent).toContain("Inbox");
    expect(ds.refresh).toHaveBeenLastCalledWith({ view: "inbox" });
  });

  it("offline disables the task screen", () => {
    const { ds, connection, taskSignal } = fake();
    taskSignal("u1").value = taskResult("u1", "Buy milk", {}, [child("c1", "Skim"), child("c2", "Whole", { completed: true })]);
    render(<App ds={ds} />);
    openU1();
    connection.value = "closed";
    return waitFor(() => {
      const boxes = screen.getAllByRole("checkbox") as HTMLButtonElement[];
      expect(boxes).toHaveLength(3);
      expect(boxes.every((b) => b.disabled)).toBe(true);
    });
  });

  it("offline, a task never fetched does not open; a cached one does", async () => {
    const { ds, connection, taskSignal } = fake();
    render(<App ds={ds} />);
    connection.value = "closed";
    await waitFor(() => expect(screen.getByText(/reach/i)).toBeTruthy());
    expect(taskSignal("u2").value).toBeUndefined();
    fireEvent.click(screen.getByText("Call the plumber"));
    expect(location.hash).toBe("");
    expect(screen.queryByRole("button", { name: "Inbox" })).toBeNull();
    fireEvent.click(screen.getByText("Buy milk"));
    expect(location.hash).toBe("#/task/u1");
  });

  it("offline, a child never fetched does not open", async () => {
    const { ds, connection, taskSignal } = fake();
    taskSignal("u1").value = taskResult("u1", "Buy milk", {}, [child("c1", "Skim")]);
    render(<App ds={ds} />);
    fireEvent.click(screen.getByText("Buy milk"));
    connection.value = "closed";
    await waitFor(() => expect((screen.getAllByRole("checkbox")[0] as HTMLButtonElement).disabled).toBe(true));
    fireEvent.click(screen.getByText("Skim"));
    expect(location.hash).toBe("#/task/u1");
  });

  it("reload on a child screen goes back to the tab root, never past the app", async () => {
    // Saved history state is not trusted on reload: entries before it may not be the app's.
    const { ds, taskSignal } = fake();
    taskSignal("u1").value = taskResult("u1", "Buy milk", {}, [child("c1", "Skim")]);
    taskSignal("c1").value = taskResult("c1", "Skim", { parent: { uid: "u1", title: "Buy milk" } });
    history.replaceState({ stack: ["u1", "c1"] }, "", taskHash("c1"));
    render(<App ds={ds} />);
    expect(document.querySelector(".back")!.textContent).toBe("Inbox");
    fireEvent.click(document.querySelector(".back")!);
    await waitFor(() => expect(screen.getByRole("heading", { level: 1 }).textContent).toContain("Inbox"));
    expect(location.hash).toBe("");
  });

  it("links in a note keep a balanced closing paren and lose a sentence one", () => {
    const { ds, taskSignal } = fake();
    taskSignal("u1").value = taskResult("u1", "Buy milk", {
      note: "see (https://example.com/a) and https://example.com/Foo_(bar).",
    });
    render(<App ds={ds} />);
    fireEvent.click(screen.getByText("Buy milk"));
    const hrefs = [...document.querySelectorAll(".note a")].map((a) => a.getAttribute("href"));
    expect(hrefs).toEqual(["https://example.com/a", "https://example.com/Foo_(bar)"]);
  });

  it("identical warnings both show", () => {
    const { ds, taskSignal } = fake();
    taskSignal("u1").value = taskResult("u1", "Buy milk", { warnings: ["odd", "odd"] });
    render(<App ds={ds} />);
    fireEvent.click(screen.getByText("Buy milk"));
    expect(screen.getAllByText("! odd")).toHaveLength(2);
  });

  it("tapping the active tab pops to the root", async () => {
    const { ds } = fake();
    render(<App ds={ds} />);
    openU1();
    fireEvent.click(screen.getByLabelText("Inbox", { selector: '[role="tab"]' }));
    await waitFor(() => expect(screen.getByRole("heading", { level: 1 }).textContent).toContain("Inbox"));
    await waitFor(() => expect(location.hash).toBe(""));
  });
});

describe("editing", () => {
  const openU1 = () => fireEvent.click(screen.getByText("Buy milk"));
  const saveBtn = async (label: string) => {
    const b = (await screen.findByRole("button", { name: label })) as HTMLButtonElement;
    await waitFor(() => expect(b.disabled).toBe(false));
    return b;
  };
  const project = (taskSignal: (u: string) => any, kids: ChildRow[] = []) => {
    taskSignal("u1").value = taskResult("u1", "Buy milk", { family: family(kids.length) }, kids);
  };

  it("edit opens the form with the task's values", async () => {
    const { ds } = fake();
    render(<App ds={ds} />);
    openU1();
    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    expect(await screen.findByRole("heading", { name: "Edit" })).toBeTruthy();
    expect((screen.getByLabelText("Title") as HTMLInputElement).value).toBe("Buy milk");
    expect(ds.checkForm.mock.calls[0][0].opened).toEqual({
      repeat: "FREQ=DAILY",
      alert: "none",
      is_subtask: false,
      series_due: null,
    });
  });

  it("a save answered after its form was replaced leaves the new form open", async () => {
    let done!: (v: unknown) => void;
    const { ds } = fake({ save: vi.fn(() => new Promise((r) => (done = r))) });
    render(<App ds={ds} />);
    openU1();
    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    fireEvent.click(await saveBtn("Save"));
    // An earlier queued add is refused meanwhile, and its Edit opens that form instead.
    const form = { new: { collection: "c1" }, values: vals({ title: "Earlier" }) };
    act(() => refusal({ kind: "add", title: "Earlier", form, message: "The list was deleted" }));
    const banner = (await screen.findByText('Could not add "Earlier": The list was deleted')).closest(".banner") as HTMLElement;
    fireEvent.click(within(banner).getByRole("button", { name: "Edit" }));
    expect(await screen.findByRole("heading", { name: "New task" })).toBeTruthy();
    await act(async () => done({ outcome: "applied", op_id: "o", revision: 2, message: "ok" }));
    expect(await screen.findByText('Saved "Buy milk"')).toBeTruthy();
    expect(screen.getByRole("heading", { name: "New task" })).toBeTruthy();
  });

  it("saving shows the banner and refetches", async () => {
    const { ds } = fake();
    render(<App ds={ds} />);
    openU1();
    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    fireEvent.click(await saveBtn("Save"));
    expect(await screen.findByText('Saved "Buy milk"')).toBeTruthy();
    expect(ds.save.mock.calls[0][2].uid).toBe("u1");
    expect(screen.queryByRole("heading", { name: "Edit" })).toBeNull();
    expect(ds.refresh).toHaveBeenLastCalledWith({ task: "u1" });
    expect(screen.getByRole("button", { name: "Undo" })).toBeTruthy();
  });

  it("title edit sends no tag change", async () => {
    const op = { Save: { uid: "u1", changes: [{ Summary: "Buy oat milk" }], to: null } };
    const { ds, taskSignal } = fake({
      checkForm: vi.fn(async () => answer({ op: op as never }, vals({ title: "Buy oat milk" }))),
    });
    taskSignal("u1").value = taskResult("u1", "Buy milk", { tags: ["invoice"] });
    render(<App ds={ds} />);
    openU1();
    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    expect(screen.queryByLabelText("Tags")).toBeNull();
    fireEvent.input(await screen.findByLabelText("Title"), { target: { value: "Buy oat milk" } });
    await waitFor(() => expect(ds.checkForm.mock.calls.at(-1)[0].values.title).toBe("Buy oat milk"));
    fireEvent.click(await saveBtn("Save"));
    await waitFor(() => expect(ds.save).toHaveBeenCalled());
    expect(JSON.stringify([ds.checkForm.mock.calls, ds.save.mock.calls])).not.toMatch(/tag|invoice/i);
  });

  it("add item opens the form for a new item of this task", async () => {
    const { ds, taskSignal } = fake();
    project(taskSignal);
    render(<App ds={ds} />);
    openU1();
    fireEvent.click(screen.getByText("+ Add item"));
    expect(await screen.findByRole("heading", { name: "New item" })).toBeTruthy();
    expect(ds.checkForm.mock.calls[0][0]).toMatchObject({ new: { collection: "c1", parent: "u1" } });
    fireEvent.click(await saveBtn("Add"));
    expect(await screen.findByText('Added "Water plants"')).toBeTruthy();
  });

  it("no add item on a plain task", () => {
    const { ds } = fake();
    render(<App ds={ds} />);
    openU1();
    expect(screen.queryByText("+ Add item")).toBeNull();
  });

  it("new task from the FAB uses the view's capture", async () => {
    const { ds } = fake();
    localStorage.setItem("twydo.tab", "today");
    render(<App ds={ds} />);
    fireEvent.click(screen.getByLabelText("New task"));
    expect(await screen.findByRole("heading", { name: "New task" })).toBeTruthy();
    expect(ds.checkForm.mock.calls[0][0]).toMatchObject({ new: { collection: "c1", due: "2026-11-17" } });
    fireEvent.click(await saveBtn("Add"));
    expect(await screen.findByText('Added "Water plants" to Inbox')).toBeTruthy();
  });

  it("opening the form without a views list loads it without moving the target", async () => {
    const { ds } = fake({ viewsList: signal(undefined) });
    render(<App ds={ds} />);
    openU1();
    ds.refresh.mockClear();
    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    expect(ds.loadViewsList).toHaveBeenCalled();
    expect(ds.refresh).not.toHaveBeenCalledWith("views");
  });

  it("a new task whose list was changed is worded without the list name", async () => {
    const { ds } = fake({ checkForm: vi.fn(async () => answer({}, vals({ title: "Water plants", list: "c9" }))) });
    render(<App ds={ds} />);
    fireEvent.click(screen.getByLabelText("New task"));
    fireEvent.click(await saveBtn("Add"));
    expect(await screen.findByText('Added "Water plants"')).toBeTruthy();
  });

  it("delete asks, pops and shows the banner", async () => {
    const { ds } = fake();
    render(<App ds={ds} />);
    openU1();
    fireEvent.click(screen.getByRole("button", { name: "Delete task" }));
    expect(screen.getByRole("dialog", { name: 'Delete "Buy milk"?' })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Delete" }));
    expect(await screen.findByText('Deleted "Buy milk"')).toBeTruthy();
    expect(ds.remove).toHaveBeenCalledWith("u1", "Buy milk");
    await waitFor(() => expect(location.hash).not.toBe("#/task/u1"));
    expect(screen.queryByRole("button", { name: "Delete task" })).toBeNull();
  });

  it("delete pops without the gone banner", async () => {
    const { ds } = fake();
    render(<App ds={ds} />);
    openU1();
    fireEvent.click(screen.getByRole("button", { name: "Delete task" }));
    fireEvent.click(screen.getByRole("button", { name: "Delete" }));
    taskGone("u1");
    await screen.findByText('Deleted "Buy milk"');
    expect(screen.queryByText("That task is gone")).toBeNull();
  });

  it("delete of a parent names its items", () => {
    const { ds, taskSignal } = fake();
    project(taskSignal, [child("k1", "One"), child("k2", "Two")]);
    render(<App ds={ds} />);
    openU1();
    fireEvent.click(screen.getByRole("button", { name: "Delete task" }));
    expect(screen.getByRole("dialog", { name: 'Delete "Buy milk" and its 2 items?' })).toBeTruthy();
  });

  it("a refused delete shows the message", async () => {
    const { ds } = fake({
      remove: vi.fn(async () => {
        throw new Error("Not allowed");
      }),
    });
    render(<App ds={ds} />);
    openU1();
    fireEvent.click(screen.getByRole("button", { name: "Delete task" }));
    fireEvent.click(screen.getByRole("button", { name: "Delete" }));
    expect(await screen.findByText("Not allowed")).toBeTruthy();
  });

  const familyTask = (taskSignal: (u: string) => any, revision: number, kids: ChildRow[]) => {
    taskSignal("u1").value = {
      ...taskResult("u1", "Buy milk", { family: { open_subtasks: kids.length, addable: true } }, kids),
      revision,
    };
  };

  it("a family delete is sent on the revision the sheet was opened on", async () => {
    const { ds, taskSignal } = fake({
      remove: vi.fn(async () => {
        throw new Error("the list changed; try again");
      }),
    });
    familyTask(taskSignal, 1, [child("k1", "One")]);
    render(<App ds={ds} />);
    openU1();
    fireEvent.click(screen.getByRole("button", { name: "Delete task" }));
    expect(screen.getByRole("dialog", { name: 'Delete "Buy milk" and its 1 items?' })).toBeTruthy();
    act(() => {
      familyTask(taskSignal, 2, [child("k1", "One"), child("k2", "Two")]);
    });
    fireEvent.click(screen.getByRole("button", { name: "Delete" }));
    await waitFor(() => expect(ds.remove).toHaveBeenCalledTimes(1));
    expect(ds.remove).toHaveBeenCalledWith("u1", "Buy milk", { epoch: "e", revision: 1 });
    expect(await screen.findByText("the list changed; try again")).toBeTruthy();
  });

  it("a family delete sends one delete on the current revision", async () => {
    const { ds, taskSignal } = fake();
    familyTask(taskSignal, 4, [child("k1", "One")]);
    render(<App ds={ds} />);
    openU1();
    fireEvent.click(screen.getByRole("button", { name: "Delete task" }));
    fireEvent.click(screen.getByRole("button", { name: "Delete" }));
    await waitFor(() => expect(ds.remove).toHaveBeenCalledTimes(1));
    expect(ds.remove).toHaveBeenCalledWith("u1", "Buy milk", { epoch: "e", revision: 4 });
  });

  it("cancelling a family delete sends nothing", () => {
    const { ds, taskSignal } = fake();
    familyTask(taskSignal, 1, [child("k1", "One")]);
    render(<App ds={ds} />);
    openU1();
    fireEvent.click(screen.getByRole("button", { name: "Delete task" }));
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(ds.remove).not.toHaveBeenCalled();
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("a refused queued save reopens the form", async () => {
    const { ds } = fake();
    render(<App ds={ds} />);
    const form = { uid: "u1", initial: vals({ title: "Buy milk" }), values: vals({ title: "Buy oat milk" }) };
    refusal({ kind: "save", uid: "u1", title: "Buy oat milk", form, message: "The task was deleted" });
    expect(await screen.findByText('Could not save "Buy oat milk": The task was deleted')).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    expect((await screen.findByLabelText("Title") as HTMLInputElement).value).toBe("Buy oat milk");
  });

  it("a refused queued add reopens the form", async () => {
    const { ds } = fake();
    render(<App ds={ds} />);
    const form = { new: { collection: "c1" }, values: vals({ title: "Water plants" }) };
    refusal({ kind: "add", title: "Water plants", form, message: "The list was deleted" });
    expect(await screen.findByText('Could not add "Water plants": The list was deleted')).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    expect(await screen.findByRole("heading", { name: "New task" })).toBeTruthy();
  });

  it("a refused queued delete shows its banner", async () => {
    const { ds } = fake();
    render(<App ds={ds} />);
    refusal({ kind: "delete", uid: "u1", title: "Buy milk", message: "Gone" });
    expect(await screen.findByText('Could not delete "Buy milk": Gone')).toBeTruthy();
  });

  it("offline disables edit, add item and delete", () => {
    const { ds, connection, taskSignal } = fake();
    project(taskSignal);
    render(<App ds={ds} />);
    openU1();
    connection.value = "closed";
    return waitFor(() => {
      expect((screen.getByRole("button", { name: "Edit" }) as HTMLButtonElement).disabled).toBe(true);
      expect((screen.getByText("+ Add item") as HTMLButtonElement).disabled).toBe(true);
      expect((screen.getByRole("button", { name: "Delete task" }) as HTMLButtonElement).disabled).toBe(true);
    });
  });
});

describe("reminders", () => {
  const fakePush = (initial: PushState = "off") => {
    const state = signal<PushState>(initial);
    const error = signal(false);
    const push = {
      state,
      error,
      enable: vi.fn(async () => {
        state.value = "on";
      }),
      disable: vi.fn(async () => {
        state.value = "off";
      }),
      resync: vi.fn(async () => {}),
    };
    return { push: push as unknown as Push, state, error, enable: push.enable, disable: push.disable, resync: push.resync };
  };
  const sw = new EventTarget();
  const deliver = (data: unknown) => act(() => void sw.dispatchEvent(new MessageEvent("message", { data })));

  beforeEach(() => {
    Object.defineProperty(navigator, "serviceWorker", { value: sw, configurable: true });
  });
  afterEach(() => {
    delete (navigator as unknown as Record<string, unknown>).serviceWorker;
  });

  it("reminders_banner_shows_the_error", () => {
    const { ds } = fake();
    const inbox = ds.view({ view: "inbox" }) as unknown as { value: ViewsGetResult };
    inbox.value = { ...inbox.value, reminders: { error: "The push service rejected us" } };
    render(<App ds={ds} />);
    const alert = screen.getByRole("alert");
    expect(alert.textContent).toContain("Reminders are failing");
    expect(alert.textContent).toContain("The push service rejected us");
  });

  it("open_message_pushes_task_without_reload", async () => {
    const { ds } = fake();
    render(<App ds={ds} />);
    deliver({ type: "open", uid: "u1" });
    await waitFor(() => expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Buy milk"));
    expect(location.hash).toBe("#/task/u1");
  });

  it("digest_message_with_open_task_goes_to_today", async () => {
    history.replaceState(null, "", taskHash("u1"));
    const { ds } = fake();
    render(<App ds={ds} />);
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Buy milk");
    deliver({ type: "open" });
    await waitFor(() => expect(screen.queryByRole("heading", { level: 1 })?.textContent).not.toBe("Buy milk"));
    expect(screen.getByRole("tab", { name: "Today" }).getAttribute("aria-selected")).toBe("true");
    cleanup();
    history.replaceState(null, "", "/");
    render(<App ds={ds} />);
    deliver({ type: "open" });
    await waitFor(() => expect(screen.getByRole("tab", { name: "Today" }).getAttribute("aria-selected")).toBe("true"));
  });

  const openForm = async () => {
    history.replaceState(null, "", taskHash("u1"));
    const { ds } = fake();
    render(<App ds={ds} />);
    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    const title = (await screen.findByLabelText("Title")) as HTMLInputElement;
    fireEvent.input(title, { target: { value: "Typed text" } });
    expect(title.value).toBe("Typed text");
    return title;
  };

  it("digest_message_with_the_form_open_keeps_it", async () => {
    const title = await openForm();
    deliver({ type: "open" });
    await new Promise((r) => setTimeout(r, 20));
    expect((screen.getByLabelText("Title") as HTMLInputElement).value).toBe("Typed text");
    expect(screen.getByLabelText("Title")).toBe(title);
  });

  it("uid_message_with_the_form_open_pushes_no_screen", async () => {
    await openForm();
    deliver({ type: "open", uid: "u2" });
    await new Promise((r) => setTimeout(r, 20));
    expect((screen.getByLabelText("Title") as HTMLInputElement).value).toBe("Typed text");
    expect(location.hash).toBe(taskHash("u1"));
  });

  it("today_hash_selects_today", () => {
    history.replaceState(null, "", "/#/today");
    const { ds } = fake();
    render(<App ds={ds} />);
    expect(screen.getByRole("tab", { name: "Today" }).getAttribute("aria-selected")).toBe("true");
    expect(location.hash).toBe("");
  });

  it("reminders_row_toggles", async () => {
    const { ds } = fake();
    const p = fakePush("off");
    render(<App ds={ds} push={p.push} />);
    expect(p.resync).toHaveBeenCalled();
    openSettings();
    const sw1 = screen.getByRole("switch", { name: "Reminders" });
    expect(sw1.getAttribute("aria-checked")).toBe("false");
    fireEvent.click(sw1);
    expect(p.enable).toHaveBeenCalled();
    await waitFor(() => expect(screen.getByRole("switch", { name: "Reminders" }).getAttribute("aria-checked")).toBe("true"));
    fireEvent.click(screen.getByRole("switch", { name: "Reminders" }));
    expect(p.disable).toHaveBeenCalled();
  });

  it("reminders_row_shows_the_turn_off_error", () => {
    const { ds } = fake();
    const p = fakePush("on");
    render(<App ds={ds} push={p.push} />);
    openSettings();
    expect(screen.queryByText("Could not turn reminders off; try again")).toBeNull();
    act(() => void (p.error.value = true));
    expect(screen.getByText("Could not turn reminders off; try again")).toBeTruthy();
  });

  it("reminders_row_explains_install_and_denied_and_hides_unsupported", () => {
    const { ds } = fake();
    const p = fakePush("install");
    render(<App ds={ds} push={p.push} />);
    openSettings();
    expect(screen.getByText("Add Twydo to your Home Screen to get reminders")).toBeTruthy();
    act(() => void (p.state.value = "denied"));
    expect(screen.getByText("Allow notifications for Twydo in Settings")).toBeTruthy();
    act(() => void (p.state.value = "unsupported"));
    expect(screen.queryByText("Reminders")).toBeNull();
  });
});

describe("settings", () => {
  const settingsOf = (ds: DataSource) => ds.settings as unknown as { value: SettingsGetResult | null | undefined };

  it("views_screen_has_a_gear_not_the_reminders_switch", () => {
    const { ds } = fake();
    render(<App ds={ds} push={{ state: signal("off"), error: signal(false), resync: vi.fn() } as unknown as Push} />);
    fireEvent.click(screen.getByRole("tab", { name: "Views" }));
    expect(screen.getByRole("button", { name: "Settings" })).toBeTruthy();
    expect(screen.queryByRole("switch", { name: "Reminders" })).toBeNull();
  });

  it("gear_opens_settings", () => {
    const { ds } = fake();
    render(<App ds={ds} push={{ state: signal("off"), error: signal(false), resync: vi.fn() } as unknown as Push} />);
    openSettings();
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Settings");
    expect(screen.getByRole("button", { name: "Views" })).toBeTruthy();
    expect(screen.getByRole("switch", { name: "Reminders" })).toBeTruthy();
    expect(screen.getByText("dav.example.net")).toBeTruthy();
    expect(screen.getByText("0.7.1")).toBeTruthy();
    expect(screen.getByText("Synced")).toBeTruthy();
    expect(ds.refresh).toHaveBeenLastCalledWith("settings");
  });

  it("settings_without_sync_has_no_server_row", () => {
    const { ds } = fake();
    settingsOf(ds).value = { version: "0.7.1", protocol: 8 };
    render(<App ds={ds} />);
    openSettings();
    expect(screen.queryByText("Server")).toBeNull();
    expect(screen.getByText("Sync is not configured")).toBeTruthy();
  });

  it("settings_shows_the_reminders_failure", () => {
    const { ds } = fake();
    settingsOf(ds).value = { ...settingsResult(), reminders: { error: "The push service rejected us" } };
    render(<App ds={ds} />);
    openSettings();
    expect(screen.getByText("The push service rejected us")).toBeTruthy();
  });

  it("settings_on_an_older_daemon", () => {
    const { ds } = fake();
    settingsOf(ds).value = null;
    render(<App ds={ds} push={{ state: signal("off"), error: signal(false), resync: vi.fn() } as unknown as Push} />);
    openSettings();
    expect(screen.getByRole("switch", { name: "Reminders" })).toBeTruthy();
    expect(screen.getByText("Daemon info unavailable")).toBeTruthy();
    expect(screen.queryByText("About")).toBeNull();
  });

  it("settings_survive_a_reload", () => {
    const { ds } = fake();
    const r = render(<App ds={ds} />);
    openSettings();
    r.unmount();
    render(<App ds={ds} />);
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Settings");
  });

  it("views_tab_retap_leaves_settings", () => {
    const { ds } = fake();
    render(<App ds={ds} />);
    openSettings();
    fireEvent.click(screen.getByRole("tab", { name: "Views" }));
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Views");
    expect(screen.getByText("Bills")).toBeTruthy();
  });

  it("settings_back_returns_to_views", async () => {
    const { ds } = fake();
    render(<App ds={ds} />);
    openSettings();
    fireEvent.click(screen.getByRole("button", { name: "Views" }));
    await waitFor(() => expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Views"));
  });

  it("settings_shows_no_fab", () => {
    const { ds } = fake();
    render(<App ds={ds} />);
    openSettings();
    expect(screen.queryByRole("button", { name: "New task" })).toBeNull();
  });
});

describe("the new format", () => {
  const withView = (rows: ViewRow[]) => ({ view: () => signal<ViewsGetResult | undefined>(mkView("Inbox", rows)) });
  const parentRow = (extra: Partial<ViewRow> = {}) =>
    row("p1", "Plan trip", { subtasks: { done: 2, total: 5 }, family: family(3), ...extra });

  it("the updated state asks for a reload", () => {
    const { ds, connection } = fake();
    connection.value = "updated";
    render(<App ds={ds} />);
    expect(screen.getByText("Twydo was updated. Reload.")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Reload" })).toBeTruthy();
  });

  it("a Scheduled view that is refused lands on Today and is remembered", async () => {
    localStorage.setItem("twydo.tab", "views");
    localStorage.setItem("twydo.open", JSON.stringify({ view: "scheduled" }));
    const { ds } = fake();
    render(<App ds={ds} />);
    await waitFor(() => expect(localStorage.getItem("twydo.open")).toBe(JSON.stringify({ view: "today" })));
    expect(ds.refresh).toHaveBeenCalledWith({ view: "today" });
    expect(ds.refresh).not.toHaveBeenCalledWith({ view: "scheduled" });
    expect(screen.queryByText("That list is gone")).toBeNull();
  });

  it("a refusal for a view that is no longer open changes nothing", () => {
    localStorage.setItem("twydo.tab", "views");
    localStorage.setItem("twydo.open", JSON.stringify({ view: "all" }));
    const { ds } = fake();
    render(<App ds={ds} />);
    gone({ view: "list", list: "c9" });
    expect(localStorage.getItem("twydo.open")).toBe(JSON.stringify({ view: "all" }));
  });

  it("a row shows d/n instead of the project icon, and starts after the due", () => {
    const { ds } = fake(withView([parentRow({ due: "Today 17:00", starts: "Tomorrow" })]));
    render(<App ds={ds} />);
    const marker = screen.getByLabelText("2 of 5 subtasks done");
    expect(marker.textContent).toBe("2/5");
    expect(screen.queryByLabelText("Project")).toBeNull();
    expect(screen.getByText("Today 17:00 · starts Tomorrow")).toBeTruthy();
  });

  it("a blocked row cannot be ticked", () => {
    const { ds } = fake(withView([row("o1", "Orphan", { blocked: "its parent is missing" })]));
    render(<App ds={ds} />);
    expect((screen.getByRole("checkbox", { name: "Complete Orphan" }) as HTMLButtonElement).disabled).toBe(true);
  });

  it("completing from the row asks first and cancel writes nothing", async () => {
    const { ds } = fake(withView([parentRow()]));
    render(<App ds={ds} />);
    fireEvent.click(screen.getByRole("checkbox", { name: "Complete Plan trip" }));
    expect(screen.getByText('Complete "Plan trip" and its 3 open subtasks?')).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(ds.complete).not.toHaveBeenCalled();
    expect(screen.queryByText(/open subtasks/)).toBeNull();
  });

  it("confirming completes once, on the revision the row came from", async () => {
    const { ds } = fake(withView([parentRow()]));
    render(<App ds={ds} />);
    fireEvent.click(screen.getByRole("checkbox", { name: "Complete Plan trip" }));
    fireEvent.click(screen.getByRole("button", { name: "Complete" }));
    await waitFor(() => expect(ds.complete).toHaveBeenCalledTimes(1));
    expect(ds.complete).toHaveBeenCalledWith("p1", { epoch: "e", revision: 1 });
    expect(await screen.findByText('Completed "Plan trip"')).toBeTruthy();
  });

  it("a stale refusal after confirming is shown as for any write", async () => {
    const { ds } = fake({
      ...withView([parentRow()]),
      complete: vi.fn(async () => {
        throw new Error("the list changed; try again");
      }),
    });
    render(<App ds={ds} />);
    fireEvent.click(screen.getByRole("checkbox", { name: "Complete Plan trip" }));
    fireEvent.click(screen.getByRole("button", { name: "Complete" }));
    expect(await screen.findByText("the list changed; try again")).toBeTruthy();
    expect((screen.getByRole("checkbox", { name: "Complete Plan trip" }) as HTMLButtonElement).disabled).toBe(false);
  });

  it("one open subtask is worded in the singular", () => {
    const { ds } = fake(withView([parentRow({ family: family(1) })]));
    render(<App ds={ds} />);
    fireEvent.click(screen.getByRole("checkbox", { name: "Complete Plan trip" }));
    expect(screen.getByText('Complete "Plan trip" and its 1 open subtask?')).toBeTruthy();
  });

  it("no open subtasks completes without asking", async () => {
    const { ds } = fake(withView([parentRow({ family: family(0) })]));
    render(<App ds={ds} />);
    fireEvent.click(screen.getByRole("checkbox", { name: "Complete Plan trip" }));
    await waitFor(() => expect(ds.complete).toHaveBeenCalledWith("p1"));
    expect(screen.queryByText(/open subtasks/)).toBeNull();
  });

  it("the task screen asks first too, and confirms on its own revision", async () => {
    const { ds, taskSignal } = fake();
    taskSignal("u1").value = taskResult("u1", "Buy milk", { family: family(2), subtasks: { done: 1, total: 3 } });
    render(<App ds={ds} />);
    fireEvent.click(screen.getByText("Buy milk"));
    expect(screen.getByText("Inbox · 1 of 3 done")).toBeTruthy();
    fireEvent.click(screen.getByRole("checkbox", { name: "Complete Buy milk" }));
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(ds.complete).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("checkbox", { name: "Complete Buy milk" }));
    expect(screen.getByText('Complete "Buy milk" and its 2 open subtasks?')).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Complete" }));
    await waitFor(() => expect(ds.complete).toHaveBeenCalledWith("u1", { epoch: "e", revision: 1 }));
    expect(ds.complete).toHaveBeenCalledTimes(1);
  });

  it("add item follows the family facts, for both allowed and blocked parents", () => {
    const a = fake();
    a.taskSignal("u1").value = taskResult("u1", "Buy milk", { family: family(0, true) });
    const first = render(<App ds={a.ds} />);
    fireEvent.click(screen.getByText("Buy milk"));
    expect(screen.getByRole("button", { name: "+ Add item" })).toBeTruthy();
    first.unmount();
    const b = fake();
    b.taskSignal("u1").value = taskResult("u1", "Buy milk", { family: family(0, false) });
    render(<App ds={b.ds} />);
    fireEvent.click(screen.getByText("Buy milk"));
    expect(screen.queryByRole("button", { name: "+ Add item" })).toBeNull();
  });

  it("an orphan task screen is read-only with its reason", () => {
    const { ds, taskSignal } = fake();
    taskSignal("u1").value = taskResult(
      "u1",
      "Buy milk",
      { blocked: "its parent is missing", family: family(0, false) },
      [child("c1", "Skim", { blocked: "read-only" })],
    );
    render(<App ds={ds} />);
    fireEvent.click(screen.getByText("Buy milk"));
    expect(screen.getByText("Read-only: its parent is missing")).toBeTruthy();
    const off = (name: string) => (screen.getByRole(name === "Complete Buy milk" || name === "Complete Skim" ? "checkbox" : "button", { name }) as HTMLButtonElement).disabled;
    expect(off("Complete Buy milk")).toBe(true);
    expect(off("Edit")).toBe(true);
    expect(off("Delete task")).toBe(true);
    expect(off("Complete Skim")).toBe(true);
    expect(screen.queryByRole("button", { name: "+ Add item" })).toBeNull();
    expect((screen.getByRole("button", { name: /Inbox/ }) as HTMLButtonElement).disabled).toBe(false); // back
  });

  const notice = "Due moved to the start";
  const saveWith = async (ds: any, result: unknown) => {
    ds.save.mockImplementation(async () => result);
    fireEvent.click(screen.getByText("Buy milk"));
    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    const b = (await screen.findByRole("button", { name: "Save" })) as HTMLButtonElement;
    await waitFor(() => expect(b.disabled).toBe(false));
    fireEvent.click(b);
  };

  it.each(["applied", "queued"])("a %s save with a notice shows it in the save banner, with Undo", async (outcome) => {
    const { ds } = fake();
    render(<App ds={ds} />);
    await saveWith(ds, { outcome, op_id: "o", revision: 2, message: "ok", notices: [notice] });
    const banner = await screen.findByRole("status");
    expect(banner.textContent).toContain('Saved "Buy milk"');
    expect(banner.textContent).toContain(notice);
    expect(screen.getByRole("button", { name: "Undo" })).toBeTruthy();
  });

  it("a save without a notice shows just the save", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const { ds } = fake();
    render(<App ds={ds} />);
    await saveWith(ds, { outcome: "applied", op_id: "o", revision: 2, message: "ok" });
    expect(await screen.findByText('Saved "Buy milk"')).toBeTruthy();
    await act(async () => void (await vi.advanceTimersByTimeAsync(4100)));
    expect(screen.queryByRole("status")).toBeNull();
  });
});
