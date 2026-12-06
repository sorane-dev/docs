#!/usr/bin/env bash
set -euo pipefail

readonly CONFORMANCE_PACKAGE="@modelcontextprotocol/conformance@0.2.0-alpha.12"
readonly MCP_SERVER_BIN="${MCP_SERVER_BIN:-target/debug/ibisOffice-mcp}"
readonly MCP_CONFORMANCE_PORT="${MCP_CONFORMANCE_PORT:-38766}"
readonly MCP_CONFORMANCE_RUNNER="${MCP_CONFORMANCE_RUNNER:-npx}"
readonly MCP_URL="http://127.0.0.1:${MCP_CONFORMANCE_PORT}/mcp"

server_log="$(mktemp -t ibis-mcp-conformance.XXXXXX)"
server_pid=""
cleanup() {
  if [[ -n "${server_pid}" ]]; then
    kill "${server_pid}" 2>/dev/null || true
    wait "${server_pid}" 2>/dev/null || true
  fi
  rm -f "${server_log}"
}
trap cleanup EXIT INT TERM

"${MCP_SERVER_BIN}" --read-only --http "${MCP_CONFORMANCE_PORT}" >"${server_log}" 2>&1 &
server_pid=$!
for _ in {1..100}; do
  if curl --silent --fail --output /dev/null \
    --header 'Content-Type: application/json' \
    --data '{"jsonrpc":"2.0","id":1,"method":"ping"}' \
    "${MCP_URL}" 2>/dev/null; then
    break
  fi
  if ! kill -0 "${server_pid}" 2>/dev/null; then
    cat "${server_log}" >&2
    exit 1
  fi
  sleep 0.1
done
if ! kill -0 "${server_pid}" 2>/dev/null; then
  cat "${server_log}" >&2
  exit 1
fi

run_scenario() {
  local spec_version=$1
  local scenario=$2
  if [[ "${MCP_CONFORMANCE_RUNNER}" == "bunx" ]]; then
    bunx "${CONFORMANCE_PACKAGE}" server \
      --url "${MCP_URL}" \
      --scenario "${scenario}" \
      --spec-version "${spec_version}"
  else
    npx --yes "${CONFORMANCE_PACKAGE}" server \
      --url "${MCP_URL}" \
      --scenario "${scenario}" \
      --spec-version "${spec_version}"
  fi
}

# These scenarios test the capabilities ibisOffice actually advertises. The full
# runner suite also contains fixture-server tools which application servers are
# not expected to implement, so it is intentionally not baselined as failures.
for scenario in server-initialize ping tools-list resources-list prompts-list dns-rebinding-protection; do
  run_scenario 2025-11-25 "${scenario}"
done
for scenario in tools-list resources-list prompts-list dns-rebinding-protection caching http-header-validation; do
  run_scenario 2026-07-28 "${scenario}"
done
