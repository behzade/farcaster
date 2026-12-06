#!/usr/bin/env bash
set -euo pipefail

fail() { printf '%s\n' "$*" >&2; exit 1; }
usage() { printf 'Usage: %s HOSTNAME ACME_EMAIL DEVICE_ID [DEVICE_ID ...]\n' "${0##*/}"; }

if [[ ${1:-} == --help ]]; then usage; exit 0; fi
[[ $# -ge 3 ]] || { usage >&2; exit 2; }

export LC_ALL=C
hostname=$1
contact=$2
shift 2
label='[a-zA-Z0-9]([a-zA-Z0-9-]{0,61}[a-zA-Z0-9])?'
[[ ${#hostname} -le 253 && $hostname =~ ^$label(\.$label)+$ && ${hostname##*.} =~ [a-zA-Z] ]] ||
    fail 'Use a fully qualified DNS name, such as relay.example.com.'
[[ $contact =~ ^[a-zA-Z0-9._%+-]+@$label(\.$label)+$ ]] || fail 'Use a valid email address for ACME.'
for device; do
    [[ $device =~ ^[0-9a-f]{64}$ ]] || fail 'Device IDs must be 64 lowercase hexadecimal characters.'
done

[[ $(uname -s) == Linux && -d /run/systemd/system ]] || fail 'This installer requires Linux with systemd.'
[[ $EUID -eq 0 ]] || fail 'Run this installer as root or through sudo.'
for command in curl tar sha256sum flock ss systemctl; do
    command -v "$command" >/dev/null || fail "Required command missing: $command"
done

version=1.5.0
architecture=$(uname -m)
case "$architecture" in
    x86_64) digest=935892e4ad570d694f7ad2780f800077b99fd72d9a56ac982792fdd04ef631b4 ;;
    aarch64) digest=99a14d2ff541711f1b175a15e0c1571a45f46c171d655cda29849d91d90a5c9c ;;
    *) fail "Unsupported relay architecture: $architecture" ;;
esac

exec 9>/run/lock/farcaster-relay.lock
flock -x 9
service=farcaster-relay.service
config_dir=/etc/farcaster-relay
bin_dir=/usr/local/lib/farcaster-relay
unit=/etc/systemd/system/$service
if [[ ! -e $unit ]] && [[ -n $(ss -H -ltn 'sport = :443 or sport = :3340') ]]; then
    fail 'TCP port 443 or 3340 is in use. Choose a server with both ports free.'
fi

work=$(mktemp -d)
modified=()
service_touched=false
enable_attempted=false
was_active=false
was_enabled=false
verified=false

cleanup() {
    local status=$? destination name rollback_ok=true
    trap - EXIT
    if ! $verified; then
        if $enable_attempted && ! $was_enabled; then
            systemctl disable "$service" || rollback_ok=false
        fi
        if $service_touched && ! $was_active; then
            systemctl stop "$service" || rollback_ok=false
        fi
        for destination in "${modified[@]}"; do
            name=${destination##*/}
            if [[ -e $work/previous/$name || -L $work/previous/$name ]]; then
                if ! { cp -a -- "$work/previous/$name" "$destination.rollback" &&
                    mv -f -- "$destination.rollback" "$destination"; }; then
                    rollback_ok=false
                fi
            else
                rm -f -- "$destination" || rollback_ok=false
            fi
            rm -f -- "$destination.new" || rollback_ok=false
        done
        if (( ${#modified[@]} )); then
            systemctl daemon-reload || rollback_ok=false
        fi
        if $service_touched && $was_active && (( ${#modified[@]} )); then
            systemctl restart "$service" || rollback_ok=false
        fi
    fi
    if $rollback_ok; then
        rm -rf -- "$work"
    else
        printf 'The relay could not be fully restored. Backups are in %s/previous.\n' "$work" >&2
        status=1
    fi
    exit "$status"
}

trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
artifact=iroh-relay-v$version-$architecture-unknown-linux-musl.tar.gz
binary=$bin_dir/iroh-relay-$version
if [[ ! -x $binary ]]; then
    curl --fail --silent --show-error --location --proto '=https' --proto-redir '=https' \
        --connect-timeout 10 --max-time 120 \
        --output "$work/$artifact" "https://github.com/n0-computer/iroh/releases/download/v$version/$artifact"
    (cd "$work" && printf '%s  %s\n' "$digest" "$artifact" | sha256sum --check --status) ||
        fail 'The relay download did not match the recorded checksum.'
    tar -xzf "$work/$artifact" -C "$work" --no-same-owner --no-same-permissions
    executable=$(find "$work" -name iroh-relay -type f -print -quit)
    [[ -n $executable ]] || fail 'The release archive has no iroh-relay executable.'
    install -d -m 0755 "$bin_dir"
    install -m 0755 "$executable" "$binary"
fi

{
    printf 'http_bind_addr = "127.0.0.1:3340"\nenable_metrics = false\n'
    printf 'access.allowlist = [\n'
    printf '  "%s",\n' "$@"
    printf ']\n\n[tls]\n'
    printf 'https_bind_addr = "[::]:443"\ncert_mode = "LetsEncrypt"\n'
    printf 'hostname = "%s"\ncontact = "%s"\ncert_dir = "/var/lib/farcaster-relay"\n' "$hostname" "$contact"
} >"$work/relay.toml"

cat >"$work/$service" <<EOF
[Unit]
Description=Farcaster relay (iroh-relay)
Wants=network-online.target
After=network-online.target

[Service]
ExecStart=$binary --config-path $config_dir/relay.toml
DynamicUser=yes
StateDirectory=farcaster-relay
AmbientCapabilities=CAP_NET_BIND_SERVICE
CapabilityBoundingSet=CAP_NET_BIND_SERVICE
NoNewPrivileges=yes
Restart=on-failure
RestartSec=5

[Install]
WantedBy=multi-user.target
EOF

if systemctl is-active --quiet "$service"; then was_active=true; fi
if systemctl is-enabled --quiet "$service"; then was_enabled=true; fi
mkdir "$work/previous"
install -d -m 0755 "$config_dir"
for destination in "$config_dir/relay.toml" "$unit"; do
    name=${destination##*/}
    source=$work/$name
    if ! cmp -s "$source" "$destination"; then
        if [[ -e $destination || -L $destination ]]; then
            cp -a -- "$destination" "$work/previous/$name"
        fi
        modified+=("$destination")
        install -m 0644 "$source" "$destination.new"
        mv -f -- "$destination.new" "$destination"
    fi
done

if (( ${#modified[@]} )); then
    systemctl daemon-reload
    service_touched=true
    systemctl restart "$service"
elif ! $was_active; then
    service_touched=true
    systemctl start "$service"
fi

for (( attempt=0; attempt<12; attempt++ )); do
    code=$(curl --silent --max-time 4 --noproxy '*' --resolve "$hostname:443:127.0.0.1" \
        --output /dev/null --write-out '%{http_code}' "https://$hostname/ping") || code=
    if [[ $code == 200 ]]; then
        enable_attempted=true
        systemctl enable "$service"
        verified=true
        printf 'https://%s/\n' "$hostname"
        exit 0
    fi
    sleep 5
done
fail "HTTPS verification failed. Check DNS, inbound TCP 443, and journalctl -u $service."
