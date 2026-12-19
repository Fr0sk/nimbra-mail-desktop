#!/usr/bin/env python3
"""Point Nimbra's updater at this fork and at the fork's own update key.

The build runs this on the upstream release's `src/update.rs`, before Cargo. The public
key is a repository variable (it is public); the private key stays in the release job.
"""

import os
import re
import sys
from pathlib import Path


def main() -> None:
    key_hex = os.environ.get("FORK_UPDATE_PUBLIC_KEY", "").strip().lower()
    repo = os.environ.get("GITHUB_REPOSITORY", "").strip()
    if not re.fullmatch(r"[0-9a-f]{64}", key_hex):
        sys.exit("FORK_UPDATE_PUBLIC_KEY must be 64 hex characters (an Ed25519 public key)")
    if not re.fullmatch(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+", repo):
        sys.exit("GITHUB_REPOSITORY must be owner/repo")

    path = Path(sys.argv[1] if len(sys.argv) > 1 else "src/update.rs")
    text = path.read_text(encoding="utf-8")

    downloads = re.compile(
        r'const DOWNLOADS: &str = "https://github\.com/nimbra-mail/desktop/releases/download/";'
    )
    text, replaced = downloads.subn(
        f'const DOWNLOADS: &str = "https://github.com/{repo}/releases/download/";',
        text,
        count=1,
    )
    if replaced != 1:
        sys.exit("could not find the DOWNLOADS constant in update.rs")

    key = ", ".join(f"0x{key_hex[index:index + 2]}" for index in range(0, 64, 2))
    update_key = re.compile(r"const UPDATE_KEY: \[u8; 32\] = \[.*?\];", re.S)
    text, replaced = update_key.subn(
        f"const UPDATE_KEY: [u8; 32] = [{key}];",
        text,
        count=1,
    )
    if replaced != 1:
        sys.exit("could not find the UPDATE_KEY constant in update.rs")

    path.write_text(text, encoding="utf-8", newline="\n")
    print(f"updater: releases from {repo}, key {key_hex[:8]}...")


if __name__ == "__main__":
    main()
