"""Temporary Bluetooth PAN link to a paired QUADERNO."""
from contextlib import contextmanager
import subprocess
import sys
from uuid import uuid4


# Phones also offer a Bluetooth PAN, for tethering. Only the name tells them apart.
NAME_PREFIXES = ("FMVDP", "DPT-")


def _run(args, timeout, ok=(0,)):
    """Return stdout, or None if the command is missing, times out or fails."""
    try:
        result = subprocess.run(args, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                                stderr=subprocess.DEVNULL, text=True, errors="replace",
                                timeout=timeout)
    except (OSError, subprocess.TimeoutExpired):
        return None
    return result.stdout if result.returncode in ok else None


def paired_papers():
    listed = _run(["bluetoothctl", "devices", "Paired"], 5)
    if listed is None:
        raise ConnectionError("Bluetoothのペアリングを確認できません")
    rows = [line.split(" ", 2) for line in listed.splitlines()]
    return [row[1] for row in rows
            if len(row) == 3 and row[0] == "Device" and row[2].startswith(NAME_PREFIXES)]


def _up(name, address):
    # QUADERNO's DHCP offers a default route. Taking it would send all traffic to
    # the device when the PC has no other network. The device is IPv4 only here.
    added = _run(["nmcli", "connection", "add", "save", "no", "type", "bluetooth",
                  "con-name", name, "bluetooth.bdaddr", address, "bluetooth.type", "panu",
                  "connection.autoconnect", "no", "ipv4.never-default", "yes",
                  "ipv4.ignore-auto-routes", "yes", "ipv4.ignore-auto-dns", "yes",
                  "ipv6.method", "disabled"], 10)
    return added is not None and _run(
        ["nmcli", "--wait", "30", "connection", "up", "id", name], 40) is not None


def _remove(name):
    # nmcli exits with 10 if the profile does not exist, as after a failed add.
    if _run(["nmcli", "--wait", "10", "connection", "delete", "id", name], 15, ok=(0, 10)) is None:
        print("Bluetoothの一時接続を削除できません。"
              f"nmcli connection delete id {name} を実行してください", file=sys.stderr)


@contextmanager
def paired_pan():
    """Keep a PAN link to the first paired QUADERNO that answers.

    Raise ConnectionError if none does. Search for the device inside the block:
    zeroconf only sees the interfaces that exist when it starts.
    """
    papers = paired_papers()
    if not papers:
        raise ConnectionError("ペアリング済みのQUADERNOがありません")
    for address in papers:
        name = f"quaderno-pan-{uuid4()}"
        try:
            if _up(name, address):
                yield name
                return
        finally:
            _remove(name)
    raise ConnectionError("QUADERNOにBluetoothで接続できません")
