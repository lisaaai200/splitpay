# SplitPay — group tabs that settle themselves, on Stellar

SplitPay is a Soroban smart contract (plus a one-page web app) for splitting a bill or pooling money
without anyone fronting the cash or chasing friends for their share.

Built for the **Build Your Bridge** hackathon (Rise In × Stellar, build window 8–20 Dec 2026),
Payments & Remittances theme.

**Demo video (58 s):** https://github.com/lisaaai200/splitpay/releases/download/v0.1.0-testnet/splitpay-demo.mp4  
**Testnet contract:** [CA5K3H33…C6D3](https://stellar.expert/explorer/testnet/contract/CA5K3H33K6KEX3BWTGDRPV6V2NVTIAUM2VDLOMQ76O3SKQJIAPQPC6D3)

## The problem

When a group splits a dinner, a holiday villa, or pools money to send home, one person usually pays
the whole thing and then spends weeks collecting shares by chat message. Some people never pay; the
organiser carries the risk. The reverse — everyone sending money to the organiser first — means trusting
one person with everything, with no refund if the plan falls through.

## How it works

1. **Open a tab.** The organiser lists who owes what (`payer → amount`), who gets paid (the payee),
   the token (any Stellar Asset Contract: XLM, USDC, …) and a deadline.
2. **Share the link.** Each payer opens the link / scans the QR code and pays exactly their share.
   Funds sit in the contract, not with the organiser.
3. **Auto-settle.** The payment that completes the tab sends the whole total to the payee in the same
   transaction. No one has to press "release".
4. **Safety valve.** If the tab is not full by the deadline, or the organiser cancels it, every payer
   can pull back exactly what they put in. Nobody else can touch it.

```
 payer A ──25──┐
 payer B ──15──┼──► [ SplitPay escrow ] ──50──► payee   (when the last share lands)
 payer C ──10──┘            │
                            └── refund each payer   (if cancelled / expired unfilled)
```

## Contract API (`contracts/splitpay`)

| function | signer | what it does |
|---|---|---|
| `open(organiser, payee, token, deadline, shares: Map<Address,i128>) -> u64` | organiser | creates a tab, returns its id |
| `pay(id, payer) -> Status` | payer | transfers the payer's fixed share into escrow; settles to payee when full |
| `cancel(id)` | organiser | closes an open tab; payers can then refund |
| `refund(id, payer) -> i128` | payer | returns the payer's escrowed amount (after cancel, or after an unfilled deadline) |
| `get(id) -> Tab` | — | full state: organiser, payee, token, deadline, shares, paid, total, collected, status |
| `remaining(id) -> i128` | — | amount still missing (0 once settled) |
| `has_paid(id, payer) -> bool` | — | whether the payer's share is in |
| `count() -> u64` | — | number of tabs opened (ids are `0..count`) |

`Status` is `Open | Settled | Cancelled`. Errors: `NotFound, NotPayer, AlreadyPaid, NotOpen, Expired,
NotRefundable, NothingToRefund, BadInput, NotOrganiser`.

**Events** (`#[contractevent]`, topics `[name, tab_id]`): `tab_opened`, `share_paid`, `tab_settled`,
`tab_cancelled`, `share_refunded` — enough for an indexer or the UI to follow a tab live.

Design notes
- Shares are fixed at open time, so a payer can never over- or under-pay; `pay` takes no amount.
- Paying exactly at the deadline is allowed; one second later it is rejected and refunds open up.
- State is in persistent storage with TTL extension on every touch; tab ids come from an instance counter.
- Refund zeroes the payer's balance before transferring (no double refund).

## Repository layout

```
contracts/splitpay/src/lib.rs    contract
contracts/splitpay/src/test.rs   unit tests (soroban testutils + a real SAC token)
scripts/deploy-testnet.sh        idempotent testnet deploy + scripted demo
deployments/testnet.json         written by the script (contract id, tx hashes)
web/index.html, web/app.js       static frontend (Freighter + stellar-sdk from CDN)
```

## Build and test

Requirements: Rust (stable) with the `wasm32v1-none` target, `stellar` CLI ≥ 23 (tested with 30.0.1), `jq`.

```bash
rustup target add wasm32v1-none
cargo test                    # 11 unit tests
stellar contract build        # -> target/wasm32v1-none/release/splitpay.wasm (~9 KB)
```

## Live on Stellar testnet

| | |
|---|---|
| Contract | [`CA5K3H33K6KEX3BWTGDRPV6V2NVTIAUM2VDLOMQ76O3SKQJIAPQPC6D3`](https://stellar.expert/explorer/testnet/contract/CA5K3H33K6KEX3BWTGDRPV6V2NVTIAUM2VDLOMQ76O3SKQJIAPQPC6D3) |
| Wasm sha256 | `680e93890ee3a4ef890b2b1cb3adec78de1098fbb5cb70f6f26a4d98eab931b1` |
| Deploy tx | [`fe855565…a9e34f`](https://stellar.expert/explorer/testnet/tx/fe8555652d55c66c29954725ceb8d4ecc64d28299832d7360f2db24a6aa9e34f) |
| Demo tab #0 | 3 payers (25 + 15 + 10 XLM) → auto-settled to payee, final tx [`c69ef266…724d2f`](https://stellar.expert/explorer/testnet/tx/c69ef266ab168e12fff7229d07b40df6dd3d3c74184159fc0e97710524724d2f) |

All tx hashes are in `deployments/testnet.json`.


## Deploy to testnet + scripted demo

```bash
./scripts/deploy-testnet.sh
```

The script:
1. creates (if missing) the identities `splitpay-demo` (organiser), `splitpay-payee`,
   `splitpay-payer1..3` and funds them with friendbot;
2. builds the wasm;
3. resolves the native XLM Stellar Asset Contract on testnet (deploys it only if absent);
4. deploys SplitPay — or reuses the contract in `deployments/testnet.json` if the wasm hash is unchanged
   (`FORCE_REDEPLOY=1` to force a new one);
5. runs the demo: opens a 50 XLM tab (25 + 15 + 10), each payer pays, the last payment settles to the
   payee; prints and records every tx hash in `deployments/testnet.json`.

`SKIP_DEMO=1` deploys only. Re-running is safe; each run adds one more demo tab.

Manual calls, if you prefer:

```bash
C=$(jq -r .contract_id deployments/testnet.json)
XLM=$(stellar contract id asset --asset native --network testnet)
stellar contract invoke --contract-id $C --source splitpay-demo --network testnet -- \
  open --organiser $(stellar keys address splitpay-demo) --payee $(stellar keys address splitpay-payee) \
       --token $XLM --deadline $(( $(date +%s) + 3600 )) \
       --shares "{\"$(stellar keys address splitpay-payer1)\":\"250000000\"}"
stellar contract invoke --contract-id $C --source splitpay-payer1 --network testnet -- \
  pay --id 0 --payer $(stellar keys address splitpay-payer1)
stellar contract invoke --contract-id $C --source splitpay-demo --network testnet --send=no -- get --id 0
```

## Web app

`web/` is plain HTML + JS, no build step. Serve it and open it in a browser with the
[Freighter](https://www.freighter.app/) extension set to **Testnet**:

```bash
python3 -m http.server -d web 8080   # then open http://localhost:8080/?c=<CONTRACT_ID>
```

- **Open a tab:** payee, deadline, payer rows (address + XLM). Signs with Freighter.
- **Share:** the page shows a link `?c=<contract>&tab=<id>` and a QR code.
- **Progress:** collected / total bar, per-payer paid/waiting, live refresh; "Pay my share",
  "Refund" and "Cancel" buttons appear only when they apply to the connected wallet.

## Hackathon context

- Event: Build Your Bridge (Rise In with Stellar communities in LatAm, Türkiye and APAC), 8–20 Dec 2026.
- Stellar pieces used: Soroban smart contracts (soroban-sdk 30), Stellar Asset Contract token interface,
  contract events, stellar-cli, Stellar RPC, Freighter wallet.
- Why Stellar: cheap, fast finality makes per-person micro-payments practical, and USDC on Stellar
  means the same tab works for real money (and cross-border pooling) without changing the contract.
- Next steps: USDC tabs on mainnet, passkey (smart wallet) sign-in so payers need no extension,
  partial payments, and an indexer feed of tab events for notifications.

## License

MIT
