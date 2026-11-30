# Helpers for reading and writing .env, sourced by the scripts in scripts/ and by install.sh.
# Run them from the repository root.

# env_get KEY: the value of an active KEY=... line in .env (quotes removed), or nothing
env_get() {
  [ -f .env ] || return 0
  sed -n "s/^[[:space:]]*$1=//p" .env | tail -1 | sed -E "s/[[:space:]]+#.*$//; s/^['\"]//; s/['\"]\$//"
}

# env_set KEY VALUE: replace KEY's line (commented out or not), else add it. Values with spaces are quoted.
env_set() {
  local key="$1" value="$2"
  case "$value" in *[[:space:]]*) value="'$value'" ;; esac
  [ -f .env ] || touch .env
  if grep -qE "^[#[:space:]]*${key}=" .env; then
    # first matching line only, so a commented example further down stays as it is
    awk -v k="$key" -v v="$value" 'BEGIN{done=0} { if (!done && $0 ~ "^[#[:space:]]*" k "=") { print k "=" v; done=1 } else print }' .env > .env.tmp && mv .env.tmp .env
  else
    printf '%s=%s\n' "$key" "$value" >> .env
  fi
}

# env_unset KEY: remove KEY's active line
env_unset() { [ -f .env ] && sed -i -E "/^${1}=/d" .env || true; }

# placeholder PATH: true for the example paths in .env.example
placeholder() { case "$1" in ""|/home/you/*) return 0 ;; *) return 1 ;; esac; }
