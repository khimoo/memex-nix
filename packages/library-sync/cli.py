import argparse
import os
from pathlib import Path
import subprocess
import sys

import backup
import recovery
import sharing


def main():
    parser = argparse.ArgumentParser(prog="library-sync")
    parser.add_argument("action", choices=["sync", "status", "recover", "backup-init",
                                           "backup", "backup-check", "snapshots", "restore"])
    parser.add_argument("--root", type=Path, default=os.getenv("LIBRARY_ROOT", Path.home() / "Library"))
    parser.add_argument("--target", type=Path)
    parser.add_argument("--snapshot", default="latest")
    args = parser.parse_args()
    root = args.root.resolve()
    if root == Path("/") or root == Path.home():
        parser.error("資料専用のフォルダを指定してください")
    if args.action in ("recover", "restore") and not args.target:
        parser.error("未使用の復元先を --target で指定してください")
    if args.action in ("sync", "backup") and not root.is_dir():
        parser.error("資料フォルダがありません")
    if args.action == "sync":
        sharing.share(root)
    elif args.action == "status":
        sharing.status(root)
    elif args.action == "recover":
        recovery.recover(root, args.target)
    else:
        backup.run(root, args.action, args.snapshot, args.target)


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError, KeyError, subprocess.TimeoutExpired) as error:
        sys.exit(str(error))
