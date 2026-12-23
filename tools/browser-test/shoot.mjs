// Usage: node tools/browser-test/shoot.mjs URL OUT_DIR
// Setup once: (cd tools/browser-test && npm install)
// Loads the game in headless Brave, runs a few inputs, and saves screenshots.
import puppeteer from "puppeteer-core";

const [url, out] = process.argv.slice(2);
const browser = await puppeteer.launch({
  executablePath: "/usr/bin/brave-browser",
  headless: true,
  userDataDir: `${out}/profile`,
  args: ["--use-angle=swiftshader", "--enable-unsafe-swiftshader", "--no-first-run"],
  defaultViewport: { width: 1280, height: 720 },
});
const page = await browser.newPage();
page.on("console", (m) => console.log(`[console.${m.type()}] ${m.text()}`));
page.on("pageerror", (e) => console.log(`[pageerror] ${e.message}`));

const wait = (ms) => new Promise((r) => setTimeout(r, ms));
const shot = (name) => page.screenshot({ path: `${out}/${name}.png` });

await page.goto(url, { waitUntil: "load" });
await wait(3000);
await shot("1-loaded");

await page.focus("#glcanvas");

// Pick a country: click Germany, then confirm with the button.
await page.mouse.click(555, 390);
await wait(300);
await shot("1b-picked-country");
await page.mouse.move(640, 670);
await wait(100);
await page.mouse.down();
await wait(100);
await page.mouse.up();
await wait(300);
await shot("1c-playing");
// The game sees one key press per frame, so space presses out.
await page.keyboard.press("Equal");
await wait(100);
await page.keyboard.press("Equal");
await wait(300);
await shot("2-paused-speed3");

await page.keyboard.press("Space");
await wait(2000);
await shot("3-running");

await page.keyboard.press("Digit2");
await page.mouse.move(700, 330);
for (let i = 0; i < 8; i++) {
  await page.mouse.wheel({ deltaY: -100 });
  await wait(50);
}
await page.mouse.click(700, 330);
await wait(500);
await shot("4-terrain-zoomed");

// Try to lose the map: drag far away, then hold a pan key, then zoom far out.
await page.mouse.move(1200, 600);
await page.mouse.down({ button: "right" });
await page.mouse.move(0, 0, { steps: 10 });
await page.mouse.up({ button: "right" });
await page.mouse.move(1200, 600);
await page.mouse.down({ button: "right" });
await page.mouse.move(0, 0, { steps: 10 });
await page.mouse.up({ button: "right" });
await page.keyboard.down("KeyD");
await page.keyboard.down("KeyS");
await wait(3000);
await page.keyboard.up("KeyD");
await page.keyboard.up("KeyS");
for (let i = 0; i < 40; i++) {
  await page.mouse.wheel({ deltaY: 100 });
  await wait(20);
}
await wait(300);
await shot("5-pushed-to-edge");

await browser.close();
