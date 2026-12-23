import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/preact";
import type { DataSource } from "../data";
import type { TasksFormResult, ViewsListResult } from "../gen/protocol";
import { answer, basis, vals } from "../formFixtures";
import { TaskForm } from "./TaskForm";

afterEach(cleanup);

const lists = {
  epoch: "e",
  revision: 1,
  now: "2026-11-17T09:00:00+01:00",
  today: "2026-11-17",
  entries: [
    { view: { view: "list", list: "c1" }, name: "Home", due_count: 0 },
    { view: { view: "list", list: "c2" }, name: "Work", due_count: 0 },
  ],
} as unknown as ViewsListResult;

function setup(ans: TasksFormResult = answer(), save = vi.fn().mockResolvedValue({})) {
  const ds = { checkForm: vi.fn().mockResolvedValue(ans), save } as unknown as DataSource;
  const onSaved = vi.fn();
  const onCancel = vi.fn();
  render(
    <TaskForm
      ds={ds}
      open={{ uid: "u1", initial: vals(), values: vals(), opened: basis() }}
      lists={lists}
      heading="Edit task"
      saveLabel="Save"
      onSaved={onSaved}
      onCancel={onCancel}
    />,
  );
  return { ds, save, onSaved, onCancel };
}

describe("TaskForm", () => {
  it("renders the fields in the answer's order", async () => {
    const a = answer();
    a.form.fields = ["notes", "title", "due"];
    setup(a);
    await screen.findByLabelText("Title");
    const labels = Array.from(document.querySelectorAll("input[aria-label], textarea")).map((e) => e.getAttribute("aria-label"));
    expect(labels.filter((l) => ["Notes", "Title", "Due"].includes(l!))).toEqual(["Notes", "Title", "Due"]);
    expect(screen.queryByLabelText("Repeat")).toBeNull();
  });

  it("shows previews under the fields", async () => {
    const a = answer();
    a.form.previews = [{ field: "due", text: "Fri 21 Nov" }];
    setup(a);
    expect(await screen.findByText("Fri 21 Nov")).toBeTruthy();
  });

  it("alert input is disabled when not editable", async () => {
    const a = answer();
    a.form.alert_editable = false;
    setup(a);
    const alert = (await screen.findByLabelText("Alert")) as HTMLInputElement;
    expect(alert.disabled).toBe(true);
    expect((screen.getByText("15m") as HTMLButtonElement).disabled).toBe(true);
  });

  it("date picker writes the date as text", async () => {
    const { ds } = setup();
    await screen.findByLabelText("Due");
    fireEvent.change(screen.getByLabelText("Due date"), { target: { value: "2026-12-01" } });
    expect((screen.getByLabelText("Due") as HTMLInputElement).value).toBe("2026-12-01");
    await waitFor(() => expect(ds.checkForm).toHaveBeenCalledTimes(2));
  });

  it("cancel with changes asks to discard", async () => {
    const { onCancel } = setup();
    fireEvent.input(await screen.findByLabelText("Title"), { target: { value: "Other" } });
    fireEvent.click(screen.getByText("Cancel"));
    const dlg = screen.getByRole("dialog");
    expect(within(dlg).getByText("Discard changes?")).toBeTruthy();
    expect(onCancel).not.toHaveBeenCalled();
    fireEvent.click(within(dlg).getByText("Discard"));
    expect(onCancel).toHaveBeenCalled();
  });

  it("cancel without changes closes at once", async () => {
    const { onCancel } = setup();
    await screen.findByLabelText("Title");
    fireEvent.click(screen.getByText("Cancel"));
    expect(onCancel).toHaveBeenCalled();
  });

  it("save submits the op and closes", async () => {
    const a = answer();
    const { save, onSaved } = setup(a);
    const btn = (await screen.findByText("Save")) as HTMLButtonElement;
    await waitFor(() => expect(btn.disabled).toBe(false));
    fireEvent.click(btn);
    await waitFor(() => expect(onSaved).toHaveBeenCalledWith("Water plants", expect.objectContaining({ title: "Water plants" })));
    expect(save.mock.calls[0]![0]).toEqual(a.op);
    expect(save.mock.calls[0]![1]).toEqual({ epoch: "e", revision: 1 });
    expect(save.mock.calls[0]![2].form).toEqual({ uid: "u1", initial: vals(), values: vals(), opened: basis() });
  });

  it("freezes the form while a save is out", async () => {
    let done!: (v: unknown) => void;
    const { onSaved, onCancel } = setup(answer(), vi.fn(() => new Promise((r) => (done = r))));
    const btn = (await screen.findByText("Save")) as HTMLButtonElement;
    await waitFor(() => expect(btn.disabled).toBe(false));
    fireEvent.click(btn);
    const controls = Array.from(document.querySelectorAll("form input, form textarea, form select, form button"));
    expect(controls.length).toBeGreaterThan(10);
    for (const c of controls) expect((c as HTMLInputElement).disabled, c.outerHTML).toBe(true);
    // Typing that slips through anyway is not taken.
    fireEvent.input(screen.getByLabelText("Notes"), { target: { value: "late typing" } });
    fireEvent.click(screen.getByText("Cancel"));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(onCancel).not.toHaveBeenCalled();
    await act(async () => done({}));
    expect(onSaved).toHaveBeenCalledWith("Water plants", vals());
  });

  it("a refusal keeps the sheet open with the message", async () => {
    const { onSaved } = setup(answer(), vi.fn().mockRejectedValue(new Error("nope, not now")));
    const btn = (await screen.findByText("Save")) as HTMLButtonElement;
    await waitFor(() => expect(btn.disabled).toBe(false));
    fireEvent.click(btn);
    expect(await screen.findByText("nope, not now")).toBeTruthy();
    expect(onSaved).not.toHaveBeenCalled();
  });

  it("a failed check shows a retry", async () => {
    const ds = {
      checkForm: vi.fn().mockRejectedValueOnce(new Error("down")).mockResolvedValue(answer()),
      save: vi.fn(),
    } as unknown as DataSource;
    render(
      <TaskForm ds={ds} open={{ uid: "u1", initial: vals(), values: vals() }} lists={lists} heading="Edit task" saveLabel="Save" onSaved={vi.fn()} onCancel={vi.fn()} />,
    );
    fireEvent.click(await screen.findByText("Retry"));
    await waitFor(() => expect(screen.queryByText("Retry")).toBeNull());
    expect(ds.checkForm).toHaveBeenCalledTimes(2);
  });

  it("a stale refusal re-checks the form", async () => {
    const err = Object.assign(new Error("stale"), { name: "RpcError", data: { kind: "stale" } });
    const { ds } = setup(answer(), vi.fn().mockRejectedValue(err));
    const btn = (await screen.findByText("Save")) as HTMLButtonElement;
    await waitFor(() => expect(btn.disabled).toBe(false));
    fireEvent.click(btn);
    await waitFor(() => expect(ds.checkForm).toHaveBeenCalledTimes(2));
  });
});

describe("TaskForm, moving a repeating due", () => {
  const moveOp = { op: "Edit", uid: "u1", due: "series" } as never;
  const onceOp = { op: "Edit", uid: "u1", due: "once" } as never;
  const asks = (extra: Partial<TasksFormResult> = {}) =>
    answer({ op: moveOp, notices: ["series notice"], once: { op: onceOp, notices: ["once notice"] }, ...extra });

  const saveForm = async () => {
    const btn = (await screen.findByRole("button", { name: "Save" })) as HTMLButtonElement;
    await waitFor(() => expect(btn.disabled).toBe(false));
    fireEvent.click(btn);
    return btn;
  };
  const sheet = () => screen.getByRole("dialog", { name: "Move the due date?" });
  const choose = (name: string) => fireEvent.click(within(sheet()).getByRole("button", { name }));

  it("save asks first and sends nothing", async () => {
    const { save } = setup(asks());
    await saveForm();
    expect(within(sheet()).getAllByRole("button").map((b) => b.textContent)).toEqual([
      "Only this one",
      "This and future",
      "Cancel",
    ]);
    expect(save).not.toHaveBeenCalled();
  });

  it.each([
    ["Only this one", onceOp, "once notice"],
    ["This and future", moveOp, "series notice"],
  ])("%s submits its own change and shows its own notices", async (name, op, notice) => {
    const { save, onSaved } = setup(asks());
    await saveForm();
    choose(name);
    expect(screen.queryByRole("dialog")).toBeNull();
    await waitFor(() => expect(onSaved).toHaveBeenCalledWith("Water plants", vals(), [notice]));
    expect(save).toHaveBeenCalledTimes(1);
    expect(save.mock.calls[0]![0]).toEqual(op);
    expect(save.mock.calls[0]![1]).toEqual({ epoch: "e", revision: 1 });
  });

  it.each(["Cancel", "backdrop"])("%s returns to the form with the typing kept", async (how) => {
    const { save, onCancel } = setup(asks());
    fireEvent.input(await screen.findByLabelText("Title"), { target: { value: "Typed" } });
    await saveForm();
    if (how === "Cancel") choose("Cancel");
    else fireEvent.click(document.querySelector(".backdrop")!);
    expect(screen.queryByRole("dialog")).toBeNull();
    expect((screen.getByLabelText("Title") as HTMLInputElement).value).toBe("Typed");
    expect(save).not.toHaveBeenCalled();
    expect(onCancel).not.toHaveBeenCalled();
  });

  it("save by Enter moves focus into the sheet, so typing does not reach the form", async () => {
    setup(asks());
    const title = (await screen.findByLabelText("Title")) as HTMLInputElement;
    await waitFor(() => expect((screen.getByRole("button", { name: "Save" }) as HTMLButtonElement).disabled).toBe(false));
    title.focus();
    fireEvent.submit(title.closest("form")!);
    const dialog = sheet();
    expect(dialog.contains(document.activeElement)).toBe(true);
    // A second Enter must not answer the question.
    expect(document.activeElement!.tagName).not.toBe("BUTTON");
  });

  it.each(["Cancel", "backdrop"])("%s returns focus to where it was", async (how) => {
    setup(asks());
    const title = (await screen.findByLabelText("Title")) as HTMLInputElement;
    await waitFor(() => expect((screen.getByRole("button", { name: "Save" }) as HTMLButtonElement).disabled).toBe(false));
    title.focus();
    fireEvent.submit(title.closest("form")!);
    if (how === "Cancel") choose("Cancel");
    else fireEvent.click(document.querySelector(".backdrop")!);
    expect(document.activeElement).toBe(title);
  });

  it("sends what the sheet opened with, and a stale refusal keeps the typing and checks again", async () => {
    const err = Object.assign(new Error("changed elsewhere"), { data: { kind: "stale" } });
    const save = vi.fn().mockRejectedValueOnce(err).mockResolvedValue({});
    const { ds } = setup(asks(), save);
    fireEvent.input(await screen.findByLabelText("Title"), { target: { value: "Typed" } });
    await saveForm();
    const before = vi.mocked(ds.checkForm).mock.calls.length;
    choose("Only this one");
    expect(save.mock.calls[0]![0]).toEqual(onceOp);
    expect(save.mock.calls[0]![1]).toEqual({ epoch: "e", revision: 1 });
    expect(save.mock.calls[0]![2].title).toBe("Typed");
    expect(save.mock.calls[0]![2].form.values).toEqual(vals({ title: "Typed" }));
    expect(await screen.findByText("changed elsewhere")).toBeTruthy();
    expect(screen.queryByRole("dialog")).toBeNull();
    expect((screen.getByLabelText("Title") as HTMLInputElement).value).toBe("Typed");
    expect(vi.mocked(ds.checkForm).mock.calls.length).toBe(before + 1);
    // The refusal frees the form for another try.
    await saveForm();
    choose("This and future");
    expect(save).toHaveBeenCalledTimes(2);
  });

  const field = (label: string) => screen.getByLabelText(label) as HTMLInputElement;
  const type = (label: string, value: string) => fireEvent.input(field(label), { target: { value } });

  it("nothing behind the sheet changes while it asks", async () => {
    const { ds } = setup(asks());
    await screen.findByLabelText("Title");
    await saveForm();
    const form = document.querySelector("form")!;
    expect(form.hasAttribute("inert")).toBe(true);
    const checks = vi.mocked(ds.checkForm).mock.calls.length;
    type("Title", "Behind");
    type("Notes", "behind");
    fireEvent.click(screen.getByRole("button", { name: "15m" }));
    choose("Cancel");
    expect(form.hasAttribute("inert")).toBe(false);
    await act(() => new Promise((r) => setTimeout(r, 300)));
    expect(vi.mocked(ds.checkForm).mock.calls.length).toBe(checks);
  });

  it("Tab stays within the sheet, both ways", async () => {
    setup(asks());
    await saveForm();
    const focused = () => document.activeElement!.textContent;
    const tab = (shiftKey = false) => {
      // False when the browser's own move was stopped.
      expect(fireEvent.keyDown(document.activeElement!, { key: "Tab", shiftKey })).toBe(false);
    };
    const names = ["Only this one", "This and future", "Cancel"];
    for (const name of [...names, names[0]]) {
      tab();
      expect(focused()).toBe(name);
    }
    for (const name of ["Cancel", "This and future", "Only this one", "Cancel"]) {
      tab(true);
      expect(focused()).toBe(name);
    }
    sheet().focus();
    tab(true);
    expect(focused()).toBe("Cancel");
  });

  it("a save after the sheet contains everything typed", async () => {
    const { save, onSaved } = setup(asks());
    await screen.findByLabelText("Title");
    type("Title", "Typed");
    type("Notes", "first");
    await saveForm();
    type("Notes", "behind the sheet");
    choose("Only this one");
    const typed = vals({ title: "Typed", notes: "first" });
    expect(save.mock.calls[0]![2].form.values).toEqual(typed);
    await waitFor(() => expect(onSaved).toHaveBeenCalledWith("Typed", typed, ["once notice"]));
  });

  it("two taps on a choice before the next render send one write", async () => {
    const save = vi.fn(() => new Promise(() => {}));
    setup(asks(), save);
    await saveForm();
    const btn = within(sheet()).getByRole("button", { name: "Only this one" });
    act(() => {
      btn.click();
      btn.click();
    });
    expect(save).toHaveBeenCalledTimes(1);
  });

  it("two taps on Save before the next render send one write", async () => {
    const save = vi.fn(() => new Promise(() => {}));
    setup(answer(), save);
    const btn = (await screen.findByRole("button", { name: "Save" })) as HTMLButtonElement;
    await waitFor(() => expect(btn.disabled).toBe(false));
    act(() => {
      btn.click();
      btn.click();
    });
    expect(save).toHaveBeenCalledTimes(1);
  });
});
