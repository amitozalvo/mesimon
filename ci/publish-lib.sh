# Sourced by the Bash publishing scripts. release.env is trusted shell code.
# It can export GH_TOKEN and MESIMON_DEPLOY_KEYCHAIN. No keychain is unlocked.
publish_require_private() {
  local mode
  mode=$(stat -f '%Lp' "$1" 2>/dev/null) || mode=$(stat -c '%a' "$1" 2>/dev/null) || mode=
  if [ ! -f "$1" ] || [ -L "$1" ] || [ ! -O "$1" ] || [ "$mode" != 600 ]; then
    echo "error: $1 must be a regular file you own with permissions 0600" >&2
    exit 1
  fi
}

# $1 is the original working directory, followed by the original arguments.
# Re-exec before sourcing credentials, once for the entire chain of scripts.
publish_init() {
  local caller=$1 env_file="$HOME/.config/mesimon/release.env"
  shift
  if [ "${MESIMON_PUBLISH_AWAKE:-}" != 1 ] && [ "$(uname -s)" = Darwin ] && command -v caffeinate >/dev/null; then
    cd "$caller"
    export MESIMON_PUBLISH_AWAKE=1
    exec caffeinate -is "$BASH" "$0" "$@"
  fi

  set +x
  if [ -e "$env_file" ] || [ -L "$env_file" ]; then
    publish_require_private "$env_file"
    . "$env_file"
  fi
  export GH_TOKEN MESIMON_DEPLOY_KEYCHAIN
}

publish_check_gh() {
  if [ -n "${GH_TOKEN:-}" ]; then
    gh api user --silent || die "GitHub authentication failed" "check GH_TOKEN"
  else
    gh auth status >/dev/null 2>&1 || die "gh is not logged in" "gh auth login"
  fi
}

# Only the network command gets this askpass and an empty credential helper
# list. Git otherwise consults configured helpers before asking for a password.
publish_git() (
  if [ -z "${GH_TOKEN:-}" ]; then
    exec git "$@"
  fi
  local dir
  dir=$(mktemp -d) || exit 1
  trap 'rm -rf "$dir"' EXIT
  cat > "$dir/askpass" <<'ASKPASS' || exit 1
#!/bin/sh
case "$1" in
  "Username for 'https://github.com':"*) printf '%s\n' x-access-token ;;
  "Password for 'https://x-access-token@github.com':"*) printf '%s\n' "$GH_TOKEN" ;;
  *) exit 1 ;;
esac
ASKPASS
  chmod 0700 "$dir/askpass" || exit 1
  export GH_TOKEN
  LC_ALL=C GIT_TERMINAL_PROMPT=0 GIT_ASKPASS="$dir/askpass" \
    git -c credential.helper= -c credential.username=x-access-token -c credential.useHttpPath=false \
      -c url.https://github.com/.insteadOf=git@github.com: \
      -c url.https://github.com/.insteadOf=ssh://git@github.com/ "$@"
)
