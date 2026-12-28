#!/usr/bin/env bash
set -euo pipefail
source "$(dirname -- "${BASH_SOURCE[0]}")/../setenv.app"
cd "$TTY_RS_HOME"
if [[ "$(uname -s)" != Linux ]]; then echo 'This fixture requires isolated Linux CI with OpenSSH server.' >&2; exit 2; fi
stage=$(mktemp -d "$TTY_RS_HOME/tmp/openssh.XXXXXXXX")
ssh-keygen -q -t ed25519 -N '' -f "$stage/host_key"
ssh-keygen -q -t ed25519 -N '' -f "$stage/client_key"
cp "$stage/client_key.pub" "$stage/authorized_keys"
chmod 600 "$stage/authorized_keys"
port=$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1]); s.close()')
cat > "$stage/sshd_config" <<EOF
Port $port
ListenAddress 127.0.0.1
HostKey "$stage/host_key"
PidFile "$stage/sshd.pid"
AuthorizedKeysFile "$stage/authorized_keys"
AllowUsers $(id -un)
PasswordAuthentication no
KbdInteractiveAuthentication no
PubkeyAuthentication yes
# The ephemeral CI workspace may have group-writable ancestor directories.
# Trust only our freshly generated key via this isolated loopback daemon.
UsePAM yes
StrictModes no
PrintMotd no
LogLevel VERBOSE
EOF
sudo -n mkdir -p /run/sshd
sudo -n /usr/sbin/sshd -t -f "$stage/sshd_config"
sudo -n /usr/sbin/sshd -D -e -f "$stage/sshd_config" > "$stage/sshd.log" 2>&1 &
server_pid=$!
cleanup() {
  result=$?
  sudo -n kill "$server_pid" 2>/dev/null || true
  wait "$server_pid" 2>/dev/null || true
  if (( result != 0 )); then cat "$stage/sshd.log" >&2; fi
}
trap cleanup EXIT
python3 - "$port" <<'PY'
import socket,sys,time
deadline=time.monotonic()+10
while True:
    try:
        with socket.create_connection(('127.0.0.1',int(sys.argv[1])),1): break
    except OSError:
        if time.monotonic()>deadline: raise
        time.sleep(.1)
PY
awk -v port="$port" '{print "[127.0.0.1]:" port " " $1 " " $2}' "$stage/host_key.pub" > "$stage/known_hosts"
export TTY_RS_OPENSSH_HOST=127.0.0.1 TTY_RS_OPENSSH_PORT="$port" TTY_RS_OPENSSH_USER="$(id -un)"
export TTY_RS_OPENSSH_KEY="$stage/client_key" TTY_RS_OPENSSH_KNOWN_HOSTS="$stage/known_hosts"
cargo test --locked --features webview --test openssh_interop -- --ignored --nocapture
# rz/sz and interactive programs over the same isolated server. Needs GNU lrzsz;
# without it this part is reported as not run instead of passing silently.
if command -v rz >/dev/null && command -v sz >/dev/null; then
  export TTY_RS_LRZSZ_REMOTE_DIR="$stage/transfer"
  mkdir -p "$TTY_RS_LRZSZ_REMOTE_DIR"
  cargo test --locked --features webview --test openssh_lrzsz -- --ignored --nocapture --test-threads=1
else
  echo 'NOT RUN: lrzsz is not installed; rz/sz over OpenSSH was not verified.' >&2
  exit 3
fi
