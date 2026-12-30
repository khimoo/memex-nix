"""Select relative paths for both exchange and backup."""
import json
import os
from pathlib import Path
import subprocess

from storage import regular


def patterns(name, default):
    value = os.getenv(name)
    if not value:
        return default
    rules = json.loads(value)
    if not isinstance(rules, list) or not all(isinstance(p, str) and p and not p.startswith("/")
                                              and ".." not in Path(p).parts for p in rules):
        raise ValueError(f"{name} には相対パスのパターンを配列で指定してください")
    return rules


def enabled():
    if os.getenv("LIBRARY_GIT_EXTENSIONS"):
        raise ValueError("旧設定を include と fileFilter に移行してください")
    return any(os.getenv(name) for name in ("LIBRARY_INCLUDE", "LIBRARY_EXCLUDE", "LIBRARY_FILE_FILTER"))


def selected(root, keys):
    if not enabled():
        return set(keys)
    include = patterns("LIBRARY_INCLUDE", ["**"])
    exclude = patterns("LIBRARY_EXCLUDE", [])
    candidates = set()
    for key in keys:
        path = Path(key)
        if (not path.parts or path.is_absolute() or str(path) != key
                or any(part.startswith(".") for part in path.parts)):
            continue
        if (any(path.full_match(p, case_sensitive=False) for p in include)
                and not any(path.full_match(p, case_sensitive=False) for p in exclude)):
            candidates.add(key)
    program = os.getenv("LIBRARY_FILE_FILTER")
    if not program:
        return candidates
    if not os.path.isabs(program):
        raise ValueError("fileFilter には実行ファイルの絶対パスを指定してください")
    data = b"".join(os.fsencode(key) + b"\0" for key in sorted(candidates))
    result = subprocess.run([program], cwd=root, input=data, stdout=subprocess.PIPE, timeout=60)
    if result.returncode:
        raise ValueError("同期対象の判定に失敗しました")
    *paths, tail = result.stdout.split(b"\0")
    accepted = {os.fsdecode(p) for p in paths}
    if tail or not accepted <= candidates:
        raise ValueError("fileFilter の出力が不正です")
    return accepted


def files(directory, *, filtered=True):
    def fail(error):
        raise error
    rules = patterns("LIBRARY_EXCLUDE", []) if filtered else []
    subtrees = [rule[:-3] for rule in rules if rule.endswith("/**")]
    for folder, dirs, names in directory.walk(on_error=fail):
        dirs[:] = [d for d in dirs if not d.startswith(".") and not (folder / d).is_symlink()
                   and not any((folder / d).relative_to(directory).full_match(p, case_sensitive=False)
                               for p in subtrees)]
        for name in names:
            path = folder / name
            if not name.startswith(".") and regular(path):
                yield str(path.relative_to(directory))
