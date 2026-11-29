/**
 * 亮亮的雲端個性與記憶（Google Apps Script 網頁服務，資料存在綁定的 Google 試算表）。
 *
 * 安裝：見 docs/07-cloud-memory.md。
 * - 個性：試算表同一個資料夾裡的 soul.md（Google 文件或純文字檔），找不到才用 soul 分頁的 A1
 * - 試算表分頁：memory（A 欄一列一筆，亮亮的筆記）、user（A 欄一列一筆，家人檔案）、log（寫入紀錄）
 * - 指令碼屬性 SECRET：裝置的 PROFILE_SECRET，對不上就拒絕
 *
 * 請求：POST JSON
 *   {"secret": "...", "action": "get"}
 *   {"secret": "...", "action": "memory", "target": "memory"|"user", "operations": [{"action": "add"|"patch"|"remove", "content": "...", "old_text": "..."}]}
 * 記憶的規則仿照 Hermes Agent：沒有 replace；patch 只換掉 old_text 那一段；一批操作的結果超過上限就整批拒絕，
 * 回傳目前的條目與用量，讓模型自己刪掉或縮短舊的再送一次。
 */

// 上限（字）配合 ESP32：中文一字 3 bytes，三份合計約 6 KB，加上韌體指示 session.update 約 9 KB
var LIMITS = { soul: 600, memory: 900, user: 600 };
var ENTRY_MAX = 200;

function doPost(e) {
  var req;
  try {
    req = JSON.parse(e.postData.contents);
  } catch (err) {
    return reply_({ ok: false, error: "不是 JSON" });
  }
  var secret = PropertiesService.getScriptProperties().getProperty("SECRET");
  if (!secret || req.secret !== secret) {
    return reply_({ ok: false, error: "密碼錯誤" });
  }
  var lock = LockService.getScriptLock();
  lock.waitLock(10000);
  try {
    if (req.action === "get") return reply_(getAll_());
    if (req.action === "memory") return reply_(applyMemory_(req));
    return reply_({ ok: false, error: "不認得的 action" });
  } finally {
    lock.releaseLock();
  }
}

function reply_(obj) {
  return ContentService.createTextOutput(JSON.stringify(obj)).setMimeType(ContentService.MimeType.JSON);
}

function sheet_(name) {
  var ss = SpreadsheetApp.getActiveSpreadsheet();
  return ss.getSheetByName(name) || ss.insertSheet(name);
}

function readEntries_(target) {
  var sh = sheet_(target);
  var n = sh.getLastRow();
  if (n === 0) return [];
  return sh.getRange(1, 1, n, 1).getValues().map(function (r) { return String(r[0]).trim(); })
    .filter(function (s) { return s.length > 0; });
}

function writeEntries_(target, entries) {
  var sh = sheet_(target);
  sh.clearContents();
  if (entries.length) sh.getRange(1, 1, entries.length, 1).setValues(entries.map(function (s) { return [s]; }));
}

function getAll_() {
  var info = soulInfo_();
  return {
    ok: true,
    soul: info.text.trim().slice(0, LIMITS.soul),
    soul_source: info.source,
    memory: store_("memory", readEntries_("memory")),
    user: store_("user", readEntries_("user")),
  };
}

/**
 * 個性：試算表所在資料夾的 soul.md；沒有就用 soul 分頁 A1。
 * source 標明來源（"soul.md"、"A1"，或 "A1（soul.md 讀取失敗：錯誤訊息）"），方便確認部署與授權。
 */
function soulInfo_() {
  var why = "找不到 soul.md";
  try {
    var parents = DriveApp.getFileById(SpreadsheetApp.getActiveSpreadsheet().getId()).getParents();
    while (parents.hasNext()) {
      var files = parents.next().getFilesByName("soul.md");
      if (files.hasNext()) {
        var f = files.next();
        var text = f.getMimeType() === MimeType.GOOGLE_DOCS
          ? DocumentApp.openById(f.getId()).getBody().getText()
          : f.getBlob().getDataAsString("UTF-8");
        return { text: text, source: "soul.md" };
      }
    }
  } catch (err) {
    why = "soul.md 讀取失敗：" + err;   // 多半是沒授權 Drive 或文件：在編輯器執行一次 testSoul
  }
  return { text: String(sheet_("soul").getRange("A1").getValue() || ""), source: "A1（" + why + "）" };
}

/** 在 Apps Script 編輯器手動執行一次：會跳出 Drive 與文件的授權畫面，並在記錄裡印出讀到的個性 */
function testSoul() {
  var info = soulInfo_();
  Logger.log("來源：" + info.source);
  Logger.log(info.text);
}

function store_(target, entries) {
  return { entries: entries, used: used_(entries), limit: LIMITS[target] };
}

/** 用量：各條目字數加上分隔符號 § 的數量 */
function used_(entries) {
  var n = 0;
  entries.forEach(function (s) { n += s.length; });
  return n + Math.max(0, entries.length - 1);
}

function applyMemory_(req) {
  var target = req.target;
  if (target !== "memory" && target !== "user") return { ok: false, error: "target 要是 memory 或 user" };
  var ops = req.operations;
  if (!ops || !ops.length) return { ok: false, error: "operations 是空的" };
  var current = readEntries_(target);
  var result = applyOps(current, ops, LIMITS[target]);
  if (result.ok) {
    writeEntries_(target, result.entries);
    sheet_("log").appendRow([new Date(), target, JSON.stringify(ops)]);
    return { ok: true, message: result.message, usage: result.usage, entries: result.entries };
  }
  return result;
}

/**
 * 套用一批操作（純函式，tools/cloud/test_profile.js 有測試）。
 * 回傳 {ok, entries, usage, message} 或 {ok:false, error, current_entries, usage}
 */
function applyOps(entries, ops, limit) {
  var next = entries.slice();
  var notes = [];
  for (var i = 0; i < ops.length; i++) {
    var op = ops[i] || {};
    var content = clean_(op.content);
    var old = clean_(op.old_text);
    if (op.action === "replace") return fail_(entries, limit, "沒有 replace，請用 patch 只改要改的那一段");
    if (op.action === "add") {
      if (!content) return fail_(entries, limit, "add 需要 content");
      if (content.length > ENTRY_MAX) return fail_(entries, limit, "單筆最多 " + ENTRY_MAX + " 字，請拆成幾筆或縮短");
      if (next.indexOf(content) >= 0) { notes.push("已有相同的一筆，沒有重複新增"); continue; }
      next.push(content);
    } else if (op.action === "patch" || op.action === "remove") {
      if (!old) return fail_(entries, limit, op.action + " 需要 old_text");
      var idx = findEntry_(next, old);
      if (idx.error) return fail_(entries, limit, idx.error, idx.closest);
      if (op.action === "remove") {
        next.splice(idx.i, 1);
      } else {
        var e = next[idx.i];
        if (e === old) {
          next[idx.i] = content;
        } else {
          if (e.split(old).length - 1 !== 1) return fail_(entries, limit, "old_text 在那一筆裡出現不只一次，請給長一點的片段");
          next[idx.i] = e.replace(old, content);
        }
        if (!next[idx.i]) next.splice(idx.i, 1);
      }
    } else {
      return fail_(entries, limit, "action 要是 add、patch 或 remove");
    }
  }
  var u = used_(next);
  if (u > limit) {
    return fail_(entries, limit, "超過上限 " + limit + " 字（這批之後會是 " + u + " 字）。請把刪掉或縮短舊條目（remove、patch）" +
      "和新增的內容放在同一批 operations 再送一次，至少要空出 " + (u - limit) + " 字");
  }
  return { ok: true, entries: next, usage: usage_(next, limit), message: notes.join("；") || "已寫入，下次對話開始生效" };
}

function findEntry_(entries, old) {
  for (var i = 0; i < entries.length; i++) if (entries[i] === old) return { i: i };
  var hits = [];
  for (var j = 0; j < entries.length; j++) if (entries[j].indexOf(old) >= 0) hits.push(j);
  if (hits.length === 1) return { i: hits[0] };
  if (hits.length > 1) return { error: "old_text 符合不只一筆，請給更長、更獨特的片段" };
  return { error: "找不到含 old_text 的條目", closest: closest_(entries, old) };
}

function closest_(entries, old) {
  var chars = old.split("");
  return entries.map(function (e) {
    var score = chars.filter(function (c) { return e.indexOf(c) >= 0; }).length;
    return { e: e, s: score };
  }).sort(function (a, b) { return b.s - a.s; }).slice(0, 3).map(function (x) { return x.e; });
}

function usage_(entries, limit) {
  var u = used_(entries);
  return Math.round(u * 100 / limit) + "% — " + u + "/" + limit;
}

function fail_(entries, limit, msg, closest) {
  var r = { ok: false, error: msg, current_entries: entries, usage: usage_(entries, limit) };
  if (closest) r.closest_entries = closest;
  return r;
}

/** 去掉控制字元與 § 分隔符號 */
function clean_(s) {
  if (s === undefined || s === null) return "";
  return String(s).replace(/[\u0000-\u001f\u007f​-‏‪-‮§]/g, " ").trim();
}

if (typeof module !== "undefined") module.exports = { applyOps: applyOps, LIMITS: LIMITS };
