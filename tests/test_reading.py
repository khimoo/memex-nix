"""Exchange the shared folders of two vaults through the service settings that reading-in-memex generates."""
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

SERVICE = json.loads(Path(os.environ["READING_SERVICES"]).read_text())
ENVIRONMENT = dict(json.loads(line).split("=", 1) for line in SERVICE["library-sync"]["Service"]["Environment"])
PROGRAM = SERVICE["library-sync"]["Service"]["ExecStart"].split()[0]
AREAS = ("Library", "Desks", "attachments")
IGNORE = "*\n!*/\n!.gitignore\n!*.md\ntarget/\nlocal.png\n"


class Vaults(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.a, self.b = self.root / "a/memex", self.root / "b/memex"
        self.a.mkdir(parents=True)
        self.git(self.a, "init", "-q")
        self.write(self.a, {"Desks/.gitignore": IGNORE, "Desks/卒論/本文.md": "text", "Desks/tracked.png": "git",
                            "Knowledge/note.md": "note"})
        self.git(self.a, "add", "-f", ".")
        self.git(self.a, "-c", "user.name=t", "-c", "user.email=t@example.com", "commit", "-qm", "x")
        self.git(self.root, "clone", "-q", self.a, self.b)
        for vault in (self.a, self.b):
            with (vault / ".git/info/exclude").open("a") as f:
                f.write("/Library/\n/attachments/\n/QUADERNO/\n")
            for name in ("Library", "attachments"):
                (vault / name).mkdir()
        self.run_tool(self.a, "backup-init")

    def git(self, folder, *args):
        subprocess.run(["git", *args], cwd=folder, check=True)

    def run_tool(self, vault, *args, fail=False):
        env = os.environ | ENVIRONMENT | dict(
            LIBRARY_ROOT=str(vault), LIBRARY_NODE=vault.parent.name, LIBRARY_REPOSITORY=str(self.root / "repo"),
            LIBRARY_PASSWORD_FILE=str(self.root / "password"), XDG_CACHE_HOME=str(self.root / "cache"))
        run = subprocess.run([PROGRAM, *(args or ("sync",))], env=env, capture_output=True, text=True)
        self.assertEqual(bool(run.returncode), fail, run.stdout + run.stderr)
        return run.stdout + run.stderr

    def write(self, vault, files):
        for name, text in files.items():
            (vault / name).parent.mkdir(parents=True, exist_ok=True)
            (vault / name).write_text(text)

    def tree(self, folder):
        return {str(p.relative_to(folder)): p.read_text() for p in folder.rglob("*")
                if p.is_file() and not p.is_symlink() and ".git" not in p.relative_to(folder).parts}

    def test_scope_move_and_restore(self):
        base = self.tree(self.b)
        shared = {"Library/本.pdf.txt": "book", "Library/target/a": "kept", "attachments/図.png": "image",
                  "attachments/memo.md": "memo", "Desks/図.PNG": "desk", "Desks/卒論/data.csv": "data"}
        private = {"Library/.hidden": "x", "Library/repo/file": "x", "attachments/repo/deep/file": "x",
                   "Desks/repo/図.png": "x", "Desks/target/a.png": "x", "Desks/local.png": "x", "Desks/draft.zip": "x",
                   "Desks/untracked.md": "x", "QUADERNO/a.pdf": "x", "Knowledge/図.png": "x", "root.png": "x"}
        self.write(self.a, shared | private)
        for folder in ("Library/repo", "attachments/repo", "Desks/repo"):
            self.git(self.a / folder, "init", "-q")
        (self.a / "Library/link").symlink_to(self.a / "Knowledge/note.md")
        (self.a / "attachments/linked").symlink_to(self.a / "Knowledge")
        self.run_tool(self.a)
        self.run_tool(self.b)
        self.assertEqual(self.tree(self.b), base | shared)
        self.assertFalse(any(self.root.glob("*/memex/.*-sync")))

        (self.b / "Library/本.pdf.txt").rename(self.b / "Desks/本.svg")
        (self.b / "attachments/memo.md").unlink()
        shared["Desks/本.svg"] = shared.pop("Library/本.pdf.txt")
        self.run_tool(self.b)
        self.run_tool(self.a)
        del shared["attachments/memo.md"]
        self.assertEqual(self.tree(self.a), base | shared | private)

        self.run_tool(self.a, "backup")
        self.run_tool(self.a, "restore", "--target", self.root / "restored")
        self.assertEqual(self.tree(self.root / "restored"), shared)
        self.run_tool(self.b, "recover", "--target", self.root / "recovered")
        self.assertEqual(self.tree(self.root / "recovered/memex"), shared)
        first = self.run_tool(self.a, "log", "attachments/memo.md").split()[0]
        self.run_tool(self.a, "restore-file", "attachments/memo.md", "--snapshot", first)
        self.assertEqual((self.a / "attachments/memo.md").read_text(), "memo")

    def test_broken_setup_stops_without_changes(self):
        files = {f"{area}/{n}.png": f"{area}{n}" for area in AREAS for n in range(3)}
        self.write(self.a, files)
        self.run_tool(self.a)
        self.run_tool(self.b)
        self.write(self.b, {"Library/new.png": "new"})
        expected = self.tree(self.a)
        aside = self.root / "aside"
        for name in (".git", ".git/index", ".git/HEAD", "Desks/.gitignore", *AREAS):
            with self.subTest(missing=name):
                (self.a / name).rename(aside)
                for action in ("sync", "backup"):
                    self.run_tool(self.a, action, fail=True)
                aside.rename(self.a / name)
        for rules in ("target/\n", "!*\n", ""):
            with self.subTest(rules=rules):
                self.write(self.a, {"Desks/.gitignore": rules})
                self.run_tool(self.a, fail=True)
        self.write(self.a, {"Desks/.gitignore": IGNORE})
        for area in AREAS:
            with self.subTest(nested=area):
                (self.a / area / ".git").mkdir()
                self.run_tool(self.a, fail=True)
                (self.a / area / ".git").rmdir()
        self.assertEqual(self.tree(self.a), expected)
        self.run_tool(self.b)
        self.run_tool(self.a)
        self.assertEqual(self.tree(self.a), expected | {"Library/new.png": "new"})
        self.assertEqual(self.tree(self.a), self.tree(self.b))


if __name__ == "__main__":
    unittest.main()
