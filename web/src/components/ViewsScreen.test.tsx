import { afterEach, expect, it } from "vitest";
import { cleanup, render, screen } from "@testing-library/preact";
import type { ViewsListItem, ViewsListResult } from "../gen/protocol";
import { ViewsScreen } from "./ViewsScreen";

afterEach(cleanup);

const next = (days: number): ViewsListItem => ({
  view: { view: "next_days", days },
  name: `Next ${days} Days`,
  color: null,
  open_count: 0,
  due_count: 0,
});
const list = (items: ViewsListItem[]): ViewsListResult => ({
  epoch: "e1",
  revision: 1,
  now: "2026-11-17T09:00:00+01:00",
  today: "2026-11-17",
  entries: items,
});

it("keeps each next_days row's identity when the day counts reorder", () => {
  const { rerender } = render(<ViewsScreen list={list([next(7), next(14)])} onOpen={() => {}} />);
  const week = screen.getByText("Next 7 Days").closest("li")!;
  rerender(<ViewsScreen list={list([next(14), next(7)])} onOpen={() => {}} />);
  expect(week.textContent).toContain("Next 7 Days");
});
