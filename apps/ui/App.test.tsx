import { expect, open, test } from "nsh/test";

test("中文录入、宿主回执、七日图和主题", async () => {
  const app = await open("./App.tsx", {
    width: 420, height: 900,
    host: { handlers: {
      reading(payload: unknown) {
        const request = JSON.parse(String(payload));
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
