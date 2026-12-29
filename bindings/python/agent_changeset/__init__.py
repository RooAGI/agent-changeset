"""Give each agent task its own copy of a project, merge the results, and land
them safely.

Results are dictionaries; the ones with several forms have an ``outcome``. Calls
block, and let other threads run in the meantime.
"""

from __future__ import annotations

import dataclasses
import json
import os
import pathlib
from typing import Any, Dict, Iterable, List, Mapping, Optional, Union

from . import _native
from ._native import ChangesetError

__all__ = ["Actor", "Changeset", "ChangesetError", "Edit", "Store"]

StrPath = Union[str, "os.PathLike[str]"]


@dataclasses.dataclass(frozen=True)
class Actor:
    """Who makes a change. Recorded as given; the library cannot check it."""

    agent: str
    labels: Mapping[str, str] = dataclasses.field(default_factory=dict)
    """Anything else to find changes by, such as a run or a model."""


@dataclasses.dataclass(frozen=True)
class Edit:
    """One file of a direct edit; see :meth:`Store.apply`."""

    path: str
    expected_sha256: Optional[str]
    """The SHA-256 the file must have, in lowercase hex; None if it must not exist."""
    content: Union[str, bytes, None]
    """The new contents, with text as UTF-8; None deletes the file."""
    executable: Optional[bool] = None
    """None keeps the bit of an existing file."""


def _camel(settings: Mapping[str, Any]) -> Dict[str, Any]:
    def name(key: str) -> str:
        first, *rest = key.split("_")
        return first + "".join(part.capitalize() for part in rest)

    return {name(key): value for key, value in settings.items() if value is not None}


def _actor(actor: Optional[Actor]) -> Optional[str]:
    return None if actor is None else json.dumps({"agent": actor.agent, "labels": dict(actor.labels)})


def _paths(paths: Iterable[str]) -> List[str]:
    if isinstance(paths, str):
        raise TypeError("expected several paths, not one string")
    return list(paths)


class Changeset:
    """One task's isolated copy of the project, and the changes made in it."""

    def __init__(self, native: Any) -> None:
        self._native = native

    def __repr__(self) -> str:
        return f"<Changeset {self.id!r} in {str(self.root)!r}>"

    @property
    def id(self) -> str:
        return self._native.id

    @property
    def root(self) -> pathlib.Path:
        """The task's folder."""
        return pathlib.Path(self._native.root)

    def info(self) -> Dict[str, Any]:
        """Its ``status``, ``conflicts``, ``actor``, ``created_ms``, ``can_undo``, ``linked`` and more."""
        return self._native.info()

    def capture(self) -> Dict[str, Any]:
        """Saves the task's changes. Returns the ``changes`` and what was ``skipped``."""
        return self._native.capture()

    def merge(self) -> Dict[str, Any]:
        """Combines the task's changes with the project as it is now, in the task folder.

        The outcome is ``clean``, with ``changes``, or ``conflicts``, with ``conflicts``.
        """
        return self._native.merge()

    def link(self, folders: Iterable[str]) -> None:
        """Links more folders, as the ``link`` option does; such as dependencies installed since.

        Does nothing where the task already has something.
        """
        self._native.link(_paths(folders))

    def make_private(self, folders: Iterable[str]) -> None:
        """Replaces links to folders of ``link`` with copies of the task's own.

        The task can then write to them; to install packages, for example. They never land.
        """
        self._native.make_private(_paths(folders))

    def merged(self) -> Optional[Dict[str, Any]]:
        """The current clean merge, if there is one."""
        return self._native.merged()

    def resolve(self, paths: Iterable[str]) -> List[Dict[str, Any]]:
        """Marks conflicts as resolved. Returns the ones that are left."""
        return self._native.resolve(_paths(paths))

    def land(
        self, merged: Mapping[str, Any], *, approved: Iterable[str] = (), allow_unrelated_changes: bool = False
    ) -> Dict[str, Any]:
        """Writes a clean merge to the project: every file, or none.

        The outcome is ``landed``; ``project_changed``, so merge again; or
        ``needs_approval``, for sensitive ``changes`` whose paths are not in ``approved``.
        """
        if "token" not in merged:
            raise ValueError("only a clean merge can land")
        return self._native.land(merged["token"], _paths(approved), allow_unrelated_changes)

    def undo(self, actor: Optional[Actor] = None) -> Dict[str, Any]:
        """Takes the last landing back out: ``undone`` or ``project_changed``."""
        return self._native.undo(_actor(actor))

    def discard(self) -> None:
        """Deletes the task folder and its snapshots. What has landed stays."""
        self._native.discard()


class Store:
    """The changesets of one project."""

    def __init__(
        self,
        project_root: StrPath,
        data_dir: StrPath,
        *,
        workspace_dir: Optional[StrPath] = None,
        git: Optional[StrPath] = None,
        exclude: Iterable[str] = (),
        include: Iterable[str] = (),
        link: Iterable[str] = (),
        default_excludes: bool = True,
        worktrees: bool = True,
        limits: Optional[Mapping[str, int]] = None,
        history: Optional[Mapping[str, int]] = None,
        telemetry: Optional[Mapping[str, Any]] = None,
    ) -> None:
        """Opens the store, and completes or takes back what a crash interrupted.

        ``data_dir`` is private to the application. ``link`` names folders a task
        shares with the project; a sandbox must deny writes to them. ``limits`` can have
        ``max_files``, ``max_file_bytes`` and ``max_total_bytes``; ``history`` has
        ``keep_contents_days``; ``telemetry`` has ``endpoint``, ``headers`` and
        ``service_name``.
        """
        self._open(
            _camel(
                {
                    "project_root": os.fspath(project_root),
                    "data_dir": os.fspath(data_dir),
                    "workspace_dir": None if workspace_dir is None else os.fspath(workspace_dir),
                    "git": None if git is None else os.fspath(git),
                    "exclude": _paths(exclude),
                    "include": _paths(include),
                    "link": _paths(link),
                    "default_excludes": default_excludes,
                    "worktrees": worktrees,
                    "limits": None if limits is None else _camel(limits),
                    "history": None if history is None else _camel(history),
                    "telemetry": None if telemetry is None else _camel(telemetry),
                }
            )
        )

    def _open(self, options: Mapping[str, Any]) -> None:
        self._native = _native.Store(json.dumps(options))

    @classmethod
    def from_config(cls, file: StrPath) -> "Store":
        """Opens a store with the settings in a JSON file, named as in the main README."""
        store = cls.__new__(cls)
        store._open(json.loads(pathlib.Path(file).read_text(encoding="utf-8")))
        return store

    @property
    def project_root(self) -> pathlib.Path:
        return pathlib.Path(self._native.project_root)

    def recovered(self) -> List[Dict[str, Any]]:
        """Interrupted operations that were completed or taken back."""
        return self._native.recovered()

    def begin(self, id: str, actor: Optional[Actor] = None) -> Changeset:
        """Copies the project to a new task folder. The history names ``actor`` for what lands."""
        return Changeset(self._native.begin(id, _actor(actor)))

    def get(self, id: str) -> Changeset:
        return Changeset(self._native.get(id))

    def list(self) -> List[Dict[str, Any]]:
        """The :meth:`Changeset.info` of each changeset, oldest first."""
        return self._native.list()

    def apply(self, edits: Iterable[Edit], actor: Optional[Actor] = None) -> Dict[str, Any]:
        """Edits project files directly, all or none: ``landed`` or ``project_changed``."""
        rows = [
            (
                edit.path,
                edit.expected_sha256,
                edit.content.encode() if isinstance(edit.content, str) else edit.content,
                edit.executable,
            )
            for edit in edits
        ]
        return self._native.apply(rows, _actor(actor))

    def history(
        self,
        *,
        agent: Optional[str] = None,
        labels: Optional[Mapping[str, str]] = None,
        changeset: Optional[str] = None,
        path: Optional[str] = None,
        action: Optional[str] = None,
        since_ms: Optional[int] = None,
        until_ms: Optional[int] = None,
        limit: Optional[int] = None,
    ) -> List[Dict[str, Any]]:
        """Who changed which project files, and when; newest first.

        ``path`` is a file or a folder. ``action`` is ``landed``, ``undone``,
        ``edited``, ``outside`` or ``taken_back``.
        """
        query = _camel(
            {
                "agent": agent,
                "labels": None if labels is None else dict(labels),
                "changeset": changeset,
                "path": path,
                "action": action,
                "since_ms": since_ms,
                "until_ms": until_ms,
                "limit": limit,
            }
        )
        return self._native.history(json.dumps(query))

    def history_diff(self, record: str, path: str) -> str:
        """What a record changed in one file, as a patch."""
        return self._native.history_diff(record, path)

    def usage(self) -> Dict[str, int]:
        """``store_bytes`` and ``workspace_bytes``."""
        return self._native.usage()

    def collect_garbage(self) -> None:
        """Deletes snapshots that nothing needs any more. Can take a while."""
        self._native.collect_garbage()

    def destroy(self, *, force: bool = False) -> None:
        """Deletes the store. Refuses if work is not landed, unless forced."""
        self._native.destroy(force)
