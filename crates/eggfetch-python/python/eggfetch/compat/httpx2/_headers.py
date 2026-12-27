"""HTTPX2 2.12.0-compatible Headers for eggfetch.

Subclasses the 0.28.1-compatible Headers with ``|``, ``|=`` merge
operators matching httpx2==2.12.0 (case-insensitive replacement,
duplicate handling, operand-type validation) while preserving redaction.
"""

from __future__ import annotations

from collections.abc import Mapping

from eggfetch.compat.httpx._headers import Headers as _BaseHeaders


class Headers(_BaseHeaders):
    """Headers with httpx2 merge operators."""

    def __or__(self, other: Mapping[str, str]) -> Headers:
        if not isinstance(other, Mapping):
            return NotImplemented
        merged = Headers(self)
        merged.update(other)
        return merged

    def __ror__(self, other: Mapping[str, str]) -> Headers:
        if not isinstance(other, Mapping):
            return NotImplemented
        merged = Headers(other)
        merged.update(self)
        return merged

    def __ior__(self, other) -> Headers:
        self.update(other)
        return self


__all__ = ["Headers"]
