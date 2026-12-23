import { useLayoutEffect, useRef } from "preact/hooks";

/** Asks whether a moved due of a repeating task is for this occurrence only. */
export function DueSheet({
  from,
  onOnce,
  onSeries,
  onCancel,
}: {
  /** Where focus was, to return it on Cancel. */
  from: HTMLElement | null;
  onOnce: () => void;
  onSeries: () => void;
  onCancel: () => void;
}) {
  const title = "Move the due date?";
  const dialog = useRef<HTMLDivElement>(null);
  // Focus leaves the form, so that typing does not change it behind the sheet. It goes to the
  // sheet itself: on a button, a second Enter would answer the question.
  useLayoutEffect(() => {
    dialog.current?.focus();
  }, []);
  const cancel = () => {
    // The form is still inert until the next render, and would refuse the focus.
    from?.closest("[inert]")?.removeAttribute("inert");
    from?.focus();
    onCancel();
  };
  // The page behind could still take the focus.
  const keepTab = (e: KeyboardEvent) => {
    if (e.key !== "Tab") return;
    e.preventDefault();
    const buttons = [...dialog.current!.querySelectorAll("button")];
    const at = buttons.indexOf(document.activeElement as HTMLButtonElement);
    const next = at < 0 ? (e.shiftKey ? -1 : 0) : at + (e.shiftKey ? -1 : 1);
    buttons.at(next % buttons.length)?.focus();
  };
  return (
    <div class="backdrop" onClick={cancel}>
      <div
        ref={dialog}
        tabIndex={-1}
        class="confirm"
        role="dialog"
        aria-label={title}
        onClick={(e) => e.stopPropagation()}
        onKeyDown={keepTab}
      >
        <h2>{title}</h2>
        <button type="button" onClick={onOnce}>
          Only this one
        </button>
        <button type="button" onClick={onSeries}>
          This and future
        </button>
        <button type="button" onClick={cancel}>
          Cancel
        </button>
      </div>
    </div>
  );
}
