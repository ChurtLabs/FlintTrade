#!/usr/bin/env node
// Records crates/view/tests/vectors/en_in.json from the browser's own
// en-IN formatting (Intl, with ICU data), an independent reference for the
// Rust en-IN formatter. Run with Node 22 or later: string inputs keep every
// decimal digit, so rounding is exact.
//
//   node scripts/record_view_vectors/en_in.mjs
//
// FlintTrade departs from Intl in two places, and the recorder leaves those
// inputs out: a value that rounds to zero never shows a minus sign, and
// September is written "Sep". The Rust unit tests cover both by hand.

import { writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

const OUT = fileURLToPath(new URL("../../crates/view/tests/vectors/en_in.json", import.meta.url));

// A small fixed generator, so the file is the same on every run.
let seed = 0x5eed1234;
function next() {
  seed = (Math.imul(seed, 1103515245) + 12345) >>> 0;
  return seed;
}

function digits(count) {
  let text = String(1 + (next() % 9));
  for (let i = 1; i < count; i += 1) text += String(next() % 10);
  return text;
}

const values = ["0", "1", "9.995", "999", "1000", "99999", "100000", "1234567.891", "0.005", "-0.005", "12345678.905"];
for (let i = 0; i < 300; i += 1) {
  const whole = digits(1 + (next() % 15));
  const fraction = digits(1 + (next() % 6)).split("").reverse().join("");
  const sign = next() % 3 === 0 ? "-" : "";
  values.push(`${sign}${whole}.${fraction}`);
}

function roundsToNegativeZero(text, places) {
  if (!text.startsWith("-")) return false;
  const plain = new Intl.NumberFormat("en-US", {
    minimumFractionDigits: places,
    maximumFractionDigits: places,
    useGrouping: false,
  }).format(text.slice(1));
  return /^[0.]+$/.test(plain);
}

const numbers = [];
const rupees = [];
for (const value of values) {
  for (const places of [0, 2, 4]) {
    if (roundsToNegativeZero(value, places)) continue;
    const options = { minimumFractionDigits: places, maximumFractionDigits: places };
    numbers.push({ value, places, expected: new Intl.NumberFormat("en-IN", options).format(value) });
    rupees.push({
      value,
      places,
      expected: new Intl.NumberFormat("en-IN", { ...options, style: "currency", currency: "INR" }).format(value),
    });
  }
}

const dates = [];
const dateFormat = new Intl.DateTimeFormat("en-IN", { day: "numeric", month: "short", year: "numeric", timeZone: "UTC" });
for (const year of [2000, 2024, 2026, 2099]) {
  for (let month = 0; month < 12; month += 1) {
    if (month === 8) continue;
    for (const day of [1, 9, 10, 28]) {
      const iso = `${year}-${String(month + 1).padStart(2, "0")}-${String(day).padStart(2, "0")}`;
      dates.push({ date: iso, expected: dateFormat.format(new Date(`${iso}T00:00:00Z`)) });
    }
  }
}

const times = [];
const timeFormat = new Intl.DateTimeFormat("en-IN", {
  hour: "2-digit",
  minute: "2-digit",
  second: "2-digit",
  hourCycle: "h23",
  timeZone: "Asia/Kolkata",
});
for (let i = 0; i < 60; i += 1) {
  const millis = 1_600_000_000_000 + (next() % 400_000_000) * 1000;
  times.push({ unix_millis: millis, expected: timeFormat.format(new Date(millis)) });
}

const source = `Intl en-IN, Node ${process.version}, ICU ${process.versions.icu}`;
// One case per line keeps the file easy to read and to review in a diff.
const section = (name, rows) => `  ${JSON.stringify(name)}: [\n${rows.map((row) => `    ${JSON.stringify(row)}`).join(",\n")}\n  ]`;
const body = [
  `  "source": ${JSON.stringify(source)}`,
  section("numbers", numbers),
  section("rupees", rupees),
  section("dates", dates),
  section("times", times),
].join(",\n");
writeFileSync(OUT, `{\n${body}\n}\n`);
console.log(`wrote ${numbers.length} numbers, ${rupees.length} rupees, ${dates.length} dates, ${times.length} times`);
