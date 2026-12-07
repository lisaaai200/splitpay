// SplitPay minimal frontend: Freighter for signing, stellar-sdk for RPC.
/* global StellarSdk, freighterApi, qrcode */
const S = StellarSdk;
const RPC_URL = "https://soroban-testnet.stellar.org";
const PASSPHRASE = S.Networks.TESTNET;
const STROOPS = 10_000_000n;
const server = new S.rpc.Server(RPC_URL);
const fr = (window.freighterApi && (window.freighterApi.default || window.freighterApi)) || null;

const $ = (id) => document.getElementById(id);
let me = null;
let currentTab = null;
let timer = null;

function log(msg) { $("log").textContent = `${new Date().toLocaleTimeString()}  ${msg}\n` + $("log").textContent; }
const xlm = (v) => (Number(BigInt(v)) / Number(STROOPS)).toLocaleString(undefined, { maximumFractionDigits: 7 });
const short = (a) => `${a.slice(0, 5)}…${a.slice(-5)}`;
const contractId = () => $("contract").value.trim();

// ---- URL params: ?c=<contract>&tab=<id> ----
const params = new URLSearchParams(location.search);
if (params.get("c")) $("contract").value = params.get("c");
if (params.get("t")) $("token").value = params.get("t");

// ---- wallet ----
async function connect() {
  if (!fr) throw new Error("Freighter API not loaded");
  const r = await fr.requestAccess();
  if (r.error) throw new Error(r.error.message || r.error);
  me = r.address;
  $("me").textContent = me;
  log(`connected ${me}`);
  if (currentTab !== null) refresh();
}

// ---- contract calls ----
function sortedAddressMap(entries) {
  // Soroban requires map keys in ascending order (by ScVal ordering); for
  // addresses this matches byte-wise comparison of their XDR encoding.
  const items = entries.map(([addr, amt]) => {
    const key = new S.Address(addr).toScVal();
    return { key, bytes: key.toXDR(), val: S.nativeToScVal(amt, { type: "i128" }) };
  });
  items.sort((a, b) => {
    for (let i = 0; i < Math.min(a.bytes.length, b.bytes.length); i++) {
      if (a.bytes[i] !== b.bytes[i]) return a.bytes[i] - b.bytes[i];
    }
    return a.bytes.length - b.bytes.length;
  });
  return S.xdr.ScVal.scvMap(items.map((i) => new S.xdr.ScMapEntry({ key: i.key, val: i.val })));
}

async function simulate(method, ...args) {
  // read-only: any well-formed source works for simulation
  const src = new S.Account(me || S.Keypair.random().publicKey(), "0");
  const tx = new S.TransactionBuilder(src, { fee: S.BASE_FEE, networkPassphrase: PASSPHRASE })
    .addOperation(new S.Contract(contractId()).call(method, ...args))
    .setTimeout(30).build();
  const sim = await server.simulateTransaction(tx);
  if (!S.rpc.Api.isSimulationSuccess(sim)) throw new Error(sim.error || "simulation failed");
  return S.scValToNative(sim.result.retval);
}

async function invoke(method, ...args) {
  if (!me) await connect();
  const account = await server.getAccount(me);
  let tx = new S.TransactionBuilder(account, { fee: S.BASE_FEE, networkPassphrase: PASSPHRASE })
    .addOperation(new S.Contract(contractId()).call(method, ...args))
    .setTimeout(120).build();
  tx = await server.prepareTransaction(tx);
  const signed = await fr.signTransaction(tx.toXDR(), { networkPassphrase: PASSPHRASE, address: me });
  if (signed.error) throw new Error(signed.error.message || signed.error);
  const sent = await server.sendTransaction(S.TransactionBuilder.fromXDR(signed.signedTxXdr, PASSPHRASE));
  if (sent.status === "ERROR") throw new Error("send failed: " + JSON.stringify(sent.errorResult));
  log(`${method}: submitted ${sent.hash}`);
  for (let i = 0; i < 30; i++) {
    await new Promise((r) => setTimeout(r, 1500));
    const res = await server.getTransaction(sent.hash);
    if (res.status === "SUCCESS") {
      log(`${method}: confirmed https://stellar.expert/explorer/testnet/tx/${sent.hash}`);
      return res.returnValue ? S.scValToNative(res.returnValue) : null;
    }
    if (res.status === "FAILED") throw new Error(`${method} failed (tx ${sent.hash})`);
  }
  throw new Error(`${method}: timed out waiting for ${sent.hash}`);
}

const addr = (a) => new S.Address(a).toScVal();
const u64 = (n) => S.nativeToScVal(BigInt(n), { type: "u64" });

// ---- open form ----
function addRow(a = "", amt = "") {
  const d = document.createElement("div");
  d.className = "row";
  d.innerHTML = `<input placeholder="payer G..." value="${a}"><input type="number" step="0.0000001" min="0" placeholder="XLM" value="${amt}">`;
  $("rows").appendChild(d);
}
function toStroops(s) {
  const [w, f = ""] = s.trim().split(".");
  return BigInt(w || "0") * STROOPS + BigInt((f + "0000000").slice(0, 7));
}

async function openTab() {
  const rows = [...$("rows").children]
    .map((r) => [r.children[0].value.trim(), r.children[1].value.trim()])
    .filter(([a, v]) => a && v);
  if (!rows.length) throw new Error("add at least one payer");
  if (!me) await connect();
  const deadline = Math.floor(Date.now() / 1000) + Number($("hours").value) * 3600;
  const shares = sortedAddressMap(rows.map(([a, v]) => [a, toStroops(v)]));
  const id = await invoke("open", addr(me), addr($("payee").value.trim()), addr($("token").value.trim()), u64(deadline), shares);
  log(`opened tab #${id}`);
  showTab(Number(id));
}

// ---- tab view ----
function showTab(id) {
  currentTab = id;
  $("tabBox").classList.remove("hidden");
  $("tabId").textContent = id;
  const url = new URL(location.href.split("?")[0]);
  url.searchParams.set("c", contractId());
  url.searchParams.set("tab", id);
  if ($("token").value.trim() !== $("token").defaultValue) url.searchParams.set("t", $("token").value.trim());
  $("link").value = url.toString();
  history.replaceState(null, "", url);
  const q = qrcode(0, "M");
  q.addData(url.toString());
  q.make();
  $("qr").innerHTML = q.createImgTag(4, 8);
  clearInterval(timer);
  refresh();
  timer = setInterval(refresh, 6000);
}

async function refresh() {
  if (currentTab === null) return;
  try {
    const t = await simulate("get", u64(currentTab));
    const status = Array.isArray(t.status) ? t.status[0] : t.status;
    const total = BigInt(t.total), got = status === "Settled" ? total : BigInt(t.collected);
    const pct = total > 0n ? Number((got * 100n) / total) : 0;
    $("status").textContent = status;
    $("status").className = "pill" + (status === "Settled" ? " ok" : "");
    $("fill").style.width = pct + "%";
    const dl = new Date(Number(t.deadline) * 1000);
    $("progress").textContent = `${xlm(got)} / ${xlm(total)} collected (${pct}%) · payee ${short(t.payee)} · deadline ${dl.toLocaleString()}`;
    const shares = Object.entries(t.shares), paid = t.paid || {};
    $("payers").innerHTML = shares.map(([a, v]) => {
      const done = paid[a] && BigInt(paid[a]) > 0n;
      return `<tr><td class="addr">${a}${a === me ? " (you)" : ""}</td><td>${xlm(v)} XLM</td><td><span class="pill${done ? " ok" : ""}">${done ? "paid" : "waiting"}</span></td></tr>`;
    }).join("");
    const mine = me && shares.some(([a]) => a === me);
    const iPaid = me && paid[me] && BigInt(paid[me]) > 0n;
    const expired = Date.now() / 1000 > Number(t.deadline);
    $("payBtn").classList.toggle("hidden", !(mine && !iPaid && status === "Open" && !expired));
    $("refundBtn").classList.toggle("hidden", !(iPaid && (status === "Cancelled" || (status === "Open" && expired))));
    $("cancelBtn").classList.toggle("hidden", !(me === t.organiser && status === "Open"));
    if (status !== "Open") clearInterval(timer);
  } catch (e) {
    log("refresh: " + e.message);
  }
}

// ---- wiring ----
const guard = (fn) => async (ev) => {
  ev.target.disabled = true;
  try { await fn(); } catch (e) { log("error: " + e.message); } finally { ev.target.disabled = false; }
};
$("connect").onclick = guard(connect);
$("addRow").onclick = () => addRow();
$("openBtn").onclick = guard(openTab);
$("payBtn").onclick = guard(async () => { await invoke("pay", u64(currentTab), addr(me)); refresh(); });
$("refundBtn").onclick = guard(async () => { await invoke("refund", u64(currentTab), addr(me)); refresh(); });
$("cancelBtn").onclick = guard(async () => { await invoke("cancel", u64(currentTab)); refresh(); });
addRow(); addRow();
if (params.get("tab") && contractId()) showTab(Number(params.get("tab")));
