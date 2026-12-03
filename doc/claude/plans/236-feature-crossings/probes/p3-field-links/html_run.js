// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @PLN236 P3 — html_run.js PAGE.html — load a loft --html page in headless chromium, print what it logs.
const { chromium } = require('playwright');
(async () => {
  const b = await chromium.launch();
  const p = await b.newPage();
  const out = [];
  p.on('console', m => out.push(m.text()));
  p.on('pageerror', e => out.push('PAGEERROR ' + e.message));
  await p.goto('file://' + require('path').resolve(process.argv[2]));
  let last = -1;
  for (let i = 0; i < 40 && (out.length === 0 || out.length !== last); i++) { last = out.length; await p.waitForTimeout(250); }
  console.log(out.join('\n'));
  await b.close();
})();
