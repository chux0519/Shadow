#!/usr/bin/env python3
"""Run Hermes CLI with streaming disabled for local OpenAI-compatible servers."""

from __future__ import annotations

import fire

import run_agent


_original_init = run_agent.AIAgent.__init__


def _patched_init(self, *args, **kwargs):
    _original_init(self, *args, **kwargs)
    self._disable_streaming = True


run_agent.AIAgent.__init__ = _patched_init

from cli import main


if __name__ == "__main__":
    fire.Fire(main)
