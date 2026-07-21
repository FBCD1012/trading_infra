#!/usr/bin/env bash
set -euo pipefail

# Passwordless access after one-time SSH public-key installation:
#   scripts/remote_target.sh nvidia-smi
#   scripts/remote_target.sh bash

jump_host="${REMOTE_JUMP_HOST:-root@106.55.61.249}"
target_host="${REMOTE_TARGET_HOST:-user@43.247.68.20}"
ssh_key="${SSH_KEY_PATH:-${HOME}/.ssh/id_ed25519}"

if [[ ! -r "${ssh_key}" ]]; then
  printf 'SSH key not found: %s\n' "${ssh_key}" >&2
  printf 'Set SSH_KEY_PATH to the private key whose public key was installed on both hosts.\n' >&2
  exit 1
fi

ssh_args=(
  -i "${ssh_key}"
  -o IdentitiesOnly=yes
  -o StrictHostKeyChecking=accept-new
  -o ConnectTimeout=15
  -J "${jump_host}"
)

if [[ "$#" -eq 0 ]]; then
  exec ssh -tt "${ssh_args[@]}" "${target_host}"
fi

exec ssh "${ssh_args[@]}" "${target_host}" "$@"
