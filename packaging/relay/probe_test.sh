#!/usr/bin/env bash
# Run a private TLS relay and test delivery with two permitted peers, then a denied peer.
set -euo pipefail
probe=$1
relay=$2
state=$(mktemp -d)
pid=
cleanup() {
  if [[ -n $pid ]]; then kill "$pid" 2>/dev/null || true; wait "$pid" 2>/dev/null || true; fi
  rm -rf -- "$state"
}
trap cleanup EXIT
openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj /CN=fixture-ca -keyout "$state/ca.key" -out "$state/ca.pem" >/dev/null 2>&1
openssl req -new -newkey rsa:2048 -nodes -subj /CN=localhost -keyout "$state/default.key" -out "$state/cert.req" >/dev/null 2>&1
printf '%s\n' 'subjectAltName=IP:127.0.0.1' 'extendedKeyUsage=serverAuth' > "$state/extensions"
openssl x509 -req -in "$state/cert.req" -CA "$state/ca.pem" -CAkey "$state/ca.key" -CAcreateserial -days 1 -extfile "$state/extensions" -out "$state/default.crt" >/dev/null 2>&1
openssl x509 -in "$state/ca.pem" -outform DER -out "$state/ca.der"
openssl rand -out "$state/sender.key" 32
openssl rand -out "$state/receiver.key" 32
ids=$("$probe" "$state" ids)
port=$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])')
cat > "$state/relay.toml" <<EOF
http_bind_addr = "127.0.0.1:0"
enable_metrics = false
access.allowlist = ["${ids%%$'\n'*}", "${ids##*$'\n'}"]
[tls]
https_bind_addr = "127.0.0.1:$port"
quic_bind_addr = "127.0.0.1:0"
cert_mode = "Manual"
cert_dir = "$state"
EOF
"$relay" --config-path "$state/relay.toml" >"$state/relay.log" 2>&1 &
pid=$!
for _ in {1..30}; do
  if curl --silent --fail --cacert "$state/ca.pem" "https://127.0.0.1:$port/ping" >/dev/null; then break; fi
  sleep 0.2
done
"$probe" "$state" verify "https://127.0.0.1:$port/" || { cat "$state/relay.log" >&2; exit 1; }
openssl rand -out "$state/sender.key" 32
if "$probe" "$state" verify "https://127.0.0.1:$port/"; then
  echo 'The relay accepted an unauthorized peer.' >&2
  exit 1
fi
echo 'Verified TLS relay delivery and allowlist rejection.'

# Hosted runners are disposable systemd Linux machines with Nix already installed.
if [[ ${3:-} == --test-systemd ]]; then
  [[ ${GITHUB_ACTIONS:-} == true && ${RUNNER_ENVIRONMENT:-} == github-hosted ]]
  config=/etc/farcaster-relay
  management=/var/lib/farcaster-relay-management
  [[ ! -e $config && ! -e $management && ! -e /nix/var/nix/profiles/farcaster-relay ]]
  package=$(dirname "$(realpath "$relay")")
  sudo install -d -m0755 "$config/fixture"
  sudo install -m0644 "$state/default.crt" "$state/default.key" "$config/fixture/"
  sudo install -d -m0700 "$management"
  sudo install -m0600 "$state/ca.der" "$management/ca.der"
  cat > "$state/adopt.toml" <<EOF
http_bind_addr = "127.0.0.1:0"
enable_metrics = false
access.allowlist = ["${ids%%$'\n'*}"]
[tls]
hostname = "127.0.0.1"
https_bind_addr = "127.0.0.1:443"
quic_bind_addr = "127.0.0.1:0"
cert_mode = "Manual"
cert_dir = "$config/fixture"
EOF
  sudo install -m0600 "$state/adopt.toml" "$config/relay.toml"
  sudo "$package/farcaster-relay" install
  sudo cmp "$state/adopt.toml" "$config/relay.toml"
  generation=$(systemctl show --property=InvocationID --value farcaster-relay.service)
  sudo "$package/farcaster-relay" install
  test "$generation" = "$(systemctl show --property=InvocationID --value farcaster-relay.service)"
  systemctl is-active --quiet farcaster-relay-update.timer
  sudo "$package/farcaster-relay" remote status 127.0.0.1 | jq -e '.automatic == false'
fi
