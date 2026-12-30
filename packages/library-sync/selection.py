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


def folders():
    value = os.getenv("LIBRARY_FOLDERS")
    if not value:
        return []
    names = json.loads(value)
    if not isinstance(names, list) or not names or not all(
            isinstance(n, str) and n and "/" not in n and not n.startswith(".") for n in names):
        raise ValueError("LIBRARY_FOLDERS には直下のフォルダ名を配列で指定してください")
    return names


def group(key):
    """Deletions are judged per folder, so that a large folder cannot hide the loss of a small one."""
    return Path(key).parts[0] if folders() else ""


def enabled():
    if os.getenv("LIBRARY_GIT_EXTENSIONS"):
        raise ValueError("旧設定を include と fileFilter に移行してください")
    return any(os.getenv(name) for name in ("LIBRARY_INCLUDE", "LIBRARY_EXCLUDE", "LIBRARY_FILE_FILTER",
                                          "LIBRARY_FOLDERS"))


def selected(root, keys):
    if not enabled():
        return set(keys)
    include = patterns("LIBRARY_INCLUDE", ["**"])
    exclude = patterns("LIBRARY_EXCLUDE", [])
    tops = folders()
    candidates = set()
    for key in keys:
        path = Path(key)
        if (not path.parts or path.is_absolute() or str(path) != key
                or any(part.startswith(".") for part in path.parts)
                or tops and (len(path.parts) < 2 or path.parts[0] not in tops)):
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
    tops = [directory / name for name in folders()] if filtered else []
    for top in tops:
        if top.is_symlink() or not top.is_dir():
            raise ValueError(f"対象のフォルダがありません  {top}")
    for start in tops or [directory]:
        for folder, dirs, names in start.walk(on_error=fail):
            dirs[:] = [d for d in dirs if not d.startswith(".") and not (folder / d).is_symlink()
                       and not any((folder / d).relative_to(directory).full_match(p, case_sensitive=False)
                                   for p in subtrees)]
            for name in names:
                path = folder / name
                if not name.startswith(".") and regular(path):
                    yield str(path.relative_to(directory))
