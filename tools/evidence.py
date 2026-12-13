"""Path and operation checks shared by the historical fixture capture tools."""
from pathlib import Path

OPERATIONS = frozenset((
    "create", "edit-title", "edit-notes", "set-due", "set-start", "set-repeat",
    "convert", "complete", "reopen", "move", "delete", "reorder", "insert",
    "reparent", "list-create", "list-metadata", "list-delete", "set-alert",
))


def inside(base: Path, value: str) -> Path:
    """Resolve only relative paths whose full resolution stays below base."""
    path = Path(value)
    if path.is_absolute() or ".." in path.parts or not value:
        raise ValueError(f"unsafe path: {value!r}")
    result = base / path
    if not result.resolve().is_relative_to(base.resolve()):
        raise ValueError(f"path escapes through a symlink: {value!r}")
    return result
