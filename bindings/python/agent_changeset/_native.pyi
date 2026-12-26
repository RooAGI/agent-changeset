from typing import Any, List, Optional

class ChangesetError(Exception):
    code: str
    """A stable name, such as ``unsupported``, ``stale_merge`` or ``unresolved``."""
    paths: Optional[List[str]]
    """The files or changesets it is about, for some codes."""

Store: Any
Changeset: Any
