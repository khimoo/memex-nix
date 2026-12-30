import argparse
from contextlib import ExitStack
import fcntl
import json
import os
from pathlib import Path
import sys

from requests.exceptions import RequestException

from device import connect, exclusive
from exchange import sync


def main():
    parser = argparse.ArgumentParser(prog="quaderno-sync", description="QUADERNO と手元の PDF を同期します")
    parser.add_argument("action", choices=["status", "sync"])
    parser.add_argument("--directory", type=Path,
                        default=os.getenv("QUADERNO_DIRECTORY", Path.home() / "QUADERNO"))
    parser.add_argument("--state", type=Path,
                        default=Path(os.getenv("XDG_STATE_HOME") or Path.home() / ".local/state") / "quaderno-sync")
    parser.add_argument("--link-root", type=Path, action="append",
                        help="文書 ID でリンク先を探すフォルダ（複数指定可）")
    parser.add_argument("--bluetooth", action="store_true")
    parser.add_argument("--if-online", action="store_true")
    parser.add_argument("--allow-removals", action="store_true")
    args = parser.parse_args()
    if args.action != "sync" and (args.allow_removals or args.if_online or args.link_root):
        parser.error("--allow-removals、--if-online、--link-root は sync 専用です")
    with ExitStack() as stack:
        profile = None
        if args.bluetooth:
            from pan import paired_pan
            profile = stack.enter_context(paired_pan())
        try:
            device = connect(profile)
        except ConnectionError:
            if args.if_online:
                return
            raise
        if args.action == "status":
            print(f"端末の PDF  {len(device.inventory())}件")
            return
        root, state = args.directory.resolve(), args.state.resolve()
        if root.is_relative_to(state) or state.is_relative_to(root):
            raise ValueError("同期フォルダと同期記録は別々に置いてください")
        state.mkdir(parents=True, exist_ok=True, mode=0o700)
        lock = stack.enter_context((state / "sync.lock").open("a"))
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        roots = args.link_root
        if roots is None:
            roots = [Path(p) for p in json.loads(os.getenv("QUADERNO_LINK_ROOTS", "[]"))]
        with exclusive(device):
            sync(root, state, device, args.allow_removals, roots)


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError, TypeError, RequestException) as error:
        sys.exit(str(error))
