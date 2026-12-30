"""Rebuild Library and its sharing state from this PC's own last published snapshot."""
import json
import os

from backup import environment, restic, staged
from selection import files
from storage import atomic
from sharing import TAG, apply, collect, latest


def recover(root, destination):
    node = os.environ["LIBRARY_NODE"]
    env = environment(destination.resolve(), False)
    heads = latest(json.loads(restic(env, "snapshots", "--no-lock", "--tag", TAG, "--json", capture=True)))
    if node not in heads:
        known = "、".join(sorted(heads)) or "なし"
        raise ValueError(f"{node} が共有した世代はありません。世代のあるPC  {known}\n"
                         "以前のPCを復元する場合は LIBRARY_NODE を以前の名前に合わせてください。"
                         "新しいPCとして始める場合は、復元せずに library-sync sync を実行してください")
    seq, snapshot = heads[node]
    with staged(root, destination) as stage:
        copy = stage / root.name
        work = stage / f".{root.name}-sync"
        outgoing = work / "outgoing"
        copy.mkdir()
        work.mkdir(mode=0o700)
        restic(env, "restore", snapshot, "--no-lock", "--verify", "--target", str(outgoing))
        entries = json.loads((outgoing / "manifest").read_text())
        apply(copy, outgoing, {}, entries)
        stamps = {}
        values, _ = collect(copy, stamps, files(copy, filtered=False))
        if values != {k: v for k, (v, _) in entries.items() if v is not None}:
            raise ValueError("復元した資料が世代の記録と一致しません")
        record = dict(node=node, seq=seq, stamps=stamps, entries=entries, published=entries)
        if (outgoing / "deletions").exists():
            record["deletions"] = json.loads((outgoing / "deletions").read_text())
        atomic(work / "state.json", json.dumps(record).encode())
        print(f"{node} の世代 {seq}  {len(values)}件")
