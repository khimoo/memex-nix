import argparse
import os
from pathlib import Path
import subprocess
import sys

import backup
import history
import recovery
import sharing


def main():
    parser = argparse.ArgumentParser(prog="library-sync")
    parser.add_argument("action", choices=["sync", "status", "recover", "backup-init",
                                           "backup", "backup-check", "snapshots", "restore",
                                           "log", "restore-file"])
    parser.add_argument("path", nargs="?", type=Path, help="資料フォルダからの相対パス（log と restore-file）")
    parser.add_argument("--root", type=Path, default=os.getenv("LIBRARY_ROOT", Path.home() / "Library"))
    parser.add_argument("--target", type=Path)
    parser.add_argument("--snapshot")
    parser.add_argument("--confirm-deletions", action="store_true",
                        help="status に出た確認待ちの削除を、意図した削除として共有する（sync）")
    parser.add_argument("--confirm-merge", action="store_true",
                        help="相手のPCとの初回同期で、差のある資料を両方とも残して合わせる（sync）")
    args = parser.parse_args()
    if (args.path is not None) != (args.action in ("log", "restore-file")):
        parser.error("log と restore-file にだけ、資料の相対パスを1つ指定してください")
    if args.action == "restore-file" and not args.snapshot:
        parser.error("log で確認した世代を --snapshot で指定してください")
    if args.confirm_deletions and args.action != "sync":
        parser.error("--confirm-deletions は sync にだけ指定できます")
    if args.confirm_merge and args.action != "sync":
        parser.error("--confirm-merge は sync にだけ指定できます")
    root = args.root.resolve()
    if root == Path("/") or root == Path.home():
        parser.error("資料専用のフォルダを指定してください")
    if args.action in ("recover", "restore") and not args.target:
        parser.error("未使用の復元先を --target で指定してください")
    if (args.action in ("sync", "backup") or args.action == "restore-file" and not args.target) and not root.is_dir():
        parser.error("資料フォルダがありません")
    if args.action == "sync":
        sharing.share(root, args.confirm_deletions, args.confirm_merge)
    elif args.action == "status":
        sharing.status(root)
    elif args.action == "recover":
        recovery.recover(root, args.target)
    elif args.action == "log":
        history.log(root, args.path)
    elif args.action == "restore-file":
        history.restore_file(root, args.path, args.snapshot, args.target)
    else:
        backup.run(root, args.action, args.snapshot or "latest", args.target)


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError, KeyError, subprocess.TimeoutExpired) as error:
        sys.exit(str(error))
