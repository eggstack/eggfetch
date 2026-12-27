"""``import httpx`` backed by eggfetch — single source for both distributions.

Packaged by ``compat/httpx-shim`` (convenience shim for downstream code that
imports ``httpx`` directly) and ``compat/httpx-controlled-replacement`` (Stage C
controlled replacement for qualification). Both use setuptools
``package-dir``, so runtime code is not duplicated. Never publish either
distribution to PyPI as ``httpx``.
"""

from eggfetch.compat.httpx import *  # noqa: F401,F403
from eggfetch.compat.httpx import __all__  # noqa: F401

__version__ = "0.28.1"  # Emulated HTTPX version

# Identity marker. The downstream qualification path
# (``scripts/run_isolated_downstream.py``) requires it to prove that ``httpx``
# resolved to the eggfetch-backed package rather than to the real httpx.
__eggfetch_shim__ = True
