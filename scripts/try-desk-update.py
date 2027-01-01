#!/usr/bin/env python3
"""Update the installed desk, go back, and restore a backup, as a user does.

Two folders each hold the installers of one version. For each kind of
installer made for this system, the older version is installed and opened,
and then:

1. a backup is made and checked, a file is changed, and a restore brings it
   back at the next start;
2. on Debian and Ubuntu, an update whose password is not given changes nothing;
3. an update to the newer version keeps the user's files and account;
4. an update that starts the wrong version is undone;
5. going back brings the older version again;
6. uninstalling keeps the user's files, and "Delete everything" in an
   installation after that removes them, but not the folder of backups.

Setup puts the password of the user's saved keys in the system's keychain.
After each step a made-up AI key has to reach a stand-in AI server on this
computer, which shows that the version then installed can still read it, and
"Delete everything" has to take it out of the keychain.

Only the download is left out: the installers are put where a proved download
would be. This installs and removes FlintTrade Desk, so it is for a machine
that is thrown away afterwards, and it stops when FlintTrade is already there.
Linux needs a display (Xvfb will do), an unlocked keychain that answers
`secret-tool`, and, for the .deb, sudo without a password.

Usage::

    python3 scripts/try-desk-update.py older-installers newer-installers
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.request
from collections.abc import Callable
from contextlib import suppress
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

PROGRAM = "flinttrade-desk"
ENGINE = "http://127.0.0.1:5100"
SUFFIXES = {"linux": (".deb", ".AppImage"), "darwin": (".dmg",), "win32": (".exe",)}
NAME = re.compile(r"FlintTrade-Desk-(\d+\.\d+\.\d+)-.+")
KEYCHAIN_ENTRY = "FlintTrade vault"
POLKIT_RULE = Path("/etc/polkit-1/rules.d/49-try-desk-update.rules")
# The workspace of this trial only: made up, and gone when it ends.
PASSWORD, PASSPHRASE, PIN = "Trial-Password-2027!", "a passphrase for this trial only", "482915"
AI_KEY = "made-up-key-for-this-trial-only"


def run(*command: str | Path, **more: object) -> None:
    subprocess.run([str(part) for part in command], check=True, timeout=600, **more)


def workspace_folder() -> Path:
    """The workspace when nobody chose another. On Windows and macOS it is the
    desk's own folder, as those systems do not tell the two names apart."""
    if sys.platform == "linux":
        return Path.home() / ".flinttrade"
    return desk_folder().with_name("flinttrade")


def desk_folder() -> Path:
    """Where the desk keeps its layouts and look."""
    if sys.platform == "win32":
        return Path(os.environ["APPDATA"]) / "FlintTrade"
    if sys.platform == "darwin":
        return Path.home() / "Library" / "Application Support" / "FlintTrade"
    return Path(os.environ.get("XDG_CONFIG_HOME") or Path.home() / ".config") / "FlintTrade"


def log_folder() -> Path:
    """Where the desk keeps its log and its engine's."""
    if sys.platform == "win32":
        return Path(os.environ["LOCALAPPDATA"]) / "FlintTrade" / "logs"
    if sys.platform == "darwin":
        return Path.home() / "Library" / "Logs" / "FlintTrade"
    return Path(os.environ.get("XDG_STATE_HOME") or Path.home() / ".local" / "state") / "FlintTrade" / "logs"


class Installation:
    """One way FlintTrade Desk is installed on this system."""

    def __init__(self, suffix: str, scratch: Path) -> None:
        self.suffix = suffix
        self.desk = {
            ".deb": Path("/usr/bin") / PROGRAM,
            ".AppImage": scratch / "FlintTrade Desk.AppImage",
            ".dmg": Path("/Applications/FlintTrade Desk.app/Contents/MacOS") / PROGRAM,
            ".exe": Path(os.environ.get("LOCALAPPDATA", "")) / "FlintTrade Desk" / f"{PROGRAM}.exe",
        }[suffix]

    def install(self, installer: Path) -> None:
        if self.suffix == ".deb":
            run("sudo", "apt-get", "install", "-y", installer)
        elif self.suffix == ".AppImage":
            shutil.copy(installer, self.desk)
            self.desk.chmod(0o755)
        elif self.suffix == ".exe":
            run(installer, "/S")
        else:
            app = self.desk.parents[2]
            with tempfile.TemporaryDirectory() as mounted:
                run("hdiutil", "attach", "-nobrowse", "-readonly", "-mountpoint", mounted, installer)
                try:
                    run("ditto", Path(mounted) / app.name, app)
                finally:
                    run("hdiutil", "detach", "-force", mounted)

    def remove(self) -> None:
        if self.suffix == ".deb":
            run("sudo", "apt-get", "remove", "-y", PROGRAM)
        elif self.suffix == ".AppImage":
            self.desk.unlink()
        elif self.suffix == ".exe":
            run(self.desk.with_name("uninstall.exe"), "/S")
        else:
            shutil.rmtree(self.desk.parents[2])


class StandInServer:
    """An AI server on this computer that only says which key it was given."""

    def __init__(self) -> None:
        given: list[str] = []

        class Answer(BaseHTTPRequestHandler):
            def do_GET(self) -> None:
                given.append(self.headers.get("Authorization", ""))
                body = json.dumps({"data": [{"id": "stand-in"}]}).encode()
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def log_message(self, *_: object) -> None:
                pass

        self.given = given
        server = ThreadingHTTPServer(("127.0.0.1", 0), Answer)
        self.address = f"http://127.0.0.1:{server.server_port}/v1"
        threading.Thread(target=server.serve_forever, daemon=True).start()


class Trial:
    def __init__(self, older: Path, newer: Path, scratch: Path) -> None:
        self.older, self.newer = older, newer
        self.installation = Installation(older.suffix, scratch)
        self.workspace = workspace_folder()
        self.backups = scratch / "backups"
        self.backups.mkdir()
        self.mine = self.workspace / "strategies" / "mine.py"
        self.updates = self.workspace / "updates"
        self.token = ""
        self.ai = StandInServer()
        # An AppImage runs without FUSE too.
        self.environment = {**os.environ, "APPIMAGE_EXTRACT_AND_RUN": "1"}

    # --- what a user does ---------------------------------------------------

    def open(self) -> None:
        subprocess.Popen(
            [str(self.installation.desk)], env=self.environment, start_new_session=True,
            stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        )
        self.wait("the engine to answer", 120, self.answers)

    def close(self) -> None:
        end_the_desk()
        self.wait("the engine to end with the desk", 30, lambda: not answering())

    def ask(self, path: str, body: dict | None = None) -> dict:
        """The answer's data; a refusal is an error with the engine's words."""
        headers = {"Content-Type": "application/json"}
        if self.token:
            headers["Authorization"] = f"Bearer {self.token}"
        request = urllib.request.Request(
            ENGINE + path, headers=headers, data=None if body is None else json.dumps(body).encode()
        )
        opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
        try:
            with opener.open(request, timeout=120) as answer:
                return json.load(answer).get("data") or {}
        except urllib.error.HTTPError as refusal:
            raise RuntimeError(f"{path} answered {refusal.code}: {refusal.read().decode()[:500]}") from None

    def answers(self) -> bool:
        try:
            self.ask("/v1/auth/status")
        except OSError:
            return False
        return True

    @staticmethod
    def wait(what: str, seconds: float, done: Callable[[], bool]) -> float:
        began = time.monotonic()
        while not done():
            if time.monotonic() - began > seconds:
                raise RuntimeError(f"waited {seconds:.0f} s for {what}")
            time.sleep(1)
        return time.monotonic() - began

    # --- the steps ----------------------------------------------------------

    def set_up(self) -> None:
        self.installation.install(self.older)
        self.open()
        account = {"username": "trial", "email": "trial@example.com", "password": PASSWORD, "pin": PIN}
        self.token = self.ask("/v1/auth/setup", account)["token"]
        if not self.ask("/v1/auth/status")["vault_open"]:
            self.ask("/v1/auth/setup/vault", {"master_password": "0f" * 32})
        self.ask("/v1/auth/setup/complete", {})
        expect(in_keychain(), True, "whether the keychain holds the password")
        ours = {"provider": "own_server", "address": self.ai.address, "key": AI_KEY}
        self.ask("/v1/ai/models/connect", ours)
        standing = self.ask("/v1/updates")
        expect(standing["version"], version_of(self.older), "the installed version")
        expect(standing["can_update"], True, "whether it can update itself")
        self.mine.parent.mkdir(exist_ok=True)
        self.mine.write_text("first", encoding="utf-8")

    def restore_a_backup(self) -> None:
        self.ask("/v1/backups/setup", {"passphrase": PASSPHRASE, "folder": str(self.backups)})
        made = self.ask("/v1/backups/make", {})["backups"]
        expect(len(made), 1, "the number of backups")
        backup = {"path": made[0]["path"], "passphrase": PASSPHRASE}
        self.ask("/v1/backups/check", backup)
        self.mine.write_text("second", encoding="utf-8")
        self.ask("/v1/backups/restore", backup)
        expect(self.mine.read_text(encoding="utf-8"), "second", "the file before the restart")
        self.close()
        self.open()
        last = self.ask("/v1/backups")["last_restore"]
        expect(last["error"], None, "the restore's error")
        expect(self.mine.read_text(encoding="utf-8"), "first", "the file after the restore")
        self.still_mine()

    def put_in_place(self, to: Path, running: Path, version: str | None = None) -> None:
        """Leave the installers where a proved download would."""
        version = version or version_of(to)
        self.updates.mkdir(exist_ok=True)

        def keep(installer: Path, version: str) -> dict[str, str]:
            name = installer.name.replace(version_of(installer), version)
            shutil.copy(installer, self.updates / name)
            return {"version": version, "file": name, "sha256": hashlib.sha256(installer.read_bytes()).hexdigest()}

        ready = {"to": keep(to, version), "from": keep(running, version_of(running))}
        (self.updates / "ready.json").write_text(json.dumps(ready), encoding="utf-8")

    def change_version(self, path: str, outcome: str, version: str) -> None:
        """Ask for it, close the desk as the desk does, and see how it ends."""
        result = self.updates / "result.json"
        result.unlink(missing_ok=True)
        standing = self.ask(path, {"anyway": True})
        expect(standing["waiting_for_close"], True, "whether it waits for the desk to close")
        end_the_desk()
        seconds = self.wait("the update to end", 600, result.is_file)
        ended = json.loads(result.read_text(encoding="utf-8"))
        print(f"  {path} ended after {seconds:.0f} s: {ended}", flush=True)
        expect(ended["outcome"], outcome, "how it ended")
        expect(ended["note"], None, "its note")
        self.wait("the engine to answer", 60, self.answers)
        expect(self.ask("/v1/updates")["version"], version, "the version that runs")
        expect(self.mine.read_text(encoding="utf-8"), "first", "the user's file")
        self.still_mine()

    def delete_everything(self) -> None:
        folders = [folder for folder in (self.workspace, desk_folder(), log_folder()) if folder.exists()]
        standing = self.ask("/v1/erase")
        listed = [Path(folder["path"]) for folder in standing["goes"]]
        for folder in folders:
            expect(any(folder.samefile(one) for one in listed), True, f"whether {folder} is listed")
        expect([Path(folder).samefile(self.backups) for folder in standing["stays"]], [True], "what stays")
        standing = self.ask("/v1/erase/start", {"pin": PIN, "sure": True})
        expect(standing["waiting_for_close"], True, "whether it waits for the desk to close")
        end_the_desk()
        self.wait("everything to be deleted", 60, lambda: not any(folder.exists() for folder in folders))
        expect(in_keychain(), False, "whether the keychain still holds the password")
        beside = [path.name for path in self.workspace.parent.glob(".flinttrade.*")]
        expect(beside, [], "what is left beside the workspace")
        expect(len(list(self.backups.glob("*.ftbackup"))) > 0, True, "whether the backups stay")

    def still_mine(self) -> None:
        """The session opens with a key in the workspace, and the AI key with
        the password in the keychain, so this needs both."""
        expect(self.ask("/v1/auth/status")["is_setup"], True, "whether the account is there")
        self.ask("/v1/updates")
        self.ai.given.clear()
        self.ask("/v1/ai/models/list", {"provider": "own_server"})
        expect(self.ai.given, [f"Bearer {AI_KEY}"], "the AI key that was sent")

    def all(self) -> None:
        older, newer = version_of(self.older), version_of(self.newer)
        step("install and set up")
        self.set_up()
        step("back up, change a file, and restore")
        self.restore_a_backup()
        if self.installation.suffix == ".deb":
            step("an update whose password is not given")
            self.put_in_place(self.newer, self.older)
            self.change_version("/v1/updates/install", "unchanged", older)
            give_the_password()
        step(f"update {older} to {newer}")
        self.put_in_place(self.newer, self.older)
        self.change_version("/v1/updates/install", "done", newer)
        step("an update that starts the wrong version")
        # The older installer under a later number.
        self.put_in_place(self.older, self.newer, "9.9.9")
        self.change_version("/v1/updates/install", "put_back", newer)
        step(f"go back to {older}")
        self.change_version("/v1/updates/go-back", "done", older)
        step("close and uninstall")
        self.close()
        self.installation.remove()
        expect(self.mine.is_file(), True, "whether the user's files stay")
        step("install again and delete everything")
        self.installation.install(self.older)
        self.open()
        self.still_mine()
        self.delete_everything()
        self.installation.remove()


def step(what: str) -> None:
    print(f"- {what}", flush=True)


def expect(got: object, wanted: object, what: str) -> None:
    if got != wanted:
        raise RuntimeError(f"{what} is {got!r}, not {wanted!r}")


def version_of(installer: Path) -> str:
    match = NAME.fullmatch(installer.name)
    if match is None:
        raise RuntimeError(f"{installer.name} is not the name of an installer")
    return match[1]


def answering() -> bool:
    with socket.socket() as probe:
        probe.settimeout(2)
        return probe.connect_ex(("127.0.0.1", 5100)) == 0


def end_the_desk() -> None:
    command = (
        ["taskkill", "/F", "/IM", f"{PROGRAM}.exe"] if sys.platform == "win32" else ["pkill", "-x", PROGRAM]
    )
    subprocess.run(command, check=True, stdout=subprocess.DEVNULL)


def give_the_password() -> None:
    """Stands for the password a user types in the system's own box."""
    rule = 'polkit.addRule(function(a, s) { if (a.id == "org.freedesktop.policykit.exec") return "yes"; });'
    run("sudo", "tee", POLKIT_RULE, input=rule, text=True, stdout=subprocess.DEVNULL)
    time.sleep(2)  # polkit reads its folder again when it changes


def in_keychain() -> bool:
    """Whether the system's keychain holds an entry of FlintTrade's."""
    look = {
        "linux": ["secret-tool", "search", "--all", "service", KEYCHAIN_ENTRY],
        "darwin": ["security", "find-generic-password", "-s", KEYCHAIN_ENTRY],
        "win32": ["cmdkey", "/list"],
    }[sys.platform]
    # What it says is never printed: on Linux it holds the password.
    found = subprocess.run(look, capture_output=True, text=True, errors="replace", timeout=60)
    return KEYCHAIN_ENTRY in found.stdout + found.stderr


def pairs(older: Path, newer: Path) -> list[tuple[Path, Path]]:
    """The installers for this system, the same kind side by side."""
    found = []
    for suffix in SUFFIXES.get(sys.platform, ()):
        two = [[path for path in folder.iterdir() if path.suffix == suffix] for folder in (older, newer)]
        if [len(paths) for paths in two] != [1, 1]:
            raise RuntimeError(f"expected one {suffix} installer in each folder")
        found.append((two[0][0], two[1][0]))
    if not found:
        raise RuntimeError("there is no installer for this system")
    return found


def show_logs(folder: Path) -> None:
    for log in sorted(path for path in folder.glob("*.log*") if path.is_file()):
        print(f"== {log}\n{log.read_text(encoding='utf-8', errors='replace')[-4000:]}", file=sys.stderr)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("older", type=Path, help="the folder with the older version's installers")
    parser.add_argument("newer", type=Path, help="the folder with the newer version's installers")
    asked = parser.parse_args(argv)
    try:
        for older, newer in pairs(asked.older.resolve(), asked.newer.resolve()):
            print(f"{older.name} and {newer.name}", flush=True)
            # Windows may still hold a program that has just ended.
            with tempfile.TemporaryDirectory(prefix="flinttrade-try-", ignore_cleanup_errors=True) as scratch:
                trial = Trial(older, newer, Path(scratch).resolve())
                for there in (trial.installation.desk, desk_folder(), workspace_folder()):
                    if there.exists():
                        raise RuntimeError(f"{there} is already there; this needs a machine without FlintTrade")
                if answering():
                    raise RuntimeError("an engine already answers on this machine")
                try:
                    trial.all()
                except BaseException:
                    for name in ("job.json", "result.json"):
                        with suppress(OSError):
                            print(name, (trial.updates / name).read_text(encoding="utf-8"), file=sys.stderr)
                    show_logs(log_folder())
                    raise
                finally:
                    with suppress(subprocess.CalledProcessError):
                        end_the_desk()
    except RuntimeError as error:
        print(f"failed: {error}", file=sys.stderr)
        return 1
    print("every installer updates, goes back, restores and deletes everything")
    return 0


if __name__ == "__main__":
    sys.exit(main())
