"""Keep untracked files of the shared folders. In Desks, keep only what the fallback rule assigns to sync."""
import os
from pathlib import Path
import subprocess
import sys

FOLDERS = ("Library", "Desks", "attachments")
# No specific rule names this path, so only the fallback rule of Desks can match it.
PROBE = b"Desks/.library-sync-probe"


def git(*args, **options):
    return subprocess.run(["git", *args], stdout=subprocess.PIPE, **options)


top = git("rev-parse", "--show-toplevel")
ignore = Path("Desks/.gitignore")
if (top.returncode or Path(os.fsdecode(top.stdout.rstrip(b"\n"))) != Path.cwd()
        or not ignore.is_file() or ignore.is_symlink()
        or any(os.path.lexists(Path(name) / ".git") for name in FOLDERS)):
    sys.exit("Vault と Desks の Git 設定を確認してください")

listing = git("ls-files", "-z", "--", *FOLDERS)
index = git("rev-parse", "--git-path", "index")
# Git reads a missing index as an empty one, which would hand every tracked file to sync.
if (listing.returncode or index.returncode
        or not os.path.exists(index.stdout.rstrip(b"\n")) and not git("rev-parse", "-q", "--verify", "HEAD").returncode):
    sys.exit("Vault の Git 管理対象を確認できません")
tracked = set(listing.stdout.split(b"\0"))

candidates = [key for key in sys.stdin.buffer.read().split(b"\0") if key and key not in tracked
              and not any(os.path.lexists(p / ".git") for p in Path(os.fsdecode(key)).parents if p != Path("."))]
desks = [key for key in candidates if key.startswith(b"Desks/")]

# A more specific ignore rule keeps a file local.
run = git("check-ignore", "-v", "--stdin", "-z", input=b"".join(key + b"\0" for key in [PROBE, *desks]))
fields = run.stdout.split(b"\0")[:-1]
shared = {path for source, _, pattern, path in zip(*[iter(fields)] * 4, strict=True)
          if pattern == b"*" and ignore.samefile(os.fsdecode(source))}
if run.returncode or PROBE not in shared:
    sys.exit("Desks/.gitignore の * による振り分けを確認できません")

sys.stdout.buffer.write(b"".join(key + b"\0" for key in candidates
                                 if key in shared or not key.startswith(b"Desks/")))
