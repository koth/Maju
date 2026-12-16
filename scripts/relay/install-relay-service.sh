#!/usr/bin/env bash
# Install the maju-relay systemd service on the relay host.
#
# Copies scripts/relay/maju-relay.env -> /etc/maju-relay/env
# Copies scripts/relay/maju-relay.service -> /etc/systemd/system/maju-relay.service
# Creates a dedicated maju-relay system user + /var/lib/maju-relay data dir.
# Reloads systemd, enables (but does NOT start) the service.
#
# Run after scripts/deploy-relay.sh has placed the binary at
# /opt/maju-relay/bin/maju-relay-server. Start manually once you've edited
# /etc/maju-relay/env (e.g. filled in RESEND_API_KEY if you want email login):
#
#     systemctl start maju-relay
#     journalctl -u maju-relay -f
#     curl -s http://127.0.0.1:8788/health
#
# Usage:
#   scripts/relay/install-relay-service.sh                # default host
#   scripts/relay/install-relay-service.sh user@host      # another host
#   REMOTE_DIR=/opt/maju-relay scripts/relay/install-relay-service.sh
#
# Re-runnable: it overwrites the unit/env each time, preserves the DB,
# and never starts the service automatically.

set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${HERE}/../.." && pwd)"

RELAY_HOST="${1:-root@120.48.49.190}"
ENV_SRC="${REPO_ROOT}/scripts/relay/maju-relay.env"
UNIT_SRC="${REPO_ROOT}/scripts/relay/maju-relay.service"

for f in "$ENV_SRC" "$UNIT_SRC"; do
  if [[ ! -f "$f" ]]; then
    echo "missing: $f" >&2
    exit 1
  fi
done

# Copy templates to the host, then finalize installation entirely over SSH
# so we don't depend on any local tooling beyond scp/ssh.
TMP_REMOTE="/tmp/maju-relay-install.$$"
ssh "${RELAY_HOST}" "mkdir -p '${TMP_REMOTE}'"
scp "$ENV_SRC"  "${RELAY_HOST}:${TMP_REMOTE}/maju-relay.env"
scp "$UNIT_SRC" "${RELAY_HOST}:${TMP_REMOTE}/maju-relay.service"

ssh "${RELAY_HOST}" "set -euo pipefail
  tmp='${TMP_REMOTE}'

  # 1. dedicated system user/group (idempotent).
  if ! getent group maju-relay >/dev/null; then
    groupadd --system maju-relay
  fi
  if ! id -u maju-relay >/dev/null 2>&1; then
    useradd --system --gid maju-relay --no-create-home --shell /usr/sbin/nologin maju-relay
  fi

  # 2. data directory for the SQLite DB (WAL siblings need a writable dir).
  install -d -o maju-relay -g maju-relay -m 0750 /var/lib/maju-relay

  # 3. env file. Preserve an existing one by backing it up so edits made on
  # the server (e.g. RESEND_API_KEY) are not silently overwritten.
  install -d -o root -g root -m 0755 /etc/maju-relay
  if [[ -f /etc/maju-relay/env ]] && ! cmp -s \"\${tmp}/maju-relay.env\" /etc/maju-relay/env; then
    cp -a /etc/maju-relay/env /etc/maju-relay/env.bak.\$(date +%Y%m%d%H%M%S)
    echo 'preserved existing /etc/maju-relay/env as .bak.*'
  fi
  install -o root -g root -m 0640 \"\${tmp}/maju-relay.env\" /etc/maju-relay/env

  # 4. systemd unit.
  install -o root -g root -m 0644 \"\${tmp}/maju-relay.service\" /etc/systemd/system/maju-relay.service
  systemctl daemon-reload

  # 5. enable (do not start). Starting requires the binary + a reviewed env.
  systemctl enable maju-relay.service

  # 6. sanity check: confirm the binary the unit will exec exists.
  if [[ -x /opt/maju-relay/bin/maju-relay-server ]]; then
    echo 'binary present: /opt/maju-relay/bin/maju-relay-server'
  else
    echo 'WARNING: /opt/maju-relay/bin/maju-relay-server not found yet.' >&2
    echo '         Run scripts/deploy-relay.sh first, then: systemctl start maju-relay' >&2
  fi

  rm -rf \"\${tmp}\"
  echo '---'
  systemctl --no-pager --lines=0 status maju-relay.service 2>/dev/null || true
  echo 'Ready. Edit /etc/maju-relay/env then: systemctl start maju-relay'
"
