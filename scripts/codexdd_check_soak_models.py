#!/usr/bin/env python3
"""Check a staged CodexDD build with the operator's active Codex profile."""

import argparse
import json
from pathlib import Path
import re
import subprocess
import sys


REQUIRED_MODELS = ("gpt-6.2-astra", "gpt-6.2-sol")
EXPECTED_REPLY = "CODEXDD_MODEL_OK"


def run_cli(exe: Path, arguments: list[str], step: str, timeout: int) -> str:
    try:
        result = subprocess.run(
            [str(exe), *arguments],
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            encoding="utf-8",
            timeout=timeout,
            check=False,
        )
    except subprocess.TimeoutExpired as error:
        raise ValueError(f"{step} timed out after {timeout} seconds") from error
    if result.returncode:
        raise ValueError(f"{step} exited with code {result.returncode}")
    return result.stdout


def check_models(exe: Path, expected_version: str, timeout: int) -> None:
    actual_version = run_cli(exe, ["--version"], "Candidate version", timeout).strip()
    if actual_version != f"codexdd {expected_version}":
        raise ValueError(f"Expected codexdd {expected_version}, found {actual_version!r}")

    catalog_json = run_cli(exe, ["debug", "models"], "Active model catalog", timeout)
    catalog = json.loads(catalog_json)
    visible_models = {
        model["slug"] for model in catalog["models"] if model.get("visibility") == "list"
    }
    missing = [model for model in REQUIRED_MODELS if model not in visible_models]
    if missing:
        raise ValueError(f"Active catalog is missing {', '.join(missing)}")

    for model in REQUIRED_MODELS:
        output = run_cli(
            exe,
            [
                "exec", "--ephemeral", "--skip-git-repo-check", "--json",
                "--sandbox", "read-only", "--model", model,
                f"Reply with exactly {EXPECTED_REPLY}. Use no tools.",
            ],
            model,
            timeout,
        )
        events = [json.loads(line) for line in output.splitlines() if line.strip()]
        replies = [
            event["item"]["text"].strip()
            for event in events
            if event["type"] == "item.completed" and event["item"]["type"] == "agent_message"
        ]
        terminal = [
            event["type"]
            for event in events
            if event["type"] in ("turn.completed", "turn.failed", "error")
        ]
        if terminal != ["turn.completed"] or replies != [EXPECTED_REPLY]:
            raise ValueError(f"{model} did not complete the expected smoke turn")
        print(f"{model} PASS")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path, help="Path to the staged bin/codex.exe")
    parser.add_argument("version", help="Exact CodexDD version, including the source suffix")
    parser.add_argument("--timeout", type=int, default=90, help="Seconds per CLI invocation")
    args = parser.parse_args()
    if not re.fullmatch(r"\d+\.\d+\.\d+\+g[0-9a-f]{12}", args.version):
        parser.error("version must include the twelve-character source SHA suffix")
    if args.timeout < 1:
        parser.error("--timeout must be positive")
    try:
        check_models(args.exe.resolve(strict=True), args.version, args.timeout)
    except (KeyError, OSError, TypeError, ValueError) as error:
        print(f"CodexDD model smoke failed: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
