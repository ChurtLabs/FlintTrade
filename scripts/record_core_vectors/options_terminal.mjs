// Evaluates the terminal's optionsMath.ts for scripts/record_core_vectors/options.py.
//
// Reads a JSON list of cases on stdin and writes the answers as JSON on
// stdout. Run by the recorder with `node --experimental-strip-types`, which
// loads the TypeScript module without a build step.

import { readFileSync } from "node:fs";
import { bsGreeks } from "../../packages/apps/terminal/src/lib/optionsMath.ts";

const cases = JSON.parse(readFileSync(0, "utf8"));
const answers = cases.map((c) => {
  const input = {
    spot: c.spot,
    strike: c.strike,
    timeToExpiryYears: c.years,
    volatility: c.vol,
    optionType: c.kind === "CE" ? "call" : "put",
  };
  if (c.rate !== null) input.rate = c.rate;
  return { ...c, greeks: bsGreeks(input) };
});
process.stdout.write(JSON.stringify(answers));
