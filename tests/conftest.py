"""Shared pytest configuration. Tests never call the network."""

from __future__ import annotations

import os

os.environ.setdefault("OPENROUTER_API_KEY", "test-key")
