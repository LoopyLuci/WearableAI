"""Pytest configuration: keep generated TinyML artifacts out of the repository."""
import os
import tempfile

# Must be set before host-tools/tinyml.py is imported, because it resolves paths at import time.
os.environ.setdefault("ARP2040_MODELS_DIR", tempfile.mkdtemp(prefix="arp2040-models-"))
os.environ.setdefault("ARP2040_DASHBOARD_DATA", tempfile.mkdtemp(prefix="arp2040-dashboard-"))
