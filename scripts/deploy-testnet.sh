#!/usr/bin/env bash
# Deploy SplitPay to Stellar testnet and run a scripted demo flow.
#
#   ./scripts/deploy-testnet.sh            # deploy (or reuse) + run demo
#   SKIP_DEMO=1 ./scripts/deploy-testnet.sh
#   FORCE_REDEPLOY=1 ./scripts/deploy-testnet.sh
#
# Idempotent: identities are created/funded only if missing, the contract is
# reused if deployments/testnet.json already points at a live contract built
# from the same wasm hash. Each run of the demo opens a fresh tab and appends
# it to deployments/testnet.json.
# Testnet only: friendbot XLM has no value.
set -euo pipefail

cd "$(dirname "$0")/.."
ROOT="$(pwd)"
STELLAR="${STELLAR:-$(command -v stellar || echo "$HOME/.local/bin/stellar")}"
NET=testnet
ORG_ID=splitpay-demo
PAYEE_ID=splitpay-payee
PAYER_IDS=(splitpay-payer1 splitpay-payer2 splitpay-payer3)
# Shares in stroops (1 XLM = 10^7 stroops): 25 + 15 + 10 = 50 XLM
SHARES=(250000000 150000000 100000000)
WASM="$ROOT/target/wasm32v1-none/release/splitpay.wasm"
OUT="$ROOT/deployments/testnet.json"
LOG="$ROOT/deployments/last-run.log"
mkdir -p "$ROOT/deployments"
: >"$LOG"

for bin in "$STELLAR" jq; do
  command -v "$bin" >/dev/null 2>&1 || [ -x "$bin" ] || { echo "missing: $bin" >&2; exit 1; }
done

say() { printf '\n==> %s\n' "$*"; }

# Run a stellar command; stdout -> returned value. The tx hash (if any) is
# written to $TXF because tx() usually runs inside $(...) (a subshell);
# read it back with last_tx.
TXF="$(mktemp)"; trap 'rm -f "$TXF"' EXIT
last_tx() { cat "$TXF"; }
tx() {
  local errf out
  errf="$(mktemp)"
  if ! out="$("$STELLAR" "$@" 2>"$errf")"; then
    cat "$errf" >&2; cat "$errf" >>"$LOG"; rm -f "$errf"; return 1
  fi
  cat "$errf" >>"$LOG"
  { grep -iE 'transaction|tx/' "$errf" | grep -oE '[0-9a-f]{64}' | tail -1 || true; } >"$TXF"
  rm -f "$errf"
  printf '%s' "$out"
}

ensure_identity() {
  local name="$1"
  if "$STELLAR" keys address "$name" >/dev/null 2>&1; then
    echo "identity $name exists: $("$STELLAR" keys address "$name")"
  else
    "$STELLAR" keys generate "$name" --network "$NET" >/dev/null
    echo "identity $name created: $("$STELLAR" keys address "$name")"
  fi
  # friendbot; harmless if the account is already funded
  "$STELLAR" keys fund "$name" --network "$NET" >/dev/null 2>&1 \
    || echo "  (fund skipped/failed for $name — probably already funded)"
}

say "1/5 identities (organiser, payee, payers) + friendbot"
for id in "$ORG_ID" "$PAYEE_ID" "${PAYER_IDS[@]}"; do ensure_identity "$id"; done
ORG="$("$STELLAR" keys address "$ORG_ID")"
PAYEE="$("$STELLAR" keys address "$PAYEE_ID")"

say "2/5 build wasm"
"$STELLAR" contract build >/dev/null
WASM_HASH="$(sha256sum "$WASM" | cut -d' ' -f1)"
echo "wasm $WASM ($(stat -c %s "$WASM") bytes) sha256=$WASM_HASH"

say "3/5 native XLM Stellar Asset Contract"
XLM="$("$STELLAR" contract id asset --asset native --network "$NET")"
# The native SAC is pre-deployed on testnet; deploy only if missing.
if ! "$STELLAR" contract invoke --contract-id "$XLM" --source "$ORG_ID" --network "$NET" --send=no \
     -- decimals >/dev/null 2>&1; then
  tx contract asset deploy --asset native --source "$ORG_ID" --network "$NET" >/dev/null || true
fi
echo "XLM SAC: $XLM"

say "4/5 deploy SplitPay"
CONTRACT=""; DEPLOY_TX=""
if [ -f "$OUT" ] && [ -z "${FORCE_REDEPLOY:-}" ]; then
  prev="$(jq -r '.contract_id // empty' "$OUT")"
  prev_hash="$(jq -r '.wasm_sha256 // empty' "$OUT")"
  if [ -n "$prev" ] && [ "$prev_hash" = "$WASM_HASH" ] && \
     "$STELLAR" contract invoke --contract-id "$prev" --source "$ORG_ID" --network "$NET" --send=no -- count >/dev/null 2>&1; then
    CONTRACT="$prev"; DEPLOY_TX="$(jq -r '.deploy_tx // empty' "$OUT")"
    echo "reusing $CONTRACT"
  fi
fi
if [ -z "$CONTRACT" ]; then
  CONTRACT="$(tx contract deploy --wasm "$WASM" --source "$ORG_ID" --network "$NET" --alias splitpay)"
  DEPLOY_TX="$(last_tx)"
  echo "deployed $CONTRACT (tx $DEPLOY_TX)"
  jq -n --arg c "$CONTRACT" --arg h "$WASM_HASH" --arg t "$DEPLOY_TX" --arg x "$XLM" \
        --arg o "$ORG" --arg p "$PAYEE" --arg d "$(date -u +%FT%TZ)" \
    '{network:"testnet", contract_id:$c, wasm_sha256:$h, deploy_tx:$t, deployed_at:$d,
      token_native_xlm_sac:$x, organiser:$o, payee:$p, demo_runs:[]}' >"$OUT"
fi

if [ -n "${SKIP_DEMO:-}" ]; then
  echo "SKIP_DEMO set; done. -> $OUT"; exit 0
fi

say "5/5 demo: open tab -> ${#PAYER_IDS[@]} payers pay -> auto-settle"
shares_json="{}"
for i in "${!PAYER_IDS[@]}"; do
  a="$("$STELLAR" keys address "${PAYER_IDS[$i]}")"
  shares_json="$(jq -c --arg a "$a" --arg v "${SHARES[$i]}" '. + {($a): $v}' <<<"$shares_json")"
done
DEADLINE=$(( $(date +%s) + 3600 ))
payee_before="$(tx contract invoke --contract-id "$XLM" --source "$ORG_ID" --network "$NET" --send=no -- balance --id "$PAYEE" | tr -d '"')"

TAB_ID="$(tx contract invoke --contract-id "$CONTRACT" --source "$ORG_ID" --network "$NET" -- \
  open --organiser "$ORG" --payee "$PAYEE" --token "$XLM" --deadline "$DEADLINE" --shares "$shares_json" | tr -d '"')"
OPEN_TX="$(last_tx)"
echo "opened tab #$TAB_ID (tx $OPEN_TX) shares=$shares_json"

pays="[]"
for i in "${!PAYER_IDS[@]}"; do
  who="${PAYER_IDS[$i]}"; a="$("$STELLAR" keys address "$who")"
  st="$(tx contract invoke --contract-id "$CONTRACT" --source "$who" --network "$NET" -- \
        pay --id "$TAB_ID" --payer "$a" | tr -d '"')"
  echo "  $who paid ${SHARES[$i]} stroops -> status $st (tx $(last_tx))"
  pays="$(jq -c --arg p "$a" --arg amt "${SHARES[$i]}" --arg t "$(last_tx)" --arg s "$st" \
          '. + [{payer:$p, amount:$amt, tx:$t, status_after:$s}]' <<<"$pays")"
done

final="$(tx contract invoke --contract-id "$CONTRACT" --source "$ORG_ID" --network "$NET" --send=no -- get --id "$TAB_ID")"
payee_after="$(tx contract invoke --contract-id "$XLM" --source "$ORG_ID" --network "$NET" --send=no -- balance --id "$PAYEE" | tr -d '"')"
status="$(jq -r '.status' <<<"$final" 2>/dev/null || echo "?")"
echo "final status: $status; payee balance $payee_before -> $payee_after"

tmp="$(mktemp)"
jq --arg id "$TAB_ID" --arg ot "$OPEN_TX" --argjson pays "$pays" --arg st "$status" \
   --arg b "$payee_before" --arg a "$payee_after" --arg d "$(date -u +%FT%TZ)" \
   '.demo_runs += [{tab_id:$id, open_tx:$ot, payments:$pays, final_status:$st,
                    payee_balance_before:$b, payee_balance_after:$a, at:$d}]' "$OUT" >"$tmp"
mv "$tmp" "$OUT"
echo
echo "done -> $OUT"
echo "explorer: https://stellar.expert/explorer/testnet/contract/$CONTRACT"
