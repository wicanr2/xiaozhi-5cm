// 模擬 Apps Script 網頁服務，給裝置端在部署前測試：POST /exec 回 302，轉址後 GET 取結果（同 Apps Script 行為）。
// 記憶規則直接載入 liangliang_profile.gs 的 applyOps。資料只放在記憶體。
// 用法（容器內，--network host）: node mock_server.js <埠> <密碼>
const fs = require("fs");
const http = require("http");
const vm = require("vm");
const ctx = { module: { exports: {} } };
vm.runInNewContext(fs.readFileSync(__dirname + "/liangliang_profile.gs", "utf8"), ctx);
const { applyOps, LIMITS } = ctx.module.exports;

const [port, secret] = [Number(process.argv[2] || 18080), process.argv[3] || "test"];
const db = {
  soul: "說話活潑、帶一點小女孩的俏皮，常用「喔」「呀」結尾。",
  memory: ["家裡有一隻貓叫咪咪"],
  user: [],
};
const results = new Map();
let seq = 0;

function used(entries) {
  return entries.reduce((n, s) => n + s.length, 0) + Math.max(0, entries.length - 1);
}

function handle(req) {
  if (req.secret !== secret) return { ok: false, error: "密碼錯誤" };
  if (req.action === "get") {
    const store = (t) => ({ entries: db[t], used: used(db[t]), limit: LIMITS[t] });
    return { ok: true, soul: db.soul, memory: store("memory"), user: store("user") };
  }
  if (req.action === "memory") {
    if (req.target !== "memory" && req.target !== "user") return { ok: false, error: "target 要是 memory 或 user" };
    const r = applyOps(db[req.target], req.operations || [], LIMITS[req.target]);
    if (r.ok) db[req.target] = Array.from(r.entries);
    return r;
  }
  return { ok: false, error: "不認得的 action" };
}

http.createServer((req, res) => {
  if (req.method === "POST") {
    let body = "";
    req.on("data", (c) => (body += c));
    req.on("end", () => {
      let out;
      try { out = handle(JSON.parse(body)); } catch (e) { out = { ok: false, error: "不是 JSON" }; }
      const id = String(++seq);
      results.set(id, JSON.stringify(out));
      console.log(new Date().toISOString(), "POST", body.slice(0, 200), "→", results.get(id).slice(0, 200));
      // ESP32 送的 Host 不一定帶埠號，轉址網址用自己的埠
      const host = req.headers.host.split(":")[0];
      res.writeHead(302, { Location: `http://${host}:${port}/result?id=${id}` });
      res.end();
    });
  } else {
    const id = new URL(req.url, "http://x").searchParams.get("id");
    const body = results.get(id) || JSON.stringify({ ok: false, error: "沒有結果" });
    results.delete(id);
    res.writeHead(200, { "Content-Type": "application/json; charset=utf-8" });
    res.end(body);
  }
}).listen(port, "0.0.0.0", () => console.log(`模擬伺服器在 ${port} 埠`));
