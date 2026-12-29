"""HTTPX-compatible Headers class for eggfetch."""

from __future__ import annotations

from collections.abc import Mapping, MutableMapping

# Header names whose values are redacted by ``__repr__`` so that logging a
# response never dumps credentials (mirrors the native PyHeaders rule).
_REDACTED_HEADER_NAMES = frozenset(
    {"authorization", "proxy-authorization", "cookie", "set-cookie"}
)


def _normalize_header_key(key, encoding: str | None = None) -> bytes:
    if isinstance(key, bytes):
        return key
    if not isinstance(key, str):
        raise TypeError(f"Header name must be str or bytes, not {type(key)}")
    return key.encode(encoding or "ascii")


def _normalize_header_value(value, encoding: str | None = None) -> bytes:
    if isinstance(value, bytes):
        return value
    if not isinstance(value, str):
        raise TypeError(f"Header value must be str or bytes, not {type(value)}")
    return value.encode(encoding or "ascii")


_UNSET = object()


class Headers(MutableMapping):
    """HTTPX-compatible Headers class.

    Internal storage mirrors HTTPX's byte-triple representation:
    `(raw_key, lower_key, value)`. Raw key casing is preserved for
    serialization while lookup and equality are case-insensitive.
    """

    __slots__ = ("_list", "_encoding")

    def __init__(self, headers=None, encoding: str | None = None):
        self._list: list[tuple[bytes, bytes, bytes]] = []
        self._encoding = encoding
        if isinstance(headers, Headers):
            self._list = list(headers._list)
        elif isinstance(headers, Mapping):
            for key, value in headers.items():
                self._append_normalized(key, value, encoding)
        elif headers is not None:
            if isinstance(headers, (str, bytes)):
                raise TypeError(
                    f"Headers() argument must be Mapping, list of pairs, or Headers, "
                    f"not {type(headers).__name__}"
                )
            try:
                pairs = list(headers)
            except TypeError as exc:
                raise TypeError(
                    f"Headers() argument must be Mapping, list of pairs, or Headers, "
                    f"not {type(headers).__name__}"
                ) from exc
            for item in pairs:
                try:
                    key, value = item
                except (TypeError, ValueError) as exc:
                    raise TypeError(
                        "Headers() argument must contain (name, value) pairs"
                    ) from exc
                self._append_normalized(key, value, encoding)

    def _append_normalized(self, key, value, encoding: str | None) -> None:
        raw_key = _normalize_header_key(key, encoding)
        raw_value = _normalize_header_value(value, encoding)
        self._validate(raw_key, raw_value)
        self._list.append((raw_key, raw_key.lower(), raw_value))

    @staticmethod
    def _validate(raw_key: bytes, raw_value: bytes) -> None:
        if b"\r" in raw_key or b"\n" in raw_key:
            raise ValueError(
                f"Header name {raw_key!r} contains invalid character CR/LF"
            )
        if b"\r" in raw_value or b"\n" in raw_value:
            raise ValueError(
                f"Header value for {raw_key!r} contains invalid character CR/LF"
            )

    def _lookup_key(self, key) -> bytes:
        if isinstance(key, bytes):
            return key.lower()
        if not isinstance(key, str):
            raise TypeError(f"Header name must be str or bytes, not {type(key)}")
        return key.lower().encode(self.encoding)

    @property
    def encoding(self) -> str:
        """Header encoding: auto-detect ascii, utf-8, then iso-8859-1."""
        if self._encoding is None:
            for encoding in ("ascii", "utf-8"):
                for key, value in self.raw:
                    try:
                        key.decode(encoding)
                        value.decode(encoding)
                    except UnicodeDecodeError:
                        break
                else:
                    self._encoding = encoding
                    break
            else:
                self._encoding = "iso-8859-1"
        return self._encoding

    @encoding.setter
    def encoding(self, value: str) -> None:
        self._encoding = value

    @property
    def raw(self) -> list[tuple[bytes, bytes]]:
        return [(raw_key, value) for raw_key, _, value in self._list]

    def get(self, name, default=None):
        try:
            return self[name]
        except KeyError:
            return default

    def get_list(self, name, split_commas: bool = False) -> list[str]:
        lookup = self._lookup_key(name)
        values = [
            value.decode(self.encoding)
            for _, item_key, value in self._list
            if item_key == lookup
        ]
        if not split_commas:
            return values
        split_values: list[str] = []
        for value in values:
            split_values.extend(item.strip() for item in value.split(","))
        return split_values

    def multi_items(self) -> list[tuple[str, str]]:
        return [
            (key.decode(self.encoding), value.decode(self.encoding))
            for _, key, value in self._list
        ]

    def keys(self) -> list[str]:
        return list(dict.fromkeys(key.decode(self.encoding) for _, key, _ in self._list))

    def values(self) -> list[str]:
        values: dict[str, str] = {}
        for _, key, value in self._list:
            str_key = key.decode(self.encoding)
            str_value = value.decode(self.encoding)
            if str_key in values:
                values[str_key] += f", {str_value}"
            else:
                values[str_key] = str_value
        return list(values.values())

    def items(self) -> list[tuple[str, str]]:
        items: dict[str, str] = {}
        for _, key, value in self._list:
            str_key = key.decode(self.encoding)
            str_value = value.decode(self.encoding)
            if str_key in items:
                items[str_key] += f", {str_value}"
            else:
                items[str_key] = str_value
        return list(items.items())

    def __iter__(self):
        return iter(self.keys())

    def __len__(self) -> int:
        return len(self._list)

    def __contains__(self, key: object) -> bool:
        lookup = self._lookup_key(key)
        return any(item_key == lookup for _, item_key, _ in self._list)

    def __setitem__(self, name, value) -> None:
        raw_key = _normalize_header_key(name, self._encoding or "utf-8")
        raw_value = _normalize_header_value(value, self._encoding or "utf-8")
        self._validate(raw_key, raw_value)
        lookup = raw_key.lower()
        found_indexes = [
            idx for idx, (_, item_key, _) in enumerate(self._list) if item_key == lookup
        ]
        for idx in reversed(found_indexes[1:]):
            del self._list[idx]
        if found_indexes:
            self._list[found_indexes[0]] = (raw_key, lookup, raw_value)
        else:
            self._list.append((raw_key, lookup, raw_value))

    def __delitem__(self, name) -> None:
        lookup = self._lookup_key(name)
        pop_indexes = [
            idx for idx, (_, item_key, _) in enumerate(self._list) if item_key == lookup
        ]
        if not pop_indexes:
            raise KeyError(name)
        for idx in reversed(pop_indexes):
            del self._list[idx]

    def __getitem__(self, name) -> str:
        lookup = self._lookup_key(name)
        values = [
            value.decode(self.encoding)
            for _, item_key, value in self._list
            if item_key == lookup
        ]
        if not values:
            raise KeyError(name)
        return ", ".join(values)

    def update(self, headers=None) -> None:
        incoming = Headers(headers)
        for key in incoming.keys():
            if key in self:
                self.pop(key)
        self._list.extend(incoming._list)

    def pop(self, name, default=_UNSET):
        try:
            value = self[name]
        except KeyError:
            if default is _UNSET:
                raise
            return default
        del self[name]
        return value

    def setdefault(self, name, default: str = "") -> str:
        try:
            return self[name]
        except KeyError:
            self[name] = default
            return default

    def popitem(self) -> tuple[str, str]:
        if not self._list:
            raise KeyError("popitem(): Headers is empty")
        name = self._list[0][1].decode(self.encoding)
        value = self[name]
        del self[name]
        return name, value

    def append(self, name, value) -> None:
        encoding = self._encoding or "utf-8"
        raw_key = _normalize_header_key(name, encoding)
        raw_value = _normalize_header_value(value, encoding)
        self._validate(raw_key, raw_value)
        self._list.append((raw_key, raw_key.lower(), raw_value))

    def clear(self) -> None:
        self._list.clear()

    def copy(self) -> "Headers":
        return Headers(self, encoding=self.encoding)

    def __eq__(self, other):
        try:
            other_headers = Headers(other)
        except (TypeError, ValueError):
            return False
        self_list = [(key, value) for _, key, value in self._list]
        other_list = [(key, value) for _, key, value in other_headers._list]
        return sorted(self_list) == sorted(other_list)

    def __repr__(self) -> str:
        items = [
            (key, "<redacted>" if key in _REDACTED_HEADER_NAMES else value)
            for key, value in self.multi_items()
        ]
        encoding_str = ""
        if self.encoding != "ascii":
            encoding_str = f", encoding={self.encoding!r}"
        as_dict = dict(items)
        if len(as_dict) == len(items):
            return f"Headers({as_dict!r}{encoding_str})"
        return f"Headers({items!r}{encoding_str})"
