"""HTTPX-compatible URL and QueryParams classes for eggfetch."""

from __future__ import annotations

import ipaddress
import re
import typing
import urllib.parse
from collections.abc import Mapping

from eggfetch.compat.httpx._exceptions import InvalidURL

try:
    import idna as _idna
except ImportError:  # pragma: no cover
    _idna = None


def _is_http_url(url: str) -> bool:
    return url.startswith("http://") or url.startswith("https://")


_DEFAULT_PORTS = {"ftp": 21, "http": 80, "https": 443, "ws": 80, "wss": 443}


def _is_default_port(scheme: str, port: int | None) -> bool:
    return port is not None and _DEFAULT_PORTS.get(scheme.lower()) == port


def _format_host(host: str) -> str:
    if ":" in host and not (host.startswith("[") and host.endswith("]")):
        return f"[{host}]"
    return host


def _param_value_to_str(value) -> str:
    if value is True:
        return "true"
    if value is False:
        return "false"
    return "" if value is None else str(value)


def _urlsplit(url: str) -> urllib.parse.SplitResult:
    return urllib.parse.urlsplit(url)


_MAX_URL_LENGTH = 65536
_UNRESERVED_CHARACTERS = (
    "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~"
)
_SUB_DELIMS = "!$&'()*+,;="
_PERCENT_ENCODED_REGEX = re.compile(r"%[A-Fa-f0-9]{2}")
_FRAG_SAFE = "".join(
    chr(i) for i in range(0x20, 0x7F) if i not in (0x20, 0x22, 0x3C, 0x3E, 0x60)
)
_QUERY_SAFE = "".join(
    chr(i) for i in range(0x20, 0x7F) if i not in (0x20, 0x22, 0x23, 0x3C, 0x3E)
)
_PATH_SAFE = "".join(
    chr(i)
    for i in range(0x20, 0x7F)
    if i not in (0x20, 0x22, 0x23, 0x3C, 0x3E, 0x3F, 0x60, 0x7B, 0x7D)
)
_USERNAME_SAFE = "".join(
    chr(i)
    for i in range(0x20, 0x7F)
    if i
    not in (0x20, 0x22, 0x23, 0x3C, 0x3E, 0x3F, 0x60, 0x7B, 0x7D)
    + (0x2F, 0x3A, 0x3B, 0x3D, 0x40, 0x5B, 0x5C, 0x5D, 0x5E, 0x7C)
)
_PASSWORD_SAFE = _USERNAME_SAFE
_USERINFO_SAFE = "".join(
    chr(i)
    for i in range(0x20, 0x7F)
    if i
    not in (0x20, 0x22, 0x23, 0x3C, 0x3E, 0x3F, 0x60, 0x7B, 0x7D)
    + (0x2F, 0x3B, 0x3D, 0x40, 0x5B, 0x5C, 0x5D, 0x5E, 0x7C)
)
_COMPONENT_REGEX = {
    "scheme": re.compile(r"([a-zA-Z][a-zA-Z0-9+.-]*)?"),
    "authority": re.compile(r"[^/?#]*"),
    "path": re.compile(r"[^?#]*"),
    "query": re.compile(r"[^#]*"),
    "fragment": re.compile(r".*"),
    "userinfo": re.compile(r"[^@]*"),
    "host": re.compile(r"(\[.*\]|[^:]*)"),
    "port": re.compile(r".*"),
}
_IPV4_STYLE_HOSTNAME = re.compile(r"^[0-9]+\.[0-9]+\.[0-9]+\.[0-9]+$")
_IPV6_STYLE_HOSTNAME = re.compile(r"^\[.*\]$")


def _percent(string: str) -> str:
    return "".join(f"%{byte:02X}" for byte in string.encode("utf-8"))


def _percent_encoded(string: str, safe: str) -> str:
    non_escaped = _UNRESERVED_CHARACTERS + safe
    if not string.rstrip(non_escaped):
        return string
    return "".join(
        char if char in non_escaped else _percent(char) for char in string
    )


def _quote(string: str, safe: str) -> str:
    parts: list[str] = []
    current_position = 0
    for match in re.finditer(_PERCENT_ENCODED_REGEX, string):
        start_position, end_position = match.start(), match.end()
        if start_position != current_position:
            parts.append(
                _percent_encoded(string[current_position:start_position], safe=safe)
            )
        parts.append(match.group(0))
        current_position = end_position
    if current_position != len(string):
        parts.append(_percent_encoded(string[current_position:], safe=safe))
    return "".join(parts)


def _encode_host(host: str) -> str:
    if not host:
        return ""
    if _IPV4_STYLE_HOSTNAME.match(host):
        try:
            ipaddress.IPv4Address(host)
        except ipaddress.AddressValueError as exc:
            raise InvalidURL(f"Invalid IPv4 address: {host!r}") from exc
        return host
    if _IPV6_STYLE_HOSTNAME.match(host):
        try:
            ipaddress.IPv6Address(host[1:-1])
        except ipaddress.AddressValueError as exc:
            raise InvalidURL(f"Invalid IPv6 address: {host!r}") from exc
        return host[1:-1]
    if host.isascii():
        whatwg_safe = '"' + "`{}%" + "|\\"
        return _quote(host.lower(), safe=_SUB_DELIMS + whatwg_safe)
    try:
        if _idna is not None:
            return _idna.encode(host.lower()).decode("ascii")
        return host.lower().encode("idna").decode("ascii")
    except Exception as exc:
        raise InvalidURL(f"Invalid IDNA hostname: {host!r}") from exc


def _normalize_port(port, scheme: str) -> int | None:
    if port is None or port == "":
        return None
    try:
        port_as_int = int(port)
    except (TypeError, ValueError) as exc:
        raise InvalidURL(f"Invalid port: {port!r}") from exc
    default_port = _DEFAULT_PORTS.get(scheme)
    if port_as_int == default_port:
        return None
    return port_as_int


def _validate_path(path: str, *, has_scheme: bool, has_authority: bool) -> None:
    if has_authority and path and not path.startswith("/"):
        raise InvalidURL("For absolute URLs, path must be empty or begin with '/'")
    if not has_scheme and not has_authority:
        if path.startswith("//"):
            raise InvalidURL("Relative URLs cannot have a path starting with '//'")
        if path.startswith(":"):
            raise InvalidURL("Relative URLs cannot have a path starting with ':'")


def _normalize_path(path: str) -> str:
    if "." not in path:
        return path
    components = path.split("/")
    if "." not in components and ".." not in components:
        return path
    output: list[str] = []
    for component in components:
        if component == ".":
            continue
        if component == "..":
            if output and output != [""]:
                output.pop()
        else:
            output.append(component)
    return "/".join(output)


def _query_fragment_presence(raw: str) -> tuple[bool, bool]:
    before_fragment, hash_mark, _ = raw.partition("#")
    _, question_mark, _ = before_fragment.partition("?")
    return bool(question_mark), bool(hash_mark)


def _userinfo_from_parts(parts: urllib.parse.SplitResult) -> str:
    if parts.username is None and parts.password is None:
        return ""
    userinfo = parts.username or ""
    if parts.password is not None:
        userinfo += ":" + parts.password
    return userinfo


class QueryParams(Mapping):
    """HTTPX-compatible QueryParams class.

    Internal storage: list of (key, value) tuples to preserve order and duplicates.
    """

    __slots__ = ("_items",)

    def __init__(self, *args, **kwargs):
        self._items: list[tuple[str, str]] = []
        if args:
            if len(args) == 1:
                value = args[0]
                if value is None:
                    pass  # Empty QueryParams
                elif isinstance(value, bytes):
                    self._parse_string(value.decode("ascii"))
                elif isinstance(value, str):
                    self._parse_string(value)
                elif isinstance(value, QueryParams):
                    self._items = list(value._items)
                elif isinstance(value, Mapping):
                    for k, v in value.items():
                        items = list(v) if isinstance(v, (list, tuple)) else [v]
                        for item in items:
                            self._items.append((str(k), _param_value_to_str(item)))
                elif isinstance(value, (list, tuple)):
                    self._items = [
                        (str(k), _param_value_to_str(v)) for k, v in value
                    ]
                else:
                    raise TypeError(
                        f"QueryParams() argument must be str, bytes, dict, list, tuple, or QueryParams, "
                        f"not {type(value).__name__}"
                    )
            else:
                raise TypeError(
                    f"QueryParams() accepts at most 1 positional argument, got {len(args)}"
                )
        if kwargs:
            for k, v in kwargs.items():
                items = list(v) if isinstance(v, (list, tuple)) else [v]
                for item in items:
                    self._items.append((str(k), _param_value_to_str(item)))

    def _parse_string(self, s: str) -> None:
        if not s:
            return
        parsed = urllib.parse.parse_qsl(s, keep_blank_values=True)
        self._items = parsed

    def get(self, key: str, default=None):
        for k, v in reversed(self._items):
            if k == key:
                return v
        return default

    def get_list(self, key: str) -> list[str]:
        return [v for k, v in self._items if k == key]

    def multi_items(self) -> list[tuple[str, str]]:
        return list(self._items)

    def keys(self) -> list[str]:
        return list(dict.fromkeys(k for k, _ in self._items))

    def values(self) -> list[str]:
        seen = set()
        result = []
        for k, v in self._items:
            if k not in seen:
                seen.add(k)
                result.append(v)
        return result

    def items(self) -> list[tuple[str, str]]:
        seen = set()
        result = []
        for k, v in self._items:
            if k not in seen:
                seen.add(k)
                result.append((k, v))
        return result

    def add(self, key: str, value=None) -> None:
        self._items.append((key, _param_value_to_str(value)))

    def set(self, key: str, value=None) -> None:
        new_items = [(k, v) for k, v in self._items if k != key]
        new_items.append((key, _param_value_to_str(value)))
        self._items = new_items

    def remove(self, key: str) -> None:
        self._items = [(k, v) for k, v in self._items if k != key]

    def update(self, params=None) -> None:
        if params is None:
            return
        if isinstance(params, QueryParams):
            new_items = [(k, v) for k, v in self._items if k not in dict(params._items)]
            new_items.extend(params._items)
            self._items = new_items
        elif isinstance(params, dict):
            for k, v in params.items():
                self.set(k, v)
        elif isinstance(params, (list, tuple)):
            for k, v in params:
                self.set(k, v)
        else:
            raise TypeError(
                f"update() argument must be QueryParams, dict, or list of tuples, "
                f"not {type(params).__name__}"
            )

    def merge(self, params=None) -> None:
        if params is None:
            return
        if isinstance(params, QueryParams):
            self._items.extend(params._items)
        elif isinstance(params, dict):
            for k, v in params.items():
                self.add(k, v)
        elif isinstance(params, (list, tuple)):
            for k, v in params:
                self.add(k, v)
        else:
            raise TypeError(
                f"merge() argument must be QueryParams, dict, or list of tuples, "
                f"not {type(params).__name__}"
            )

    def __getitem__(self, key: str) -> str:
        for k, v in reversed(self._items):
            if k == key:
                return v
        raise KeyError(key)

    def __setitem__(self, key: str, value) -> None:
        self.set(key, value)

    def __delitem__(self, key: str) -> None:
        before = len(self._items)
        self.remove(key)
        if len(self._items) == before:
            raise KeyError(key)

    def __contains__(self, key: object) -> bool:
        return any(k == key for k, _ in self._items)

    def __len__(self) -> int:
        return len(self._items)

    def __iter__(self):
        return iter(self.keys())

    def __bool__(self) -> bool:
        return len(self._items) > 0

    def __eq__(self, other):
        if isinstance(other, QueryParams):
            return self._items == other._items
        return NotImplemented

    def __hash__(self):
        return hash(tuple(self._items))

    def __str__(self) -> str:
        return urllib.parse.urlencode(self._items)

    def __repr__(self) -> str:
        return f"QueryParams({self!s})"


class URL:
    """HTTPX-compatible URL class using urllib.parse internally."""

    __slots__ = ("_parts", "_raw")

    def __new__(cls, url="", *, base_url=None, **kwargs):
        if isinstance(url, URL) and base_url is None and not kwargs:
            return url
        instance = object.__new__(cls)
        instance._init(url, base_url)
        if kwargs:
            instance._apply_kwargs(kwargs)
        return instance

    def _init(self, url, base_url):
        if url is None:
            url = ""
        if isinstance(url, bytes):
            url = url.decode("ascii", errors="replace")
        if isinstance(url, URL):
            if base_url is None:
                self._parts = url._parts
                self._raw = url._raw
                return
            url = str(url)

        if base_url is not None:
            if isinstance(base_url, URL):
                base_str = str(base_url)
            else:
                base_str = str(base_url)
            url = urllib.parse.urljoin(base_str, url)

        self._raw = url
        if _is_http_url(url):
            self._parts = _urlsplit(url)
        else:
            parts = urllib.parse.urlsplit(url)
            if parts.scheme:
                self._parts = parts
            else:
                # Relative reference ("/a", "./b", "//other.com/x"): keep parsed
                # components instead of fabricating an authority, so resolution
                # against a base URL behaves like RFC 3986.
                self._parts = parts

    @property
    def scheme(self) -> str:
        return self._parts.scheme

    @property
    def host(self) -> str | None:
        host = self._parts.hostname
        if host and host.startswith("xn--"):
            try:
                if _idna is not None:
                    return _idna.decode(host)
                return host.encode("ascii").decode("idna")
            except Exception:
                return host
        return host

    @property
    def port(self) -> int | None:
        return self._parts.port

    @property
    def path(self) -> str:
        return urllib.parse.unquote(self._parts.path)

    @property
    def query(self) -> bytes:
        if self._parts.query:
            return self._parts.query.encode("utf-8")
        return b""

    @property
    def fragment(self) -> str:
        return urllib.parse.unquote(self._parts.fragment)

    @property
    def username(self) -> str:
        if self._parts.username is None:
            return ""
        return urllib.parse.unquote(self._parts.username)

    @property
    def password(self) -> str:
        if self._parts.password is None:
            return ""
        return urllib.parse.unquote(self._parts.password)

    @property
    def netloc(self) -> bytes:
        hostname = self._parts.hostname or ""
        if hostname:
            candidate = _format_host(hostname) if ":" in hostname else hostname
            host = _format_host(_encode_host(candidate))
        else:
            host = ""
        port = self._parts.port
        if port is not None and not _is_default_port(self._parts.scheme, port):
            host = f"{host}:{port}"
        return host.encode("ascii")

    @property
    def userinfo(self) -> bytes:
        return _userinfo_from_parts(self._parts).encode("utf-8")

    @property
    def raw_host(self) -> bytes | None:
        hostname = self._parts.hostname
        if not hostname:
            return None
        candidate = f"[{hostname}]" if ":" in hostname and not hostname.startswith("[") else hostname
        try:
            return _encode_host(candidate).encode("ascii")
        except InvalidURL:
            return hostname.encode("utf-8")

    @property
    def raw_path(self) -> bytes:
        path = self._parts.path
        if not path:
            path = "/"
        has_query, _ = _query_fragment_presence(self._raw)
        if has_query:
            path = f"{path}?{self._parts.query}"
        return path.encode("utf-8")

    @property
    def raw_scheme(self) -> bytes:
        return self._parts.scheme.encode("utf-8")

    @property
    def raw(self) -> tuple[bytes, bytes | None, int | None, bytes]:
        """Return raw URL components as ``(scheme, host, port, path)``.

        Matches the HTTPX 0.28.1 ``URL.raw`` public property.
        Default ports (80/http, 443/https) are returned as ``None``.
        The path includes the query string if present.
        """
        scheme = self._parts.scheme.encode("ascii")
        host = self.raw_host
        port = self._parts.port
        if port is not None:
            if (self._parts.scheme == "http" and port == 80) or (
                self._parts.scheme == "https" and port == 443
            ):
                port = None
        return (scheme, host, port, self.raw_path)

    @property
    def is_absolute_url(self) -> bool:
        return bool(self._parts.scheme and self._parts.hostname)

    @property
    def is_relative_url(self) -> bool:
        return not self.is_absolute_url

    @property
    def params(self) -> QueryParams:
        if self._parts.query:
            return QueryParams(self._parts.query)
        return QueryParams()

    def copy_with(self, **kwargs: typing.Any) -> "URL":
        """Return a copy of this URL with selected components replaced."""
        result = object.__new__(self.__class__)
        result._parts = self._parts
        result._raw = self._raw
        result._apply_kwargs(kwargs)
        return result

    def _apply_kwargs(self, kwargs) -> None:
        kwargs = dict(kwargs)
        allowed = {
            "scheme": str,
            "username": str,
            "password": str,
            "userinfo": bytes,
            "host": str,
            "port": int,
            "netloc": bytes,
            "path": str,
            "query": bytes,
            "raw_path": bytes,
            "fragment": str,
            "params": object,
        }
        for key, value in list(kwargs.items()):
            if key not in allowed:
                raise TypeError(f"{key!r} is an invalid keyword argument for URL()")
            expected = allowed[key]
            if value is not None and not isinstance(value, expected):
                raise TypeError(
                    f"Argument {key!r} must be {expected.__name__} "
                    f"but got {type(value).__name__}"
                )
            if isinstance(value, bytes):
                kwargs[key] = value.decode("ascii")

        if "params" in kwargs:
            params = kwargs.pop("params")
            kwargs["query"] = None if not params else str(QueryParams(params))

        parts = self._parts
        has_query, has_fragment = _query_fragment_presence(self._raw)
        old_scheme = parts.scheme or ""
        old_userinfo = _userinfo_from_parts(parts)
        old_host = parts.hostname or ""
        old_port = parts.port
        old_path = parts.path or ""
        old_query = parts.query if has_query else None
        old_fragment = parts.fragment if has_fragment else None

        if "port" in kwargs:
            port = kwargs["port"]
            kwargs["port"] = str(port) if isinstance(port, int) else port
        if "netloc" in kwargs:
            netloc = kwargs.pop("netloc") or ""
            kwargs["host"], _, kwargs["port"] = netloc.partition(":")
        if "username" in kwargs or "password" in kwargs:
            username = _quote(kwargs.pop("username", "") or "", _USERNAME_SAFE)
            password = _quote(kwargs.pop("password", "") or "", _PASSWORD_SAFE)
            kwargs["userinfo"] = f"{username}:{password}" if password else username
        if "raw_path" in kwargs:
            raw_path = kwargs.pop("raw_path") or ""
            kwargs["path"], separator, kwargs["query"] = raw_path.partition("?")
            if not separator:
                kwargs["query"] = None
        if "host" in kwargs:
            host_value = kwargs.get("host") or ""
            if ":" in host_value and not (
                host_value.startswith("[") and host_value.endswith("]")
            ):
                kwargs["host"] = f"[{host_value}]"

        for key, value in kwargs.items():
            if value is not None:
                if len(value) > _MAX_URL_LENGTH:
                    raise InvalidURL(f"URL component '{key}' too long")
                if any(char.isascii() and not char.isprintable() for char in value):
                    char = next(
                        char
                        for char in value
                        if char.isascii() and not char.isprintable()
                    )
                    index = value.find(char)
                    raise InvalidURL(
                        f"Invalid non-printable ASCII character in URL {key} "
                        f"component, {char!r} at position {index}."
                    )
                pattern = _COMPONENT_REGEX.get(key)
                if pattern is not None and not pattern.fullmatch(value):
                    raise InvalidURL(f"Invalid URL component '{key}'")

        scheme = kwargs.get("scheme", old_scheme) or ""
        userinfo = kwargs.get("userinfo", old_userinfo) or ""
        host = kwargs.get("host", old_host) or ""
        if (
            "host" not in kwargs
            and ":" in host
            and not (host.startswith("[") and host.endswith("]"))
        ):
            host = f"[{host}]"
        port = kwargs.get("port", old_port)
        path = kwargs.get("path", old_path) or ""
        query = kwargs.get("query", old_query)
        fragment = kwargs.get("fragment", old_fragment)

        parsed_scheme = scheme.lower()
        parsed_userinfo = _quote(userinfo, _USERINFO_SAFE)
        parsed_host = _encode_host(host)
        parsed_port = _normalize_port(port, scheme)
        has_scheme = parsed_scheme != ""
        has_authority = (
            parsed_userinfo != "" or parsed_host != "" or parsed_port is not None
        )
        _validate_path(path, has_scheme=has_scheme, has_authority=has_authority)
        if has_scheme or has_authority:
            path = _normalize_path(path)
        parsed_path = _quote(path, _PATH_SAFE)
        parsed_query = (
            None if query is None else _quote(query, _QUERY_SAFE)
        )
        parsed_fragment = (
            None if fragment is None else _quote(fragment, _FRAG_SAFE)
        )

        authority = ""
        if parsed_userinfo:
            authority += f"{parsed_userinfo}@"
        authority += f"[{parsed_host}]" if ":" in parsed_host else parsed_host
        if parsed_port is not None:
            authority += f":{parsed_port}"
        canonical = "".join(
            [
                f"{parsed_scheme}:" if parsed_scheme else "",
                f"//{authority}" if authority else "",
                parsed_path,
                f"?{parsed_query}" if parsed_query is not None else "",
                f"#{parsed_fragment}" if parsed_fragment is not None else "",
            ]
        )
        self._raw = canonical
        self._parts = urllib.parse.urlsplit(canonical)

    def copy_set_param(self, key: str, value=None) -> "URL":
        params = self.params
        params.set(key, value)
        return self.copy_with(params=params)

    def copy_remove_param(self, key: str) -> "URL":
        params = self.params
        params.remove(key)
        return self.copy_with(params=params)

    def copy_merge_params(self, params) -> "URL":
        existing = self.params
        existing.merge(params)
        return self.copy_with(params=existing)

    def copy_add_param(self, key: str, value=None) -> "URL":
        params = self.params
        params.add(key, value)
        return self.copy_with(params=params)

    def join(self, other: "URL") -> "URL":
        """Resolve *other* against *self* using RFC 3986 reference resolution."""
        return URL(urllib.parse.urljoin(str(self), str(other)))

    def _default_port(self):
        if self._parts.port is None:
            return None
        if self._parts.scheme == "http" and self._parts.port == 80:
            return 80
        if self._parts.scheme == "https" and self._parts.port == 443:
            return 443
        return None

    def _display_str(self) -> str:
        parts = self._parts
        has_query, has_fragment = _query_fragment_presence(self._raw)
        query = f"?{parts.query}" if has_query else ""
        fragment = f"#{parts.fragment}" if has_fragment else ""
        if not parts.scheme:
            # Relative reference (possibly protocol-relative).
            if parts.netloc:
                return f"//{parts.netloc}{parts.path}{query}{fragment}"
            return f"{parts.path}{query}{fragment}"
        userinfo = _userinfo_from_parts(parts)
        if userinfo:
            userinfo = f"{userinfo}@"
        host = _format_host(parts.hostname or "")
        port = parts.port
        if port is not None and not _is_default_port(parts.scheme, port):
            host = f"{host}:{port}"
        authority = f"{userinfo}{host}"
        return f"{parts.scheme}:{'//' if authority else ''}{authority}{parts.path}{query}{fragment}"

    def __str__(self) -> str:
        return self._display_str()

    def __bytes__(self) -> bytes:
        return str(self).encode("utf-8")

    def __repr__(self) -> str:
        display = self._display_str()
        raw_userinfo = _userinfo_from_parts(self._parts)
        password = raw_userinfo.partition(":")[2]
        if ":" in raw_userinfo and password:
            display = display.replace(f":{password}@", ":***@")
        return f"URL({display!r})"

    def __eq__(self, other):
        if isinstance(other, URL):
            return str(self) == str(other)
        if isinstance(other, str):
            return str(self) == str(URL(other))
        return NotImplemented

    def __hash__(self):
        return hash(str(self))

    def __lt__(self, other):
        if isinstance(other, URL):
            return str(self) < str(other)
        return NotImplemented

    def __bool__(self) -> bool:
        return bool(self._raw)
