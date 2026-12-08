"""Install and operate a single Nix-managed relay on this server."""

import argparse
import fcntl
import json
import os
from pathlib import Path
import re
import secrets
import subprocess
import sys
import tempfile
import time
import tomllib
import urllib.request

REPO = "behzade/farcaster"
PACKAGE = Path(os.environ["FARCASTER_RELAY_PACKAGE"])
PROFILE = Path("/nix/var/nix/profiles/farcaster-relay")
STATE = Path("/var/lib/farcaster-relay-management")
CONFIG = Path("/etc/farcaster-relay/relay.toml")
UNITS = Path("/etc/systemd/system")
SERVICE = "farcaster-relay.service"
TIMER = "farcaster-relay-update.timer"
DEPLOY_UNITS = (SERVICE, "farcaster-relay-update.service", TIMER)
LEGACY = Path("/usr/local/lib/farcaster-relay/install-relay.sh")
LOCK = Path("/run/farcaster-relay.lock")
ID = re.compile(r"[a-f0-9]{64}")
TAG = re.compile(r"v[0-9]+\.[0-9]+\.[0-9]+")
NIX = ["nix", "--extra-experimental-features", "nix-command flakes"]


def run(*args, capture=False, timeout=600):
    return subprocess.run(args, check=True, text=True, timeout=timeout,
                          stdout=subprocess.PIPE if capture else sys.stderr).stdout


def write(path, data, mode=0o600):
    path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as out:
        try:
            out.write(data)
            os.fchmod(out.fileno(), mode)
            out.flush()
            os.fsync(out.fileno())
            os.replace(out.name, path)
        finally:
            Path(out.name).unlink(missing_ok=True)
    directory = os.open(path.parent, os.O_RDONLY)
    try:
        os.fsync(directory)
    finally:
        os.close(directory)


def json_write(path, obj):
    write(path, json.dumps(obj).encode())


def read(path, default=None):
    return json.loads(path.read_bytes()) if path.exists() else default


def config():
    value = tomllib.loads(CONFIG.read_text())
    if "access" not in value:
        raise ValueError("Set the relay access policy explicitly before managing this relay.")
    return value


def hostname(value):
    if len(value) > 253 or not all(re.fullmatch(r"[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?", label)
                                  for label in value.split(".")) or "." not in value:
        raise ValueError("A fully qualified relay hostname is required.")
    return value


def prepare(package=None):
    config()
    STATE.mkdir(mode=0o700, parents=True, exist_ok=True)
    for name in ("sender.key", "receiver.key"):
        if not (STATE / name).exists():
            write(STATE / name, secrets.token_bytes(32))
    ids = run((package or PACKAGE) / "bin/probe", STATE, "ids", capture=True)
    if len(ids.splitlines()) != 2 or not all(map(ID.fullmatch, ids.splitlines())):
        raise ValueError("Invalid probe identities")
    write(STATE / "probe-ids", ids.encode())


def serve():
    import tomli_w
    credentials = Path(os.environ["CREDENTIALS_DIRECTORY"])
    cfg = tomllib.loads((credentials / "relay.toml").read_text())
    access = cfg["access"]
    if isinstance(access, dict) and "allowlist" in access:
        access["allowlist"] = list(dict.fromkeys(access["allowlist"] + (credentials / "probe-ids").read_text().splitlines()))
    path = Path(os.environ["RUNTIME_DIRECTORY"]) / "relay.toml"
    write(path, tomli_w.dumps(cfg).encode())
    os.execl(PACKAGE / "bin/iroh-relay", "iroh-relay", "--config-path", path)


def verify():
    url = "https://" + hostname(config()["tls"]["hostname"]) + "/"
    end = time.monotonic() + 120
    while True:
        try:
            run(PROFILE / "bin/probe", STATE, "verify", url, timeout=18)
            return
        except (subprocess.SubprocessError, OSError):
            if time.monotonic() >= end:
                raise
            time.sleep(2)


def unit_links():
    for name in DEPLOY_UNITS:
        path = UNITS / name
        target = PROFILE / "share" / name
        tmp = path.with_suffix(path.suffix + ".farcaster-new")
        tmp.unlink(missing_ok=True)
        tmp.symlink_to(target)
        os.replace(tmp, path)


def switch(package):
    run("nix-env", "--profile", PROFILE, "--set", package)
    run("systemctl", "daemon-reload")
    run("systemctl", "restart", SERVICE)


def recover():
    previous = read(STATE / "rollback.json")
    if previous is not None:
        switch(previous)
        verify()
        (STATE / "rollback.json").unlink()


def activate(package):
    previous = PROFILE.resolve(strict=True)
    if previous == package:
        return
    json_write(STATE / "rollback.json", str(previous))
    try:
        switch(package)
        verify()
    except Exception:
        recover()
        raise
    (STATE / "rollback.json").unlink()


def download(url):
    with urllib.request.urlopen(url, timeout=25) as response:
        data = response.read(2_000_001)
    if len(data) > 2_000_000:
        raise ValueError("Oversized relay release metadata")
    return data


def release():
    releases = json.loads(download(f"https://api.github.com/repos/{REPO}/releases?per_page=30"))
    required = {"relay.json", "relay.sigstore.json"}
    candidates = (r["tag_name"] for r in releases if not r["draft"] and not r["prerelease"]
                  and TAG.fullmatch(r["tag_name"]) and required <= {a["name"] for a in r["assets"]})
    tag = max(candidates, key=version, default=None)
    if tag is None:
        return None
    remote = f"https://github.com/{REPO}/releases/download/{tag}"
    with tempfile.TemporaryDirectory() as temp:
        manifest = Path(temp) / "relay.json"
        bundle = Path(temp) / "relay.sigstore.json"
        manifest.write_bytes(download(f"{remote}/{manifest.name}"))
        bundle.write_bytes(download(f"{remote}/{bundle.name}"))
        run("cosign", "verify-blob", "--bundle", bundle, "--certificate-identity",
            f"https://github.com/{REPO}/.github/workflows/release.yml@refs/tags/{tag}",
            "--certificate-oidc-issuer", "https://token.actions.githubusercontent.com", manifest,
            capture=True)
        data = json.loads(manifest.read_bytes())
    if data["tag"] != tag or not re.fullmatch(r"[0-9a-f]{40}", data["revision"]):
        raise ValueError("Invalid signed release manifest")
    system = os.uname().machine + "-linux"
    if not re.fullmatch(r"/nix/store/[0-9a-z]{32}-farcaster-relay-[a-zA-Z0-9.-]+", data["packages"][system]):
        raise ValueError("Invalid signed relay package")
    return {"tag": tag, "revision": data["revision"], "package": data["packages"][system]}


def version(tag):
    return tuple(map(int, tag[1:].split(".")))


def refresh(apply):
    recover()
    available = release()
    if available is None:
        return
    installed = read(STATE / "installed.json", {})
    if installed and version(available["tag"]) < version(installed["tag"]):
        raise ValueError("Refusing to downgrade the relay from a newer release")
    json_write(STATE / "available.json", available)
    if apply and PROFILE.resolve() != Path(available["package"]):
        with tempfile.TemporaryDirectory(dir=STATE) as temp:
            candidate = Path(temp) / "candidate"
            run(*NIX, "build", "--no-update-lock-file", "--no-write-lock-file", "--out-link", candidate,
                f"github:{REPO}/{available['revision']}#farcaster-relay")
            package = candidate.resolve(strict=True)
            if str(package) != available["package"]:
                raise ValueError("Built relay differs from the signed release")
            activate(package)
    if str(PROFILE.resolve()) == available["package"]:
        json_write(STATE / "installed.json", available)


def status():
    current = PROFILE.resolve(strict=True)
    available = read(STATE / "available.json", {})
    installed = read(STATE / "installed.json", {})
    return {"installed": installed.get("tag", current.name[33:] + " (" + current.name[:8] + ")"), "available": available.get("tag"),
            "upgrade": bool(available and available["package"] != str(current)),
            "automatic": (STATE / "automatic").exists(), "hostname": config()["tls"]["hostname"]}


def initial_config(args):
    host = hostname((args.host or "").lower())
    if not args.email:
        raise ValueError("New relay requires a certificate contact email.")
    if args.public:
        access = "everyone"
    elif args.device and all(map(ID.fullmatch, args.device)):
        access = {"allowlist": list(dict.fromkeys(args.device))}
    else:
        raise ValueError("Choose --public or supply one or more --device IDs, owner first.")
    return {"http_bind_addr": "127.0.0.1:3340", "enable_metrics": False, "access": access,
            "tls": {"https_bind_addr": args.bind, "hostname": host, "contact": args.email,
                    "cert_mode": "LetsEncrypt", "cert_dir": "/var/lib/farcaster-relay"},
            "limits": {"client": {"rx": {"bytes_per_second": 8388608, "max_burst_bytes": 16777216}}}}


def configure(args):
    if CONFIG.exists():
        if args.host or args.email or args.device or args.public:
            raise ValueError("Existing configuration found. Use install without arguments to adopt it.")
    else:
        import tomli_w
        write(CONFIG, tomli_w.dumps(initial_config(args)).encode())


def enabled_link(unit):
    target = "timers.target" if unit == TIMER else "multi-user.target"
    return UNITS / (target + ".wants") / unit


def checkpoint(path):
    if path.is_symlink():
        return {"link": str(path.readlink())}
    if path.is_file():
        return {"text": path.read_text(), "mode": path.stat().st_mode & 0o777}
    if path.exists():
        raise ValueError(f"Unexpected file type: {path}")
    return None


def restore_file(path, saved):
    path.unlink(missing_ok=True)
    if saved is None:
        return
    if "link" in saved:
        path.symlink_to(saved["link"])
    else:
        write(path, saved["text"].encode(), saved["mode"])


def active(unit):
    return subprocess.run(["systemctl", "is-active", "--quiet", unit]).returncode == 0


def rollback_install(journal):
    baseline = read(journal)
    # Stop while the installed units can still be resolved.
    for unit in (TIMER, SERVICE):
        if active(unit):
            run("systemctl", "stop", unit)
    for name, saved in baseline["files"].items():
        restore_file(Path(name), saved)
    if not baseline["profile"]:
        PROFILE.unlink(missing_ok=True)
    if not baseline["config"]:
        CONFIG.unlink(missing_ok=True)
    run("systemctl", "daemon-reload")
    for unit, was_active in baseline["active"].items():
        if was_active:
            run("systemctl", "start", unit)
    journal.unlink()


def install(args):
    journal = STATE / "installation.json"
    if journal.exists():
        rollback_install(journal)
    if PROFILE.exists():
        recover()
    files = [UNITS / name for name in DEPLOY_UNITS]
    for path in files:
        if path.is_symlink() and path.readlink() != PROFILE / "share" / path.name:
            raise ValueError(f"Declaratively managed unit: {path}. Use the NixOS module.")
    if LEGACY.exists():
        files.append(LEGACY)
    units = (SERVICE, TIMER)
    files.extend(enabled_link(unit) for unit in units)
    # Validate adoption before interrupting an existing service.
    if CONFIG.exists():
        configure(args)
        config()
    if (CONFIG.exists() and PROFILE.exists() and all((UNITS / name).is_symlink() for name in DEPLOY_UNITS)
            and all(enabled_link(unit).exists() and active(unit) for unit in units)):
        verify()
        return
    STATE.mkdir(mode=0o700, parents=True, exist_ok=True)
    json_write(journal, {"files": {str(p): checkpoint(p) for p in files},
                         "active": {unit: active(unit) for unit in units},
                         "profile": PROFILE.exists(), "config": CONFIG.exists()})
    try:
        configure(args)
        prepare()
        if not PROFILE.exists():
            run("nix-env", "--profile", PROFILE, "--set", PACKAGE)
        unit_links()
        if LEGACY in files:
            write(LEGACY, b'#!/bin/sh\n[ "$#" = 2 ] && [ "$1" = --revoke ] || exit 2\nexec /nix/var/nix/profiles/farcaster-relay/bin/farcaster-relay revoke "$2"\n', 0o755)
        for unit in units:
            link = enabled_link(unit)
            link.parent.mkdir(parents=True, exist_ok=True)
            if not link.is_symlink():
                link.symlink_to(UNITS / unit)
        run("systemctl", "daemon-reload")
        run("systemctl", "restart", SERVICE)
        verify()
        run("systemctl", "start", TIMER)
    except Exception:
        rollback_install(journal)
        raise
    journal.unlink()


def revoke(device):
    import tomli_w
    cfg = config()
    if CONFIG.is_symlink():
        raise ValueError("Edit the declarative relay configuration to change its allowlist.")
    if not isinstance(cfg["access"], dict) or "allowlist" not in cfg["access"]:
        raise ValueError("This relay does not use a device allowlist.")
    ids = cfg["access"]["allowlist"]
    if not ID.fullmatch(device) or not ids or device == ids[0]:
        raise ValueError("Invalid revocation or owner device")
    if device in ids:
        original = CONFIG.read_bytes()
        cfg["access"]["allowlist"] = [i for i in ids if i != device]
        write(CONFIG, tomli_w.dumps(cfg).encode())
        try:
            run("systemctl", "restart", SERVICE)
            verify()
        except Exception:
            write(CONFIG, original)
            run("systemctl", "restart", SERVICE)
            raise
    print(f"FARCASTER-REVOKED-v1 https://{cfg['tls']['hostname']}/ {device}")


def main():
    parser = argparse.ArgumentParser()
    commands = parser.add_subparsers(dest="command", required=True)
    setup = commands.add_parser("install")
    setup.add_argument("--host")
    setup.add_argument("--email")
    access = setup.add_mutually_exclusive_group()
    access.add_argument("--device", action="append")
    access.add_argument("--public", action="store_true")
    setup.add_argument("--bind", choices=["[::]:443", "0.0.0.0:443"], default="[::]:443")
    remote = commands.add_parser("remote")
    remote.add_argument("verb", choices=["status", "check", "upgrade", "auto-on", "auto-off"])
    remote.add_argument("hostname")
    commands.add_parser("revoke").add_argument("device")
    commands.add_parser("automatic").add_argument("mode", choices=["on", "off"])
    for command in ["serve", "ensure", "status", "check", "daily", "upgrade"]:
        commands.add_parser(command)
    args = parser.parse_args()
    if args.command == "serve":
        return serve()
    if os.geteuid() != 0:
        raise ValueError("Server operator access required")
    with LOCK.open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        if args.command == "remote":
            if hostname(args.hostname) != config()["tls"]["hostname"].lower():
                raise ValueError("This SSH host manages a different relay")
            if args.verb in ("auto-on", "auto-off"):
                args.command, args.mode = "automatic", args.verb[5:]
            else:
                args.command = args.verb
        if args.command == "install":
            install(args)
        elif args.command == "ensure":
            prepare(PROFILE if PROFILE.exists() else PACKAGE)
            if not PROFILE.exists():
                run("nix-env", "--profile", PROFILE, "--set", PACKAGE)
        elif args.command == "revoke":
            revoke(args.device)
        elif args.command == "automatic":
            if args.mode == "on":
                write(STATE / "automatic", b"")
            else:
                (STATE / "automatic").unlink(missing_ok=True)
        elif args.command in ("daily", "check", "upgrade"):
            refresh(args.command == "upgrade" or args.command == "daily" and (STATE / "automatic").exists())
        if args.command not in ("revoke", "ensure"):
            print(json.dumps(status()))


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError, subprocess.SubprocessError) as error:
        sys.exit(str(error))
