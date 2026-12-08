#!/usr/bin/env bash
set -euo pipefail

fail() { printf '%s\n' "$*" >&2; exit 1; }
usage() {
    printf 'Usage: %s HOSTNAME ACME_EMAIL LOCAL_DEVICE_ID [PEER_DEVICE_ID ...]\n' "${0##*/}"
    printf '       %s --revoke PEER_DEVICE_ID\n' "${0##*/}"
}

if [[ ${1:-} == --help ]]; then usage; exit 0; fi
export LC_ALL=C
revoked=
if [[ ${1:-} == --revoke ]]; then
    [[ $# -eq 2 && $2 =~ ^[0-9a-f]{64}$ ]] || fail 'Use --revoke with one peer device ID.'
    revoked=$2
else
    [[ $# -ge 3 ]] || { usage >&2; exit 2; }
    hostname=$1
    contact=$2
    shift 2
fi
label='[a-zA-Z0-9]([a-zA-Z0-9-]{0,61}[a-zA-Z0-9])?'

[[ $(uname -s) == Linux && -d /run/systemd/system ]] || fail 'This installer requires Linux with systemd.'
[[ $EUID -eq 0 ]] || fail 'Run this installer as root or through sudo.'
for command in cmp curl tar sha256sum flock ip ss systemctl; do
    command -v "$command" >/dev/null || fail "Required command missing: $command"
done

version=1.5.0
architecture=$(uname -m)
case "$architecture" in
    x86_64)
        archive_digest=935892e4ad570d694f7ad2780f800077b99fd72d9a56ac982792fdd04ef631b4
        binary_digest=4a13dbcfb84be491882ef0da09144fdb014a123cd0601e0114ee77c9ebf527c1
        ;;
    aarch64)
        archive_digest=99a14d2ff541711f1b175a15e0c1571a45f46c171d655cda29849d91d90a5c9c
        binary_digest=fabe7094229c606cae063c39b5e0ca86b62d45d87e7d22b88aec9e72f453b4f7
        ;;
    *) fail "Unsupported relay architecture: $architecture" ;;
esac

exec 9>/run/farcaster-relay.lock
flock -x 9
service=farcaster-relay.service
config_dir=/etc/farcaster-relay
bin_dir=/usr/local/lib/farcaster-relay
unit=/etc/systemd/system/$service
managed_installer=$bin_dir/install-relay.sh

select_https_bind_addr() {
    local ipv6=/proc/sys/net/ipv6 ipv4_addrs ipv6_addrs
    https_bind_addr=0.0.0.0:443
    if [[ ! -r $ipv6/bindv6only || ! -r $ipv6/conf/all/disable_ipv6 ||
        ! -r $ipv6/conf/lo/disable_ipv6 || $(<"$ipv6/conf/all/disable_ipv6") == 1 ||
        $(<"$ipv6/conf/lo/disable_ipv6") == 1 ]]; then
        return
    fi
    case $(<"$ipv6/bindv6only") in
        0) https_bind_addr='[::]:443' ;;
        1)
            # A v6-only socket serves an IPv6-only host, but cannot serve an IPv4 address.
            ipv4_addrs=$(ip -o -4 address show up scope global)
            ipv6_addrs=$(ip -o -6 address show up scope global)
            if [[ -z $ipv4_addrs && -n $ipv6_addrs ]]; then https_bind_addr='[::]:443'; fi
            ;;
    esac
}

write_config() {
    printf 'http_bind_addr = "127.0.0.1:3340"\nenable_metrics = false\n'
    printf 'access.allowlist = [\n'
    printf '  "%s",\n' "$@"
    printf ']\n\n[tls]\n'
    printf 'https_bind_addr = "%s"\ncert_mode = "LetsEncrypt"\n' "$https_bind_addr"
    printf 'hostname = "%s"\ncontact = "%s"\ncert_dir = "/var/lib/farcaster-relay"\n' "$hostname" "$contact"
    printf '\n[limits.client.rx]\nbytes_per_second = 8388608\nmax_burst_bytes = 16777216\n'
}

if [[ -n $revoked ]]; then
    config=$config_dir/relay.toml
    [[ -f $config && ! -L $config && -f $unit ]] || fail 'The managed relay is not installed.'
    allowlist=()
    entry='^  "([0-9a-f]{64})",$'
    hostname_line='^hostname = "([^"]+)"$'
    contact_line='^contact = "([^"]+)"$'
    bind_line='^https_bind_addr = "(\[::\]|0\.0\.0\.0):443"$'
    hostname= contact= https_bind_addr=
    while IFS= read -r line; do
        if [[ $line =~ $entry ]]; then
            allowlist+=("${BASH_REMATCH[1]}")
        elif [[ $line =~ $hostname_line ]]; then
            hostname=${BASH_REMATCH[1]}
        elif [[ $line =~ $contact_line ]]; then
            contact=${BASH_REMATCH[1]}
        elif [[ $line =~ $bind_line ]]; then
            https_bind_addr=${BASH_REMATCH[1]}:443
        fi
    done <"$config"
    [[ -n $https_bind_addr ]] && (( ${#allowlist[@]} )) && write_config "${allowlist[@]}" | cmp -s -- "$config" - ||
        fail 'The relay configuration has changes outside the installer.'
    [[ ${allowlist[0]} != "$revoked" ]] || fail 'The relay owner cannot be revoked remotely.'
    set --
    for device in "${allowlist[@]}"; do
        if [[ $device != "$revoked" ]]; then set -- "$@" "$device"; fi
    done
fi

hostname=${hostname,,}
[[ ${#hostname} -le 253 && $hostname =~ ^$label(\.$label)+$ && ${hostname##*.} =~ [a-zA-Z] ]] ||
    fail 'Use a fully qualified DNS name, such as relay.example.com.'
[[ $contact =~ ^[a-zA-Z0-9._%+-]+@$label(\.$label)+$ ]] || fail 'Use a valid email address for ACME.'
declare -A seen_devices=()
devices=()
for device; do
    [[ $device =~ ^[0-9a-f]{64}$ ]] || fail 'Device IDs must be 64 lowercase hexadecimal characters.'
    if [[ -z ${seen_devices[$device]:-} ]]; then
        seen_devices[$device]=1
        devices+=("$device")
    fi
done

installer_source=
if [[ -z $revoked ]]; then
    select_https_bind_addr
    if [[ -e $managed_installer || -L $managed_installer ]]; then
        installer_source=${BASH_SOURCE[0]:-}
        [[ -f $installer_source ]] || fail 'Run the installer from a file to update relay management.'
    fi
fi
case "$https_bind_addr" in
    '0.0.0.0:443') loopback=127.0.0.1 ;;
    '[::]:443') loopback='[::1]' ;;
esac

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
if [[ -e $binary || -L $binary ]]; then
    [[ -f $binary && -x $binary && ! -L $binary ]] ||
        fail 'The installed relay binary is not a regular executable file.'
    printf '%s  %s\n' "$binary_digest" "$binary" | sha256sum --check --status ||
        fail 'The installed relay binary does not match the recorded checksum.'
else
    [[ -z $revoked ]] || fail 'The managed relay binary is missing. Run the relay installer.'
    curl --fail --silent --show-error --location --proto '=https' --proto-redir '=https' \
        --connect-timeout 10 --max-time 120 \
        --output "$work/$artifact" "https://github.com/n0-computer/iroh/releases/download/v$version/$artifact"
    (cd "$work" && printf '%s  %s\n' "$archive_digest" "$artifact" | sha256sum --check --status) ||
        fail 'The relay download did not match the recorded checksum.'
    tar -xzf "$work/$artifact" -C "$work" --no-same-owner --no-same-permissions
    executable=$(find "$work" -name iroh-relay -type f -print -quit)
    [[ -n $executable ]] || fail 'The release archive has no iroh-relay executable.'
    printf '%s  %s\n' "$binary_digest" "$executable" | sha256sum --check --status ||
        fail 'The extracted relay binary does not match the recorded checksum.'
    install -d -m 0755 "$bin_dir"
    install -m 0755 "$executable" "$binary"
fi

write_config "${devices[@]}" >"$work/relay.toml"
config_digest=$(sha256sum <"$work/relay.toml")
config_digest=${config_digest%% *}

# Open the config before launching iroh, which falls back to public defaults if its path is missing.
# Use the open file for both the checksum and startup so a rename cannot change what iroh reads.
cat >"$work/$service" <<EOF
[Unit]
Description=Farcaster relay (iroh-relay)
Wants=network-online.target
After=network-online.target

[Service]
ExecStart=/bin/sh -ec 'exec 3<$config_dir/relay.toml; \\
    echo "$config_digest  /proc/self/fd/3" | sha256sum --check --quiet; \\
    exec $binary --config-path /proc/self/fd/3'
DynamicUser=yes
StateDirectory=farcaster-relay
StateDirectoryMode=0700
AmbientCapabilities=CAP_NET_BIND_SERVICE
CapabilityBoundingSet=CAP_NET_BIND_SERVICE
NoNewPrivileges=yes
PrivateDevices=yes
ProtectHome=yes
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectControlGroups=yes
RestrictNamespaces=yes
LockPersonality=yes
MemoryDenyWriteExecute=yes
Environment=TOKIO_WORKER_THREADS=2
MemoryMax=256M
TasksMax=256
CPUQuota=80%
LimitNOFILE=1024
Restart=on-failure
RestartSec=5

[Install]
WantedBy=multi-user.target
EOF

if systemctl is-active --quiet "$service"; then was_active=true; fi
if [[ -z $revoked ]] && systemctl is-enabled --quiet "$service"; then was_enabled=true; fi
mkdir "$work/previous"
install -d -m 0755 "$config_dir"
destinations=("$config_dir/relay.toml" "$unit")
if [[ -n $installer_source ]]; then
    cp -- "$installer_source" "$work/install-relay.sh"
    destinations+=("$managed_installer")
fi
for destination in "${destinations[@]}"; do
    name=${destination##*/}
    source=$work/$name
    mode=0644
    if [[ $destination == "$managed_installer" ]]; then mode=0755; fi
    if ! cmp -s "$source" "$destination"; then
        if [[ -e $destination || -L $destination ]]; then
            cp -a -- "$destination" "$work/previous/$name"
        fi
        modified+=("$destination")
        install -m "$mode" "$source" "$destination.new"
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
    code=$(curl --silent --max-time 4 --noproxy '*' --resolve "$hostname:443:$loopback" \
        --output /dev/null --write-out '%{http_code}' "https://$hostname/ping") || code=
    if [[ $code == 200 ]]; then
        if [[ -z $revoked ]]; then
            enable_attempted=true
            systemctl enable --quiet "$service"
        fi
        verified=true
        if [[ -n $revoked ]]; then
            printf 'FARCASTER-REVOKED-v1 https://%s/ %s\n' "$hostname" "$revoked"
        else
            printf 'https://%s/\n' "$hostname"
        fi
        exit 0
    fi
    sleep 5
done
fail "HTTPS verification failed. Check DNS, inbound TCP 443, and journalctl -u $service."
