// liangliang_profile.gs 的 applyOps 測試。用法: node test_profile.js（容器內）
const assert = require("assert");
const fs = require("fs");
const vm = require("vm");
const src = fs.readFileSync(__dirname + "/liangliang_profile.gs", "utf8");
const ctx = { module: { exports: {} } };
vm.runInNewContext(src, ctx);
const { applyOps } = ctx.module.exports;

let r = applyOps([], [{ action: "add", content: "小芸喜歡藍色" }], 100);
assert.ok(r.ok);
assert.deepStrictEqual(Array.from(r.entries), ["小芸喜歡藍色"]);

r = applyOps(["小芸喜歡藍色"], [{ action: "add", content: "小芸喜歡藍色" }], 100);
assert.ok(r.ok && r.entries.length === 1 && r.message.includes("沒有重複"), "重複新增");

r = applyOps(["小芸喜歡藍色，也喜歡貓"], [{ action: "patch", old_text: "藍色", content: "紫色" }], 100);
assert.strictEqual(r.entries[0], "小芸喜歡紫色，也喜歡貓", "patch 只換一段");

r = applyOps(["爸爸生日 3 月 5 日"], [{ action: "patch", old_text: "爸爸生日 3 月 5 日", content: "爸爸生日 3 月 6 日" }], 100);
assert.strictEqual(r.entries[0], "爸爸生日 3 月 6 日", "整筆比對優先");

r = applyOps(["a 貓 b", "c 貓 d"], [{ action: "remove", old_text: "貓" }], 100);
assert.ok(!r.ok && r.error.includes("不只一筆"), "多筆符合要拒絕");

r = applyOps(["一二三"], [{ action: "remove", old_text: "四五" }], 100);
assert.ok(!r.ok && r.closest_entries, "找不到要附最接近的");

r = applyOps(["一"], [{ action: "replace", old_text: "一", content: "二" }], 100);
assert.ok(!r.ok && r.error.includes("patch"), "沒有 replace");

const full = ["1234567890", "abcdefghij"];
r = applyOps(full, [{ action: "add", content: "新的一筆很長很長" }], 25);
assert.ok(!r.ok && r.error.includes("超過上限") && r.current_entries.length === 2, "超過上限整批拒絕");

r = applyOps(full, [{ action: "remove", old_text: "123" }, { action: "add", content: "新的一筆很長很長" }], 25);
assert.ok(r.ok && r.entries.length === 2, "同一批先刪再加");

r = applyOps(["x"], [{ action: "add", content: "有§分隔\u0007控制" }], 100);
assert.strictEqual(r.entries[1], "有 分隔 控制", "清掉 § 與控制字元");

r = applyOps([], [{ action: "add", content: "長".repeat(201) }], 1000);
assert.ok(!r.ok && r.error.includes("200"), "單筆上限");

console.log("applyOps 測試全部通過");
