#!/bin/sh
# Installs the archive's plugin using the selected harness's marketplace commands.

set -eu
root=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd -P)

require() {
    for cli in "$@"; do
      command -v "$cli" >/dev/null && return
    done
    printf '%s CLI not found; nothing was installed for %s.\n' "$1" "$harness" >&2
    exit 1
}

configure_mcp() {
    plugin="$root/plugins/$1"
    binary="$plugin/bin/latch"
    # An absolute executable path leaves the MCP process in the project directory.
    if [ "$binary" != "$(printf '%s' "$binary" | LC_ALL=C tr -d '[:cntrl:]')" ]; then
      printf '%s\n' 'Move the extracted Latch folder to a path without control characters.' >&2
      exit 1
    fi
    escaped=$(printf '%s' "$binary" | sed 's/\\/\\\\/g; s/"/\\"/g')
    config=$(mktemp "$plugin/.mcp.XXXXXX")
    trap 'rm -f -- "$config"' EXIT
    printf '{"mcpServers":{"latch":{"type":"stdio","command":"%s","args":%s}}}\n' "$escaped" "$2" > "$config"
    mv -- "$config" "$plugin/.mcp.json"
}

harness=${1:-}
case "$harness" in
  codex)
    require codex
    configure_mcp codex '["mcp"]'
    codex plugin marketplace add "$root"
    codex plugin add latch@latch-tools
    ;;
  claude)
    claude plugin marketplace add "$root"
    claude plugin install latch@latch-tools
    ;;
  copilot)
    require copilot
    configure_mcp copilot '["mcp","--require-project-directory"]'
    copilot plugin marketplace add "$root"
    copilot plugin install latch@latch-tools
    ;;
  opencode)
    version=$(opencode --version)
    version=${version#opencode }
    version=${version#v}
    config_dir="${XDG_CONFIG_HOME:-"$HOME/.config"}/opencode"
    directory="$config_dir/plugins"
    mkdir -p -- "$directory"
    target="$root/plugins/opencode/index.js"
    link="$directory/latch.js"
    if [ -e "$link" ] || [ -L "$link" ]; then
      [ "$(readlink "$link" 2>/dev/null || true)" = "$target" ] || {
        printf '%s\n' 'A different plugin already exists at the OpenCode Latch link.' >&2
        exit 1
      }
    fi
    case "$version" in
      1.*)
        command -v npm >/dev/null || {
          printf '%s\n' 'Install Node.js and npm for OpenCode v1 setup.' >&2
          exit 1
        }
        printf '%s\n' 'Preparing OpenCode v1 dependencies…'
        npm install --prefix "$config_dir" --save-exact --ignore-scripts --no-audit --no-fund \
          --fetch-retries=1 --fetch-timeout=15000 "@opencode-ai/plugin@$version"
        ;;
    esac
    if [ "$(readlink "$link" 2>/dev/null || true)" != "$target" ]; then
      ln -s -- "$target" "$link"
    fi
    ;;
  openhands|cursor|devin|grok|kiro)
    case "$1" in
      cursor) require cursor-agent agent ;;
      kiro) require kiro-cli ;;
      *) require "$1" ;;
    esac
    "$root/bin/latch" install "$@"
    ;;
  kimi)
    require kimi
    printf 'In Kimi Code, run: /plugins install %s\n' "$root/plugins/kimi"
    exit 0
    ;;
  pi)
    version=$(pi --version)
    if ! printf '%s\n' "$version" | awk -F '[.+-]' '
      $1 > 1 || ($1 == 1 && ($2 > 5 || ($2 == 5 && $3 >= 2))) { supported = 1 }
      END { exit !supported }
    '; then
      printf 'Latch requires Pi 1.5.2 or later. Found %s.\n' "$version" >&2
      exit 1
    fi
    pi install "$root/plugins/pi"
    ;;
  *)
    printf '%s\n' 'Usage: ./install codex|claude|copilot|opencode|pi|openhands|kimi|cursor|devin|grok|kiro' >&2
    exit 2
    ;;
esac

printf '%s\n' 'Start a new agent session to use Latch.'
