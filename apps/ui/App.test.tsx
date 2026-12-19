import { expect, open, test } from "nsh/test";

test("中文录入、宿主回执、七日图和主题", async () => {
  const app = await open("./App.tsx", {
    width: 420, height: 900,
    host: { handlers: {
      reading(payload: unknown) {
        if (payload === "sync:status") return JSON.stringify({ open:true, phase:"Local" });
        const request = JSON.parse(String(payload));
        if (request.op === "conflicts") return JSON.stringify({Ok:[]});
        const entry = request.reading;
        const days = Array.from({ length: 7 }, (_, index) => ({
          day: "2026-12-1" + (index + 1), minutes: entry && index === 6 ? entry.minutes : 0
        }));
        return JSON.stringify({ Ok: { records: entry ? [entry] : [], days } });
      }
    }}
  });
  await app.waitFor("宿主已连接 · 同步未启用");
  await app.press("save");
  expect(app.texts()).toContain("请填写书名和 1 至 1440 分钟");
  await app.type("title", "海底两万里");
  await app.type("minutes", "35");
  await app.press("save");
  await app.waitFor("海底两万里");
  expect(app.texts().filter(text => text === "35 分钟").length).toBe(2);
  expect(JSON.stringify(app.layoutTree()).includes('"type":"canvas"')).toBe(true);
  const target = app.texts().includes("深色模式") ? "浅色模式" : "深色模式";
  await app.press("theme");
  expect(app.texts()).toContain(target);
});

test("画布只在释放时提交，重开恢复位置与比例", async () => {
  let revision = 0;
  let panels = [{ x: 14, y: 16, zoom: 100 }, { x: 146, y: 136, zoom: 100 }];
  const app = await open("./App.tsx", {
    width: 420, height: 900,
    host: { handlers: {
      reading(payload: unknown) {
        if (payload === "sync:status") return JSON.stringify({ open:true, phase:"Local" });
        const request = JSON.parse(String(payload));
        if (request.op === "conflicts") return JSON.stringify({Ok:[]});
        if (request.op === "week") return JSON.stringify({ Ok: { records: [], days: [] } });
        if (request.op === "place") {
          revision++;
          panels = request.panels;
        }
        return JSON.stringify({ Ok: { revision, panels } });
      }
    }}
  });
  await app.press("画布");
  await app.waitFor("面板 1");
  await app.dragAndHold("panel0", { x: 60, y: 30 });
  expect(revision).toBe(0);
  await app.drop();
  expect(revision).toBe(1);
  expect(panels[0]).toEqual({ x: 74, y: 46, zoom: 100 });
  await app.drag("resize0", { x: 20 });
  expect(revision).toBe(2);
  await app.press("长文");
  await app.waitFor("100000 字符");
  await app.press("画布");
  await app.waitFor("74, 46");
  expect(app.texts()).toContain("↔ 120%");
  expect(panels[1]).toEqual({ x: 146, y: 136, zoom: 100 });
});
