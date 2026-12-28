from contextlib import contextmanager
from dataclasses import dataclass
from hashlib import sha256
from pathlib import Path
from urllib.parse import quote_plus

from dptrp1.dptrp1 import DigitalPaper, LookUpDPT, find_auth_files


@dataclass(frozen=True)
class Document:
    id: str
    path: Path
    revision: str


def pan_address(profile):
    from ipaddress import IPv4Interface, IPv4Address
    from queue import Queue, Empty
    import subprocess
    from zeroconf import ServiceBrowser, ServiceListener, Zeroconf

    result = subprocess.run(["nmcli", "-g", "IP4.ADDRESS", "connection", "show", profile],
                            capture_output=True, text=True, timeout=5)
    if result.returncode or not result.stdout.strip():
        raise ConnectionError("Bluetooth 接続のアドレスがありません")
    interface = IPv4Interface(result.stdout.splitlines()[0])
    found = Queue()

    class Listener(ServiceListener):
        def add_service(self, zc, service, name):
            info = zc.get_service_info(service, name, timeout=3000)
            for address in info.addresses if info else []:
                if IPv4Address(address) in interface.network:
                    found.put(str(IPv4Address(address)))

        update_service = add_service

        def remove_service(self, zc, service, name):
            pass

    with Zeroconf(interfaces=[str(interface.ip)]) as zc:
        browser = ServiceBrowser(zc, ["_dp_fujitsu._tcp.local.", "_digitalpaper._tcp.local."], Listener())
        try:
            return found.get(timeout=12)
        except Empty:
            return None
        finally:
            browser.cancel()


def connect(profile=None):
    addr = pan_address(profile) if profile else LookUpDPT(quiet=True).find(None, timeout=12)
    if not addr:
        raise ConnectionError("QUADERNOが見つかりません")
    paper = DigitalPaper(addr=addr, quiet=True)
    client, key = find_auth_files()
    paper.authenticate(Path(client).read_text().splitlines()[0].strip(), Path(key).read_text())
    return Device(paper)


class Device:
    def __init__(self, paper):
        self.paper = paper
        serial = paper.get_info()["serial_number"]
        if not serial:
            raise ValueError("端末を識別できません")
        self.identity = sha256(serial.encode()).hexdigest()

    def inventory(self):
        docs = {}
        self.folders = {}
        for row in self.paper.list_documents():
            path = Path(row["entry_path"]).relative_to("Document")
            if ".." in path.parts or path.is_absolute():
                raise ValueError("端末のパスが不正です")
            if path.parts[:1] == ("Reading.sync.lock",):
                continue
            key = row["entry_id"]
            if row["entry_type"] == "folder":
                self.folders[path] = key
            elif path.suffix.lower() == ".pdf":
                if key in docs:
                    raise ValueError("端末の文書IDが重複しています")
                docs[key] = Document(key, path, row["file_revision"])
        if Path(".") not in self.folders or len({d.path for d in docs.values()}) != len(docs):
            raise ValueError("端末の一覧を確認できません")
        return docs

    def folder(self, path):
        if path not in self.folders:
            parent = self.folder(path.parent)
            response = self.paper._post_endpoint("/folders2", data={
                "folder_name": path.name, "parent_folder_id": parent})
            response.raise_for_status()
            self.folders[path] = self.paper._get_object_id(str("Document" / path))
        return self.folders[path]

    def lookup(self, path):
        row = self.paper.list_document_info(str("Document" / path))
        return Document(row["entry_id"], path, row["file_revision"])

    def read(self, key):
        response = self.paper._get_endpoint(f"/documents/{key}/file")
        response.raise_for_status()
        return response.content

    def check(self, doc):
        if self.lookup(doc.path) != doc:
            raise ValueError("同期中に端末の文書が変更されました")

    def write(self, key, path, data):
        response = self.paper._put_endpoint(f"/documents/{key}/file",
            files={"file": (quote_plus(path.name), data, "rb")})
        response.raise_for_status()
        doc = self.lookup(path)
        if doc.id != key or self.read(key) != data:
            raise ValueError("送信内容を確認できません")
        return doc

    def create(self, path, data):
        response = self.paper._post_endpoint("/documents2", data={
            "file_name": path.name, "parent_folder_id": self.folder(path.parent),
            "document_source": ""})
        response.raise_for_status()
        return self.write(response.json()["document_id"], path, data)

    def rename(self, doc, path):
        self.check(doc)
        response = self.paper.move_file_to_folder_by_id(doc.id, self.folder(path.parent), path.name)
        response.raise_for_status()
        result = self.lookup(path)
        if result.id != doc.id:
            raise ValueError("移動後の文書IDが変わりました")
        return result

    def remove(self, doc):
        self.check(doc)
        self.paper._delete_endpoint(f"/documents/{doc.id}").raise_for_status()


@contextmanager
def exclusive(device):
    paper = device.paper
    root = paper._get_object_id("Document")
    name = "Reading.sync.lock"
    result = paper._post_endpoint("/folders2", data={"folder_name": name, "parent_folder_id": root})
    if result.status_code == 400:
        raise ConnectionError("QUADERNO の同期を保留しました。Reading.sync.lock を確認してください")
    result.raise_for_status()
    key = result.json()["folder_id"]
    try:
        yield
    finally:
        rows = paper.list_documents()
        prefix = "Document/" + name
        if (any(r["entry_id"] == key and r["entry_path"] == prefix for r in rows)
                and not any(r["entry_path"].startswith(prefix + "/") for r in rows)):
            paper._delete_endpoint(f"/folders/{key}").raise_for_status()
